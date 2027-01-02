use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Point, Rect, shapes};
use vectorcraft_color::{BlendMode, Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, Artboard, CharStyle, Dash, Document, ImageBlob, ImageObject, LineCap, LineJoin, Node, NodeId, NodeKind, TextObject,
};

use crate::*;

mod actual_text;
mod blend;
mod charstroke;
mod cmykblend;
mod cmykimages;
mod colorize;
mod compression;
mod conic;
mod dashalign;
mod diamond;
mod editing;
mod encrypt;
mod file_fonts;
mod file_info;
mod focal;
mod fx;
mod gradient_overprint;
mod import_coarse_images;
mod import_color;
pub(super) mod import_fidelity;
mod import_knockout;
mod import_knockout_images;
mod import_layer_clips;
mod import_layer_nesting;
mod import_layers;
mod import_lines;
mod import_links;
mod import_options;
mod import_overprint;
mod import_turns;
mod import_xobject_groups;
pub(crate) mod jpegimages;
mod knockout_layers;
mod lab_spot;
mod layers;
mod links;
pub(super) mod live_text;
mod long_clip;
mod marks;
mod measuring;
mod mesh_export;
mod mesh_plates;
mod nested_patterns;
mod object_blend;
mod output;
mod pattern_overprint;
mod pdf13;
mod pdfx;
mod print;
mod printadvanced;
mod reader_compat;
mod reader_streaming;
mod realtext;
mod reshaped;
mod reshaped_file_fonts;
mod rgb_spot;
mod see_through_overprint;
mod settings;
mod spot_gradient_images;
mod spread;
mod stretched_strokes;
pub(super) mod stroke;
mod strokeout;
mod tagged;
mod text_placement;
mod textstroke;
mod webview;

fn doc(w: f64, h: f64) -> Document {
    Document::new(w, h)
}

fn add(d: &mut Document, mut n: Node) -> NodeId {
    n.id = d.alloc_id();
    let layer = d.default_layer().expect("layer");
    let len = d.children(Some(layer)).map_or(0, |c| c.len());
    d.insert(Some(layer), len, n).expect("insert")
}

fn rect_node(r: Rect, fill: Color) -> Node {
    Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(Paint::solid(fill), Paint::None, 0.0))
}

/// An object of `d` that places by `xf` a file with the art `art`, whose box is `frame`. Reads are kept by
/// `key`, so each test has its own.
pub(crate) fn placed_file(d: &mut Document, key: &str, art: Node, frame: Rect, xf: Affine) -> Node {
    placed_file_of(d, key, (doc(frame.width(), frame.height()), art), frame, xf)
}

/// [`placed_file`] with the definitions of `file`, such as its brushes.
pub(crate) fn placed_file_of(d: &mut Document, key: &str, (file, art): (Document, Node), frame: Rect, xf: Affine) -> Node {
    let p = vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new(format!("{key}.vectorcraft")),
        key: key.into(),
        bounding: true,
        page_box: Default::default(),
        width: frame.width(),
        height: frame.height(),
        xf,
        placement: Default::default(),
    };
    let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
    vectorcraft_doc::placed_document::prime(&p, blob.bytes.clone(), (file, art, frame));
    d.images.insert(key.into(), blob);
    Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(p)))
}

/// The box of the black square that [`file_moving_its_art`] shows.
const MOVED_ART: Rect = Rect::new(215.0, 45.0, 225.0, 55.0);

/// A file of 20 × 20 pt placed at (-60, 40), left of the first artboard. An effect on its layer moves the
/// black square in it to [`MOVED_ART`].
fn file_moving_its_art(d: &mut Document, key: &str) -> Node {
    let mut layer = Node::group(NodeId(0), vec![Arc::new(rect_node(Rect::new(5.0, 5.0, 15.0, 15.0), Color::BLACK))]);
    let right = serde_json::json!({"moveH": 270.0});
    layer.appearance.effects = vec![vectorcraft_doc::Effect { id: "distort.transform".into(), params: right, visible: true }];
    placed_file(d, key, layer, Rect::new(0.0, 0.0, 20.0, 20.0), Affine::translate((-60.0, 40.0)))
}

fn leaves(d: &Document) -> Vec<&Node> {
    let mut out = vec![];
    d.walk(|n| {
        if !n.is_container() && !matches!(n.kind, NodeKind::Path { clipping: true, .. }) {
            out.push(n);
        }
    });
    out
}

fn close(a: Rect, b: Rect, tol: f64) -> bool {
    (a.x0 - b.x0).abs() < tol && (a.y0 - b.y0).abs() < tol && (a.x1 - b.x1).abs() < tol && (a.y1 - b.y1).abs() < tol
}

/// `d` exported with the default options and imported back: the document a round trip through a PDF
/// gives.
fn roundtrip(d: &Document) -> Document {
    let bytes = export(d, &PdfOptions::default()).expect("export");
    import(&bytes).expect("import")
}

/// `d` exported uncompressed, dated `created: Some(0)` rather than by the clock: two exports of one
/// document are then the same bytes, where the clock's dates, in whole seconds, differ whenever a
/// second ticks between them.
fn uncompressed(d: &Document) -> String {
    let bytes = export(d, &PdfOptions { created: Some(0), ..PdfOptions::uncompressed() }).expect("export");
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A font with Hebrew letters: Noto Sans Hebrew where craft-fonts is built in, or an installed one.
/// `None` where there is none, and an error where craft-fonts is required.
fn hebrew_face() -> Option<Arc<vectorcraft_text::FontFace>> {
    let db = vectorcraft_text::FontDb::global();
    let families = ["Arial", "Noto Sans Hebrew", "DejaVu Sans", "Liberation Sans"];
    let face = families.into_iter().filter_map(|f| db.face(f, "Regular")).find(|f| f.covers('ש'));
    assert!(face.is_some() || std::env::var("CRAFT_FONTS_REQUIRED").as_deref() != Ok("1"), "Noto Sans Hebrew is required");
    face
}

fn page_count(bytes: &[u8]) -> usize {
    craft::pdf::syntax::Pdf::new(bytes.to_vec()).expect("parse").pages().len()
}

#[test]
fn export_is_valid_pdf() {
    let mut d = doc(200.0, 100.0);
    add(&mut d, rect_node(Rect::new(10.0, 10.0, 50.0, 50.0), Color::rgb(1.0, 0.0, 0.0)));
    let bytes = export(&d, &PdfOptions::default()).unwrap();
    assert!(bytes.starts_with(b"%PDF-1.7"));
    let tail = String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(64)..]).into_owned();
    assert!(tail.contains("startxref") && tail.contains("%%EOF"), "{tail}");
    assert!(String::from_utf8_lossy(&bytes).contains("xref"));
    assert_eq!(page_count(&bytes), 1);
}

#[test]
fn metadata_creator_and_title() {
    let mut d = doc(100.0, 100.0);
    d.title = "Poster".into();
    let s = uncompressed(&d);
    assert!(s.contains("VectorCraft"));
    assert!(s.contains("Poster"));
}

#[test]
fn one_page_per_artboard_with_sizes() {
    let mut d = doc(200.0, 100.0);
    d.artboards.push(Artboard {
        id: 2,
        name: "B".into(),
        rect: Rect::new(300.0, 0.0, 400.0, 400.0),
        locked: false,
        show_center_mark: false,
        show_cross_hairs: false,
        show_video_safe_areas: false,
        video_ruler_pixel_aspect_ratio: 1.0,
        color: None,
        guide_label: None,
    });
    d.artboards.push(Artboard {
        id: 3,
        name: "C".into(),
        rect: Rect::new(0.0, 500.0, 612.0, 1292.0),
        locked: false,
        show_center_mark: false,
        show_cross_hairs: false,
        show_video_safe_areas: false,
        video_ruler_pixel_aspect_ratio: 1.0,
        color: None,
        guide_label: None,
    });
    let bytes = export(&d, &PdfOptions::default()).unwrap();
    let pdf = craft::pdf::syntax::Pdf::new(bytes).unwrap();
    let sizes: Vec<(f32, f32)> = pdf.pages().iter().map(|p| p.render_dimensions()).collect();
    assert_eq!(sizes, vec![(200.0, 100.0), (100.0, 400.0), (612.0, 792.0)]);
}

#[test]
fn artboard_range_and_bad_index() {
    let mut d = doc(200.0, 100.0);
    d.artboards.push(Artboard {
        id: 2,
        name: "B".into(),
        rect: Rect::new(300.0, 0.0, 400.0, 400.0),
        locked: false,
        show_center_mark: false,
        show_cross_hairs: false,
        show_video_safe_areas: false,
        video_ruler_pixel_aspect_ratio: 1.0,
        color: None,
        guide_label: None,
    });
    let bytes = export(&d, &PdfOptions { artboards: Some(vec![1]), ..Default::default() }).unwrap();
    let pdf = craft::pdf::syntax::Pdf::new(bytes).unwrap();
    assert_eq!(pdf.pages().len(), 1);
    assert_eq!(pdf.pages()[0].render_dimensions(), (100.0, 400.0));
    assert_eq!(export(&d, &PdfOptions { artboards: Some(vec![5]), ..Default::default() }), Err(PdfError::BadArtboard(5)));
    d.artboards.clear();
    assert_eq!(export(&d, &PdfOptions::default()), Err(PdfError::NoArtboards));
}

#[test]
fn roundtrip_rect_and_ellipse_bounds() {
    let mut d = doc(300.0, 200.0);
    add(&mut d, rect_node(Rect::new(10.0, 20.0, 110.0, 70.0), Color::rgb(1.0, 0.0, 0.0)));
    let e = Node::path(
        NodeId(0),
        shapes::ellipse(Rect::new(150.0, 40.0, 250.0, 180.0)),
        Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0),
    );
    add(&mut d, e);
    let out = roundtrip(&d);
    let l = leaves(&out);
    assert_eq!(l.len(), 2);
    assert!(close(l[0].geometric_bounds().unwrap(), Rect::new(10.0, 20.0, 110.0, 70.0), 0.01), "{:?}", l[0].geometric_bounds());
    assert!(close(l[1].geometric_bounds().unwrap(), Rect::new(150.0, 40.0, 250.0, 180.0), 0.05), "{:?}", l[1].geometric_bounds());
    assert_eq!(out.artboards.len(), 1);
    assert!(close(out.artboards[0].rect, Rect::new(0.0, 0.0, 300.0, 200.0), 1e-6));
}

#[test]
fn an_instance_whose_art_reaches_the_page_is_written() {
    // The symbol's red rectangle, (100, 50) to (140, 90), drawn from (-50, -50): on the page, while
    // the 20 × 20 square around the origin, moved to (-60, -60) to (-40, -40), is off it.
    let mut d = doc(200.0, 100.0);
    let red = rect_node(Rect::new(100.0, 50.0, 140.0, 90.0), Color::rgb(1.0, 0.0, 0.0));
    let far = vectorcraft_doc::Symbol { dynamic: false, name: "Far".into(), art: Arc::new(red) };
    d.symbols.push(far.clone());
    let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Far".into(), xf: Affine::translate((-50.0, -50.0)) });
    add(&mut d, instance.clone());
    let out = roundtrip(&d);
    let l = leaves(&out);
    assert_eq!(l.len(), 1);
    assert!(close(l[0].geometric_bounds().unwrap(), Rect::new(50.0, 0.0, 90.0, 40.0), 0.01), "{:?}", l[0].geometric_bounds());
    // An element of a knockout group, beside a blue rectangle.
    let mut d = doc(200.0, 100.0);
    d.symbols.push(far);
    let blue = rect_node(Rect::new(150.0, 10.0, 170.0, 30.0), Color::rgb(0.0, 0.0, 1.0));
    let mut group = Node::group(NodeId(0), vec![Arc::new(instance), Arc::new(blue)]);
    group.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, group);
    let fills: Vec<[u8; 4]> = leaves(&roundtrip(&d)).iter().filter_map(|n| Some(n.appearance.fill_paint().color()?.to_rgba8(1.0))).collect();
    assert!(fills.contains(&[255, 0, 0, 255]) && fills.contains(&[0, 0, 255, 255]), "{fills:?}");
}

/// The art of a symbol that holds an instance of itself, directly or through another symbol, is written
/// once for each instance outside it: the instance inside it draws nothing.
#[test]
fn a_symbol_that_holds_itself_is_written_once() {
    let square = |x: f64, y: f64| Rect::new(x, y, x + 10.0, y + 10.0);
    let instance = |name: &str, x: f64, y: f64| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::translate((x, y)) });
    // A red square, and 20 pt to the right of it an instance of the symbol `shown`.
    let symbol = |name: &str, shown: &str| {
        let red = rect_node(square(0.0, 0.0), Color::rgb(1.0, 0.0, 0.0));
        let art = Node::group(NodeId(0), vec![Arc::new(red), Arc::new(instance(shown, 20.0, 0.0))]);
        vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: Arc::new(art) }
    };
    // "Loop" alone, and "Loop" and "Other", each in the art of the other.
    let direct = vec![symbol("Loop", "Loop")];
    let through = vec![symbol("Loop", "Other"), symbol("Other", "Loop")];
    for (symbols, columns) in [(direct, &[20.0][..]), (through, &[20.0, 40.0][..])] {
        let mut d = doc(200.0, 100.0);
        d.symbols = symbols;
        // An instance of a missing symbol draws nothing. The last instance is drawn after the art of
        // the one before it.
        add(&mut d, instance("Missing", 20.0, 20.0));
        for y in [20.0, 60.0] {
            add(&mut d, instance("Loop", 20.0, y));
        }
        let report = vectorcraft_testkit::with_stack(8 << 20, || export_with_report(&d, &PdfOptions::default()).unwrap());
        assert_eq!(report.warnings, [vectorcraft_doc::depth::symbols_note()]);
        let out = import(&report.bytes).unwrap();
        let boxes: Vec<Rect> = leaves(&out).iter().map(|n| n.geometric_bounds().unwrap()).collect();
        let expected: Vec<Rect> = [20.0, 60.0].iter().flat_map(|y| columns.iter().map(|x| square(*x, *y))).collect();
        assert_eq!(boxes.len(), expected.len(), "{boxes:?}");
        for (written, square) in boxes.iter().zip(&expected) {
            assert!(close(*written, *square, 0.01), "{boxes:?}");
        }
    }
    // The opacity mask of the instance inside is left out with it. Only the visible loop warns.
    let cases = [(20.0, 1.0, 1.0, true), (190.0, 1.0, 1.0, false), (20.0, 0.0, 1.0, false), (20.0, 1.0, 0.0, false)];
    for (x, outer_opacity, inner_opacity, noted) in cases {
        let mut inside = instance("Loop", 40.0, 0.0);
        inside.opacity = inner_opacity;
        let shown = rect_node(square(0.0, 0.0), Color::WHITE);
        inside.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(shown, true)));
        let red = rect_node(square(0.0, 0.0), Color::rgb(1.0, 0.0, 0.0));
        let art = Node::group(NodeId(0), vec![Arc::new(red), Arc::new(inside)]);
        let mut d = doc(200.0, 100.0);
        d.symbols = vec![vectorcraft_doc::Symbol { dynamic: false, name: "Loop".into(), art: Arc::new(art) }];
        let mut outer = instance("Loop", x, 20.0);
        outer.opacity = outer_opacity;
        add(&mut d, outer);
        let report = vectorcraft_testkit::with_stack(8 << 20, || export_with_report(&d, &PdfOptions::uncompressed()).unwrap());
        assert!(
            !String::from_utf8_lossy(&report.bytes).contains("/Luminosity"),
            "at x = {x}, outer opacity = {outer_opacity}, inner opacity = {inner_opacity}"
        );
        assert_eq!(
            report.warnings.contains(&vectorcraft_doc::depth::symbols_note()),
            noted,
            "at x = {x}, outer opacity = {outer_opacity}, inner opacity = {inner_opacity}"
        );
    }
}

/// A see-through instance of a symbol in that symbol's own knockout group is left out with its opacity
/// mask, so an image missing from that mask doesn't leave out the object the whole art masks. An
/// instance of another symbol keeps its mask, which the missing image makes unwritable.
#[test]
fn the_mask_of_a_symbol_inside_itself_is_left_out_of_knockout_masks() {
    for (shown, left_out) in [("Loop", false), ("Other", true)] {
        let square = rect_node(Rect::new(10.0, 10.0, 50.0, 30.0), Color::BLACK);
        let mut inside = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: shown.into(), xf: Affine::IDENTITY });
        inside.opacity = 0.5;
        let image = missing_image(Affine::new([10.0, 0.0, 0.0, 10.0, 10.0, 10.0]));
        inside.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(image, true)));
        let mut group = Node::group(NodeId(0), vec![Arc::new(square.clone()), Arc::new(inside)]);
        group.knockout = vectorcraft_doc::Knockout::On;
        let mut d = doc(100.0, 100.0);
        for (name, art) in [("Loop", group), ("Other", square)] {
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        let mask = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Loop".into(), xf: Affine::IDENTITY });
        let (warnings, paths) = vectorcraft_testkit::with_stack(8 << 20, || wide_mask_report(d, mask));
        let missing = warnings.iter().any(|w| w == "an image couldn't be decoded and is missing from the picture");
        assert_eq!((missing, paths), (left_out, if left_out { 1 } else { 2 }), "an instance of {shown}: {warnings:?}");
    }
}

/// 2,000 symbols, then two named "Mark" (a red square, then a blue one), with an instance of
/// "Mark" at (25, 25) and, in a knockout group above a green square, a half-opaque one at (70, 70).
/// With `second` the blue square's symbol is named that instead.
fn marks(second: &str) -> Document {
    let mut d = doc(100.0, 100.0);
    for i in 0..2000 {
        let art = rect_node(Rect::new(0.0, 0.0, 1.0, 1.0), Color::BLACK);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: format!("Filler {i}"), art: Arc::new(art) });
    }
    for (name, color) in [("Mark", Color::rgb(1.0, 0.0, 0.0)), (second, Color::rgb(0.0, 0.0, 1.0))] {
        let art = rect_node(Rect::new(-10.0, -10.0, 10.0, 10.0), color);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
    }
    add(&mut d, Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((25.0, 25.0)) }));
    let green = rect_node(Rect::new(60.0, 60.0, 80.0, 80.0), Color::rgb(0.0, 1.0, 0.0));
    let mut above = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((70.0, 70.0)) });
    above.opacity = 0.5;
    let mut group = Node::group(NodeId(0), vec![Arc::new(green), Arc::new(above)]);
    group.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, group);
    d
}

/// Instances among many symbols are written with the first symbol of their name, the same bytes
/// as when no other symbol has that name.
#[test]
fn instances_are_written_with_the_first_symbol_of_their_name() {
    let d = marks("Mark");
    assert!(uncompressed(&d) == uncompressed(&marks("Other")), "the files differ");
    let fills: Vec<[u8; 4]> = leaves(&roundtrip(&d)).iter().filter_map(|n| Some(n.appearance.fill_paint().color()?.to_rgba8(1.0))).collect();
    assert!(fills.contains(&[255, 0, 0, 255]) && !fills.contains(&[0, 0, 255, 255]), "{fills:?}");
}

/// An export of 300 instances with drop shadows, among 2,000 symbols, reads the symbol list once
/// to find their symbols.
#[test]
fn an_export_reads_the_symbol_list_once() {
    let mut d = marks("Other");
    for i in 0..300 {
        let xf = Affine::translate((f64::from(i % 20) * 5.0, f64::from(i / 20) * 5.0)) * Affine::scale(0.2);
        let mut n = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf });
        n.appearance.effects.push(vectorcraft_doc::Effect {
            id: "stylize.dropShadow".into(),
            params: serde_json::json!({"x": 1, "y": 1, "blur": 0}),
            visible: true,
        });
        add(&mut d, n);
    }
    let before = vectorcraft_doc::symbols_read();
    export(&d, &PdfOptions::default()).expect("export");
    let read = vectorcraft_doc::symbols_read() - before;
    assert!(read <= d.symbols.len(), "{read} symbols read, {} in the document", d.symbols.len());
}

#[test]
fn an_instance_whose_brush_art_reaches_the_page_is_written() {
    // The symbol's art: a line from (0, 40) to (0, 60) with a 1 pt stroke painted by a 20 pt round
    // nib. Drawn from (-5, 0), the line lies left of the page, and the nib paints 10 pt either side
    // of it, onto the page.
    let mut d = doc(200.0, 100.0);
    let mut lib = vectorcraft_brush::library(&d);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    c.size = 20.0;
    vectorcraft_brush::store(&mut d, &lib);
    let mut stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    stroke.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let line = Node::path(NodeId(0), shapes::line((0.0, 40.0).into(), (0.0, 60.0).into()), stroke);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(line) });
    add(&mut d, Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Nib".into(), xf: Affine::translate((-5.0, 0.0)) }));
    let out = roundtrip(&d);
    let l = leaves(&out);
    assert_eq!(l.len(), 1, "the nib's art");
    assert!(close(l[0].geometric_bounds().unwrap(), Rect::new(-15.0, 30.0, 5.0, 70.0), 0.01), "{:?}", l[0].geometric_bounds());
}

#[test]
fn an_instance_whose_character_strokes_reach_the_page_is_written() {
    // Type with 2 pt character strokes, scaled 10 times by its instance: the strokes draw 10 pt
    // past the glyphs. Their joins are round, as a miter could draw farther. The type's box ends
    // 6 pt left of the page.
    let mut d = doc(200.0, 100.0);
    let style = vectorcraft_doc::CharStyle {
        stroke: Paint::solid(Color::BLACK),
        stroke_width: 2.0,
        stroke_join: vectorcraft_doc::LineJoin::Round,
        ..Default::default()
    };
    let text = Node::new(NodeId(0), NodeKind::Text(Box::new(vectorcraft_doc::TextObject::point(Point::ZERO, "I", style))));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Type".into(), art: Arc::new(text) });
    let right = d.symbol_boxes().art_bounds("Type").unwrap().x1;
    let place =
        |x: f64| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::translate((x, 60.0)) * Affine::scale(10.0) });
    for (gap, written) in [(6.0, true), (100.0, false)] {
        let mut d = d.clone();
        add(&mut d, place(-10.0 * right - gap));
        assert_eq!(!leaves(&roundtrip(&d)).is_empty(), written, "{gap} pt left of the page");
    }
}

/// A line 40 pt left of the page with a 1 pt stroke that a 100 pt round nib paints is written with
/// the nib's art, 10 pt of which is on the page: on its own and as a symbol's art. 60 pt left of
/// the page, where the nib does not reach it, the line is left out.
#[test]
fn a_path_whose_wide_nib_reaches_the_page_is_written() {
    for (x, written) in [(-40.0, true), (-60.0, false)] {
        for instanced in [false, true] {
            let mut d = doc_with_nib(100.0);
            let mut n = nib_line(x, true);
            if instanced {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(n) });
                n = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Nib".into(), xf: Affine::IDENTITY });
            }
            add(&mut d, n);
            assert_eq!(!leaves(&roundtrip(&d)).is_empty(), written, "x {x}, instance {instanced}");
        }
    }
}

/// A 200 × 100 pt document whose 3 pt. Round brush paints a 20 pt round nib.
fn doc_with_wide_nib() -> Document {
    doc_with_nib(20.0)
}

/// A 200 × 100 pt document whose 3 pt. Round brush paints a round nib `size` pt wide.
fn doc_with_nib(size: f64) -> Document {
    let mut d = doc(200.0, 100.0);
    let mut lib = vectorcraft_brush::library(&d);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    c.size = size;
    vectorcraft_brush::store(&mut d, &lib);
    d
}

/// A line from (`x`, 40) to (`x`, 60) with a 1 pt black stroke, painted by the 3 pt. Round brush
/// when `brushed`.
fn nib_line(x: f64, brushed: bool) -> Node {
    let mut stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    if brushed {
        stroke.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    }
    Node::path(NodeId(0), shapes::line((x, 40.0).into(), (x, 60.0).into()), stroke)
}

#[test]
fn a_path_whose_brush_art_reaches_the_page_is_written() {
    // The line at x = -5 lies left of the page, and the 20 pt nib paints 10 pt either side of it,
    // onto the page: alone, in a group, in a knockout group and as a compound path.
    let compound = |n: Node| {
        let mut c = Node::new(NodeId(0), NodeKind::Compound { children: vec![Arc::new(nib_line(-5.0, false))], rule: FillRule::NonZero });
        c.appearance = n.appearance;
        c
    };
    let knockout = |n: Node| {
        let mut g = Node::group(NodeId(0), vec![Arc::new(n), Arc::new(rect_node(Rect::new(150.0, 10.0, 170.0, 30.0), Color::rgb(0.0, 0.0, 1.0)))]);
        g.knockout = vectorcraft_doc::Knockout::On;
        g
    };
    let group = |n: Node| Node::group(NodeId(0), vec![Arc::new(n)]);
    let wraps: [(&str, &dyn Fn(Node) -> Node); 4] =
        [("path", &|n| n), ("group", &group), ("knockout group", &knockout), ("compound path", &compound)];
    for (what, wrap) in wraps {
        let mut d = doc_with_wide_nib();
        add(&mut d, wrap(nib_line(-5.0, true)));
        let out = roundtrip(&d);
        let nib: Vec<Rect> = leaves(&out).iter().filter_map(|n| n.geometric_bounds()).filter(|b| b.x1 < 100.0).collect();
        assert_eq!(nib.len(), 1, "{what}: the nib's art, {nib:?}");
        assert!(close(nib[0], Rect::new(-15.0, 30.0, 5.0, 70.0), 0.01), "{what}: {nib:?}");
    }
    // Without its brush, or 100 pt left of the page, where the nib does not reach it, the line is
    // left out.
    for line in [nib_line(-5.0, false), nib_line(-100.0, true)] {
        let mut d = doc_with_wide_nib();
        add(&mut d, line);
        assert!(leaves(&roundtrip(&d)).is_empty());
    }
    // A clipping path left of the page keeps the nib's art off it.
    let mut d = doc_with_wide_nib();
    let clip = Node::new(
        NodeId(0),
        NodeKind::Path {
            path: shapes::rectangle(Rect::new(-30.0, 0.0, -2.0, 100.0)),
            rule: FillRule::NonZero,
            live: None,
            clipping: true,
            guide: false,
        },
    );
    add(&mut d, Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(nib_line(-5.0, true))], clip: true }));
    let out = roundtrip(&d);
    assert!(leaves(&out).is_empty(), "{:?}", leaves(&out));
}

/// Area type right of the page whose line starts 50 pt left of its frame, with a 1 pt red stroke
/// painted by a 20 pt round nib, is written when only the brush art along its letters reaches the
/// page: alone, in a group and as a symbol's art. Without the brush, or with the frame 13 pt farther
/// right, where the brush art stops short of the page, no red is written.
#[test]
fn area_type_whose_brush_art_along_hanging_glyphs_reaches_the_page_is_written() {
    // The stroke's miter limit gives it a reach of 5 pt, so without its brush the type can paint as
    // far as 55 pt left of the frame. The first letter's stem starts 48.2 pt left of the frame.
    for (left, brushed, written) in [(257.0, true, true), (257.0, false, false), (270.0, true, false)] {
        for what in ["type", "group", "symbol"] {
            let mut d = doc_with_wide_nib();
            let mut t = TextObject::point(Point::ZERO, "Plan A", CharStyle { size: 20.0, ..Default::default() });
            t.xf = Affine::IDENTITY;
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(left, 10.0, left + 90.0, 60.0)) };
            t.para.left_indent = -50.0;
            t.cached_bounds = None;
            let mut stroke = Appearance::basic(Paint::None, Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 1.0);
            stroke.stroke_mut().unwrap().brush = brushed.then(|| "3 pt. Round".into());
            let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
            text.appearance = stroke.into();
            let n = match what {
                "group" => Node::group(NodeId(0), vec![Arc::new(text)]),
                "symbol" => {
                    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Type".into(), art: Arc::new(text) });
                    Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::IDENTITY })
                }
                _ => text,
            };
            add(&mut d, n);
            let out = roundtrip(&d);
            let paints: Vec<[u8; 4]> =
                leaves(&out).iter().flat_map(|n| n.appearance.items.iter()).filter_map(|i| i.paint().color()).map(|c| c.to_rgba8(1.0)).collect();
            assert_eq!(paints.contains(&[255, 0, 0, 255]), written, "{what} at {left}, brushed={brushed}: {paints:?}");
        }
    }
}

/// The live effects in a symbol's art apply where the instance places the art, as on the canvas:
/// the symbol's square at (10, 40), which a Transform effect moves 100 pt right, is written at
/// (110, 40).
#[test]
fn symbol_art_effects_are_written_where_they_draw() {
    let mut d = doc(200.0, 100.0);
    let mut square = rect_node(Rect::new(10.0, 40.0, 20.0, 50.0), Color::rgb(1.0, 0.0, 0.0));
    square.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": 100.0}),
        visible: true,
    });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Moved".into(), art: Arc::new(square) });
    add(&mut d, Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Moved".into(), xf: Affine::IDENTITY }));
    let out = roundtrip(&d);
    let l = leaves(&out);
    assert_eq!(l.len(), 1);
    assert!(close(l[0].geometric_bounds().unwrap(), Rect::new(110.0, 40.0, 120.0, 50.0), 0.01), "{:?}", l[0].geometric_bounds());
}

/// A file placed off the page is written when an effect in it moves its art onto the page.
#[test]
fn a_placed_file_whose_art_reaches_the_page_is_written() {
    let mut d = doc(300.0, 100.0);
    let file = file_moving_its_art(&mut d, "pdf-art-on-the-page");
    add(&mut d, file);
    let boxes: Vec<_> = leaves(&roundtrip(&d)).iter().filter_map(|n| n.geometric_bounds()).collect();
    assert!(matches!(boxes[..], [b] if close(b, MOVED_ART, 0.01)), "{boxes:?}");
}

/// An instance of a symbol with 9-slice guides, scaled to 200 × 150, is written as the canvas
/// draws it: its 10 × 10 corner square stays 10 × 10 and its 10 × 10 center square becomes 30 × 20.
#[test]
fn a_scaled_nine_slice_instance_keeps_its_corners() {
    let mut d = doc(300.0, 200.0);
    let art = Node::group(
        NodeId(0),
        vec![
            Arc::new(rect_node(Rect::new(0.0, 0.0, 100.0, 100.0), Color::rgb8(200, 200, 200))),
            Arc::new(rect_node(Rect::new(0.0, 0.0, 10.0, 10.0), Color::rgb(1.0, 0.0, 0.0))),
            Arc::new(rect_node(Rect::new(45.0, 45.0, 55.0, 55.0), Color::rgb(0.0, 0.0, 1.0))),
        ],
    );
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(art) });
    d.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let xf = Affine::translate((20.0, 20.0)) * Affine::scale_non_uniform(2.0, 1.5);
    add(&mut d, Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Panel".into(), xf }));
    let out = roundtrip(&d);
    let boxes: Vec<Rect> = leaves(&out).iter().filter_map(|n| n.geometric_bounds()).collect();
    assert_eq!(boxes.len(), 3, "{boxes:?}");
    assert!(close(boxes[0], Rect::new(20.0, 20.0, 220.0, 170.0), 0.01), "{boxes:?}");
    assert!(close(boxes[1], Rect::new(20.0, 20.0, 30.0, 30.0), 0.01), "{boxes:?}");
    assert!(close(boxes[2], Rect::new(105.0, 85.0, 135.0, 105.0), 0.01), "{boxes:?}");
}

/// An instance of symbol `name` placed by `xf`, its fill red at `opacity` (shown when `visible`).
fn stained_instance(name: &str, xf: Affine, opacity: f32, visible: bool) -> Node {
    let mut n = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.into(), xf });
    n.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0).into();
    n.appearance.items.retain(AppearanceItem::is_fill);
    if let AppearanceItem::Fill(f) = &mut n.appearance.items[0] {
        (f.opacity, f.visible) = (opacity, visible);
    }
    n
}

/// The fill colors of `d`'s leaves, in paint order.
fn leaf_fills(d: &Document) -> Vec<String> {
    leaves(d).iter().filter_map(|n| n.appearance.fill_paint().color()).map(|c| c.to_hex()).collect()
}

/// A stained instance is written in the colors the canvas draws it in
/// ([`vectorcraft_brush::instance_art`]): on its own, with a Transform effect that moves it, inside
/// a group, after a dynamic symbol's own fill change, and placed through 9-slice guides. A hidden
/// fill or one at 0% opacity leaves the art's colors as they are.
#[test]
fn a_stained_instance_keeps_its_stain() {
    let blue = Color::rgb8(30, 90, 220);
    let art = || Node::group(NodeId(0), vec![Arc::new(rect_node(Rect::new(0.0, 0.0, 100.0, 100.0), blue))]);
    let canvas = |n: &Node| leaf_fills_of(&vectorcraft_brush::instance_art(&art(), n));
    fn leaf_fills_of(n: &Node) -> Vec<String> {
        let mut d = doc(10.0, 10.0);
        add(&mut d, n.clone());
        leaf_fills(&d)
    }
    let write = |n: Node, nine_slice: bool| {
        let mut d = doc(300.0, 200.0);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Panel".into(), art: Arc::new(art()) });
        if nine_slice {
            d.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
        }
        add(&mut d, n);
        leaf_fills(&roundtrip(&d))
    };
    let half = stained_instance("Panel", Affine::translate((20.0, 20.0)), 0.5, true);
    let want = canvas(&half);
    assert_ne!(want, [blue.to_hex()], "the stain changes the color");
    assert_eq!(write(half.clone(), false), want, "on its own");
    let mut moved = half.clone();
    moved.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": 30.0}),
        visible: true,
    });
    assert_eq!(write(moved, false), want, "with a geometry effect");
    assert_eq!(write(Node::group(NodeId(0), vec![Arc::new(half.clone())]), false), want, "in a group");
    let mut scaled = half.clone();
    scaled.kind = NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::translate((20.0, 20.0)) * Affine::scale_non_uniform(2.0, 1.5) };
    assert_eq!(write(scaled, true), want, "through 9-slice guides");
    let mut changed = half.clone();
    changed.extras_mut().symbol_overrides =
        vec![vectorcraft_doc::SymbolOverride { path: vec![0], fill: Some(Paint::solid(Color::rgb(0.0, 1.0, 0.0))), ..Default::default() }];
    let changed_want = canvas(&changed);
    assert_ne!(changed_want, want, "the part's own fill is stained");
    assert_eq!(write(changed, false), changed_want, "after a dynamic symbol's change");
    for (opacity, visible) in [(0.0, true), (0.5, false)] {
        assert_eq!(write(stained_instance("Panel", Affine::IDENTITY, opacity, visible), false), [blue.to_hex()], "unstained");
    }
}

/// A stained instance of a symbol whose art has a live effect is written in its stained colors,
/// where the effect draws the art.
#[test]
fn a_stained_instance_keeps_its_stain_when_its_art_has_effects() {
    let blue = Color::rgb8(30, 90, 220);
    let square = rect_node(Rect::new(10.0, 40.0, 20.0, 50.0), blue);
    let half = stained_instance("Moved", Affine::IDENTITY, 0.5, true);
    let want = vectorcraft_brush::instance_art(&square, &half).appearance.fill_paint().color().unwrap().to_hex();
    assert_ne!(want, blue.to_hex(), "the stain changes the color");
    let mut art = square;
    art.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": 100.0}),
        visible: true,
    });
    let mut d = doc(200.0, 100.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Moved".into(), art: Arc::new(art) });
    add(&mut d, half);
    let out = roundtrip(&d);
    let l = leaves(&out);
    assert_eq!(l.len(), 1);
    assert!(close(l[0].geometric_bounds().unwrap(), Rect::new(110.0, 40.0, 120.0, 50.0), 0.01), "{:?}", l[0].geometric_bounds());
    assert_eq!(leaf_fills(&out), [want]);
}

/// The placed art of all the 9-slice instances in one export holds at most `MAX_SYMBOL_NODES`
/// objects, opacity-mask art included, as on the canvas: of two instances whose art placed through
/// the guides holds about 9,009,000 objects each (a gradient square in all nine cells, each copy
/// with a disabled opacity mask of 1,001,001 objects), the first is written in its nine cells and
/// the second is left out. With a small mask both are written.
#[test]
fn nine_slice_instances_share_one_object_limit_in_an_export() {
    let doc = |mask_objects: usize| {
        let mut d = doc(300.0, 200.0);
        let leaf = Arc::new(rect_node(Rect::new(0.0, 0.0, 1.0, 1.0), Color::BLACK));
        let inner = Arc::new(Node::group(NodeId(0), vec![leaf; mask_objects]));
        let mut mask = vectorcraft_doc::OpacityMask::new(Node::group(NodeId(0), vec![inner; mask_objects]), true);
        (mask.linked, mask.disabled) = (false, true);
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let mut square = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(gradient, Paint::None, 0.0));
        square.extras_mut().mask = Some(Box::new(mask));
        let art = Node::group(NodeId(0), vec![Arc::new(square)]);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(art) });
        d.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
        for x in [20.0, 40.0] {
            let xf = Affine::translate((x, 20.0)) * Affine::scale_non_uniform(2.0, 1.5);
            add(&mut d, Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Panel".into(), xf }));
        }
        d
    };
    for (mask_objects, expected, omitted) in [(2, 18, false), (1_000, 9, true)] {
        let report = export_with_report(&doc(mask_objects), &PdfOptions::default()).expect("export");
        let art = import(&report.bytes).expect("import");
        assert_eq!(leaves(&art).len(), expected);
        assert_eq!(report.warnings.iter().any(|warning| warning.contains("symbol instances") && warning.contains("object limit")), omitted);
    }
}

#[test]
fn roundtrip_colours_preserved() {
    let mut d = doc(300.0, 100.0);
    let cols = [Color::rgb8(0x12, 0x34, 0x56), Color::rgb8(0xff, 0x80, 0x00), Color::rgb8(0x00, 0xc0, 0x40)];
    for (i, c) in cols.iter().enumerate() {
        add(&mut d, rect_node(Rect::new(10.0 + 90.0 * i as f64, 10.0, 90.0 + 90.0 * i as f64, 90.0), *c));
    }
    let out = roundtrip(&d);
    let got: Vec<String> = leaves(&out).iter().map(|n| n.appearance.fill_paint().color().unwrap().to_hex()).collect();
    assert_eq!(got, cols.iter().map(|c| c.to_hex()).collect::<Vec<_>>());
}

#[test]
fn roundtrip_stroke_params_merge_fill_and_stroke() {
    let mut d = doc(200.0, 200.0);
    let mut p = Node::path(
        NodeId(0),
        shapes::rectangle(Rect::new(20.0, 20.0, 120.0, 120.0)),
        Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 4.0),
    );
    {
        let st = p.appearance.stroke_mut().unwrap();
        st.cap = LineCap::Round;
        st.join = LineJoin::Bevel;
        st.miter_limit = 7.0;
        st.dash = Some(Dash { pattern: vec![6.0, 3.0], offset: 1.0, align_corners: false });
    }
    add(&mut d, p);
    let out = roundtrip(&d);
    let l = leaves(&out);
    assert_eq!(l.len(), 1, "fill + stroke of one path should import as one object");
    let st = l[0].appearance.stroke().unwrap();
    assert!((st.width - 4.0).abs() < 1e-3);
    assert_eq!(st.cap, LineCap::Round);
    assert_eq!(st.join, LineJoin::Bevel);
    assert!((st.miter_limit - 7.0).abs() < 1e-3);
    let dash = st.dash.as_ref().unwrap();
    assert_eq!(dash.pattern.len(), 2);
    assert!((dash.pattern[0] - 6.0).abs() < 1e-3 && (dash.offset - 1.0).abs() < 1e-3);
    assert_eq!(l[0].appearance.fill_paint().color().unwrap().to_hex(), "#ffffff");
}

#[test]
fn roundtrip_open_path_and_even_odd() {
    let mut d = doc(200.0, 200.0);
    let mut bp = craft_geom::BezPath::new();
    bp.move_to((10.0, 10.0));
    bp.curve_to((50.0, 0.0), (80.0, 100.0), (150.0, 60.0));
    add(&mut d, Node::path(NodeId(0), PathData::from_bezpath(&bp), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0)));
    let mut ring = shapes::rectangle(Rect::new(20.0, 100.0, 120.0, 190.0));
    ring.subpaths.extend(shapes::rectangle(Rect::new(40.0, 120.0, 100.0, 170.0)).subpaths);
    let mut n = rect_node(Rect::ZERO, Color::BLACK);
    n.kind = NodeKind::Path { path: ring, rule: FillRule::EvenOdd, live: None, clipping: false, guide: false };
    add(&mut d, n);
    let out = roundtrip(&d);
    let l = leaves(&out);
    assert_eq!(l.len(), 2);
    let pb = l[0].path_data().unwrap();
    assert!(!pb.is_closed());
    let b = l[0].geometric_bounds().unwrap();
    let want = bp.bounding_box_exact();
    assert!(close(b, want, 0.05), "{b:?} vs {want:?}");
    assert!(matches!(l[1].kind, NodeKind::Path { rule: FillRule::EvenOdd, .. }));
    assert_eq!(l[1].path_data().unwrap().subpaths.len(), 2);
}

trait Exact {
    fn bounding_box_exact(&self) -> Rect;
}
impl Exact for craft_geom::BezPath {
    fn bounding_box_exact(&self) -> Rect {
        kurbo::Shape::bounding_box(self)
    }
}

#[test]
fn gradients_exported_as_shadings_and_reimported() {
    let mut d = doc(300.0, 100.0);
    let lin = GradientPaint::new(Gradient::default());
    let mut n = rect_node(Rect::new(0.0, 0.0, 140.0, 100.0), Color::BLACK);
    n.appearance.set_fill(Paint::Gradient(Box::new(lin)));
    add(&mut d, n);
    let rad = GradientPaint::new(Gradient { kind: GradientKind::Radial, ..Gradient::default() });
    let mut n = rect_node(Rect::new(150.0, 0.0, 250.0, 100.0), Color::BLACK);
    n.appearance.set_fill(Paint::Gradient(Box::new(rad)));
    add(&mut d, n);
    let s = uncompressed(&d);
    let s = s.replace(' ', "");
    assert!(s.contains("/ShadingType2"), "axial shading");
    assert!(s.contains("/ShadingType3"), "radial shading");
    let out = roundtrip(&d);
    let l = leaves(&out);
    assert_eq!(l.len(), 2);
    let Paint::Gradient(g) = l[0].appearance.fill_paint() else { panic!("linear gradient lost: {:?}", l[0].appearance) };
    assert_eq!(g.gradient.kind, GradientKind::Linear);
    let geom = g.geom.unwrap();
    assert!((geom.start.x - 0.0).abs() < 0.1 && (geom.end.x - 140.0).abs() < 0.1, "{geom:?}");
    assert_eq!(g.gradient.stops.first().unwrap().color.to_hex(), "#ffffff");
    assert_eq!(g.gradient.stops.last().unwrap().color.to_hex(), "#000000");
    let Paint::Gradient(g) = l[1].appearance.fill_paint() else { panic!("radial gradient lost") };
    assert_eq!(g.gradient.kind, GradientKind::Radial);
    assert!((g.geom.unwrap().start - Point::new(200.0, 50.0)).hypot() < 0.1);
}

#[test]
fn axial_shading_roundtrip_keeps_both_hard_padding_colors() {
    let mut d = doc(200.0, 100.0);
    let (left, right) = (Color::rgb(1.0, 1.0, 0.0), Color::rgb(0.0, 1.0, 0.0));
    let stops =
        vec![GradientStop::new(0.0, left), GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::BLACK), GradientStop::new(1.0, right)];
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    g.geom = Some(vectorcraft_color::GradientGeom { start: Point::new(60.0, 50.0), end: Point::new(140.0, 50.0), aspect: 1.0, focal: None });
    let mut n = rect_node(Rect::new(10.0, 10.0, 190.0, 90.0), Color::BLACK);
    n.appearance.set_fill(Paint::Gradient(Box::new(g)));
    add(&mut d, n);
    let out = roundtrip(&d);
    let paths = leaves(&out);
    let Paint::Gradient(g) = paths[0].appearance.fill_paint() else { panic!("axial gradient lost") };
    assert_eq!(g.gradient.stops.first().unwrap().color.to_hex(), "#ffff00");
    assert_eq!(g.gradient.stops.last().unwrap().color.to_hex(), "#00ff00");
}

#[test]
fn smooth_revolve_exports_axial_vector_shading_without_images_and_keeps_the_source_live() {
    let mut d = doc(200.0, 200.0);
    let bp = craft_geom::BezPath::from_svg("M100 30 C140 50 140 120 100 160").unwrap();
    let mut n = Node::path(NodeId(0), PathData::from_bezpath(&bp), Appearance::basic(Paint::solid(Color::rgb(0.2, 0.55, 0.9)), Paint::None, 0.0));
    n.appearance.effects.push(vectorcraft_doc::Effect {
        id: "threeD.revolve".into(),
        visible: true,
        params: serde_json::json!({"offset":20,"rotationX":-25,"cap":true,"segments":16}),
    });
    add(&mut d, n);
    let before = d.clone();
    let pdf = uncompressed(&d).replace(' ', "");
    assert!(pdf.matches("/ShadingType2").count() > 50);
    assert!(!pdf.contains("/Subtype/Image"));
    assert_eq!(d, before);
    let back = roundtrip(&d);
    let strokes: Vec<_> = leaves(&back)
        .into_iter()
        .flat_map(|n| n.appearance.items.iter())
        .filter_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s) } else { None })
        .collect();
    assert!(strokes.len() >= 2, "continuous cap rims remain vector strokes");
    assert!(strokes.iter().all(|s| s.join == LineJoin::Round), "seam strokes keep round joins in PDF");
}

#[test]
fn hidden_objects_and_template_layers_skipped() {
    let mut d = doc(200.0, 200.0);
    add(&mut d, rect_node(Rect::new(10.0, 10.0, 50.0, 50.0), Color::BLACK));
    let mut hidden = rect_node(Rect::new(60.0, 10.0, 90.0, 50.0), Color::BLACK);
    hidden.visible = false;
    add(&mut d, hidden);
    let t = d.add_layer(Some("Template"));
    if let NodeKind::Layer { template, .. } = &mut d.node_mut(t).unwrap().kind {
        *template = true;
    }
    let mut n = rect_node(Rect::new(100.0, 100.0, 150.0, 150.0), Color::BLACK);
    n.id = d.alloc_id();
    d.insert(Some(t), 0, n).unwrap();
    let mut guide = rect_node(Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
    if let NodeKind::Path { guide: g, .. } = &mut guide.kind {
        *g = true;
    }
    add(&mut d, guide);
    let out = roundtrip(&d);
    assert_eq!(leaves(&out).len(), 1);
}

#[test]
fn objects_outside_artboard_are_culled() {
    let mut d = doc(100.0, 100.0);
    add(&mut d, rect_node(Rect::new(10.0, 10.0, 50.0, 50.0), Color::BLACK));
    add(&mut d, rect_node(Rect::new(500.0, 500.0, 550.0, 550.0), Color::BLACK));
    assert_eq!(leaves(&roundtrip(&d)).len(), 1);
}

/// A line from (10, `y`) to (90, `y`).
fn line(y: f64) -> PathData {
    let mut bp = craft_geom::BezPath::new();
    bp.move_to((10.0, y));
    bp.line_to((90.0, y));
    PathData::from_bezpath(&bp)
}

/// Art that the PDF would hold a value beyond a billion points for is left out: a path that far,
/// a gradient placed that far, a stroke so wide that its group's box reaches that far, and an
/// image placed that far. Each would be written with -2,147,483,648, which the PDF writer panics
/// on in builds with overflow checks.
#[test]
fn art_reaching_beyond_a_billion_points_is_left_out() {
    let far = -2_147_483_649.0;
    let shaded = |kind, start, end| {
        let mut n = rect_node(Rect::new(60.0, 10.0, 90.0, 50.0), Color::BLACK);
        let geom = GradientGeom { start, end, aspect: 1.0, focal: None };
        let g = GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient { kind, ..Gradient::default() }) };
        n.appearance.set_fill(Paint::Gradient(Box::new(g)));
        n
    };
    let mut wide = Node::path(NodeId(0), line(0.0), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4_294_967_296.0));
    wide.opacity = 0.5;
    let image = ImageObject {
        key: "img1".into(),
        width: 4,
        height: 2,
        xf: Affine::new([5.5e8, 0.0, 0.0, 10.0, far, 60.0]),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    for (what, n) in [
        ("path", rect_node(Rect::new(far, 60.0, 90.0, 90.0), Color::BLACK)),
        ("linear gradient", shaded(GradientKind::Linear, Point::new(far, 0.0), Point::new(90.0, 0.0))),
        ("radial gradient", shaded(GradientKind::Radial, Point::new(far, 30.0), Point::new(far + 100.0, 30.0))),
        ("stroke", wide),
        ("image", Node::new(NodeId(0), NodeKind::Image(Box::new(image)))),
    ] {
        let mut d = doc(100.0, 100.0);
        d.images.insert("img1".into(), ImageBlob::new("image/png", tiny_png()));
        add(&mut d, rect_node(Rect::new(10.0, 10.0, 50.0, 50.0), Color::BLACK));
        add(&mut d, n);
        assert_eq!(leaves(&roundtrip(&d)).len(), 1, "{what}");
    }
}

/// A dash offset beyond a billion points is written as its remainder after whole periods of the
/// pattern: -2,147,483,649 (-2,147,483,648 as an f32, which the PDF writer panics on in builds
/// with overflow checks) is 1 in a pattern of 5 and 5.
#[test]
fn dash_offsets_beyond_a_billion_points_wrap_into_their_pattern() {
    let mut d = doc(100.0, 100.0);
    let mut n = Node::path(NodeId(0), line(50.0), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0));
    n.appearance.stroke_mut().unwrap().dash = Some(Dash { pattern: vec![5.0, 5.0], offset: -2_147_483_649.0, align_corners: false });
    add(&mut d, n);
    assert!(uncompressed(&d).contains("[5 5]1 d"));
}

/// A 40 pt square painted with a pattern of `art` whose tiles are too small for a tiling pattern and
/// too many for a fill, in a document whose one brush is Dots.
fn dense_pattern_doc(art: Node, stroked: bool) -> Document {
    let mut d = doc(100.0, 100.0);
    let dots = vectorcraft_brush::BrushKind::Scatter(Default::default());
    vectorcraft_brush::store(&mut d, &[vectorcraft_brush::Brush { name: "Dots".into(), kind: dots }]);
    let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(art)]) });
    let tiled = Paint::Pattern { pattern: "Tile".into(), xf: Affine::scale(1e-7) };
    let (fill, stroke) = if stroked { (Paint::None, tiled) } else { (tiled, Paint::None) };
    add(&mut d, Node::path(NodeId(0), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), Appearance::basic(fill, stroke, 4.0)));
    d
}

/// The colors `d` is written with, and its warnings about patterns.
fn written_fills(d: &Document) -> (Vec<String>, Vec<String>) {
    let mut out = export_with_report(d, &PdfOptions::default()).unwrap();
    out.warnings.retain(|w| w.contains("pattern"));
    (leaf_fills(&import(&out.bytes).unwrap()), out.warnings)
}

/// A pattern fill or stroke written as its tiles that needs more of them than a fill places is
/// written in its art's color, or gray where the art has none to take, with a warning. Art that
/// paints nothing writes nothing.
#[test]
fn a_pattern_of_too_many_tiles_is_written_as_one_color() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let square = |fill: Paint| Node::path(NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(fill, Paint::None, 0.0));
    for stroked in [false, true] {
        let (fills, warnings) = written_fills(&dense_pattern_doc(square(Paint::solid(red)), stroked));
        assert_eq!(fills, [red.to_hex()], "stroked: {stroked}");
        assert!(warnings.len() == 1 && warnings[0].contains("as one color"), "{warnings:?}");
    }
    let mut gray = doc(100.0, 100.0);
    add(&mut gray, rect_node(Rect::new(20.0, 20.0, 60.0, 60.0), Color::gray(0.5)));
    let brushed = |brush: &str| {
        let mut n = square(Paint::None);
        let stroke = vectorcraft_doc::StrokeLayer { brush: Some(brush.into()), ..vectorcraft_doc::StrokeLayer::new(Paint::solid(red), 1.0) };
        n.appearance.items.push(AppearanceItem::Stroke(stroke));
        n
    };
    assert_eq!(written_fills(&dense_pattern_doc(brushed("Dots"), false)).0, written_fills(&gray).0, "the brush draws its own art");
    assert_eq!(written_fills(&dense_pattern_doc(brushed("Missing"), false)).0, [red.to_hex()], "a plain line");
    assert_eq!(written_fills(&dense_pattern_doc(square(Paint::None), false)), (vec![], vec![]));
    // The color is as see-through as the art. It blends as the art does while the fill is opaque.
    let mut d = dense_pattern_doc(Node { opacity: 0.5, blend: BlendMode::Multiply, ..square(Paint::solid(red)) }, false);
    let text = uncompressed(&d).replace(' ', "");
    assert!(text.contains("/ca0.5") && text.contains("/BM/Multiply"));
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().appearance.fill_mut().unwrap().opacity = 0.5;
    let text = uncompressed(&d).replace(' ', "");
    assert!(text.contains("/ca0.25") && !text.contains("/BM/Multiply"));
}

/// The color that stands in for a pattern overprints as the art it comes from does. On a separation
/// plate it darkens what is below, art without the plate's ink adds nothing, and art without a color
/// to take is left out with a warning, since gray there is ink.
#[test]
fn the_color_of_a_pattern_of_too_many_tiles_overprints_and_separates_as_its_art_does() {
    let square = |overprint: bool| {
        let fill = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let mut n = Node::path(NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(fill, Paint::None, 0.0));
        n.appearance.fill_mut().unwrap().overprint = overprint;
        n
    };
    let cmyk = |art: Node| {
        let mut d = dense_pattern_doc(art, false);
        d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        d
    };
    let plate = |d: &Document, ink: &str| crate::print::plate_document(d, &Default::default(), ink);
    for overprint in [false, true] {
        let d = cmyk(square(overprint));
        assert_eq!(uncompressed(&d).contains("/OP true/op true"), overprint);
        let cyan = plate(&d, "Cyan");
        assert_eq!(written_fills(&cyan).0, [Color::BLACK.to_hex()], "full ink");
        assert_eq!(uncompressed(&cyan).contains("/Darken"), overprint);
        let magenta = written_fills(&plate(&d, "Magenta")).0;
        assert_eq!(magenta, if overprint { vec![] } else { vec![Color::WHITE.to_hex()] }, "white knocks out unless it overprints");
    }
    // Simulated overprints darken on the page.
    let settings = serde_json::from_value(serde_json::json!({"advanced": {"overprints": "simulate"}})).unwrap();
    let simulated = uncompressed(&crate::print::printed_document(&cmyk(square(true)), &settings));
    assert!(simulated.contains("/Darken") && !simulated.contains("/OP true"));

    let symbol = || Node::new(NodeId(900), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
    let (fills, warnings) = written_fills(&plate(&cmyk(symbol()), "Cyan"));
    assert!(fills.is_empty(), "{fills:?}");
    assert!(warnings.len() == 1 && warnings[0].contains("left out of plates"), "{warnings:?}");

    // An opacity mask's art isn't ink: its fill is gray on a plate too.
    let mut masked = cmyk(symbol());
    let id = masked.layers[0].children().unwrap()[0].id;
    let shown = masked.node_mut(id).unwrap();
    let art = Node { id: NodeId(901), ..shown.clone() };
    shown.appearance = Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0).into();
    shown.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
    let (_, warnings) = written_fills(&plate(&masked, "Cyan"));
    assert!(warnings.len() == 1 && warnings[0].contains("as one color"), "{warnings:?}");
}

/// The page of an artboard beyond a billion points is left blank: what is on it would be placed
/// through -2,147,483,648, which the PDF writer panics on in builds with overflow checks.
#[test]
fn artboards_beyond_a_billion_points_export_blank_pages() {
    let mut d = doc(100.0, 100.0);
    d.artboards[0].rect = Rect::new(2_147_483_649.0, 0.0, 2_147_483_749.0, 100.0);
    let mut n = rect_node(Rect::new(2_147_483_659.0, 10.0, 2_147_483_699.0, 50.0), Color::BLACK);
    n.opacity = 0.5;
    add(&mut d, n);
    let bytes = export(&d, &PdfOptions::default()).unwrap();
    assert_eq!(page_count(&bytes), 1);
    assert!(leaves(&import(&bytes).unwrap()).is_empty());
}

#[test]
fn opacity_and_blend_modes() {
    let mut d = doc(200.0, 200.0);
    let mut n = rect_node(Rect::new(10.0, 10.0, 100.0, 100.0), Color::rgb(1.0, 0.0, 0.0));
    n.opacity = 0.5;
    n.blend = BlendMode::Multiply;
    add(&mut d, n);
    let s = uncompressed(&d);
    let s = s.replace(' ', "");
    assert!(s.contains("/BM/Multiply"), "blend mode in ExtGState");
    assert!(s.contains("/ca0.5"), "opacity in ExtGState");
    assert!(s.contains("/Transparency"), "transparency group");
    let out = roundtrip(&d);
    let l = leaves(&out);
    assert_eq!(l.len(), 1);
    // Opacity/blend end up on the object or an enclosing group.
    let mut op = 1.0;
    let mut bm = BlendMode::Normal;
    out.walk(|n| {
        op *= n.opacity * n.appearance.fill().map_or(1.0, |f| f.opacity);
        if n.blend != BlendMode::Normal {
            bm = n.blend;
        }
    });
    assert!((op - 0.5).abs() < 0.01, "{op}");
    assert_eq!(bm, BlendMode::Multiply);
}

#[test]
fn clip_group_roundtrip() {
    let mut d = doc(200.0, 200.0);
    let clip = Node::new(
        NodeId(0),
        NodeKind::Path {
            path: shapes::ellipse(Rect::new(20.0, 20.0, 120.0, 120.0)),
            rule: FillRule::NonZero,
            live: None,
            clipping: true,
            guide: false,
        },
    );
    let mut clip = clip;
    clip.id = d.alloc_id();
    let mut a = rect_node(Rect::new(0.0, 0.0, 100.0, 100.0), Color::rgb(0.0, 1.0, 0.0));
    a.id = d.alloc_id();
    let mut b = rect_node(Rect::new(50.0, 50.0, 150.0, 150.0), Color::rgb(0.0, 0.0, 1.0));
    b.id = d.alloc_id();
    let g = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(a), Arc::new(b)], clip: true });
    add(&mut d, g);
    let out = roundtrip(&d);
    let mut groups = vec![];
    out.walk(|n| {
        if let NodeKind::Group { clip: true, children } = &n.kind {
            groups.push(children.len());
        }
    });
    assert_eq!(groups, vec![3]);
    let cg = {
        let mut r = None;
        out.walk(|n| {
            if matches!(n.kind, NodeKind::Group { clip: true, .. }) {
                r = n.geometric_bounds();
            }
        });
        r.unwrap()
    };
    assert!(close(cg, Rect::new(20.0, 20.0, 120.0, 120.0), 0.05), "{cg:?}");
}

#[test]
fn text_exported_as_outlines() {
    let mut d = doc(300.0, 100.0);
    let t = TextObject::point(Point::new(10.0, 50.0), "Hello", CharStyle { size: 24.0, ..CharStyle::default() });
    add(&mut d, Node::new(NodeId(0), NodeKind::Text(Box::new(t))));
    let mut outlined = PdfOptions::uncompressed();
    outlined.settings.advanced.outline_text = true;
    let s = String::from_utf8_lossy(&export(&d, &outlined).unwrap()).into_owned();
    assert!(!s.contains("/Font"), "no fonts when outlining text");
    // Real text in an embedded font by default, as a PDF from Illustrator has it (#733).
    assert!(uncompressed(&d).contains("/FontFile"), "a font embedded by default");
    let r = import_with_report(&export(&d, &outlined).unwrap(), &ImportOptions::default()).unwrap();
    let l = leaves(&r.document);
    assert!(!l.is_empty());
    assert!(l.iter().all(|n| matches!(n.kind, NodeKind::Path { .. })));
    let b = l.iter().fold(None, |acc, n| craft_geom::union_opt(acc, n.geometric_bounds())).unwrap();
    assert!(b.x0 >= 9.0 && b.x1 < 120.0 && b.y1 <= 56.0 && b.y0 > 25.0, "{b:?}");
}

/// Colour bitmap glyphs (emoji) are images in the PDF: in their font's Type 3 glyphs with real
/// text, else drawn where the glyphs are.
#[test]
fn colour_bitmap_glyphs_export_as_images() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_family, colour_bitmap_font};
    for sbix in [true, false] {
        vectorcraft_text::FontDb::global().add_font(colour_bitmap_font(sbix).unwrap());
        let mut d = doc(300.0, 100.0);
        let st = CharStyle { font_family: colour_bitmap_family(sbix).into(), size: 24.0, ..CharStyle::default() };
        add(&mut d, Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 50.0), &format!("{COLOUR_CHAR}F"), st)))));
        let text = uncompressed(&d).replace(' ', "");
        assert!(text.contains("/Type3") && text.contains("/Subtype/Image"), "an image in a Type 3 glyph (sbix {sbix})");
        let mut outlined = PdfOptions::uncompressed();
        outlined.settings.advanced.outline_text = true;
        let r = import_with_report(&export(&d, &outlined).unwrap(), &ImportOptions::default()).unwrap();
        let l = leaves(&r.document);
        let images: Vec<_> = l.iter().filter(|n| matches!(n.kind, NodeKind::Image(_))).collect();
        assert_eq!(images.len(), 1, "outlined, the glyph is an image (sbix {sbix})");
        let b = images[0].geometric_bounds().unwrap();
        assert!((b.width() - 24.0).abs() < 0.1 && (b.height() - 24.0).abs() < 0.1, "one em: {b:?}");
        assert!(l.iter().any(|n| matches!(n.kind, NodeKind::Path { .. })), "the other glyph stays an outline");
    }
}

/// A bitmap glyph that is another glyph's picture mirrored is drawn as a mirrored image, and its
/// character is written as invisible text: the font's plain outline doesn't show.
#[test]
fn a_mirrored_bitmap_glyph_exports_as_an_image_over_invisible_text() {
    use vectorcraft_text::test_fonts::{COLOUR_LARGE, COLOUR_PPEM, COLOUR_SMALL, SbixRecord, sbix_font, solid_png};
    const FAMILY: &str = "Pdfflip Emoji";
    let png = solid_png(COLOUR_PPEM.into(), COLOUR_LARGE);
    let small = solid_png((COLOUR_PPEM / 2).into(), COLOUR_SMALL);
    let records = [('E', SbixRecord::Png(&png, (0, 0))), ('F', SbixRecord::Named(b"flip", 'E')), ('H', SbixRecord::Named(b"flip", 'E'))];
    vectorcraft_text::FontDb::global()
        .add_font(sbix_font(FAMILY, &[(COLOUR_PPEM / 2, &[('H', SbixRecord::Png(&small, (0, 0)))]), (COLOUR_PPEM, &records)]).unwrap());
    let exported = |text: &str, fill: Paint| {
        let mut d = doc(300.0, 100.0);
        let st = CharStyle { font_family: FAMILY.into(), size: 24.0, fill, ..CharStyle::default() };
        add(&mut d, Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 50.0), text, st)))));
        export(&d, &PdfOptions::uncompressed()).unwrap()
    };
    let imported = |bytes: &[u8]| {
        let r = import_with_report(bytes, &ImportOptions::default()).unwrap();
        let (mut mirrored, mut characters) = (vec![], vec![]);
        for n in leaves(&r.document) {
            match &n.kind {
                NodeKind::Image(im) => mirrored.push(im.xf.determinant() < 0.0),
                NodeKind::Text(t) => characters.extend(t.runs.iter().flat_map(|r| r.text.chars().map(|c| (c, r.style.fill.is_none())))),
                _ => panic!("neither an image nor text: {n:?}"),
            }
        }
        mirrored.sort_unstable();
        characters.sort_unstable();
        (mirrored, characters)
    };
    let black = Paint::solid(Color::BLACK);
    assert_eq!(imported(&exported("FG", black.clone())), (vec![true], vec![('F', true), ('G', false)]), "each character is text, F without paint");
    // Type without paint draws its images once, and the glyphs that would show stay out of its text.
    assert_eq!(imported(&exported("EFG", Paint::None)), (vec![false, true], vec![('F', true), ('G', true)]));
    // Krilla takes H's own PNG from the smaller strike.
    let pdf = exported("H", black);
    let text = String::from_utf8_lossy(&pdf).replace(' ', "");
    assert!(text.contains("/Type3") && text.contains("/Subtype/Image"), "H is an image in a Type 3 glyph");
    assert_eq!(imported(&pdf), (vec![false], vec![]), "one unmirrored image");
}

/// A glyph whose bitmap is larger than the layout takes, or whose COLR layers don't read, is drawn as
/// its outline in the text's paint, if it has one, and stays out of the visible and the invisible text.
/// The export warns either way.
#[test]
fn a_glyph_whose_colours_are_left_out_exports_as_its_outline() {
    use vectorcraft_text::test_fonts::{
        COLOUR_CHAR, COLOUR_LARGE, colour_bitmap_font_as, colour_bitmap_font_without_outline, colr_loop_font, solid_png,
    };
    // One pixel more than the longest side the layout takes.
    let png = solid_png(1025, COLOUR_LARGE);
    let (sbix, cbdt, colr, bare) = ("Pdfoversized Sbix", "Pdfoversized Cbdt", "Pdflooped Colr", "Pdfoversized Bare");
    let fonts = [
        (sbix, colour_bitmap_font_as(sbix, true, &png), 1),
        (cbdt, colour_bitmap_font_as(cbdt, false, &png), 1),
        (colr, colr_loop_font(colr), 1),
        (bare, colour_bitmap_font_without_outline(bare, &png), 0),
    ];
    for (family, font, filled) in fonts {
        vectorcraft_text::FontDb::global().add_font(font.unwrap());
        for (fill, outlines) in [(Paint::solid(Color::rgb8(0, 255, 0)), filled), (Paint::None, 0)] {
            let mut d = doc(300.0, 100.0);
            let st = CharStyle { font_family: family.into(), size: 24.0, fill: fill.clone(), ..CharStyle::default() };
            let t = TextObject::point(Point::new(10.0, 50.0), &format!("{COLOUR_CHAR}F"), st);
            add(&mut d, Node::new(NodeId(0), NodeKind::Text(Box::new(t))));
            let exported = export_with_report(&d, &PdfOptions::uncompressed()).unwrap();
            let warned: Vec<_> = exported.warnings.iter().map(|w| w.contains(family)).collect();
            assert_eq!(warned, [true], "one warning names the font: {:?}", exported.warnings);
            let text = String::from_utf8_lossy(&exported.bytes).replace(' ', "");
            assert!(!text.contains("/Type3") && !text.contains("/Subtype/Image"), "{family}, {fill:?}: no bitmap");
            let r = import_with_report(&exported.bytes, &ImportOptions::default()).unwrap();
            let (mut paths, mut characters) = (vec![], String::new());
            for n in leaves(&r.document) {
                match &n.kind {
                    NodeKind::Path { .. } | NodeKind::Compound { .. } => paths.push(n.appearance.fill_paint().color().unwrap().to_hex()),
                    NodeKind::Text(t) => characters += &t.plain_text(),
                    _ => panic!("neither an outline nor text: {n:?}"),
                }
            }
            assert_eq!((paths, characters.as_str()), (vec!["#00ff00".to_string(); outlines], "F"), "{family}, {fill:?}");
        }
    }
}

/// Type drawn as outlines alone, with `outlineText` or a stroke and no fill, warns of such a glyph too. A
/// joiner, which draws nothing, gives no warning. A list's number E warns, and its tab does not.
#[test]
fn a_glyph_whose_colours_are_left_out_warns_in_outlined_type() {
    use vectorcraft_doc::text::{NumberStyle, ParaList};
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, COLOUR_LARGE, colour_bitmap_font_without_outline, solid_png};
    const FAMILY: &str = "Pdfoutlined Bare";
    let font = colour_bitmap_font_without_outline(FAMILY, &solid_png(1025, COLOUR_LARGE)).unwrap();
    vectorcraft_text::FontDb::global().add_font(font);
    let black = Paint::solid(Color::BLACK);
    let filled = CharStyle { font_family: FAMILY.into(), size: 24.0, fill: black.clone(), ..CharStyle::default() };
    let stroked = CharStyle { fill: Paint::None, stroke: black, stroke_width: 1.0, ..filled.clone() };
    for (style, outline_text) in [(filled, true), (stroked, false)] {
        // Number 5 of a list in capital letters is E, and 6 is F.
        let numbered = |start| Some(ParaList::numbered(NumberStyle::UpperLetters).starting_at(Some(start)));
        for (text, list, warnings) in [
            (format!("{COLOUR_CHAR}F"), None, 1),
            (format!("{COLOUR_CHAR}\u{200D}F"), None, 1),
            ("\u{200D}F".to_string(), None, 0),
            ("F".to_string(), numbered(5), 1),
            ("F".to_string(), numbered(6), 0),
        ] {
            let mut d = doc(300.0, 100.0);
            let mut t = TextObject::point(Point::new(10.0, 50.0), &text, style.clone());
            t.para.list = list;
            add(&mut d, Node::new(NodeId(0), NodeKind::Text(Box::new(t))));
            let mut options = PdfOptions::uncompressed();
            options.settings.advanced.outline_text = outline_text;
            let report = export_with_report(&d, &options).unwrap();
            assert_eq!(report.warnings.iter().filter(|w| w.contains(FAMILY)).count(), warnings, "{text:?}: {:?}", report.warnings);
        }
    }
}

fn tiny_png() -> Vec<u8> {
    let mut img = image::RgbaImage::new(4, 2);
    for (x, _, p) in img.enumerate_pixels_mut() {
        *p = image::Rgba([if x < 2 { 255 } else { 0 }, 0, 0, 255]);
    }
    let mut out = vec![];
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
            .map(|__b| out.extend_from_slice(&__b))
    }
    .unwrap();
    out
}

#[test]
fn image_roundtrip() {
    let mut d = doc(200.0, 200.0);
    d.images.insert("img1".into(), ImageBlob::new("image/png", tiny_png()));
    let im = ImageObject {
        key: "img1".into(),
        width: 4,
        height: 2,
        xf: Affine::translate((20.0, 30.0)) * Affine::scale(10.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    add(&mut d, Node::new(NodeId(0), NodeKind::Image(Box::new(im))));
    let out = roundtrip(&d);
    let l = leaves(&out);
    assert_eq!(l.len(), 1);
    let NodeKind::Image(im) = &l[0].kind else { panic!("expected image, got {:?}", l[0].kind_label()) };
    assert_eq!((im.width, im.height), (4, 2));
    assert!(close(l[0].geometric_bounds().unwrap(), Rect::new(20.0, 30.0, 60.0, 50.0), 0.01), "{:?}", l[0].geometric_bounds());
    let blob = &out.images[&im.key];
    let decoded = craft_image_codecs::decode(&blob.bytes)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgba8();
    assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
    assert_eq!(decoded.get_pixel(3, 0).0, [0, 0, 0, 255]);
}

/// Images are written with /Interpolate true, so viewers may smooth them; a pixelated image (an
/// envelope's with Anti-Alias off) is written without it.
#[test]
fn a_pixelated_image_asks_viewers_not_to_smooth_it() {
    for pixelated in [false, true] {
        let mut d = doc(200.0, 200.0);
        d.images.insert("img1".into(), ImageBlob::new("image/png", tiny_png()));
        let im = ImageObject {
            key: "img1".into(),
            width: 4,
            height: 2,
            xf: Affine::translate((20.0, 30.0)) * Affine::scale(10.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut n = Node::new(NodeId(0), NodeKind::Image(Box::new(im)));
        n.extras_mut().pixelated = pixelated;
        add(&mut d, n);
        let pdf = uncompressed(&d);
        assert_eq!(pdf.matches("/Width 4").count(), 1, "the image is written");
        assert_eq!(pdf.matches("/Interpolate").count(), usize::from(!pixelated), "pixelated: {pixelated}");
    }
}

/// A 4 × 2 red image encoded as `format`, cut short `keep` bytes past the first `tag` in it: its
/// header reads, and its pixel data can't be decoded.
fn cut_image(format: craft_image_codecs::Format, tag: &[u8], keep: usize) -> Vec<u8> {
    let mut out = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(4, 2, image::Rgba([255, 0, 0, 255]))).into();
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
        craft_image_codecs::encode(&__cimg, format, &craft_image_codecs::EncodeOptions::default()).map(|__b| out.extend_from_slice(&__b))
    }
    .unwrap();
    let at = out.windows(tag.len()).position(|w| w == tag).expect("tag");
    out.truncate(at + tag.len() + keep);
    out
}

/// An image whose pixel data can't be decoded (a PNG, GIF or WebP whose header reads) is left out
/// of the PDF and of a print job, with one note however many there are, and the rest of the page is
/// written.
#[test]
fn an_image_whose_pixels_cant_be_decoded_is_left_out_with_one_note() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut d = doc(200.0, 300.0);
    let blobs = [
        ("good", ImageBlob::new("image/png", tiny_png())),
        ("png", ImageBlob::new("image/png", cut_image(craft_image_codecs::Format::Png, b"IDAT", 4))),
        ("png2", ImageBlob::new("image/png", cut_image(craft_image_codecs::Format::Png, b"IDAT", 6))),
        ("gif", ImageBlob::new("image/gif", cut_image(craft_image_codecs::Format::Gif, b"GIF89a", 7))),
        ("webp", ImageBlob::new("image/webp", cut_image(craft_image_codecs::Format::WebP, b"VP8L", 9))),
    ];
    for (i, (key, blob)) in blobs.into_iter().enumerate() {
        d.images.insert(key.into(), blob);
        let xf = Affine::translate((20.0, 20.0 + 50.0 * i as f64)) * Affine::scale(10.0);
        let im = ImageObject { key: key.into(), width: 4, height: 2, xf, link: None, placement: Default::default(), pixels: None };
        add(&mut d, Node::new(NodeId(0), NodeKind::Image(Box::new(im))));
    }
    add(&mut d, rect_node(Rect::new(100.0, 100.0, 150.0, 150.0), Color::BLACK));
    let written = |bytes: &[u8]| {
        let back = import(bytes).expect("import");
        let l = leaves(&back);
        let images: Vec<Rect> = l.iter().filter(|n| matches!(n.kind, NodeKind::Image(_))).filter_map(|n| n.geometric_bounds()).collect();
        (images, l.iter().filter(|n| n.path_data().is_some()).count())
    };
    let r = export_with_report(&d, &PdfOptions::default()).expect("export");
    assert_eq!(r.warnings, [NOTE]);
    let (images, paths) = written(&r.bytes);
    assert!(images.len() == 1 && close(images[0], Rect::new(20.0, 20.0, 60.0, 40.0), 0.01), "{images:?}");
    assert_eq!(paths, 1);
    let p = print(&d, &PrintOptions::default()).expect("print");
    assert_eq!(p.warnings.iter().filter(|w| *w == NOTE).count(), 1, "{:?}", p.warnings);
    assert_eq!(written(&p.bytes).0.len(), 1);
}

/// #2023: a group's Transform effect copies an image among its members as it does the paths: the
/// PDF draws the image three times, where the effect put it, the original on top.
#[test]
fn a_group_transform_effect_exports_its_image_copies() {
    let mut d = doc(200.0, 100.0);
    d.images.insert("img1".into(), ImageBlob::new("image/png", tiny_png()));
    let im = ImageObject {
        key: "img1".into(),
        width: 4,
        height: 2,
        xf: Affine::translate((20.0, 30.0)) * Affine::scale(5.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let image = Arc::new(Node::new(d.alloc_id(), NodeKind::Image(Box::new(im))));
    let mut square = rect_node(Rect::new(20.0, 60.0, 30.0, 70.0), Color::BLACK);
    square.id = d.alloc_id();
    let mut g = Node::group(NodeId(0), vec![Arc::new(square), image]);
    g.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": 50, "copies": 2}),
        visible: true,
    });
    add(&mut d, g);
    let out = roundtrip(&d);
    let lefts: Vec<f64> =
        leaves(&out).iter().filter(|n| matches!(n.kind, NodeKind::Image(_))).filter_map(|n| n.geometric_bounds()).map(|b| b.x0.round()).collect();
    assert_eq!(lefts, [120.0, 70.0, 20.0]);
}

/// Build a PDF with a correct xref table from object bodies.
fn handmade_pdf(content: &str, media: &str) -> Vec<u8> {
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox {media} /Contents 4 0 R /Resources << >> >>"),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len() + 1),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offs = vec![];
    for (i, o) in objs.iter().enumerate() {
        offs.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).bytes());
    for o in offs {
        out.extend(format!("{o:010} 00000 n \n").bytes());
    }
    out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).bytes());
    out
}

#[test]
fn import_handmade_pdf() {
    let content = "1 0 0 RG 0 0 1 rg 3 w 10 10 50 30 re B \
                   0 1 1 0 k 100 100 20 20 re f \
                   0.5 g q 1 0 0 1 150 0 cm 0 0 m 40 0 l 20 30 l h f Q";
    let bytes = handmade_pdf(content, "[0 0 200 300]");
    let r = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    let d = r.document;
    assert!(close(d.artboards[0].rect, Rect::new(0.0, 0.0, 200.0, 300.0), 1e-9));
    let l = leaves(&d);
    assert_eq!(l.len(), 3);
    // y-up PDF rect (10,10)-(60,40) → y-down (10,260)-(60,290).
    assert!(close(l[0].geometric_bounds().unwrap(), Rect::new(10.0, 260.0, 60.0, 290.0), 1e-6), "{:?}", l[0].geometric_bounds());
    assert_eq!(l[0].appearance.fill_paint().color().unwrap().to_hex(), "#0000ff");
    assert_eq!(l[0].appearance.stroke_paint().color().unwrap().to_hex(), "#ff0000");
    assert!((l[0].appearance.stroke_width() - 3.0).abs() < 1e-6);
    // CMYK red-ish (0,1,1,0) → approximately red through the CMYK profile.
    let [r_, g_, b_] = l[1].appearance.fill_paint().color().unwrap().to_rgb();
    assert!(r_ > 0.8 && g_ < 0.3 && b_ < 0.3, "{r_} {g_} {b_}");
    // Gray 0.5 and the `cm` translation.
    assert_eq!(l[2].appearance.fill_paint().color().unwrap().to_hex(), "#808080");
    assert!(close(l[2].geometric_bounds().unwrap(), Rect::new(150.0, 270.0, 190.0, 300.0), 1e-6));
}

/// Art off the page opens on the pasteboard round its artboard, not cut away (#472).
#[test]
fn import_keeps_art_outside_the_page() {
    let content = "0 0 1 rg 10 10 50 30 re f 0 1 0 rg -300 -300 50 50 re f 1 0 0 rg 500 500 20 20 re f";
    let d = import(&handmade_pdf(content, "[0 0 200 300]")).unwrap();
    assert!(close(d.artboards[0].rect, Rect::new(0.0, 0.0, 200.0, 300.0), 1e-9));
    let bounds: Vec<Rect> = leaves(&d).iter().map(|n| n.geometric_bounds().unwrap()).collect();
    let want = [Rect::new(10.0, 260.0, 60.0, 290.0), Rect::new(-300.0, 550.0, -250.0, 600.0), Rect::new(500.0, -220.0, 520.0, -200.0)];
    assert_eq!(bounds.len(), want.len(), "{bounds:?}");
    for (b, w) in bounds.iter().zip(want) {
        assert!(close(*b, w, 1e-6), "{b:?} vs {w:?}");
    }
}

#[test]
fn import_invalid_dash_array_strokes_solid() {
    // A dash array with a negative value is invalid (PDF 32000-1 §8.4.3.6): the line is solid. A valid
    // array next to it stays dashed.
    let content = "0 0 1 RG 4 w [-5 3] 0 d 10 10 m 90 10 l S [6 2] 1 d 10 50 m 90 50 l S";
    let d = import(&handmade_pdf(content, "[0 0 100 100]")).unwrap();
    let l = leaves(&d);
    assert_eq!(l.len(), 2);
    let dash = |n: &Node| match &n.appearance.items[..] {
        [.., AppearanceItem::Stroke(st)] => st.dash.clone(),
        items => panic!("no stroke: {items:?}"),
    };
    assert_eq!(dash(l[0]), None);
    assert_eq!(dash(l[1]).map(|d| d.pattern), Some(vec![6.0, 2.0]));
    // And the exporter never writes an invalid array back.
    let mut d2 = doc(100.0, 100.0);
    let mut n = rect_node(Rect::new(10.0, 10.0, 90.0, 90.0), Color::rgb(1.0, 0.0, 0.0));
    n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0).into();
    if let Some(AppearanceItem::Stroke(st)) = n.appearance.items.last_mut() {
        st.dash = Some(Dash { pattern: vec![-5.0, 3.0], offset: 0.0, align_corners: false });
    }
    add(&mut d2, n);
    let s = uncompressed(&d2);
    assert!(!s.contains("-5 3]") && !s.contains("[0 3]"), "invalid dash written:\n{s}");
}

#[test]
fn import_clip_from_handmade_pdf() {
    let content = "q 0 0 50 50 re W n 1 0 0 rg 0 0 100 100 re f Q";
    let d = import(&handmade_pdf(content, "[0 0 100 100]")).unwrap();
    let mut clip_groups = 0;
    d.walk(|n| {
        if matches!(n.kind, NodeKind::Group { clip: true, .. }) {
            clip_groups += 1;
            assert!(close(n.geometric_bounds().unwrap(), Rect::new(0.0, 50.0, 50.0, 100.0), 1e-6));
        }
    });
    assert_eq!(clip_groups, 1);
}

#[test]
fn import_max_pages_and_multi_page() {
    let mut d = doc(200.0, 100.0);
    d.artboards.push(Artboard {
        id: 2,
        name: "B".into(),
        rect: Rect::new(300.0, 0.0, 400.0, 400.0),
        locked: false,
        show_center_mark: false,
        show_cross_hairs: false,
        show_video_safe_areas: false,
        video_ruler_pixel_aspect_ratio: 1.0,
        color: None,
        guide_label: None,
    });
    add(&mut d, rect_node(Rect::new(10.0, 10.0, 50.0, 50.0), Color::BLACK));
    add(&mut d, rect_node(Rect::new(310.0, 10.0, 350.0, 50.0), Color::BLACK));
    let bytes = export(&d, &PdfOptions::default()).unwrap();
    let all = import(&bytes).unwrap();
    assert_eq!(all.artboards.len(), 2);
    assert_eq!(all.layers.len(), 2);
    assert!((all.artboards[1].rect.width() - 100.0).abs() < 1e-9 && (all.artboards[1].rect.height() - 400.0).abs() < 1e-9);
    // The second page's rect lands at the same place relative to its artboard.
    let second = leaves(&all)[1].geometric_bounds().unwrap();
    let ab = all.artboards[1].rect;
    assert!(close(second, Rect::new(ab.x0 + 10.0, 10.0, ab.x0 + 50.0, 50.0), 0.01), "{second:?}");
    let one = import_with_report(&bytes, &ImportOptions { max_pages: Some(1), ..Default::default() }).unwrap();
    assert_eq!(one.document.artboards.len(), 1);
    assert_eq!(leaves(&one.document).len(), 1);
}

#[test]
fn import_rejects_garbage() {
    assert!(matches!(import(b"not a pdf at all"), Err(PdfError::Parse(_)) | Err(PdfError::NoPages)));
}

/// Options with `settings` changed by `f`.
fn with(f: impl FnOnce(&mut PdfSettings)) -> PdfOptions {
    let mut o = PdfOptions::default();
    f(&mut o.settings);
    o
}

#[test]
fn compatibility_levels() {
    let mut d = doc(100.0, 100.0);
    add(&mut d, rect_node(Rect::new(10.0, 10.0, 50.0, 50.0), Color::rgb(1.0, 0.0, 0.0)));
    for (c, header) in [(Compatibility::Pdf14, "%PDF-1.4"), (Compatibility::Pdf16, "%PDF-1.6"), (Compatibility::Pdf20, "%PDF-2.0")] {
        let b = export(&d, &with(|s| s.compatibility = c)).unwrap();
        assert!(b.starts_with(header.as_bytes()), "{c:?}");
    }
    let a = export(&d, &with(|s| s.standard = Standard::PdfA2b)).unwrap();
    assert!(String::from_utf8_lossy(&a).contains("pdfaid"), "PDF/A identification in XMP");
    // PDF/X files are PDF 1.3 (PDF/X-1a, PDF/X-3) or at most 1.6 (PDF/X-4): not the default 1.7.
    for (x, header) in [(Standard::PdfX1a, "%PDF-1.3"), (Standard::PdfX3, "%PDF-1.3"), (Standard::PdfX4, "%PDF-1.6")] {
        assert!(matches!(export(&d, &with(|s| s.standard = x)), Err(PdfError::BadSetting(_))), "{x:?}");
        let b = export(&d, &with(|s| (s.standard, s.compatibility) = (x, x.version()))).unwrap();
        assert!(b.starts_with(header.as_bytes()), "{x:?}");
    }
    // PDF/A-2b is a PDF 1.7 standard.
    let e = export(&d, &with(|s| (s.standard, s.compatibility) = (Standard::PdfA2b, Compatibility::Pdf20)));
    assert!(matches!(e, Err(PdfError::BadSetting(_))), "{e:?}");
}

#[test]
fn compress_option_changes_output() {
    let mut d = doc(100.0, 100.0);
    for i in 0..20 {
        add(&mut d, rect_node(Rect::new(i as f64, i as f64, 50.0 + i as f64, 50.0), Color::BLACK));
    }
    let c = export(&d, &PdfOptions::default()).unwrap();
    let u = export(&d, &PdfOptions::uncompressed()).unwrap();
    assert!(u.len() > c.len());
    assert!(String::from_utf8_lossy(&u).contains(" re") || String::from_utf8_lossy(&u).contains(" l"));
}

#[test]
fn stroke_alignment_and_arrowheads_export() {
    let mut d = doc(200.0, 200.0);
    let mut p = Node::path(
        NodeId(0),
        shapes::rectangle(Rect::new(20.0, 20.0, 120.0, 120.0)),
        Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 6.0),
    );
    p.appearance.stroke_mut().unwrap().align = vectorcraft_doc::StrokeAlign::Inside;
    add(&mut d, p);
    let mut line = Node::path(
        NodeId(0),
        shapes::line(Point::new(10.0, 150.0), Point::new(150.0, 150.0)),
        Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0),
    );
    line.appearance.stroke_mut().unwrap().end_arrow = Some(vectorcraft_doc::Arrowhead::Triangle);
    add(&mut d, line);
    let r = export_with_report(&d, &PdfOptions::default()).unwrap();
    let out = import(&r.bytes).unwrap();
    let mut widths = vec![];
    out.walk(|n| {
        if let Some(AppearanceItem::Stroke(s)) = n.appearance.items.iter().find(|i| matches!(i, AppearanceItem::Stroke(_))) {
            widths.push(s.width);
        }
    });
    assert!(widths.iter().any(|w| (w - 12.0).abs() < 1e-3), "inside stroke doubled and clipped: {widths:?}");
    // The arrowed line is one filled object, its head higher than its 2 pt line.
    let filled = |n: &&Node| n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if !f.paint.is_none()));
    let boxes: Vec<Rect> = leaves(&out).into_iter().filter(filled).filter_map(Node::geometric_bounds).collect();
    assert!(matches!(boxes[..], [b] if b.height() > 4.0 && b.x0 < 11.0 && b.x1 > 149.0), "{boxes:?}");
}

#[test]
fn creation_date_written() {
    let d = doc(100.0, 100.0);
    // 2024-02-29 12:34:56 UTC
    let bytes = export(&d, &PdfOptions { created: Some(1_709_210_096), ..PdfOptions::uncompressed() }).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("D:20240229123456"));
}

#[test]
fn a_later_modification_date_is_written_beside_the_creation_date() {
    let d = doc(100.0, 100.0);
    // 2020-01-01 00:00:00 and 2026-10-17 14:03:00 UTC.
    let (created, modified) = (1_577_836_800, 1_792_245_780);
    for standard in [Standard::None, Standard::PdfX1a, Standard::PdfX3, Standard::PdfX4, Standard::PdfA2b] {
        let mut o = PdfOptions { created: Some(created), modified: Some(modified), ..PdfOptions::uncompressed() };
        (o.settings.standard, o.settings.compatibility) = (standard, standard.version());
        let bytes = export(&d, &o).unwrap();
        let t = String::from_utf8_lossy(&bytes);
        assert!(t.contains("/CreationDate(D:20200101000000Z)") && t.contains("/ModDate(D:20261017140300Z)"), "{standard:?}: document information");
        let info = file_info(&bytes, None).unwrap();
        assert_eq!((info.created, info.modified), (Some(created), Some(modified)), "{standard:?}: XMP");
        // PDF/A files record when they were saved and converted: at the time of writing too.
        assert_eq!(t.contains("<stEvt:when>2026-10-17T14:03:00"), standard == Standard::PdfA2b, "{standard:?}");
        assert!(!t.contains("<stEvt:when>2020"), "{standard:?}");
        assert_eq!(import(&bytes).unwrap().artboards.len(), 1, "{standard:?}: the file reads back");
    }
    // Without a modification date, the file is modified when it was created.
    let bytes = export(&d, &PdfOptions { created: Some(created), ..PdfOptions::uncompressed() }).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("/ModDate(D:20200101000000Z)"));
    assert_eq!(file_info(&bytes, None).unwrap().modified, Some(created));
}

#[test]
fn opacity_mask_exports_as_luminosity_soft_mask() {
    let mut d = doc(100.0, 100.0);
    let mut n = rect_node(Rect::new(10.0, 10.0, 90.0, 90.0), Color::rgb(1.0, 0.0, 0.0));
    let art = rect_node(Rect::new(10.0, 10.0, 50.0, 90.0), Color::WHITE);
    n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
    add(&mut d, n);
    let bytes = export(&d, &PdfOptions::uncompressed()).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("/SMask"), "soft mask in an ExtGState");
    assert!(text.contains("/Luminosity"));
}

#[test]
fn print_separations_leaves_out_art_with_an_undecodable_image_mask() {
    let mut d = doc(100.0, 100.0);
    d.images.insert("mask".into(), ImageBlob::png(cut_image(craft_image_codecs::Format::Png, b"IDAT", 4)));
    let mask = Node::new(
        NodeId(0),
        NodeKind::Image(Box::new(ImageObject {
            key: "mask".into(),
            width: 4,
            height: 2,
            xf: Affine::translate((10.0, 10.0)) * Affine::scale(10.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    let mut masked = rect_node(Rect::new(10.0, 10.0, 50.0, 30.0), Color::BLACK);
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, false)));
    add(&mut d, masked);
    add(&mut d, rect_node(Rect::new(60.0, 60.0, 80.0, 80.0), Color::BLACK));
    let mut opts = PrintOptions::default();
    opts.settings.output.mode = crate::OutputMode::Separations;
    opts.settings.output.inks =
        ["Cyan", "Magenta", "Yellow"].map(|name| InkSettings { name: name.into(), print: false, ..Default::default() }).into();
    let report = print(&d, &opts).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("couldn't be decoded")));
    let back = import(&report.bytes).unwrap();
    let paths: Vec<_> = leaves(&back).into_iter().filter_map(Node::geometric_bounds).collect();
    assert_eq!(paths.len(), 1);
    assert!((paths[0].width() - 20.0).abs() < 0.01);
}

/// The warnings and path count after exporting an image mask and a separate rectangle.
fn image_mask_report(colorized: bool, available: bool, nested: bool, unwritable: bool) -> (Vec<String>, usize) {
    let mut d = doc(100.0, 100.0);
    if available {
        d.images.insert("mask-image".into(), ImageBlob::png(tiny_png()));
    }
    let im = ImageObject {
        key: "mask-image".into(),
        width: 4,
        height: 2,
        // The unwritable one covers the page.
        xf: if unwritable { Affine::new([1e10, 0.0, 0.0, 1e10, -1e10, -1e10]) } else { Affine::new([10.0, 0.0, 0.0, 10.0, 10.0, 10.0]) },
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut art = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    if colorized {
        art.extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0))));
    }
    if nested {
        let mut outer_art = rect_node(Rect::new(10.0, 10.0, 50.0, 30.0), Color::WHITE);
        outer_art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, false)));
        art = outer_art;
    }
    mask_report(d, art, &PdfOptions::uncompressed())
}

/// The warnings and path count after exporting `d` with a rectangle in an unclipped opacity mask of
/// `art` and a separate rectangle.
fn mask_report(d: Document, art: Node, options: &PdfOptions) -> (Vec<String>, usize) {
    mask_report_over(Rect::new(10.0, 10.0, 50.0, 30.0), d, art, options)
}

/// [`mask_report`] with the masked rectangle over most of the page.
fn wide_mask_report(d: Document, art: Node) -> (Vec<String>, usize) {
    mask_report_over(Rect::new(5.0, 5.0, 95.0, 95.0), d, art, &PdfOptions::uncompressed())
}

/// [`mask_report`] with the masked rectangle at `area`.
fn mask_report_over(area: Rect, mut d: Document, art: Node, options: &PdfOptions) -> (Vec<String>, usize) {
    let mut masked = rect_node(area, Color::rgb(1.0, 0.0, 0.0));
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, false)));
    add(&mut d, masked);
    add(&mut d, rect_node(Rect::new(60.0, 60.0, 80.0, 80.0), Color::BLACK));
    let report = export_with_report(&d, options).expect("export");
    let imported = import(&report.bytes).expect("import");
    let paths = leaves(&imported).into_iter().filter(|n| n.path_data().is_some()).count();
    (report.warnings, paths)
}

/// A rectangle over the page filled with a linear gradient that starts 10^10 points away, its stops
/// `opacity` opaque.
fn far_gradient(opacity: f32) -> Node {
    let mut n = rect_node(Rect::new(0.0, 0.0, 100.0, 100.0), Color::BLACK);
    let mut gradient = Gradient::default();
    for stop in &mut gradient.stops {
        stop.opacity = opacity;
    }
    let geom = GradientGeom { start: Point::new(-1e10, 0.0), end: Point::new(90.0, 0.0), aspect: 1.0, focal: None };
    n.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..GradientPaint::new(gradient) })));
    n
}

/// A rectangle from 10^10 points left of the page to over it, filled with a freeform gradient of points
/// `points` opaque whose stops are `stops` opaque.
fn far_freeform(points: f32, stops: f32) -> Node {
    use vectorcraft_color::freeform::{Freeform, FreeformPoint};

    let mut n = rect_node(Rect::new(-1e10, 0.0, 90.0, 90.0), Color::BLACK);
    let mut gradient = Gradient { kind: GradientKind::Freeform, ..Gradient::default() };
    for stop in &mut gradient.stops {
        stop.opacity = stops;
    }
    let point = |x: f64| FreeformPoint { opacity: points, ..FreeformPoint::new(Point::new(x, 20.0), Color::BLACK) };
    let freeform = Freeform { points: vec![point(20.0), point(40.0)], ..Freeform::default() };
    n.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint { freeform: Some(freeform), ..GradientPaint::new(gradient) })));
    n
}

/// Type over the page, in a text space 10^10 times as large as the page's. `change` changes its
/// characters' style.
fn far_type(change: impl FnOnce(&mut CharStyle)) -> Node {
    let mut style = CharStyle { size: 24.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
    change(&mut style);
    let mut t = TextObject::point(Point::ZERO, "H", style);
    t.xf = Affine::scale(1e10) * Affine::translate((-10.0, 10.0));
    Node::new(NodeId(0), NodeKind::Text(Box::new(t)))
}

/// Opacity mask art past the coordinates a file holds can't be written, and the mask without it
/// would hide another part of the object: the object is left out, with a warning.
#[test]
fn unwritable_art_in_unclipped_masks_omits_masked_objects() {
    let far = Rect::new(-1e10, 0.0, 90.0, 90.0);
    let wide = Node::path(NodeId(0), line(20.0), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1e10));
    let clip = Node::path(NodeId(0), shapes::rectangle(far), Appearance::basic(Paint::None, Paint::None, 0.0));
    let near = rect_node(Rect::new(10.0, 10.0, 30.0, 30.0), Color::BLACK);
    let mut clipped = Node::group(NodeId(0), vec![Arc::new(clip), Arc::new(near.clone())]);
    clipped.set_clips(true);
    // Only the stroke of this clipping path reaches the page.
    let stroked = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 40.0);
    let stroked = Node::path(NodeId(0), shapes::rectangle(Rect::new(-1e10, 0.0, -5.0, 90.0)), stroked);
    let mut stroked_clip = Node::group(NodeId(0), vec![Arc::new(stroked), Arc::new(near.clone())]);
    stroked_clip.set_clips(true);
    let nested = near.clone().with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(rect_node(far, Color::BLACK), false))));
    // A clear element of a knockout group knocks out what is below it.
    let mut hole = rect_node(far, Color::BLACK);
    hole.opacity = 0.0;
    let mut knockout = Node::group(NodeId(0), vec![Arc::new(near.clone()), Arc::new(hole)]);
    knockout.knockout = vectorcraft_doc::Knockout::On;
    // So may one with a clear fill, which has an opacity mask of its own here.
    let mut clear_fill = nested.clone();
    clear_fill.appearance.fill_mut().unwrap().opacity = 0.0;
    let mut masked_knockout = Node::group(NodeId(0), vec![Arc::new(near), Arc::new(clear_fill)]);
    masked_knockout.knockout = vectorcraft_doc::Knockout::On;
    // The lowest element that shows counts.
    let mut knockout_clip = clipped.clone();
    knockout_clip.knockout = vectorcraft_doc::Knockout::On;
    let mut own_fill = far_type(|style| style.fill = Paint::None);
    own_fill.appearance.set_fill(Paint::solid(Color::BLACK));
    let mut see_through = own_fill.clone();
    see_through.appearance.fill_mut().unwrap().opacity = 0.5;
    let real = PdfOptions::uncompressed();
    let mut outlined = PdfOptions::uncompressed();
    outlined.settings.advanced.outline_text = true;
    for (what, art, options) in [
        ("path", rect_node(far, Color::BLACK), &real),
        ("gradient", far_gradient(1.0), &real),
        ("freeform gradient of opaque points and clear stops", far_freeform(1.0, 0.0), &real),
        ("stroke", wide, &real),
        ("clipping path", clipped, &real),
        ("clipping path of a knockout group", knockout_clip, &real),
        ("stroke of a clipping path", stroked_clip, &real),
        ("nested mask", nested, &real),
        ("clear path in a knockout group", knockout, &real),
        ("nested mask of a clear fill in a knockout group", masked_knockout, &real),
        ("type", far_type(|_| {}), &real),
        ("outlined type", far_type(|_| {}), &outlined),
        ("type with a fill of its own", own_fill, &real),
        ("type with a see-through fill of its own", see_through, &real),
        (
            "stroked type",
            far_type(|style| {
                style.fill = Paint::None;
                (style.stroke, style.stroke_width) = (Paint::solid(Color::BLACK), 1.0);
            }),
            &real,
        ),
    ] {
        let (warnings, paths) = mask_report(doc(100.0, 100.0), art, options);
        assert!(warnings.iter().any(|w| w.contains("art in an opacity mask is too large or too far away")), "{what}: {warnings:?}");
        assert_eq!(paths, 1, "{what}");
    }
}

/// Mask art past those coordinates that would show nothing on the page leaves the mask as it is.
#[test]
fn unwritable_mask_art_that_shows_nothing_keeps_masked_objects() {
    let far = Rect::new(-1e10, 0.0, 90.0, 90.0);
    let mut clear = rect_node(far, Color::BLACK);
    clear.appearance.fill_mut().unwrap().opacity = 0.0;
    let mut clear_gradient = rect_node(far, Color::BLACK);
    clear_gradient.appearance = far_gradient(0.0).appearance;
    // A gradient without stops paints nothing.
    let mut no_stops = rect_node(far, Color::BLACK);
    no_stops.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![])))));
    let mut clear_group = Node::group(NodeId(0), vec![Arc::new(rect_node(far, Color::BLACK))]);
    clear_group.opacity = 0.0;
    // A clear element with nothing below it knocks nothing out.
    let mut lowest = rect_node(far, Color::BLACK);
    lowest.opacity = 0.0;
    let near = rect_node(Rect::new(10.0, 10.0, 30.0, 30.0), Color::BLACK);
    let mut knockout = Node::group(NodeId(0), vec![Arc::new(lowest.clone()), Arc::new(near.clone())]);
    knockout.knockout = vectorcraft_doc::Knockout::On;
    // Below a translucent element, it is drawn through a soft mask.
    let mut translucent = near.clone();
    translucent.appearance.fill_mut().unwrap().opacity = 0.5;
    let mut soft_knockout = Node::group(NodeId(0), vec![Arc::new(lowest), Arc::new(translucent)]);
    soft_knockout.knockout = vectorcraft_doc::Knockout::On;
    // The object in this clear group has an opacity mask of its own that can't be written.
    let masked = near.clone().with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(rect_node(far, Color::BLACK), false))));
    // This rectangle with a clear fill and this group of one have such a mask too.
    let mut masked_clear_fill = masked.clone();
    masked_clear_fill.appearance.fill_mut().unwrap().opacity = 0.0;
    let mut masked_clear_members = Node::group(NodeId(0), vec![Arc::new(clear.clone())]);
    masked_clear_members.extras_mut().mask = masked.extras().mask.clone();
    let mut masked_lowest = Node::group(NodeId(0), vec![Arc::new(masked_clear_fill.clone()), Arc::new(near.clone())]);
    masked_lowest.knockout = vectorcraft_doc::Knockout::On;
    let mut clear_masked = Node::group(NodeId(0), vec![Arc::new(masked)]);
    clear_masked.opacity = 0.0;
    // The clipping path ends left of the art in it.
    let clip = shapes::rectangle(Rect::new(-1e10, 0.0, 10.0, 90.0));
    let clip = Node::path(NodeId(0), clip, Appearance::basic(Paint::None, Paint::None, 0.0));
    let mut clipped_away = Node::group(NodeId(0), vec![Arc::new(clip), Arc::new(rect_node(Rect::new(50.0, 50.0, 90.0, 90.0), Color::BLACK))]);
    clipped_away.set_clips(true);
    // This clipping path holds only a clear fill.
    let clip = Node::path(NodeId(0), shapes::rectangle(far), Appearance::basic(Paint::None, Paint::None, 0.0));
    let mut near_clear = rect_node(Rect::new(10.0, 10.0, 30.0, 30.0), Color::BLACK);
    near_clear.appearance.fill_mut().unwrap().opacity = 0.0;
    let mut clear_member = Node::group(NodeId(0), vec![Arc::new(clip), Arc::new(near_clear)]);
    clear_member.set_clips(true);
    // The elements of these knockout groups have nothing below them to knock out.
    let clip = Node::path(NodeId(0), shapes::rectangle(far), Appearance::basic(Paint::None, Paint::None, 0.0));
    let mut near_lowest = rect_node(Rect::new(10.0, 10.0, 30.0, 30.0), Color::BLACK);
    near_lowest.opacity = 0.0;
    let mut clear_element = Node::group(NodeId(0), vec![Arc::new(clip.clone()), Arc::new(near_lowest.clone())]);
    clear_element.set_clips(true);
    clear_element.knockout = vectorcraft_doc::Knockout::On;
    let mut inner = Node::group(NodeId(0), vec![Arc::new(near_lowest)]);
    inner.knockout = vectorcraft_doc::Knockout::On;
    let mut clear_inner_element = Node::group(NodeId(0), vec![Arc::new(clip), Arc::new(inner)]);
    clear_inner_element.set_clips(true);
    // This clipping path can be written, and the art in it lies below it.
    let clip = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
    let clip = Node::path(NodeId(0), clip, Appearance::basic(Paint::None, Paint::None, 0.0));
    let below = rect_node(Rect::new(-1e10, 50.0, 90.0, 90.0), Color::BLACK);
    let mut outside_clip = Node::group(NodeId(0), vec![Arc::new(clip), Arc::new(below)]);
    outside_clip.set_clips(true);
    // The art in this clipping path only touches its edge.
    let clip = shapes::rectangle(Rect::new(-1e10, 0.0, 10.0, 90.0));
    let clip = Node::path(NodeId(0), clip, Appearance::basic(Paint::None, Paint::None, 0.0));
    let beside = rect_node(Rect::new(10.0, 20.0, 30.0, 30.0), Color::BLACK);
    let mut touching = Node::group(NodeId(0), vec![Arc::new(clip), Arc::new(beside)]);
    touching.set_clips(true);
    // The characters of this type have no fill, and its own is clear.
    let mut clear_type = far_type(|style| style.fill = Paint::None);
    clear_type.appearance.set_fill(Paint::solid(Color::BLACK));
    clear_type.appearance.fill_mut().unwrap().opacity = 0.0;
    for (what, art) in [
        ("type with a clear fill of its own", clear_type),
        ("off the page", rect_node(Rect::new(-1e10, 0.0, -10.0, 90.0), Color::BLACK)),
        ("clear path", clear),
        ("unpainted path", Node::path(NodeId(0), shapes::rectangle(far), Appearance::basic(Paint::None, Paint::None, 0.0))),
        ("clear gradient placed far away", far_gradient(0.0)),
        ("path with a clear gradient", clear_gradient),
        ("path with a gradient without stops", no_stops),
        ("freeform gradient of clear points and opaque stops", far_freeform(0.0, 1.0)),
        ("ending at the edge of the page", rect_node(Rect::new(-1e10, 0.0, 0.0, 90.0), Color::BLACK)),
        ("clear group", clear_group),
        ("lowest element of a knockout group", knockout),
        ("lowest element of a knockout group below a translucent one", soft_knockout),
        ("nested mask in a clear group", clear_masked),
        ("nested mask of a clear fill", masked_clear_fill),
        ("nested mask of a group of clear fills", masked_clear_members),
        ("nested mask of the lowest element of a knockout group, with a clear fill", masked_lowest),
        ("clipping path with nothing in it", clipped_away),
        ("clipping path of clear art", clear_member),
        ("clipping path of the clear lowest element of a knockout group", clear_element),
        ("clipping path of a knockout group with a clear lowest element", clear_inner_element),
        ("art outside its clipping path", outside_clip),
        ("art touching the edge of its clipping path", touching),
    ] {
        let (warnings, paths) = mask_report(doc(100.0, 100.0), art, &PdfOptions::uncompressed());
        assert!(!warnings.iter().any(|w| w.contains("opacity mask")), "{what}: {warnings:?}");
        assert_eq!(paths, 2, "{what}");
    }
}

/// An image whose pixels the document doesn't have, 4 × 2 pixels placed by `xf`.
fn missing_image(xf: Affine) -> Node {
    let im = ImageObject { key: "missing".into(), width: 4, height: 2, xf, link: None, placement: Default::default(), pixels: None };
    Node::new(NodeId(0), NodeKind::Image(Box::new(im)))
}

/// Mask art that can't be written counts only over the masked object, here from (10, 10) to (50, 30).
#[test]
fn unwritable_mask_art_beside_the_masked_object_keeps_it() {
    let far = |top: f64| rect_node(Rect::new(-1e10, top, 90.0, 90.0), Color::BLACK);
    let near = |top: f64| rect_node(Rect::new(10.0, top, 50.0, top + 20.0), Color::BLACK);
    let nested = |top: f64| near(top).with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(far(0.0), false))));
    let clipped = |top: f64| {
        let clip = Node::path(NodeId(0), shapes::rectangle(Rect::new(-1e10, 0.0, 90.0, 90.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        let mut group = Node::group(NodeId(0), vec![Arc::new(clip), Arc::new(near(top))]);
        group.set_clips(true);
        group
    };
    let placed = |top: f64| missing_image(Affine::new([10.0, 0.0, 0.0, 10.0, 10.0, top]));
    let unwritable = |top: f64| missing_image(Affine::new([1e10, 0.0, 0.0, 1e10, -1e10, top]));
    for (what, art, omitted) in [
        ("path over it", far(20.0), true),
        ("path below it", far(40.0), false),
        ("path touching its edge", far(30.0), false),
        ("paths of a group below it", Node::group(NodeId(0), vec![Arc::new(near(10.0)), Arc::new(far(40.0))]), false),
        ("nested mask over it", nested(10.0), true),
        ("nested mask of an object below it", nested(40.0), false),
        ("clipping path with art over it", clipped(10.0), true),
        ("clipping path with art below it", clipped(40.0), false),
        ("missing image over it", placed(10.0), true),
        ("missing image below it", placed(40.0), false),
        ("unwritable image over it", unwritable(0.0), true),
        ("unwritable image below it", unwritable(40.0), false),
    ] {
        let (warnings, paths) = mask_report(doc(100.0, 100.0), art, &PdfOptions::uncompressed());
        assert_eq!(paths, if omitted { 1 } else { 2 }, "{what}: {warnings:?}");
        let named = |w: &String| w.contains("art in an opacity mask is too large") || w.contains("an image couldn't be");
        assert!(!omitted || warnings.iter().any(named), "{what}: {warnings:?}");
        assert!(omitted || !warnings.iter().any(|w| w.contains("opacity mask")), "{what}: {warnings:?}");
    }
}

/// Mask art can affect a brush stamp outside the stroke's estimated box.
#[test]
fn unwritable_mask_art_over_the_edge_of_a_brush_stamp_counts() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    let mut d = doc(100.0, 100.0);
    let art = rect_node(Rect::new(0.0, 0.0, 60.0, 60.0), Color::BLACK);
    let kind = BrushKind::Scatter(Scatter { art, ..Default::default() });
    vectorcraft_brush::store(&mut d, &[Brush { name: "Square".into(), kind }]);
    let mut stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    stroke.stroke_mut().expect("stroke").brush = Some("Square".into());
    // At 100% size and spacing, a 1 pt stroke places the first stamp 30 pt along the line.
    // The stamp is centered at (50, 50) at scale 1 and spans y = 20 to 80.
    let line = Node::path(NodeId(0), shapes::line((20.0, 50.0).into(), (80.0, 50.0).into()), stroke);
    // The mask crosses the stamp 27 to 29 pt from the line, past the estimated 24 pt padding.
    let far = rect_node(Rect::new(-1e10, 77.0, 65.0, 79.0), Color::BLACK);
    // The same line with a subpath too far away to write, masking an object at the edge of the stamp.
    let mut lines = shapes::line((20.0, 50.0).into(), (80.0, 50.0).into()).to_bezpath();
    lines.move_to((-1e10, 50.0));
    lines.line_to((-1e10, 40.0));
    let far_line = Node::path(NodeId(0), PathData::from_bezpath(&lines), (*line.appearance).clone());
    let beside = rect_node(Rect::new(30.0, 77.0, 60.0, 79.0), Color::BLACK);
    for (masked, art) in [(line, far), (beside, far_line)] {
        let mut d = d.clone();
        add(&mut d, masked.with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(art, false)))));
        let report = export_with_report(&d, &PdfOptions::uncompressed()).expect("export");
        assert!(report.warnings.iter().any(|w| w.contains("art in an opacity mask is too large or too far away")), "{:?}", report.warnings);
    }
}

/// The brush art of clipped mask art is drawn where a stamp reaches into the clipping path from a
/// stroke outside it.
#[test]
fn unwritable_brush_stamps_in_masks_count_in_a_clipping_path_beside_their_stroke() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    for (clip, omitted) in [(Rect::new(20.0, 77.0, 80.0, 79.0), true), (Rect::new(20.0, 10.0, 80.0, 12.0), false)] {
        let mut d = doc(100.0, 100.0);
        let mut art = far_gradient(1.0);
        art.kind = rect_node(Rect::new(0.0, 0.0, 60.0, 60.0), Color::BLACK).kind;
        vectorcraft_brush::store(&mut d, &[Brush { name: "Square".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let mut stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        stroke.stroke_mut().unwrap().brush = Some("Square".into());
        // The one stamp spans y = 20 to 80, and the box of the stroke with its room only 25 to 75.
        let line = Node::path(NodeId(0), shapes::line((20.0, 50.0).into(), (80.0, 50.0).into()), stroke);
        let clip_path = Node::path(NodeId(0), shapes::rectangle(clip), Appearance::basic(Paint::None, Paint::None, 0.0));
        let clipped = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip_path), Arc::new(line)], clip: true });
        let (warnings, _) = wide_mask_report(d, clipped);
        let noted = warnings.iter().any(|w| w.contains("art in an opacity mask is too large or too far away"));
        assert_eq!(noted, omitted, "{clip:?}: {warnings:?}");
    }
}

/// The brush art of a tile in mask art counts over a masked object that only the edge of a stamp
/// reaches.
#[test]
fn unwritable_brush_stamps_in_the_tiles_of_masks_count_past_their_stroke() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    for (at, omitted) in [(Rect::new(30.0, 77.0, 60.0, 79.0), true), (Rect::new(30.0, 2.0, 60.0, 4.0), false)] {
        let mut d = doc(100.0, 100.0);
        let mut art = far_gradient(1.0);
        art.kind = rect_node(Rect::new(0.0, 0.0, 60.0, 60.0), Color::BLACK).kind;
        vectorcraft_brush::store(&mut d, &[Brush { name: "Square".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let mut stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        stroke.stroke_mut().unwrap().brush = Some("Square".into());
        // The one stamp spans y = 20 to 80, and the box of the stroke with its room only 25 to 75.
        let line = Node::path(NodeId(0), shapes::line((20.0, 50.0).into(), (80.0, 50.0).into()), stroke);
        let tile = Rect::new(0.0, 0.0, 100.0, 100.0);
        d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(line)]) });
        let mut tiled = rect_node(tile, Color::BLACK);
        tiled.appearance.set_fill(Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY });
        add(&mut d, rect_node(at, Color::BLACK).with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(tiled, false)))));
        let warnings = export_with_report(&d, &PdfOptions::uncompressed()).unwrap().warnings;
        let noted = warnings.iter().any(|w| w.contains("art in an opacity mask is too large or too far away"));
        assert_eq!(noted, omitted, "{at:?}: {warnings:?}");
    }
}

/// Mask art counts in a strip whose page edges are one f32 step apart.
/// Skipping the masked object leaves subsequent painting in its original state.
#[test]
fn unwritable_mask_art_in_a_thin_overlap_counts() {
    use vectorcraft_testkit::raster::{assert_rgb, render_artboard};

    let edge = f64::from(f32::from_bits(50.0_f32.to_bits() + 1));
    let far = rect_node(Rect::new(-1e10, 30.0, 65.0, edge), Color::BLACK);
    for blended in [false, true] {
        let mut d = doc(100.0, 100.0);
        add(&mut d, rect_node(Rect::new(72.0, 72.0, 95.0, 95.0), Color::rgb(1.0, 0.0, 0.0)));
        let mut masked = rect_node(Rect::new(20.0, 50.0, 70.0, 70.0), Color::BLACK);
        if blended {
            masked.blend = BlendMode::Difference;
            masked.isolate = true;
            masked.appearance.set_stroke(Paint::solid(Color::BLACK));
        }
        add(&mut d, masked.with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(far.clone(), false)))));
        add(&mut d, rect_node(Rect::new(75.0, 75.0, 90.0, 90.0), Color::BLACK));
        let report = export_with_report(&d, &PdfOptions::uncompressed()).expect("export");
        assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
        assert!(report.warnings[0].contains("opacity mask"), "{:?}", report.warnings);
        let imported = import(&report.bytes).expect("import");
        assert_eq!(leaves(&imported).into_iter().filter(|n| n.path_data().is_some()).count(), 2);
        let pixels = render_artboard(&imported);
        assert_rgb(&pixels, 40, 60, [255; 3], 0);
        assert_rgb(&pixels, 80, 80, [0; 3], 3);
    }
}

/// Mask art in a clipping path counts where it is inside the path's outline, and not where it is only
/// inside the box round it.
#[test]
fn unwritable_mask_art_counts_inside_the_outline_of_its_clipping_path() {
    let at = |x: f64, y: f64| Rect::new(x, y, x + 20.0, y + 20.0);
    let painted = |r: Rect| {
        let mut n = far_gradient(1.0);
        n.kind = rect_node(r, Color::BLACK).kind;
        n
    };
    let black = |r: Rect| rect_node(r, Color::BLACK);
    // The upper left half of the page, and two paths too wide to write: on the page, one shows only a
    // sliver at the top, and the other shows down to the bottom.
    let half = "M0 0L100 0L0 100Z";
    let sliver = "M-10000000000 0L100 0L-10000000000 100Z";
    let whole = "M-10000000000 0L100 0L100 100Z";
    for (what, outline, art, omitted) in [
        ("gradient inside", half, painted(at(10.0, 10.0)), true),
        ("gradient across the outline", half, painted(at(40.0, 40.0)), true),
        ("gradient outside", half, painted(at(70.0, 70.0)), false),
        ("missing image inside", half, missing_image(Affine::new([5.0, 0.0, 0.0, 5.0, 10.0, 10.0])), true),
        ("missing image outside", half, missing_image(Affine::new([5.0, 0.0, 0.0, 5.0, 70.0, 70.0])), false),
        ("path in an unwritable clipping path", whole, black(at(10.0, 50.0)), true),
        ("path outside an unwritable clipping path", sliver, black(at(10.0, 50.0)), false),
    ] {
        let outline = PathData::from_bezpath(&craft_geom::BezPath::from_svg(outline).unwrap());
        let clip = Node::path(NodeId(0), outline, Appearance::basic(Paint::None, Paint::None, 0.0));
        let mut clipped = Node::group(NodeId(0), vec![Arc::new(clip), Arc::new(art)]);
        clipped.set_clips(true);
        let (warnings, paths) = wide_mask_report(doc(100.0, 100.0), clipped);
        assert_eq!(paths, if omitted { 1 } else { 2 }, "{what}: {warnings:?}");
        assert!(omitted || !warnings.iter().any(|w| w.contains("opacity mask")), "{what}: {warnings:?}");
    }
    // A clipping path round the masked object counts too.
    for (corner, omitted) in [(10.0, true), (70.0, false)] {
        let clip = PathData::from_bezpath(&craft_geom::BezPath::from_svg(half).unwrap());
        let clip = Node::path(NodeId(0), clip, Appearance::basic(Paint::None, Paint::None, 0.0));
        let mask = vectorcraft_doc::OpacityMask::new(painted(at(corner, corner)), false);
        let masked = black(Rect::new(5.0, 5.0, 95.0, 95.0)).with_mask(Some(Box::new(mask)));
        let mut group = Node::group(NodeId(0), vec![Arc::new(clip), Arc::new(masked)]);
        group.set_clips(true);
        let mut d = doc(100.0, 100.0);
        add(&mut d, group);
        let report = export_with_report(&d, &PdfOptions::uncompressed()).expect("export");
        let noted = report.warnings.iter().any(|w| w.contains("art in an opacity mask is too large or too far away"));
        assert_eq!(noted, omitted, "at {corner}: {:?}", report.warnings);
    }
}

/// A clear element of a knockout group in mask art counts where it knocks out the element below it.
#[test]
fn unwritable_clear_knockout_elements_in_masks_count_over_the_art_below_them() {
    let below = rect_node(Rect::new(10.0, 10.0, 30.0, 30.0), Color::BLACK);
    let mut see_through = below.clone();
    see_through.opacity = 0.5;
    // Opacity can define the knockout shape: a clear element then knocks out nothing.
    let cases = [("opaque", &below, false), ("see-through", &see_through, false), ("opaque under a clear shape", &below, true)];
    for (what, below, by_opacity) in cases {
        for (top, over) in [(20.0, true), (30.0, false), (50.0, false)] {
            let omitted = over && !by_opacity;
            let mut hole = rect_node(Rect::new(-1e10, top, 90.0, 90.0), Color::BLACK);
            (hole.opacity, hole.knockout_shape) = (0.0, by_opacity);
            let mut knockout = Node::group(NodeId(0), vec![Arc::new(below.clone()), Arc::new(hole)]);
            knockout.knockout = vectorcraft_doc::Knockout::On;
            let (warnings, paths) = wide_mask_report(doc(100.0, 100.0), knockout);
            let noted = warnings.iter().any(|w| w.contains("art in an opacity mask is too large or too far away"));
            assert_eq!((noted, paths), (omitted, if omitted { 1 } else { 2 }), "{what} art, from {top}: {warnings:?}");
        }
    }
}

/// The fill and stroke of a clipping path share one drawing of its opacity mask, so mask art over
/// either of them counts.
#[test]
fn unwritable_art_in_the_mask_of_a_clipping_path_counts_over_its_fill_and_stroke() {
    for (top, omitted) in [(40.0, true), (64.0, true), (72.0, false)] {
        let painted = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 20.0);
        let art = rect_node(Rect::new(-1e10, top, 90.0, 90.0), Color::BLACK);
        let clip = Node::path(NodeId(0), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), painted)
            .with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(art, false))));
        let mut group = Node::group(NodeId(0), vec![Arc::new(clip), Arc::new(rect_node(Rect::new(30.0, 30.0, 50.0, 50.0), Color::WHITE))]);
        group.set_clips(true);
        let mut d = doc(100.0, 100.0);
        add(&mut d, group);
        let report = export_with_report(&d, &PdfOptions::uncompressed()).expect("export");
        let noted = report.warnings.iter().any(|w| w.contains("art in an opacity mask is too large or too far away"));
        assert_eq!(noted, omitted, "from {top}: {:?}", report.warnings);
    }
}

/// A clear object on the page is not reported missing when the art of its opacity mask can't be written.
#[test]
fn unwritable_mask_art_of_clear_objects_is_not_reported() {
    let far = rect_node(Rect::new(-1e10, 0.0, 90.0, 90.0), Color::BLACK);
    for (opacity, fill, reported) in [(1.0, 1.0, true), (0.0, 1.0, false), (1.0, 0.0, false)] {
        let mut d = doc(100.0, 100.0);
        let mut masked = rect_node(Rect::new(10.0, 10.0, 50.0, 30.0), Color::BLACK);
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(far.clone(), false)));
        masked.opacity = opacity;
        masked.appearance.fill_mut().unwrap().opacity = fill;
        add(&mut d, masked);
        let report = export_with_report(&d, &PdfOptions::uncompressed()).expect("export");
        let noted = report.warnings.iter().any(|w| w.contains("art in an opacity mask is too large or too far away"));
        assert_eq!(noted, reported, "at {opacity} with a fill at {fill}: {:?}", report.warnings);
    }
}

/// Pattern and brush art past those coordinates counts where the fill or stroke it paints shows.
#[test]
fn unwritable_pattern_and_brush_art_in_masks_counts_where_its_paint_shows() {
    let mut d = doc(100.0, 100.0);
    let art = far_gradient(1.0);
    let tile = Rect::new(0.0, 0.0, 100.0, 100.0);
    d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Far", vec![Arc::new(art.clone())]) });
    let scatter = vectorcraft_brush::BrushKind::Scatter(vectorcraft_brush::Scatter { art, ..Default::default() });
    vectorcraft_brush::store(&mut d, &[vectorcraft_brush::Brush { name: "Far".into(), kind: scatter }]);
    for (opacity, paths) in [(1.0, 1), (0.0, 2)] {
        let mut tiled = rect_node(tile, Color::BLACK);
        tiled.appearance.set_fill(Paint::Pattern { pattern: "Far".into(), xf: Affine::IDENTITY });
        tiled.appearance.fill_mut().unwrap().opacity = opacity;
        let mut stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let row = stroke.stroke_mut().unwrap();
        (row.brush, row.opacity) = (Some("Far".into()), opacity);
        let brushed = Node::path(NodeId(0), shapes::line((0.0, 50.0).into(), (100.0, 50.0).into()), stroke);
        for (what, art) in [("pattern", tiled), ("brush", brushed)] {
            let (warnings, written) = mask_report(d.clone(), art, &PdfOptions::uncompressed());
            let noted = warnings.iter().any(|w| w.contains("art in an opacity mask is too large or too far away"));
            assert_eq!((noted, written), (paths == 1, paths), "{what} at {opacity}: {warnings:?}");
        }
    }
}

/// A brushed stroke in a clear paint counts only when its brush has art of its own, which can have other
/// colors. One without art, or that the document lacks, draws with the paint.
#[test]
fn unwritable_brushed_strokes_in_masks_count_where_their_brush_or_paint_shows() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    let mut d = doc(100.0, 100.0);
    let dot = rect_node(Rect::new(0.0, 0.0, 4.0, 4.0), Color::BLACK);
    let brushes = [
        Brush { name: "Dots".into(), kind: BrushKind::Scatter(Scatter { art: dot, ..Default::default() }) },
        Brush { name: "Pen".into(), kind: BrushKind::Calligraphic(Default::default()) },
        Brush { name: "Hairs".into(), kind: BrushKind::Bristle(Default::default()) },
    ];
    vectorcraft_brush::store(&mut d, &brushes);
    let clear = far_gradient(0.0).appearance.fill_mut().unwrap().paint.clone();
    let black = Paint::solid(Color::BLACK);
    let stroked = |shape: Rect, brush: &str, paint: &Paint| {
        let mut appearance = Appearance::basic(Paint::None, paint.clone(), 1.0);
        appearance.stroke_mut().unwrap().brush = Some(brush.into());
        Node::path(NodeId(0), shapes::rectangle(shape), appearance)
    };
    let far = Rect::new(-1e10, 0.0, 90.0, 90.0);
    for (brush, paint, omitted) in [
        ("Dots", &clear, true),
        ("Pen", &clear, false),
        ("Hairs", &clear, false),
        ("Missing", &clear, false),
        ("Pen", &black, true),
        ("Hairs", &black, true),
        ("Missing", &black, true),
    ] {
        // The stroke of a far path, and that of the art of a tile that fills one.
        let mut d = d.clone();
        let tile = Rect::new(0.0, 0.0, 100.0, 100.0);
        let art = vec![Arc::new(stroked(Rect::new(20.0, 20.0, 60.0, 60.0), brush, paint))];
        d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Tile", art) });
        let mut tiled = rect_node(far, Color::BLACK);
        tiled.appearance.set_fill(Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY });
        for (what, art) in [("path", stroked(far, brush, paint)), ("tile", tiled)] {
            let (warnings, paths) = mask_report(d.clone(), art, &PdfOptions::uncompressed());
            let noted = warnings.iter().any(|w| w.contains("art in an opacity mask is too large or too far away"));
            assert_eq!((noted, paths), (omitted, if omitted { 1 } else { 2 }), "{what} with {brush} in {paint:?}: {warnings:?}");
        }
    }
}

/// A pattern fill in mask art counts where it shows art of its tile: not when that art is clear, and
/// not for the art in a part of the tile that the fill doesn't show.
#[test]
fn unwritable_pattern_fills_in_masks_count_where_their_tile_art_shows() {
    let small = Rect::new(0.0, 0.0, 100.0, 100.0);
    // Its period can't be written, so its tiles are drawn one by one.
    let huge = Rect::new(0.0, 0.0, 2e9, 2e9);
    let near = rect_node(Rect::new(0.0, 0.0, 40.0, 40.0), Color::BLACK);
    let mut clear = near.clone();
    clear.opacity = 0.0;
    let mut corner = rect_node(Rect::new(60.0, 60.0, 80.0, 80.0), Color::BLACK);
    corner.appearance = far_gradient(1.0).appearance;
    // A freeform gradient without points or stops still paints.
    let mut freeform = near.clone();
    freeform.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Freeform, vec![])))));
    let grouped = Node::group(NodeId(0), vec![Arc::new(near.clone()), Arc::new(corner.clone())]);
    let far = Rect::new(-1e10, 0.0, 90.0, 90.0);
    let square = |from: f64, to: f64| Rect::new(from, from, to, to);
    // This group reaches both ends of the tile, with the far art between them or at one of them.
    let end = rect_node(square(92.0, 98.0), Color::BLACK);
    let mut far_end = end.clone();
    far_end.appearance = far_gradient(1.0).appearance;
    let spanning = Node::group(NodeId(0), vec![Arc::new(near.clone()), Arc::new(corner.clone()), Arc::new(end)]);
    let far_ended = Node::group(NodeId(0), vec![Arc::new(near.clone()), Arc::new(far_end)]);
    // Type over the whole width of the tile. Only its first three characters have a fill, or only the
    // one between the ends of the tile.
    let far_type = |far_run: usize| {
        let far_paint = far_gradient(1.0).appearance.fill_mut().unwrap().paint.clone();
        let runs = ["HHH", "H", "HHH"].into_iter().enumerate().map(|(i, text)| {
            let fill = if i == far_run { far_paint.clone() } else { Paint::None };
            vectorcraft_doc::TextRun { text: text.into(), style: CharStyle { size: 30.0, fill, ..CharStyle::default() }, inline: None }
        });
        let mut t = TextObject::point(Point::new(0.0, 25.0), "", CharStyle::default());
        t.runs = runs.collect();
        Node::new(NodeId(0), NodeKind::Text(Box::new(t)))
    };
    // The fill of a square over the whole tile with a pattern of the far art.
    let mut inner = rect_node(small, Color::BLACK);
    inner.appearance.set_fill(Paint::Pattern { pattern: "Corner".into(), xf: Affine::IDENTITY });
    let corner_def = vectorcraft_doc::PatternDef { tile: small, ..vectorcraft_doc::PatternDef::new("Corner", vec![Arc::new(corner.clone())]) };
    for (what, tile, art, moved, filled, omitted) in [
        ("far path of a clear tile", small, vec![clear], 0.0, far, false),
        ("far path of a tile with art", small, vec![near.clone()], 0.0, far, true),
        ("far path of a tile with a freeform gradient without stops", small, vec![freeform], 0.0, far, true),
        ("part of the tile without the far art", small, vec![corner.clone()], 0.0, square(10.0, 30.0), false),
        ("part of the tile with the far art", small, vec![corner.clone()], 0.0, square(50.0, 90.0), true),
        ("part of the tile without the far art of a group", small, vec![grouped], 0.0, square(10.0, 30.0), false),
        ("edge of two tiles without the far art", small, vec![corner.clone()], 50.0, square(40.0, 60.0), false),
        ("edge of two tiles without the far art of a group", small, vec![spanning], 50.0, square(40.0, 60.0), false),
        ("edge of two tiles with the far art of a group", small, vec![far_ended], 50.0, square(40.0, 60.0), true),
        ("edge of two tiles without the far character of type", small, vec![far_type(1)], 50.0, square(40.0, 60.0), false),
        ("edge of two tiles with the far characters of type", small, vec![far_type(0)], 50.0, square(40.0, 60.0), true),
        ("edge of two tiles without the far art of a pattern in them", small, vec![inner.clone()], 50.0, square(40.0, 60.0), false),
        ("part of the tile with the far art of a pattern in it", small, vec![inner], 0.0, square(50.0, 90.0), true),
        ("moved tile with the far art", small, vec![corner.clone()], 50.0, square(10.0, 30.0), true),
        ("part of a huge tile without the far art", huge, vec![near.clone(), corner.clone()], 0.0, square(10.0, 30.0), false),
        ("part of a huge tile with the far art", huge, vec![near, corner], 0.0, square(50.0, 90.0), true),
    ] {
        let mut d = doc(100.0, 100.0);
        let art = art.into_iter().map(Arc::new).collect();
        d.patterns.push(corner_def.clone());
        d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Tile", art) });
        let mut tiled = rect_node(filled, Color::BLACK);
        tiled.appearance.set_fill(Paint::Pattern { pattern: "Tile".into(), xf: Affine::translate((moved, moved)) });
        let (warnings, paths) = wide_mask_report(d, tiled);
        let noted = warnings.iter().any(|w| w.contains("art in an opacity mask is too large or too far away"));
        assert_eq!((noted, paths), (omitted, if omitted { 1 } else { 2 }), "{what}: {warnings:?}");
    }
}

#[test]
fn missing_colorized_image_in_unclipped_mask_omits_masked_object() {
    let (warnings, paths) = image_mask_report(true, false, false, false);
    assert!(warnings.iter().any(|w| w == "an image couldn't be decoded and is missing from the picture"), "{warnings:?}");
    assert_eq!(paths, 1);
}

#[test]
fn missing_plain_image_in_unclipped_mask_omits_masked_object() {
    let (warnings, paths) = image_mask_report(false, false, false, false);
    assert!(warnings.iter().any(|w| w == "an image couldn't be decoded and is missing from the picture"), "{warnings:?}");
    assert_eq!(paths, 1);
}

#[test]
fn missing_image_in_nested_mask_omits_outer_masked_object() {
    let (warnings, paths) = image_mask_report(false, false, true, false);
    assert!(warnings.iter().any(|w| w == "an image couldn't be decoded and is missing from the picture"), "{warnings:?}");
    assert_eq!(paths, 1);
}

#[test]
fn writable_colorized_image_in_unclipped_mask_keeps_masked_object() {
    let (warnings, paths) = image_mask_report(true, true, false, false);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(paths, 2);
}

#[test]
fn unwritable_images_in_unclipped_masks_omit_masked_objects() {
    for colorized in [false, true] {
        let (warnings, paths) = image_mask_report(colorized, true, false, true);
        assert!(warnings.iter().any(|w| w == "an image couldn't be written and is missing from the picture"), "{warnings:?}");
        assert_eq!(paths, 1, "colorized: {colorized}");
    }
}

#[test]
fn empty_and_populated_file_info_preserve_key_presence() {
    let mut d = doc(100.0, 100.0);
    d.title.clear();
    let s = uncompressed(&d);
    for key in ["/Title", "/Author", "/Keywords", "<dc:title>", "<dc:creator>", "<pdf:Keywords>"] {
        assert!(!s.contains(key), "unexpected empty metadata {key}");
    }
    assert!(!s.contains("/DisplayDocTitle true"), "the default export does not request displaying its metadata title");
    d.title = "Synthetic title".into();
    d.metadata.author = " Test author ".into();
    d.metadata.keywords = vec!["test keyword".into()];
    let bytes = export(&d, &PdfOptions { display_doc_title: true, created: Some(1_700_000_000), ..PdfOptions::uncompressed() }).unwrap();
    let s = String::from_utf8_lossy(&bytes);
    for key in ["/Title", "/Author", "/Keywords", "/CreationDate", "<dc:title>", "<dc:creator>", "<pdf:Keywords>"] {
        assert!(s.contains(key), "missing populated metadata {key}");
    }
    assert!(s.contains("Synthetic title") && s.contains("Test author") && s.contains("test keyword"));
    assert!(s.contains("/ViewerPreferences<</DisplayDocTitle true>>"), "viewers should show the document title (#3646)");
}

/// The text of the `/Lang` entry of the catalog of `pdf` (a literal string), if any.
fn catalog_lang(pdf: &[u8]) -> Option<String> {
    let xref = crate::patch::Xref::read(pdf).expect("a cross-reference table");
    let root = xref.trailer_ref(pdf, b"/Root").expect("a catalog");
    let (start, end) = xref.dict(pdf, root).expect("the catalog's dictionary");
    let catalog = String::from_utf8_lossy(&pdf[start..end]).into_owned();
    let at = catalog.find("/Lang")? + "/Lang".len();
    let rest = catalog[at..].trim_start().strip_prefix('(').expect("a literal string");
    Some(rest[..rest.find(')').expect("a closed string")].to_string())
}

/// The catalog gives the document language chosen in Document Setup as its BCP 47 tag, in
/// exported and printed PDFs, and the XMP packet says it too (#3644).
#[test]
fn the_catalog_gives_the_document_language() {
    let mut d = doc(100.0, 100.0);
    for (language, tag) in [(None, "en-US"), (Some("French"), "fr"), (Some("German: Swiss"), "de-CH"), (Some("Portuguese: Brazilian"), "pt-BR")] {
        if let Some(language) = language {
            d.setup.language = language.into();
        }
        for opts in [PdfOptions::uncompressed(), PdfOptions::default()] {
            let bytes = export(&d, &opts).unwrap();
            assert_eq!(catalog_lang(&bytes).as_deref(), Some(tag), "{language:?}");
        }
        // Print to PDF writes its file with the same writer.
        let printed = print(&d, &PrintOptions { created: Some(1_700_000_000), ..Default::default() }).unwrap();
        assert_eq!(catalog_lang(&printed.bytes).as_deref(), Some(tag), "{language:?}: printed");
        let s = uncompressed(&d);
        assert!(s.contains(&format!("<dc:language><rdf:Bag><rdf:li>{tag}</rdf:li></rdf:Bag></dc:language>")), "{language:?}: {s}");
    }
    // A language without a tag (from a file) writes none rather than a guess.
    d.setup.language = "Klingon".into();
    assert_eq!(catalog_lang(&export(&d, &PdfOptions::uncompressed()).unwrap()), None);
}

/// A function or colour space built on itself is refused before the interpreter builds it (by
/// recursion, with no cap: a stack overflow), and those of real files are read.
#[test]
fn functions_and_colour_spaces_built_on_themselves_are_refused() {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
    let first = first_extra(1);
    let (me, next) = (format!("{first} 0 R"), format!("{} 0 R", first + 1));
    let shaded = PdfPage {
        resources: format!("/Shading << /S << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function {me} >> >>"),
        ..PdfPage::new(100.0, 100.0, "/S sh")
    };
    let filled = PdfPage { resources: format!("/ColorSpace << /C {me} >>"), ..PdfPage::new(100.0, 100.0, "/C cs 0 sc 0 0 50 50 re f") };
    let stitch = |on: &str| format!("<< /FunctionType 3 /Domain [0 1] /Functions [{on}] /Bounds [] /Encode [0 1] >>");
    let indexed = |on: &str| format!("[/Indexed {on} 1 <000000ffffff>]");
    let ramp = "<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >>";
    // `n` functions, each stitching the next, then a plain one.
    let chain = |n: usize| (1..=n).map(|i| stitch(&format!("{} 0 R", first + i))).chain([ramp.to_string()]).collect::<Vec<_>>();
    let calculator =
        |program: &str| format!("<< /FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1] /Length {} >>\nstream\n{program}\nendstream", program.len());
    for (what, page, objects) in [
        ("a function stitching itself", &shaded, vec![stitch(&me)]),
        ("two functions stitching each other", &shaded, vec![stitch(&next), stitch(&me)]),
        ("twenty functions, each stitching the next", &shaded, chain(20)),
        ("procedures in procedures", &shaded, vec![calculator(&format!("{}{}", "{".repeat(100), "}".repeat(100)))]),
        ("a colour space on itself", &filled, vec![indexed(&me)]),
        ("two colour spaces on each other", &filled, vec![indexed(&next), indexed(&me)]),
        // Its leading items are read by the interpreter all the same: an item that can't be read
        // (a stream of an external file) after them doesn't hide them.
        ("a function stitching itself, then an item that can't be read", &shaded, vec![stitch(&format!("{me} << /F (x) >> stream"))]),
        ("a colour space on itself, then an item that can't be read", &filled, vec![format!("[/Indexed {me} 1 <000000ffffff> << /F (x) >> stream]")]),
    ] {
        let objects: Vec<&str> = objects.iter().map(String::as_str).collect();
        let e = import(&pdf_with(std::slice::from_ref(page), &objects, None)).err().map(|e| e.to_string());
        // A damaged array is refused as damaged: what it holds can't be looked at whole.
        let refused = |e: &str| e.contains("built on one another without end") || e.contains("is damaged and can't be read");
        assert!(e.as_deref().is_some_and(refused), "{what}: {e:?}");
    }
    for (what, page, objects) in [
        ("a function stitching one", &shaded, vec![stitch(&next), ramp.to_string()]),
        ("three functions, each stitching the next", &shaded, chain(3)),
        ("a calculator function", &shaded, vec![calculator("{ dup 1 exch sub 0 }")]),
        ("an indexed colour space", &filled, vec![indexed("/DeviceRGB")]),
    ] {
        let objects: Vec<&str> = objects.iter().map(String::as_str).collect();
        let d = import(&pdf_with(std::slice::from_ref(page), &objects, None)).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(d.layers.iter().any(|l| l.children().is_some_and(|c| !c.is_empty())), "{what}: its art is read");
    }
}

/// A dictionary value the reader can't parse (a name with a broken `#` escape, a number with a
/// stray `-`) is left out of the nesting check, which goes on with the rest of the file: a file
/// whose shading has a plain function is read, and one whose function stitches itself is refused.
#[test]
fn dictionary_values_the_reader_cannot_parse_are_skipped() {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
    let me = format!("{} 0 R", first_extra(1));
    let shaded = PdfPage {
        resources: format!("/Shading << /S << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function {me} >> >>"),
        ..PdfPage::new(100.0, 100.0, "/S sh")
    };
    let ramp = "<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >>";
    let stitch = format!("<< /FunctionType 3 /Domain [0 1] /Functions [{me}] /Bounds [] /Encode [0 1] >>");
    for junk in ["<< /A /#zz >>", "<< /A 12-.5 >>"] {
        let [plain, looped] = [ramp, stitch.as_str()].map(|f| pdf_with(std::slice::from_ref(&shaded), &[f, junk], None));
        assert_eq!(info(&plain, None).map(|i| i.pages.len()).ok(), Some(1), "{junk}");
        let d = import(&plain).unwrap_or_else(|e| panic!("{junk}: {e}"));
        assert!(d.layers.iter().any(|l| l.children().is_some_and(|c| !c.is_empty())), "{junk}: its art is read");
        let e = import(&looped).err().map(|e| e.to_string());
        assert!(e.as_deref().is_some_and(|e| e.contains("built on one another without end")), "{junk}: {e:?}");
    }
}

/// Illustrator's documentation describes dither as the gradient converted to pixels with subtle
/// noise, at the Document Raster Effects resolution
/// (https://helpx.adobe.com/illustrator/desktop/paint-and-fill/create-and-edit-gradients/control-dither-in-gradients.html):
/// a dithered gradient fill is drawn as an image at that resolution, clipped to the shape; a
/// stroke (dither applies to fills only) and an undithered fill stay shadings.
#[test]
fn dithered_gradient_fills_export_as_images_and_strokes_as_shadings() {
    let grad = |dither| Paint::Gradient(Box::new(GradientPaint::new(Gradient { dither, ..Default::default() })));
    let shape = shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 60.0));
    let mut d = doc(200.0, 100.0);
    d.raster_effects_ppi = 144.0;
    add(&mut d, Node::path(NodeId(0), shape.clone(), Appearance::basic(grad(true), grad(true), 4.0)));
    let pdf = uncompressed(&d).replace(' ', "");
    assert!(pdf.contains("/Subtype/Image"), "the fill is an image");
    assert!(pdf.contains("/Width200") && pdf.contains("/Height100"), "two pixels a point at 144 ppi");
    assert!(pdf.contains("/ShadingType2"), "the stroke keeps its shading");
    let mut plain = doc(200.0, 100.0);
    add(&mut plain, Node::path(NodeId(0), shape, Appearance::basic(grad(false), Paint::None, 0.0)));
    let pdf = uncompressed(&plain).replace(' ', "");
    assert!(!pdf.contains("/Subtype/Image") && pdf.contains("/ShadingType2"));
}

/// Illustrator's documentation: perceptual gradients aren't supported in PDF exports, and are
/// rasterised when saved that way
/// (https://helpx.adobe.com/illustrator/desktop/paint-and-fill/create-and-edit-gradients/control-perceptual-interpolation-in-gradients.html).
/// A Perceptual fill and stroke are drawn as images at the raster effects resolution, clipped to
/// what they paint; a Classic gradient stays a shading, and so does a gradient along a stroke
/// (slices through stops on the perceptual curve, as the canvas draws it).
#[test]
fn perceptual_gradients_export_as_images_and_classic_ones_as_shadings() {
    let grad = |method| Paint::Gradient(Box::new(GradientPaint::new(Gradient { method, ..Default::default() })));
    let p = grad(vectorcraft_color::GradientMethod::Perceptual);
    let shape = shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 60.0));
    let mut d = doc(200.0, 100.0);
    d.raster_effects_ppi = 144.0;
    add(&mut d, Node::path(NodeId(0), shape.clone(), Appearance::basic(p.clone(), p.clone(), 4.0)));
    let pdf = uncompressed(&d).replace(' ', "");
    assert_eq!(pdf.matches("/Subtype/Image").count(), 2, "the fill and the stroke are images");
    assert!(pdf.contains("/Width200") && pdf.contains("/Height100"), "two pixels a point at 144 ppi");
    assert!(!pdf.contains("/ShadingType2"), "no shading");
    let mut along = Appearance::basic(Paint::None, p, 4.0);
    if let Some(AppearanceItem::Stroke(st)) = along.items.get_mut(1) {
        st.gradient_mode = vectorcraft_doc::StrokeGradientMode::Along;
    }
    let mut a = doc(200.0, 100.0);
    add(&mut a, Node::path(NodeId(0), shape.clone(), along));
    let pdf = uncompressed(&a).replace(' ', "");
    assert!(!pdf.contains("/Subtype/Image") && pdf.contains("/ShadingType2"), "along the stroke: slices");
    let c = grad(vectorcraft_color::GradientMethod::Classic);
    let mut plain = doc(200.0, 100.0);
    add(&mut plain, Node::path(NodeId(0), shape, Appearance::basic(c.clone(), c, 4.0)));
    let pdf = uncompressed(&plain).replace(' ', "");
    assert!(!pdf.contains("/Subtype/Image") && pdf.contains("/ShadingType2"));
}

/// A dithered Perceptual gradient: the fill and the stroke are images (Perceptual), and dither
/// adds its noise to the fill's pixels only.
#[test]
fn dithered_perceptual_gradients_export_as_images_with_noise_on_the_fill() {
    let grad = |dither| {
        Paint::Gradient(Box::new(GradientPaint::new(Gradient {
            dither,
            method: vectorcraft_color::GradientMethod::Perceptual,
            ..Default::default()
        })))
    };
    let shape = shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 60.0));
    let export_with = |dither, stroke: bool| {
        let mut d = doc(200.0, 100.0);
        let (fill, stroke) = if stroke { (Paint::None, grad(dither)) } else { (grad(dither), Paint::None) };
        add(&mut d, Node::path(NodeId(0), shape.clone(), Appearance::basic(fill, stroke, 4.0)));
        uncompressed(&d).replace(' ', "")
    };
    for stroke in [false, true] {
        let pdf = export_with(true, stroke);
        assert_eq!(pdf.matches("/Subtype/Image").count(), 1, "stroke {stroke}: an image");
        assert!(!pdf.contains("/ShadingType"), "stroke {stroke}: no shading");
    }
    assert_ne!(export_with(true, false), export_with(false, false), "the fill's pixels carry the noise");
    assert_eq!(export_with(true, true), export_with(false, true), "a stroke has no dither");
}

/// COLR glyphs in the PDF: as real text, in their font's Type 3 glyphs (the foreground layer in
/// the fill); outlined, as vector art, a sweep glyph as an image.
#[test]
fn colr_glyphs_export_as_vector_art() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, COLR_SWEEP_CHAR, colr_family, colr_font};
    for v1 in [false, true] {
        vectorcraft_text::FontDb::global().add_font(colr_font(v1).unwrap());
    }
    let page = |v1: bool, ch: char, outline_text: bool| {
        let mut d = doc(300.0, 100.0);
        let fill = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let st = CharStyle { font_family: colr_family(v1).into(), size: 24.0, fill, ..CharStyle::default() };
        add(&mut d, Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 50.0), &ch.to_string(), st)))));
        let mut o = PdfOptions::uncompressed();
        o.settings.advanced.outline_text = outline_text;
        import_with_report(&export(&d, &o).unwrap(), &ImportOptions::default()).unwrap().document
    };
    let fills = |d: &Document| -> Vec<Paint> { leaves(d).iter().map(|n| n.appearance.fill_paint()).collect() };
    let near =
        |p: &Paint, rgb: [f32; 3]| matches!(p, Paint::Solid { color, .. } if color.to_rgb().iter().zip(rgb).all(|(a, b)| (a - b).abs() < 0.02));
    for outline_text in [false, true] {
        let v0 = fills(&page(false, COLOUR_CHAR, outline_text));
        assert!(v0.iter().any(|p| near(p, [1.0, 0.0, 0.0])), "the red layer (outlined {outline_text}): {v0:?}");
        assert!(v0.iter().any(|p| near(p, [0.0, 0.0, 1.0])), "the foreground layer in the fill (outlined {outline_text}): {v0:?}");
    }
    let v1 = page(true, COLOUR_CHAR, true);
    assert!(!leaves(&v1).iter().any(|n| matches!(n.kind, NodeKind::Image(_))), "vector art");
    assert!(fills(&v1).iter().any(|p| matches!(p, Paint::Gradient(_))), "with its gradients");
    let sweep = page(true, COLR_SWEEP_CHAR, true);
    assert!(leaves(&sweep).iter().any(|n| matches!(n.kind, NodeKind::Image(_))), "a sweep glyph is an image");
}

/// The layers of a COLR glyph drawn as art are written on an artboard away from the document's
/// origin, for type that is moved, and for type that is turned and scaled too.
#[test]
fn outlined_colr_glyphs_show_on_an_artboard_away_from_the_origin() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colr_family, colr_font};
    for v1 in [false, true] {
        vectorcraft_text::FontDb::global().add_font(colr_font(v1).unwrap());
    }
    let page = |v1: bool, turned: Affine| {
        let mut d = doc(100.0, 100.0);
        d.artboards[0].rect = Rect::new(700.0, 400.0, 1000.0, 500.0);
        let fill = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let st = CharStyle { font_family: colr_family(v1).into(), size: 24.0, fill, ..CharStyle::default() };
        let mut t = TextObject::point(Point::new(710.0, 450.0), &COLOUR_CHAR.to_string(), st);
        t.xf *= turned;
        add(&mut d, Node::new(NodeId(0), NodeKind::Text(Box::new(t))));
        let mut o = PdfOptions::uncompressed();
        o.settings.advanced.outline_text = true;
        import_with_report(&export(&d, &o).unwrap(), &ImportOptions::default()).unwrap().document
    };
    let fills = |d: &Document| -> Vec<Paint> { leaves(d).iter().map(|n| n.appearance.fill_paint()).collect() };
    let near =
        |p: &Paint, rgb: [f32; 3]| matches!(p, Paint::Solid { color, .. } if color.to_rgb().iter().zip(rgb).all(|(a, b)| (a - b).abs() < 0.02));
    for turned in [Affine::IDENTITY, Affine::rotate(std::f64::consts::FRAC_PI_2) * Affine::scale(1.5)] {
        let v0 = fills(&page(false, turned));
        assert!(v0.iter().any(|p| near(p, [1.0, 0.0, 0.0])), "the red layer ({turned:?}): {v0:?}");
        assert!(v0.iter().any(|p| near(p, [0.0, 0.0, 1.0])), "the foreground layer in the fill ({turned:?}): {v0:?}");
        let v1 = fills(&page(true, turned));
        assert!(v1.iter().any(|p| matches!(p, Paint::Gradient(_))), "the clipped layers with their gradients ({turned:?}): {v1:?}");
    }
}

/// Registers the reader of SVG glyphs that these tests share, since the first one a process
/// registers stays. It stands in for the SVG importer: a document that holds an index gives the
/// square of [`cmykblend::glyph_fill`], and any other gives a square one em wide that multiplies,
/// in a group at 50%.
pub(crate) fn read_svg_glyphs() {
    use kurbo::Shape as _;
    vectorcraft_text::set_svg_glyph_reader(|document, _, upem, _, _| {
        if let Some(square) = cmykblend::glyph_fill(document) {
            return Some((square, false));
        }
        let path = PathData::from_bezpath(&Rect::new(0.0, -upem, upem, 0.0).to_path(0.1));
        let mut square = Node::path(NodeId(u64::MAX), path, Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0));
        square.blend = BlendMode::Multiply;
        let mut group = Node::group(NodeId(u64::MAX), vec![Arc::new(square)]);
        group.opacity = 0.5;
        Some((group, false))
    });
}

/// The mask that carries the opacity of a color glyph's group is filled when the type is scaled
/// down so far that the page, in the type's own space, is beyond the coordinates a file holds. An
/// empty mask hides the group.
#[test]
fn a_color_glyphs_opacity_mask_is_filled_in_type_scaled_down_very_far() {
    use vectorcraft_text::test_fonts::{SVG_CHAR, source_sans_gid, svg_font};
    const FAMILY: &str = "Svgtest Opacity";
    read_svg_glyphs();
    let g = source_sans_gid(SVG_CHAR).unwrap();
    vectorcraft_text::FontDb::global().add_font(svg_font(FAMILY, &[(g, g, "<svg/>")]).unwrap());
    // At the last size the square ends half a unit below the largest coordinate a file holds, so
    // the mask has no room for its whole margin of one unit.
    for size in [24.0, 24e7, 999_999_999.5] {
        let scale = 24.0 / size;
        let mut d = doc(100.0, 100.0);
        d.artboards[0].rect = Rect::new(700.0, 400.0, 1000.0, 500.0);
        // 24 pt on the page at every size.
        let st = CharStyle { font_family: FAMILY.into(), size, ..CharStyle::default() };
        let mut t = TextObject::point(Point::new(710.0, 450.0), &SVG_CHAR.to_string(), st);
        t.xf *= Affine::scale(scale);
        add(&mut d, Node::new(NodeId(0), NodeKind::Text(Box::new(t))));
        let mut o = PdfOptions::uncompressed();
        o.settings.advanced.outline_text = true;
        let pdf = String::from_utf8_lossy(&export(&d, &o).unwrap()).replace(' ', "");
        assert!(pdf.contains("/S/Alpha") && pdf.contains("/BM/Multiply"), "the group, through a mask (size {size}): {pdf}");
        // Nothing else on the page is white.
        assert!(pdf.contains("111rg"), "the mask's fill (size {size}): {pdf}");
    }
}
