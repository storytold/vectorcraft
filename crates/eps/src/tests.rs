//! EPS output read back: the DSC header and bounding box, the page's operators, gradients at both
//! levels, images, colours, the preview header and TIFF, and the data the file carries.

use std::sync::Arc;

use craft_geom::{Affine, PathData, Point, Rect, SubPath, Vec2, shapes};
use vectorcraft_color::{
    Color, ContourGradient, Freeform, FreeformPoint, Gradient, GradientKind, GradientMethod, GradientPaint, GradientStop, Paint, Swatch,
};
use vectorcraft_doc::{Appearance, AppearanceItem, Dash, Document, ImageBlob, ImageObject, LineCap, LineJoin, Node, NodeKind};
use vectorcraft_testkit::postscript::checked_page;

use crate::*;

mod long_ink_names;
mod nested_patterns;
mod overprint_tiles;
mod reads_back;
mod scaled_patterns;
mod symbol_limit;

/// A 200 × 200 pt document whose first layer holds what `nodes` makes.
fn doc_with(nodes: impl FnOnce(&mut Document) -> Vec<Node>) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let nodes = nodes(&mut d);
    let layer = d.layers[0].id;
    for n in nodes {
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    d
}

fn path(d: &mut Document, p: PathData, fill: Paint, stroke: Paint, width: f64) -> Node {
    Node::path(d.alloc_id(), p, Appearance::basic(fill, stroke, width))
}

fn red_rect(d: &mut Document) -> Node {
    path(d, shapes::rectangle(Rect::new(50.0, 60.0, 150.0, 100.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0)
}

/// The first artboard as the region, its bottom-left corner the origin; no preview.
fn opts(d: &Document) -> EpsOptions {
    let r = d.artboards[0].rect;
    EpsOptions { region: r, origin: Point::new(r.x0, r.y1), preview: Preview::None, ..EpsOptions::default() }
}

fn text(out: &EpsOutput) -> String {
    String::from_utf8(sections(&out.bytes).unwrap().0.to_vec()).unwrap()
}

#[test]
fn editable_eps_marker_requires_adjacent_complete_lines() {
    for newline in ["\n", "\r\n"] {
        let eps = |body: &str| format!("%!PS-Adobe-3.0 EPSF-3.0{newline}{body}{newline}"); // brand-ok: DSC EPS header
        let markers = format!("%AI9_PrintingDataEnd{newline}%AI9_PrivateDataBegin");
        assert!(has_editable_eps_data(eps(&markers).as_bytes()));
        for body in [
            format!("prefix{markers}"),
            format!("{markers}suffix"),
            format!("%AI9_PrintingDataEnd{newline}other{newline}%AI9_PrivateDataBegin"),
            "%AI9_PrivateDataBegin".into(),
        ] {
            assert!(!has_editable_eps_data(eps(&body).as_bytes()), "{body:?}");
        }
    }
    assert!(!has_editable_eps_data(b"not an EPS"));
}

#[test]
fn editable_eps_keeps_live_area_type_without_a_native_attachment() {
    let board = Rect::new(0.0, 0.0, 200.0, 200.0);
    editable_area_roundtrip(board, board, Point::new(0.0, 200.0));
}

/// The editing copy of an EPS keeps an inside stroke on a path and on type.
#[test]
fn editable_eps_keeps_inside_strokes_on_a_path_and_type() {
    use vectorcraft_doc::{CharStyle, StrokeAlign, TextObject};

    let mut doc = doc_with(|d| {
        let mut rect = path(d, shapes::rectangle(Rect::new(25.0, 25.0, 125.0, 75.0)), Paint::None, Paint::solid(Color::BLACK), 3.0);
        rect.appearance.stroke_mut().unwrap().align = StrokeAlign::Inside;
        let style = CharStyle {
            size: 24.0,
            stroke: Paint::solid(Color::rgb(0.25, 0.5, 0.75)),
            stroke_width: 1.5,
            stroke_align: StrokeAlign::Inside,
            ..CharStyle::default()
        };
        let text = TextObject::point(Point::new(25.0, 125.0), "Editable", style);
        vec![rect, Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)))]
    });
    Arc::make_mut(&mut doc.layers[0]).name = Some("Inside strokes".into());

    let options = opts(&doc);
    let (editing, write_warnings) = eps_editing_data(&doc, &AiEditingOptions::default(), options.region).unwrap();
    let editable = export(&doc, &EpsOptions { editing: Some(editing), ..options }, None, None).unwrap();
    assert!(native(&editable.bytes).is_none());
    let read = import_trusting(&editable.bytes, true, true).unwrap();
    let layer = read.document.layers.iter().find(|l| l.name.as_deref() == Some("Inside strokes")).expect("the layer from the editing copy");
    let [rect, text] = layer.children().unwrap().as_slice() else {
        panic!("expected two editable objects; EPS write warnings: {write_warnings:?}; read warnings: {:?}", read.warnings);
    };
    assert!(matches!(rect.kind, NodeKind::Path { .. }));
    let NodeKind::Text(t) = &text.kind else { panic!("expected editable text") };
    assert_eq!(t.plain_text(), "Editable");
    for node in [rect, text] {
        assert_eq!(node.appearance.stroke().unwrap().align, StrokeAlign::Inside);
    }
}

#[test]
fn editable_eps_aligns_a_fractional_print_page_with_large_canvas_art() {
    let board = Rect::new(-25.25, -15.75, 17_000.0, 220.0);
    let page = Rect::new(-2.25, 5.5, 198.125, 155.75);
    editable_area_roundtrip(board, page, Point::new(-40.25, 190.75));
}

#[test]
fn editable_eps_matches_visible_or_print_only_pages_by_their_writer() {
    let mut doc = doc_with(|d| vec![red_rect(d)]);
    for (parent, name, bounds) in [
        (None, "Nonprinting layer", Rect::new(10.0, 110.0, 90.0, 190.0)),
        (Some(doc.layers[0].id), "Nonprinting sublayer", Rect::new(110.0, 110.0, 190.0, 190.0)),
    ] {
        let mut layer = Node::layer(doc.alloc_id(), name, vectorcraft_doc::LayerColor::Preset(0));
        let NodeKind::Layer { printable, .. } = &mut layer.kind else { panic!("the {name} fixture must be a layer") };
        *printable = false;
        let layer = doc.insert(parent, usize::MAX, layer).unwrap();
        let art = path(&mut doc, shapes::rectangle(bounds), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
        doc.insert(Some(layer), usize::MAX, art).unwrap();
    }
    let layer = |doc: &Document, name: &str| {
        let mut found = None;
        doc.walk(|node| {
            if node.name.as_deref() == Some(name) {
                found = Some((node.id, node.visible, node.children().map_or(0, Vec::len)));
            }
        });
        found.unwrap()
    };
    let options = opts(&doc);
    let (editing, _) = eps_editing_data(&doc, &AiEditingOptions::default(), options.region).unwrap();

    let visible = export(&doc, &EpsOptions { editing: Some(editing), ..options }, None, None).unwrap();
    assert!(native(&visible.bytes).is_none());
    let page = import_with(&visible.bytes, false).unwrap();
    let mut drawn_paths = 0;
    page.document.walk(|node| drawn_paths += usize::from(matches!(node.kind, NodeKind::Path { clipping: false, .. })));
    assert_eq!(drawn_paths, 3);
    let read = import_with(&visible.bytes, true).unwrap();
    for name in ["Nonprinting layer", "Nonprinting sublayer"] {
        let (id, shown, children) = layer(&read.document, name);
        assert!(shown && children == 1, "{name}: {:?}", read.warnings);
        assert!(matches!(read.document.node(id).unwrap().kind, NodeKind::Layer { printable: false, .. }));
    }

    let mut printed = doc.clone();
    for name in ["Nonprinting layer", "Nonprinting sublayer"] {
        let (id, _, _) = layer(&printed, name);
        printed.node_mut(id).unwrap().visible = false;
    }
    let options = opts(&doc);
    let (editing, _) = eps_editing_data(&doc, &AiEditingOptions::default(), options.region).unwrap();
    let printed = export(&printed, &EpsOptions { editing: Some(editing), ..options }, None, None).unwrap();
    let third_party = text(&printed).replacen(concat!("%%Creator: VectorCraft ", env!("CARGO_PKG_VERSION")), "%%Creator: Print-to-file fixture", 1);
    let read = import_with(third_party.as_bytes(), true).unwrap();
    for name in ["Nonprinting layer", "Nonprinting sublayer"] {
        let (id, shown, children) = layer(&read.document, name);
        assert!(shown && children == 1, "{name}: {:?}", read.warnings);
        assert!(matches!(read.document.node(id).unwrap().kind, NodeKind::Layer { printable: false, .. }));
    }
}

/// The page art of an EPS whose editing data has one more object goes on the layers its page draws: on one
/// that doesn't print too in our own editable EPS, and not in another app's, where it comes in empty.
#[test]
fn page_art_goes_on_nonprinting_layers_only_where_the_page_draws_them() {
    let blue = |doc: &mut Document, layer, bounds| {
        let art = path(doc, shapes::rectangle(bounds), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
        doc.insert(Some(layer), usize::MAX, art).unwrap();
    };
    let mut doc = doc_with(|d| vec![red_rect(d)]);
    let mut notes = Node::layer(doc.alloc_id(), "Notes", vectorcraft_doc::LayerColor::Preset(0));
    let NodeKind::Layer { printable, .. } = &mut notes.kind else { panic!("the notes must be a layer") };
    *printable = false;
    let notes = doc.insert(None, usize::MAX, notes).unwrap();
    blue(&mut doc, notes, Rect::new(10.0, 110.0, 90.0, 190.0));
    let mut edited = doc.clone();
    let art = edited.layers[0].id;
    blue(&mut edited, art, Rect::new(110.0, 110.0, 190.0, 190.0));
    let mut printed = doc.clone();
    printed.node_mut(notes).unwrap().visible = false;

    let creator = concat!("%%Creator: VectorCraft ", env!("CARGO_PKG_VERSION"));
    for (page, writer, on_notes) in [(&doc, creator, 1), (&printed, "%%Creator: Print-to-file fixture", 0)] {
        let options = opts(page);
        let (editing, _) = eps_editing_data(&edited, &AiEditingOptions::default(), options.region).unwrap();
        let file = export(page, &EpsOptions { editing: Some(editing), ..options }, None, None).unwrap();
        let read = import_with(text(&file).replacen(creator, writer, 1).as_bytes(), true).unwrap();
        assert!(read.warnings.iter().any(|w| w.starts_with("the file's layers weren't read")), "{writer}: {:?}", read.warnings);
        let layers: Vec<_> = read.document.layers.iter().map(|l| (l.name.as_deref().unwrap(), l.children().unwrap().len())).collect();
        assert_eq!(layers, [("Layer 1", 1), ("Notes", on_notes)], "{writer}: {:?}", read.warnings);
        assert_eq!(read.warnings.iter().any(|w| w.ends_with("the layers its page doesn't draw come in empty")), on_notes == 0, "{writer}");
    }
}

#[test]
fn editable_eps_keeps_template_art_out_of_its_visible_page_comparison() {
    let mut doc = doc_with(|d| vec![red_rect(d)]);
    let mut template = Node::layer(doc.alloc_id(), "Synthetic template", vectorcraft_doc::LayerColor::Preset(0));
    let NodeKind::Layer { printable, template: is_template, .. } = &mut template.kind else {
        panic!("the template fixture must be a layer");
    };
    *printable = false;
    *is_template = true;
    let template = doc.insert(None, usize::MAX, template).unwrap();
    let blue = path(&mut doc, shapes::rectangle(Rect::new(100.0, 0.0, 200.0, 200.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
    doc.insert(Some(template), usize::MAX, blue).unwrap();

    let options = opts(&doc);
    let (editing, _) = eps_editing_data(&doc, &AiEditingOptions::default(), options.region).unwrap();
    let eps = export(&doc, &EpsOptions { editing: Some(editing), ..options }, None, None).unwrap();
    let page = import_with(&eps.bytes, false).unwrap();
    let mut paths = 0;
    page.document.walk(|node| paths += usize::from(matches!(node.kind, NodeKind::Path { clipping: false, .. })));
    assert_eq!(paths, 1, "only ordinary art is painted by the EPS page");

    let read = import_with(&eps.bytes, true).unwrap();
    let template = read.document.layers.iter().find(|n| n.name.as_deref() == Some("Synthetic template")).unwrap();
    assert!(matches!(template.kind, NodeKind::Layer { template: true, printable: false, .. }));
    assert!(template.visible && template.children().is_some_and(|children| children.len() == 1), "{:?}", read.warnings);
}

#[test]
fn editable_eps_keeps_the_print_and_dim_images_settings_of_template_layers() {
    let settings = [(false, None), (true, None), (true, Some(30)), (false, Some(80))];
    let mut doc = doc_with(|d| vec![red_rect(d)]);
    for (i, (print, dim)) in settings.into_iter().enumerate() {
        let mut layer = Node::layer(doc.alloc_id(), &format!("Template {i}"), vectorcraft_doc::LayerColor::Preset(0));
        let NodeKind::Layer { template, printable, dim_images, .. } = &mut layer.kind else { panic!("the fixture must be a layer") };
        (*template, *printable, *dim_images) = (true, print, dim);
        let layer = doc.insert(None, usize::MAX, layer).unwrap();
        let blue = path(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 50.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
        doc.insert(Some(layer), usize::MAX, blue).unwrap();
    }
    let options = opts(&doc);
    let (editing, _) = eps_editing_data(&doc, &AiEditingOptions::default(), options.region).unwrap();
    let eps = export(&doc, &EpsOptions { editing: Some(editing), ..options }, None, None).unwrap();
    let read = import_with(&eps.bytes, true).unwrap();
    for (i, (print, dim)) in settings.into_iter().enumerate() {
        let layer = read.document.layers.iter().find(|n| n.name.as_deref() == Some(&*format!("Template {i}"))).unwrap();
        let NodeKind::Layer { template, printable, dim_images, children, .. } = &layer.kind else { panic!("Template {i} must be a layer") };
        assert_eq!((*template, *printable, *dim_images, children.len()), (true, print, dim, 1), "Template {i}: {:?}", read.warnings);
    }
}

#[test]
fn editable_eps_keeps_covered_text_on_a_non_printing_layer() {
    use vectorcraft_doc::{CharStyle, TextObject};

    let mut doc = doc_with(|d| vec![red_rect(d)]);
    let mut layer = Node::layer(doc.alloc_id(), "Notes", vectorcraft_doc::LayerColor::Preset(0));
    let NodeKind::Layer { printable, .. } = &mut layer.kind else { panic!("the fixture must be a layer") };
    *printable = false;
    // Below the layer of the rectangle that covers it.
    let layer = doc.insert(None, 0, layer).unwrap();
    let note = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(70.0, 85.0), "Note", CharStyle::default()))));
    let id = doc.insert(Some(layer), 0, note).unwrap();
    let covered = doc.node(id).unwrap().visual_bounds().unwrap();
    assert!(Rect::new(50.0, 60.0, 150.0, 100.0).contains_rect(covered), "the rectangle covers the text: {covered:?}");

    let options = opts(&doc);
    let (editing, _) = eps_editing_data(&doc, &AiEditingOptions::default(), options.region).unwrap();
    let eps = export(&doc, &EpsOptions { editing: Some(editing), ..options }, None, None).unwrap();
    let read = import_with(&eps.bytes, true).unwrap();
    let layer = read.document.layers.iter().find(|n| n.name.as_deref() == Some("Notes")).unwrap();
    let [text] = layer.children().unwrap().as_slice() else { panic!("the text is gone: {:?}", read.warnings) };
    let NodeKind::Text(text) = &text.kind else { panic!("the text is not editable: {:?}", read.warnings) };
    assert_eq!(text.plain_text(), "Note");
}

/// Editing data written before its template layers had the template flag has them as dimmed layers
/// that don't print, which the page doesn't draw. With the mark, such a layer is an ordinary one,
/// which the page draws.
#[test]
fn editable_eps_without_the_template_mark_keeps_its_dimmed_non_printing_layer() {
    let mut doc = doc_with(|d| vec![red_rect(d)]);
    let mut dimmed = Node::layer(doc.alloc_id(), "Dimmed", vectorcraft_doc::LayerColor::Preset(0));
    let NodeKind::Layer { printable, dim_images, .. } = &mut dimmed.kind else { panic!("the fixture must be a layer") };
    *printable = false;
    *dim_images = Some(50);
    let dimmed = doc.insert(None, usize::MAX, dimmed).unwrap();
    let area = Rect::new(100.0, 0.0, 200.0, 200.0);
    let blue = path(&mut doc, shapes::rectangle(area), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
    doc.insert(Some(dimmed), usize::MAX, blue).unwrap();
    let mut as_template = doc.clone();
    let NodeKind::Layer { template, .. } = &mut as_template.node_mut(dimmed).unwrap().kind else { panic!("the fixture must be a layer") };
    *template = true;

    let mark = format!("%{}\r\n", crate::ai_editing::TEMPLATE_LAYERS_FLAGGED);
    for (page, marked) in [(&as_template, false), (&doc, true)] {
        let options = opts(&doc);
        let (mut editing, _) = eps_editing_data(&doc, &AiEditingOptions::default(), options.region).unwrap();
        assert!(editing.0.contains(&mark));
        if !marked {
            editing.0 = editing.0.replacen(&mark, "", 1);
        }
        let eps = export(page, &EpsOptions { editing: Some(editing), ..options }, None, None).unwrap();
        let read = import_with(&eps.bytes, true).unwrap();
        let layer = read.document.layers.iter().find(|n| n.name.as_deref() == Some("Dimmed")).unwrap();
        assert!(matches!(layer.kind, NodeKind::Layer { template: false, printable: false, dim_images: Some(50), .. }), "marked: {marked}");
        let [art] = layer.children().unwrap().as_slice() else { panic!("marked: {marked}: {:?}", read.warnings) };
        assert!(matches!(art.kind, NodeKind::Path { .. }), "marked: {marked}: {:?}", read.warnings);
        let bounds = art.visual_bounds().unwrap();
        assert!((bounds.width() - area.width()).abs() < 0.01 && (bounds.height() - area.height()).abs() < 0.01, "marked: {marked}: {bounds:?}");
    }
}

fn editable_area_roundtrip(board: Rect, page: Rect, origin: Point) {
    use craft_geom::SubPath;
    use vectorcraft_doc::{CharStyle, TextKind, TextObject};

    let points = [Point::new(40.0, 40.0), Point::new(165.0, 40.0), Point::new(148.0, 98.0), Point::new(25.0, 98.0)];
    let mut d = doc_with(|d| {
        let mut text = TextObject::point(Point::ZERO, "Editable area", CharStyle::default());
        text.kind = TextKind::Area { frame: PathData::single(SubPath::polyline(&points, true)) };
        // New area type measures its lines so in a frame of another shape than a rectangle, as the file does.
        text.cap_height_lines = true;
        vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)))]
    });
    d.artboards[0].rect = board;
    Arc::make_mut(&mut d.layers[0]).name = Some("Type layer".into());
    d.swatches = vec![Swatch { name: "Test ink".into(), paint: Paint::solid(Color::rgb(0.25, 0.5, 0.75)), global: true, spot: false }].into();

    let options = EpsOptions { region: page, origin, ..opts(&d) };
    let ordinary = export(&d, &options, None, None).unwrap();
    let (editing, write_warnings) = eps_editing_data(&d, &AiEditingOptions::default(), options.region).unwrap();
    let editable = export(&d, &EpsOptions { editing: Some(editing), ..options }, None, None).unwrap();
    assert!(native(&editable.bytes).is_none());

    let read = import_trusting(&editable.bytes, true, true).unwrap();
    let imported = read.document;
    let layer = imported.layers.iter().find(|l| l.name.as_deref() == Some("Type layer")).expect("recovers the named layer from the editing copy");
    let children = layer.children().expect("the imported layer holds artwork");
    let [node] = children.as_slice() else {
        panic!("expected one live text object in the named layer; EPS write warnings: {write_warnings:?}; read warnings: {:?}", read.warnings);
    };
    let NodeKind::Text(value) = &node.kind else { panic!("expected editable text") };
    let TextKind::Area { frame } = &value.kind else { panic!("expected a live Area Type frame") };
    assert_eq!(value.plain_text(), "Editable area");
    let [path] = frame.subpaths.as_slice() else { panic!("expected one frame contour") };
    assert!(path.closed);
    assert_eq!(path.anchors.len(), points.len());
    // The reader can move the document origin. Match every corner relative to its bounds.
    let relative_corners = |mut points: Vec<Point>| {
        let x = points.iter().map(|p| p.x).reduce(f64::min).unwrap();
        let y = points.iter().map(|p| p.y).reduce(f64::min).unwrap();
        let mut relative: Vec<_> = points.drain(..).map(|p| p - Point::new(x, y)).collect();
        relative.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
        relative
    };
    let actual = relative_corners(path.anchors.iter().map(|anchor| anchor.p).collect());
    let expected = relative_corners(points.to_vec());
    for (actual, expected) in actual.into_iter().zip(expected) {
        assert!((actual - expected).hypot() < 0.001);
    }
    assert!(imported.swatches.iter().any(|swatch| swatch.name == "Test ink"));

    let output = text(&editable);
    let (drawing, _) = output.split_once("%AI9_PrintingDataEnd\n").expect("editable EPS keeps a separate printing program");
    let metadata = format!("%%AI8_CreatorVersion: {CREATOR_VERSION}\n%AI9_PrintingDataBegin\n");
    assert_eq!(drawing.replace(&metadata, ""), text(&ordinary), "editability leaves the printing program unchanged");
}

fn page_of(d: &Document, o: &EpsOptions) -> String {
    checked_page(&text(&export(d, o, None, None).unwrap()))
}

/// The value of DSC comment `key` (`%%Key:`).
fn dsc(ps: &str, key: &str) -> Option<String> {
    let prefix = format!("%%{key}:");
    ps.lines().find_map(|l| l.strip_prefix(&prefix)).map(|v| v.trim().to_string())
}

#[test]
fn the_header_follows_dsc_and_the_file_ends_with_eof() {
    let d = doc_with(|d| vec![red_rect(d)]);
    let out = export(&d, &EpsOptions { title: "Poster (draft)".into(), created: Some(0), ..opts(&d) }, None, None).unwrap();
    let ps = text(&out);
    assert!(ps.starts_with("%!PS-Adobe-3.0 EPSF-3.0\n"), "{ps}");
    assert!(dsc(&ps, "Creator").unwrap().starts_with("VectorCraft"));
    assert_eq!(dsc(&ps, "Title").as_deref(), Some("(Poster \\(draft\\))"));
    assert_eq!(dsc(&ps, "CreationDate").as_deref(), Some("(1970-01-01 00:00:00 UTC)"));
    assert_eq!(dsc(&ps, "LanguageLevel").as_deref(), Some("3"));
    assert_eq!(dsc(&ps, "DocumentData").as_deref(), Some("Clean7Bit"));
    assert_eq!(dsc(&ps, "Pages").as_deref(), Some("1"));
    let order = ["%%EndComments", "%%BeginProlog", "%%EndProlog", "%%BeginSetup", "%%EndSetup", "%%Page: 1 1", "showpage", "%%Trailer", "%%EOF"];
    let at: Vec<usize> = order.iter().map(|m| ps.find(m).unwrap_or_else(|| panic!("{m}"))).collect();
    assert!(at.windows(2).all(|w| w[0] < w[1]), "sections in order");
    assert!(ps.ends_with("%%EOF\n"));
    assert!(ps.is_ascii() && ps.lines().all(|l| l.len() <= 255), "7-bit lines DSC readers take");
    let page = checked_page(&ps);
    assert!(page.contains("1 0 0 rg\n50 60 m\n150 60 l\n150 100 l\n50 100 l\n50 60 l\nh\nf\n"), "red, in document space: {page}");
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn the_bounding_box_is_y_up_from_the_origin() {
    let d = doc_with(|d| vec![red_rect(d)]);
    // The art's bounds on a 200 pt artboard: 60..100 down from the top is 100..140 up from the bottom.
    let art = Rect::new(50.0, 60.0, 150.5, 100.0);
    let out = export(&d, &EpsOptions { region: art, ..opts(&d) }, None, None).unwrap();
    let ps = text(&out);
    assert_eq!(dsc(&ps, "BoundingBox").as_deref(), Some("50 100 151 140"));
    assert_eq!(dsc(&ps, "HiResBoundingBox").as_deref(), Some("50 100 150.5 140"));
    // The page maps document space onto it: y flipped about the artboard's bottom edge.
    assert!(ps.contains("[1 0 0 -1 0 200] cm"), "{ps}");
    assert_eq!(bounding_box(art, Point::new(0.0, 200.0)), [50, 100, 151, 140]);
    assert_eq!(preview_rect(art, Point::new(0.0, 200.0)), Rect::new(50.0, 60.0, 151.0, 100.0));
    // An artboard of its own: the origin at its bottom-left corner.
    let ab = Rect::new(300.0, -50.0, 400.0, 50.0);
    assert_eq!(bounding_box(ab, Point::new(300.0, 50.0)), [0, 0, 100, 100]);
    // Objects off the region are left out.
    let off = page_of(&d, &EpsOptions { region: ab, origin: Point::new(300.0, 50.0), ..opts(&d) });
    assert!(off.contains("[1 0 0 -1 -300 50] cm") && !off.contains(" rg\n"), "nothing drawn: {off}");
}

/// A region off the box that a file is placed by holds the art that baking moved onto it.
#[test]
fn a_region_off_the_box_of_a_placed_file_holds_its_baked_art() {
    use vectorcraft_doc::PlacedDocument;
    use vectorcraft_doc::placed_document::{SourceArt, prime};

    let mut file = Document::new(200.0, 200.0);
    let art = red_rect(&mut file);
    let p = PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("red.vectorcraft"),
        key: "eps-baked-off-the-box".into(),
        bounding: true,
        page_box: Default::default(),
        width: 200.0,
        height: 200.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let blob = ImageBlob::new("application/json", vec![48]);
    prime(&p, blob.bytes.clone(), (file, art, Rect::new(0.0, 0.0, 200.0, 200.0)));
    let mut d = doc_with(|d| vec![Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(p.clone())))]);
    d.images.insert(p.key.clone(), blob);
    let mut d = d.with_placed_art().into_owned();
    let mut baked = d.placed_file_art(&p.key).unwrap();
    baked.transform(Affine::translate((200.0, 0.0)), false);
    d.bake_placed_art(&p.key, baked);
    let o = EpsOptions { region: Rect::new(240.0, 50.0, 360.0, 110.0), ..opts(&d) };
    let draws = || crate::scene::Scene::new(&d, &o).run().body.contains("1 0 0 rg");
    assert!(draws());
    let _source = SourceArt::show();
    assert!(!draws(), "the file has its art in its box");
}

fn gradient_doc(kind: GradientKind) -> Document {
    let stops = vec![
        GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)),
        GradientStop::new(0.4, Color::rgb(1.0, 1.0, 0.0)),
        GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0)),
    ];
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(kind, stops))));
    doc_with(|d| vec![path(d, shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 120.0)), paint, Paint::None, 0.0)])
}

#[test]
fn gradients_are_smooth_shadings_at_level_3_and_stepped_fills_at_level_2() {
    let linear = gradient_doc(GradientKind::Linear);
    let page = page_of(&linear, &opts(&linear));
    assert!(page.contains("/ShadingType 2 /ColorSpace /DeviceRGB"), "{page}");
    assert!(page.contains("/FunctionType 3") && page.contains("/Bounds [0.4 ]") && page.contains("/Encode [0 1 0 1 ]"), "{page}");
    assert!(page.contains("/C0 [1 0 0] /C1 [1 1 0]") && page.contains("/C0 [1 1 0] /C1 [0 0 1]"), "{page}");
    let clip = page.find("W\n").unwrap();
    assert!(page[clip..].contains("shfill"), "clipped to the shape: {page}");
    let radial = gradient_doc(GradientKind::Radial);
    assert!(page_of(&radial, &opts(&radial)).contains("/ShadingType 3"));

    for (d, o) in [
        (&linear, EpsOptions { level: Level::Two, ..opts(&linear) }),
        (&radial, EpsOptions { level: Level::Two, ..opts(&radial) }),
        (&linear, EpsOptions { compatible_gradients: true, ..opts(&linear) }),
    ] {
        let page = page_of(d, &o);
        assert!(!page.contains("shfill") && !page.contains("ShadingType"), "{page}");
        let bands = page.matches("rectfill").count() + page.matches("arc fill").count();
        assert!(bands > 100, "a band per colour step: {bands}");
        assert!(
            page.contains("0 0 1 rg")
                && page.contains(
                    " 0 rg
"
                ),
            "from red through yellow to blue"
        );
    }
    assert!(page_of(&radial, &EpsOptions { level: Level::Two, ..opts(&radial) }).contains("0 360 newpath arc fill"));
    let ps = text(&export(&linear, &EpsOptions { level: Level::Two, ..opts(&linear) }, None, None).unwrap());
    assert_eq!(dsc(&ps, "LanguageLevel").as_deref(), Some("2"));
}

#[test]
fn smooth_axial_shading_encodes_both_hard_padding_colors() {
    let stops = vec![
        GradientStop::new(0.0, Color::rgb(1.0, 1.0, 0.0)),
        GradientStop::new(0.0, Color::BLACK),
        GradientStop::new(1.0, Color::BLACK),
        GradientStop::new(1.0, Color::rgb(0.0, 1.0, 0.0)),
    ];
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    g.geom = Some(vectorcraft_color::GradientGeom { start: Point::new(60.0, 50.0), end: Point::new(140.0, 50.0), aspect: 1.0, focal: None });
    let d = doc_with(|d| {
        let area = shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 120.0));
        vec![path(d, area, Paint::Gradient(Box::new(g)), Paint::None, 0.0)]
    });
    let page = page_of(&d, &opts(&d));
    assert!(page.contains("/C0 [1 1 0] /C1 [1 1 0]"), "left padding: {page}");
    assert!(page.contains("/C0 [0 1 0] /C1 [0 1 0]"), "right padding: {page}");
}

/// PostScript has no conic shading: a conic is solid wedges about its center at both levels, each
/// running on to the seam, and read back from the PostScript it looks as the canvas paints it.
#[test]
fn conic_gradients_are_solid_wedges_at_both_levels() {
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    for aspect in [1.0, -0.5] {
        let mut g = GradientPaint::new(Gradient::new(GradientKind::Conic, stops.clone()));
        g.geom = Some(vectorcraft_color::GradientGeom { start: Point::new(100.0, 70.0), end: Point::new(150.0, 70.0), aspect, focal: None });
        let paint = Paint::Gradient(Box::new(g));
        let d = doc_with(|d| vec![path(d, shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 120.0)), paint, Paint::None, 0.0)]);
        for o in [opts(&d), EpsOptions { level: Level::Two, ..opts(&d) }] {
            let out = export(&d, &o, None, None).unwrap();
            assert!(out.warnings.iter().any(|w| w.contains("conic gradients are written as solid wedges")), "{:?}", out.warnings);
            let page = page_of(&d, &o);
            assert!(!page.contains("shfill"), "no shading stands in");
            assert_eq!(page.matches("closepath fill").count(), 360, "a wedge a degree");
        }
        let out = export(&d, &opts(&d), None, None).unwrap();
        let back = import_with(&out.bytes, false).unwrap().document;
        vectorcraft_testkit::raster::assert_similar(
            &vectorcraft_testkit::raster::render_artboard(&d),
            &vectorcraft_testkit::raster::render_artboard(&back),
            8.0,
            0.01,
        );
    }
}

/// PostScript has no diamond shading: a diamond is four axial shadings at Level 3 (stepped fills at
/// Level 2), each clipped to a quadrant of its frame, and read back from the PostScript it looks
/// as the canvas paints it, with no hairline between the quadrants.
#[test]
fn diamond_gradients_are_four_linear_gradients_clipped_to_quadrants() {
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Diamond, stops));
    g.geom = Some(vectorcraft_color::GradientGeom { start: Point::new(100.0, 70.0), end: Point::new(140.0, 40.0), aspect: 0.6, focal: None });
    let paint = Paint::Gradient(Box::new(g));
    let d = doc_with(|d| vec![path(d, shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 120.0)), paint, Paint::None, 0.0)]);
    for (o, shadings) in [(opts(&d), 4), (EpsOptions { level: Level::Two, ..opts(&d) }, 0)] {
        let out = export(&d, &o, None, None).unwrap();
        assert!(out.warnings.iter().any(|w| w.contains("diamond gradients are written as four linear gradients")), "{:?}", out.warnings);
        let page = page_of(&d, &o);
        assert_eq!(page.matches("shfill").count(), shadings);
        assert_eq!(page.matches("closepath clip newpath").count(), 4, "a clip a quadrant");
    }
    let out = export(&d, &opts(&d), None, None).unwrap();
    let back = import_with(&out.bytes, false).unwrap().document;
    vectorcraft_testkit::raster::assert_similar(
        &vectorcraft_testkit::raster::render_artboard(&d),
        &vectorcraft_testkit::raster::render_artboard(&back),
        6.0,
        0.01,
    );
}

/// PostScript's shadings pad past their ends: a linear, radial or diamond gradient that repeats or
/// reflects is written with its stops repeated over the shape, a conic one as wedges that repeat
/// with the stops; read back from the PostScript, each looks as the canvas paints it, at Level 3
/// and Level 2.
#[test]
fn spread_gradients_are_written_with_their_stops_repeated() {
    use vectorcraft_color::{GradientGeom, GradientSpread};
    let c = Point::new(100.0, 100.0);
    let around = GradientGeom { start: c, end: c + craft_geom::Vec2::new(60.0, -25.0), aspect: 0.7, focal: None };
    let cases = [
        (GradientKind::Linear, GradientGeom { start: Point::new(70.0, 80.0), end: Point::new(150.0, 110.0), aspect: 1.0, focal: None }),
        (GradientKind::Radial, around),
        (GradientKind::Radial, GradientGeom { focal: Some(c + craft_geom::Vec2::new(-15.0, 12.0)), ..around }),
        (GradientKind::Conic, around),
        (GradientKind::Diamond, around),
    ];
    for (kind, geom) in cases {
        for spread in [GradientSpread::Repeat, GradientSpread::Reflect] {
            let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
            let mut g = GradientPaint::new(Gradient { spread, repeats: 3, ..Gradient::new(kind, stops) });
            g.geom = Some(geom);
            let paint = Paint::Gradient(Box::new(g));
            let d = doc_with(|d| vec![path(d, shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 180.0)), paint, Paint::None, 0.0)]);
            for o in [opts(&d), EpsOptions { level: Level::Two, ..opts(&d) }] {
                let out = export(&d, &o, None, None).unwrap();
                let back = import_with(&out.bytes, false).unwrap().document;
                let (a, b) = (vectorcraft_testkit::raster::render_artboard(&d), vectorcraft_testkit::raster::render_artboard(&back));
                let st = vectorcraft_testkit::raster::perceptual_diff(&a, &b, 12.0);
                assert!(
                    (st.bad_pixels as f64) < 0.03 * st.pixels as f64,
                    "{kind:?} {spread:?} level {:?}: {} of {} pixels differ",
                    o.level,
                    st.bad_pixels,
                    st.pixels
                );
            }
        }
    }
}

/// A gradient that repeats with no stops (a file can hold one) is written as one that pads, to
/// EPS, legacy `.ai` and the `.ai` editing data.
#[test]
fn a_spread_gradient_without_stops_is_written() {
    use vectorcraft_color::GradientSpread;
    for kind in [GradientKind::Linear, GradientKind::Radial, GradientKind::Conic, GradientKind::Diamond] {
        let doc = |spread: GradientSpread| {
            let g = GradientPaint::new(Gradient { spread, repeats: 3, ..Gradient::new(kind, vec![]) });
            let paint = Paint::Gradient(Box::new(g));
            doc_with(|d| vec![path(d, shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 180.0)), paint.clone(), paint, 4.0)])
        };
        let (d, pad) = (doc(GradientSpread::Repeat), doc(GradientSpread::Pad));
        assert_eq!(page_of(&d, &opts(&d)), page_of(&pad, &opts(&pad)), "{kind:?}: EPS");
        assert_eq!(
            export_legacy_ai(&d, &LegacyAiOptions::default()).unwrap().bytes,
            export_legacy_ai(&pad, &LegacyAiOptions::default()).unwrap().bytes,
            "{kind:?}: legacy .ai"
        );
        assert_eq!(
            crate::export_ai_editing(&d, &crate::AiEditingOptions::default()).unwrap().program,
            crate::export_ai_editing(&pad, &crate::AiEditingOptions::default()).unwrap().program,
            "{kind:?}: .ai editing data"
        );
    }
}

/// A gradient repeated 256 times across the shape keeps each run's place: the smooth shading's
/// stitching bounds lie where the runs meet, to well under a run's thousandth.
#[test]
fn many_repeats_keep_their_places_in_a_smooth_shading() {
    use vectorcraft_color::{GradientGeom, GradientSpread};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    // A run of 0.4 pt across a shape 160 pt wide: capped at 256 runs.
    let mut g = GradientPaint::new(Gradient { spread: GradientSpread::Repeat, repeats: 100, ..Gradient::new(GradientKind::Linear, stops) });
    g.geom = Some(GradientGeom { start: Point::new(20.0, 100.0), end: Point::new(60.0, 100.0), aspect: 1.0, focal: None });
    let paint = Paint::Gradient(Box::new(g));
    let d = doc_with(|d| vec![path(d, shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 180.0)), paint, Paint::None, 0.0)]);
    let page = page_of(&d, &opts(&d));
    let bounds: Vec<f64> =
        page.split("/Bounds [").nth(1).and_then(|s| s.split(']').next()).unwrap().split_whitespace().map(|v| v.parse().unwrap()).collect();
    let runs = (bounds.len() + 1) as f64;
    assert_eq!(runs, 256.0, "{bounds:?}");
    for b in bounds {
        assert!((b * runs - (b * runs).round()).abs() < 1e-3, "bound {b} is {} runs along", b * runs);
    }
}

/// A repeating gradient over a fill of 500 runs, more than are written, is written with the 20 runs
/// the page shows, which lie past the first 256, each in its place and without a warning.
#[test]
fn a_fill_larger_than_the_page_repeats_the_stops_the_page_shows() {
    use vectorcraft_color::{GradientGeom, GradientSpread};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let mut g = GradientPaint::new(Gradient { spread: GradientSpread::Repeat, repeats: 1, ..Gradient::new(GradientKind::Linear, stops) });
    g.geom = Some(GradientGeom { start: Point::new(-3900.0, 100.0), end: Point::new(-3890.0, 100.0), aspect: 1.0, focal: None });
    let paint = Paint::Gradient(Box::new(g));
    let d = doc_with(|d| vec![path(d, shapes::rectangle(Rect::new(-3900.0, -1900.0, 1100.0, 2100.0)), paint, Paint::None, 0.0)]);
    let out = export(&d, &opts(&d), None, None).unwrap();
    assert!(!out.warnings.iter().any(|w| w.contains("at most 256 runs")), "{:?}", out.warnings);
    let page = checked_page(&text(&out));
    let bounds = page.split("/Bounds [").nth(1).and_then(|s| s.split(']').next()).unwrap();
    assert_eq!(bounds.split_whitespace().count(), 19, "20 runs: {bounds}");
    vectorcraft_testkit::raster::assert_similar(
        &vectorcraft_testkit::raster::render_artboard(&d),
        &vectorcraft_testkit::raster::render_artboard(&import(&out.bytes).unwrap().document),
        12.0,
        0.05,
    );
}

/// Level 3 smooth shadings handle two-stop (`FunctionType 2`), hard-edge (duplicate offset),
/// zero-span (solid fallback), and degenerate zero-length linear/radial gradients cleanly.
#[test]
fn smooth_shadings_handle_two_stop_hard_edge_and_degenerate_gradients() {
    use vectorcraft_color::GradientGeom;

    // Two-stop linear gradient emits a single FunctionType 2 (no stitching FunctionType 3).
    let two_stop = Gradient::new(
        GradientKind::Linear,
        vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))],
    );
    let two_doc = doc_with(|d| {
        vec![path(
            d,
            shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 120.0)),
            Paint::Gradient(Box::new(GradientPaint::new(two_stop))),
            Paint::None,
            0.0,
        )]
    });
    let two_page = page_of(&two_doc, &opts(&two_doc));
    assert!(two_page.contains("/ShadingType 2") && two_page.contains("/FunctionType 2"), "{two_page}");
    assert!(!two_page.contains("/FunctionType 3"), "{two_page}");

    // Hard-edge gradient (two stops at offset 0.5) skips the zero-width segment and stitches at 0.5.
    let hard = Gradient::new(
        GradientKind::Linear,
        vec![
            GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)),
            GradientStop::new(0.5, Color::rgb(1.0, 0.0, 0.0)),
            GradientStop::new(0.5, Color::rgb(0.0, 0.0, 1.0)),
            GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0)),
        ],
    );
    let hard_doc = doc_with(|d| {
        vec![path(d, shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 120.0)), Paint::Gradient(Box::new(GradientPaint::new(hard))), Paint::None, 0.0)]
    });
    let hard_page = page_of(&hard_doc, &opts(&hard_doc));
    assert!(hard_page.contains("/FunctionType 3") && hard_page.contains("/Bounds [0.5 ] /Encode [0 1 0 1 ]"), "{hard_page}");

    // Two stops at the same interior offset pad to 0 and 1, emitting a hard-edge stitch at 0.5.
    let flat = Gradient::new(
        GradientKind::Linear,
        vec![GradientStop::new(0.5, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(0.5, Color::rgb(0.0, 0.0, 1.0))],
    );
    let flat_doc = doc_with(|d| {
        vec![path(d, shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 120.0)), Paint::Gradient(Box::new(GradientPaint::new(flat))), Paint::None, 0.0)]
    });
    let flat_page = page_of(&flat_doc, &opts(&flat_doc));
    assert!(flat_page.contains("/FunctionType 3") && flat_page.contains("/Bounds [0.5 ] /Encode [0 1 0 1 ]"), "{flat_page}");
    assert!(flat_page.contains("/C0 [1 0 0] /C1 [1 0 0]") && flat_page.contains("/C0 [0 0 1] /C1 [0 0 1]"), "{flat_page}");

    // Zero-length linear and radial gradients still emit valid shfill geometry.
    for kind in [GradientKind::Linear, GradientKind::Radial] {
        let mut gp = GradientPaint::new(Gradient::new(
            kind,
            vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))],
        ));
        gp.geom = Some(GradientGeom { start: Point::new(50.0, 50.0), end: Point::new(50.0, 50.0), aspect: 1.0, focal: None });
        let deg_doc =
            doc_with(|d| vec![path(d, shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 120.0)), Paint::Gradient(Box::new(gp)), Paint::None, 0.0)]);
        let deg_page = page_of(&deg_doc, &opts(&deg_doc));
        assert!(deg_page.contains("shfill"), "{kind:?}: {deg_page}");
    }
}

#[test]
fn strokes_keep_their_caps_joins_and_dashes() {
    let d = doc_with(|d| {
        let mut n = path(d, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), Paint::None, Paint::solid(Color::BLACK), 4.0);
        for i in &mut n.appearance.items {
            if let AppearanceItem::Stroke(s) = i {
                s.cap = LineCap::Round;
                s.join = LineJoin::Bevel;
                s.dash = Some(Dash { pattern: vec![6.0, 2.0], offset: 1.0, ..Dash::default() });
            }
        }
        vec![n]
    });
    let page = page_of(&d, &opts(&d));
    assert!(page.contains("4 w 1 J 2 j 10 M [6 2 ] 1 d\n"), "{page}");
    assert!(page.contains("0 0 0 rg\n20 20 m\n80 20 l\n80 80 l\n20 80 l\n20 20 l\nh\nS\n"), "{page}");
}

/// PostScript's `stroke` paints a subpath that never leaves its first point only with round caps: a
/// stroke that would lose the square dot of a projecting cap is written as its filled outline.
#[test]
fn a_stroke_that_would_lose_a_dot_is_written_as_its_outline() {
    let at = Point::new(50.0, 50.0);
    let still = [at, at];
    for (cap, outlined) in [(LineCap::Square, true), (LineCap::Round, false), (LineCap::Butt, false)] {
        let d = doc_with(|d| {
            let mut n = path(d, PathData::single(SubPath::polyline(&still, false)), Paint::None, Paint::solid(Color::BLACK), 12.0);
            for i in &mut n.appearance.items {
                if let AppearanceItem::Stroke(s) = i {
                    s.cap = cap;
                }
            }
            vec![n]
        });
        let page = page_of(&d, &opts(&d));
        let has = |op: &str| page.lines().any(|l| l == op);
        assert_eq!((has("f"), has("S")), (outlined, !outlined), "{cap:?}: {page}");
    }
}

/// The page for a square stroked 4 pt with `paint`, aligned `align`.
fn aligned_stroke_page(align: vectorcraft_doc::StrokeAlign, paint: impl FnOnce(&mut Document) -> Paint) -> String {
    let d = doc_with(|d| {
        let paint = paint(d);
        let mut n = path(d, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), Paint::None, paint, 4.0);
        for i in &mut n.appearance.items {
            if let AppearanceItem::Stroke(s) = i {
                s.align = align;
            }
        }
        vec![n]
    });
    page_of(&d, &opts(&d))
}

/// Where the first line of `page` that `matches` is.
fn line_at(page: &str, matches: impl Fn(&str) -> bool) -> Option<usize> {
    page.lines().position(matches)
}

/// A stroke inside or outside a closed path is drawn at twice its width, clipped first: inside to
/// the path, outside to everything but the path (even-odd), so only its own half shows.
#[test]
fn inside_and_outside_strokes_are_clipped_to_their_side_and_drawn_twice_as_wide() {
    use vectorcraft_doc::StrokeAlign;
    let black = |_: &mut Document| Paint::solid(Color::BLACK);
    for (align, clip) in [(StrokeAlign::Inside, "W"), (StrokeAlign::Outside, "W*")] {
        let page = aligned_stroke_page(align, black);
        let clip_at = line_at(&page, |l| l == clip);
        let width_at = line_at(&page, |l| l.starts_with("8 w "));
        let stroke_at = line_at(&page, |l| l == "S");
        assert!(clip_at.is_some() && clip_at < width_at && width_at < stroke_at, "{align:?}: {page}");
        let other = if clip == "W" { "W*" } else { "W" };
        assert_eq!(line_at(&page, |l| l == other), None, "{align:?}: {page}");
    }
    // Centered: the width as set, with no clip.
    let page = aligned_stroke_page(StrokeAlign::Center, black);
    assert!(line_at(&page, |l| l.starts_with("4 w ")).is_some(), "{page}");
    assert_eq!(line_at(&page, |l| l == "W" || l == "W*"), None, "{page}");
}

/// A fill or stroke whose pattern is missing is mid-gray on a composite page and is left out of a
/// plate, where gray is the plate's own ink. The art around it is drawn on both.
#[test]
fn a_missing_pattern_puts_no_ink_on_a_plate() {
    let missing = || Paint::Pattern { pattern: "gone".into(), xf: Affine::IDENTITY };
    for (fill, stroke) in [(missing(), Paint::None), (Paint::None, missing())] {
        let d = doc_with(|d| {
            let below = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Paint::solid(Color::rgb(0.25, 0.25, 0.25)), Paint::None, 0.0);
            vec![below, path(d, shapes::rectangle(Rect::new(50.0, 60.0, 150.0, 100.0)), fill, stroke, 4.0)]
        });
        for plate in [false, true] {
            let out = crate::scene::Scene::new(&d, &opts(&d)).on_plate(plate).run();
            assert!(out.body.contains("0.25 0.25 0.25 rg"), "{plate}: {}", out.body);
            assert_eq!(out.body.contains("0.5 g\n"), !plate, "{plate}: {}", out.body);
            assert_eq!(out.body.contains("rectfill"), !plate, "{plate}: {}", out.body);
            let left_out = out.warnings.iter().any(|w| w == crate::scene::MISSING_PATTERN_OFF_PLATE);
            let gray = out.warnings.iter().any(|w| w.contains("mid-grey"));
            assert_eq!((left_out, gray), (plate, !plate), "{:?}", out.warnings);
        }
    }
}

/// A stroke painted with a pattern is written as the area it covers, filled with the pattern's
/// tiles, not as a stroke.
#[test]
fn a_pattern_stroke_is_written_as_its_filled_outline() {
    let pattern = |d: &mut Document| {
        let square = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
        d.patterns.push(vectorcraft_doc::PatternDef::new("tile", vec![Arc::new(square)]));
        Paint::Pattern { pattern: "tile".into(), xf: Affine::IDENTITY }
    };
    let page = aligned_stroke_page(vectorcraft_doc::StrokeAlign::Center, pattern);
    assert!(page.contains("0 0 1 rg"), "the tile is painted: {page}");
    assert_eq!(line_at(&page, |l| l == "S" || l.contains("strokepath") || l.contains(" w ")), None, "{page}");
}

/// The 9-slice guides of a symbol in a pattern's tile cut its instance at the size it has in the
/// pattern, whatever the scale the pattern is painted at: the corner scales with the pattern.
#[test]
fn nine_slice_symbols_in_tiles_are_cut_at_the_size_of_the_pattern() {
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    for (in_tile, scale, corner) in [(1.0, 2.0, 20.0), (2.0, 0.5, 5.0)] {
        let d = doc_with(|d| {
            let mut square = |side: f64, color: Color| {
                Arc::new(path(d, shapes::rectangle(Rect::new(0.0, 0.0, side, side)), Paint::solid(color), Paint::None, 0.0))
            };
            let squares = vec![square(100.0, blue), square(10.0, red)];
            let art = Node::group(d.alloc_id(), squares);
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(art) });
            d.set_symbol_nine_slice("Panel", Some(Default::default()));
            let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::scale(in_tile) });
            let mut def = vectorcraft_doc::PatternDef::new("panels", vec![Arc::new(instance)]);
            def.tile = Rect::new(0.0, 0.0, 100.0 * in_tile, 100.0 * in_tile);
            d.patterns.push(def);
            let paint = Paint::Pattern { pattern: "panels".into(), xf: Affine::scale(scale) };
            // Only the first tile reaches the shape.
            vec![path(d, shapes::rectangle(Rect::new(1.0, 1.0, 60.0, 60.0)), paint, Paint::None, 0.0)]
        });
        let out = export(&d, &opts(&d), None, None).unwrap();
        let read = import_with(&out.bytes, false).unwrap().document;
        let mut widths = vec![];
        read.walk(|n| {
            let painted = n.appearance.fill().is_some_and(|f| f.paint == Paint::solid(red));
            widths.extend(n.path_data().filter(|_| painted).and_then(|p| p.bounds()).map(|b| b.width()));
        });
        assert!(widths.len() == 1 && (widths[0] - corner).abs() < 0.01, "{in_tile} in the tile, painted at {scale}: {widths:?}");
    }
}

/// A pattern fill or stroke that needs more tiles than a fill places is written in its art's color,
/// with a warning, instead of as nothing; one the limit allows keeps its tiles without a warning.
#[test]
fn a_pattern_of_too_many_tiles_is_written_as_one_color() {
    let page = |scale: f64, stroked: bool| {
        let d = doc_with(|d| {
            let square = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
            d.patterns.push(vectorcraft_doc::PatternDef::new("tile", vec![Arc::new(square)]));
            let tiled = Paint::Pattern { pattern: "tile".into(), xf: Affine::scale(scale) };
            let (fill, stroke) = if stroked { (Paint::None, tiled) } else { (tiled, Paint::None) };
            vec![path(d, shapes::rectangle(Rect::new(50.0, 60.0, 150.0, 100.0)), fill, stroke, 4.0)]
        });
        let out = crate::scene::Scene::new(&d, &opts(&d)).run();
        (out.body, out.warnings)
    };
    for stroked in [false, true] {
        let (body, warnings) = page(1e-3, stroked);
        assert!(body.contains("0 0 1 rg") && body.contains("rectfill"), "{stroked}: {body}");
        assert!(warnings.iter().any(|w| w == crate::scene::PATTERN_TILES), "{stroked}: {warnings:?}");
        let (body, warnings) = page(1.0, stroked);
        assert!(body.contains("0 0 1 rg") && !body.contains("rectfill"), "{stroked}: {body}");
        assert!(!warnings.iter().any(|w| w == crate::scene::PATTERN_TILES), "{stroked}: {warnings:?}");
    }
}

/// A pattern fill whose tiles hold more objects and points than the page has left is written in its
/// art's color, with a warning, and one that just fits keeps its tiles. The fills in the tiles take
/// from the same room as their tiles are written.
#[test]
fn a_pattern_with_too_much_in_its_tiles_is_written_as_one_color() {
    let run = |nested: bool, limit: usize| {
        let d = doc_with(|d| {
            let named = |name: &str| Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
            let dot = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
            d.patterns.push(vectorcraft_doc::PatternDef::new("dot", vec![Arc::new(dot)]));
            let inside = if nested { named("dot") } else { Paint::solid(Color::rgb(0.0, 0.0, 1.0)) };
            let square = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), inside, Paint::None, 0.0);
            d.patterns.push(vectorcraft_doc::PatternDef::new("tile", vec![Arc::new(square)]));
            vec![path(d, shapes::rectangle(Rect::new(50.0, 60.0, 150.0, 100.0)), named("tile"), Paint::None, 0.0)]
        });
        let out = crate::scene::Scene::new(&d, &opts(&d)).with_tile_work(limit).run();
        // Art filled with a pattern has no color of its own to take, so gray stands in for it.
        let color = if nested && limit < 240 { "0.5 g" } else { "0 0 1 rg" };
        assert!(out.body.contains(color), "{nested}, {limit}: {}", out.body);
        (out.body.matches("rectfill").count(), out.warnings.iter().any(|w| w == vectorcraft_effects::TILES_TOO_DETAILED))
    };
    // Forty tiles of a square: the tile, the object and its four points.
    assert_eq!(run(false, 240), (0, false));
    assert_eq!(run(false, 239), (1, true));
    // Each of the forty tiles holds four more tiles of a square.
    assert_eq!(run(true, 240 + 40 * 24), (0, false));
    assert_eq!(run(true, 240 + 10 * 24), (30, true), "the first ten squares keep their tiles");
    assert_eq!(run(true, 239), (1, true));
}

/// What the effects in brush art make in a pattern's tile counts toward the room for its tiles.
#[test]
fn the_effects_in_brush_art_count_toward_the_tiles_limit() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    let blue = || Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let warned = |copies: usize| {
        let d = doc_with(|d| {
            let mut art = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 3.0, 3.0)), blue(), Paint::None, 0.0);
            let params = serde_json::json!({"moveH": 0.1, "copies": copies});
            art.appearance.effects = vec![vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true }];
            vectorcraft_brush::store(d, &[Brush { name: "Copies".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
            let mut line = path(d, shapes::line(Point::new(2.0, 5.0), Point::new(7.0, 5.0)), Paint::None, blue(), 1.0);
            line.appearance.stroke_mut().unwrap().brush = Some("Copies".into());
            let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
            d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("tile", vec![Arc::new(line)]) });
            let tiled = Paint::Pattern { pattern: "tile".into(), xf: Affine::IDENTITY };
            vec![path(d, shapes::rectangle(Rect::new(50.0, 60.0, 150.0, 100.0)), tiled, Paint::None, 0.0)]
        });
        // Forty tiles, with room in each for a few squares of one object and four points, not for fifty.
        let out = crate::scene::Scene::new(&d, &opts(&d)).with_tile_work(40 * 60).run();
        out.warnings.iter().any(|w| w == vectorcraft_effects::TILES_TOO_DETAILED)
    };
    assert_eq!([0, 50].map(warned), [false, true]);
}

/// On a PostScript plate the effects in a brush's art apply in its own colors, before the pieces take the
/// plate's ink: they print as the same pieces do as objects.
#[test]
fn effects_in_brush_art_apply_before_a_postscript_plate() {
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};
    // The gray of the cyan plate.
    let cyan_plate = |n: &mut Node| {
        fn separate(n: &mut Node) {
            if let Some(ink) = n.appearance.fill().and_then(|f| f.paint.color()).map(|c| c.to_cmyk()[0]) {
                n.appearance.set_fill(Paint::solid(Color::gray(1.0 - ink)));
            }
            n.children_mut().into_iter().flatten().for_each(|c| separate(Arc::make_mut(c)));
        }
        separate(n);
    };
    let line = || shapes::line(Point::new(20.0, 50.0), Point::new(80.0, 50.0));
    let plate = |hue: f64, objects: bool| {
        let mut d = doc_with(|d| {
            let mut n = path(d, line(), Paint::None, Paint::solid(Color::BLACK), 1.0);
            n.appearance.stroke_mut().unwrap().brush = Some("Stamps".into());
            vec![n]
        });
        let mut art = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        let params = serde_json::json!({"hue": hue});
        art.appearance.effects = vec![vectorcraft_doc::Effect { id: "adjust.hueSaturation".into(), params, visible: true }];
        let brush =
            Brush { name: "Stamps".into(), kind: BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() }) };
        if objects {
            let stroke = d.layers[0].children().unwrap()[0].appearance.stroke().unwrap().clone();
            let pieces = vectorcraft_brush::stroke_pieces(&d, &brush, &line().to_bezpath(), &stroke);
            let mut scratch = d.clone();
            let drawn = |mut n: Node| {
                n = vectorcraft_effects::bake_art(&mut scratch, &n).unwrap_or(n);
                cyan_plate(&mut n);
                Arc::new(n)
            };
            let pieces = pieces.into_iter().map(drawn).collect();
            *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = pieces;
        }
        vectorcraft_brush::store(&mut d, &[brush]);
        let white = vectorcraft_doc::overprint::DiscardWhite::of(&d);
        d.brush_plate = Some(vectorcraft_doc::BrushPlate::postscript(cyan_plate, white, Default::default()));
        let body = crate::scene::Scene::new(&d, &opts(&d)).on_plate(true).run().body;
        body.lines().filter(|l| l.ends_with(" g") || l.ends_with(" rg") || l.ends_with(" k")).map(str::to_owned).collect::<Vec<_>>()
    };
    let green = plate(120.0, false);
    assert!(!green.is_empty());
    assert_eq!(green, plate(120.0, true));
    assert_ne!(green, plate(0.0, false), "the red stamp has another ink");
}

/// A gradient in a pattern's tile counts as the bands it is written in, where gradients are written as
/// stepped fills.
#[test]
fn the_bands_of_a_stepped_gradient_count_toward_the_tiles_limit() {
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let shaded = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let d = doc_with(|d| {
        let square = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), shaded, Paint::None, 0.0);
        d.patterns.push(vectorcraft_doc::PatternDef::new("tile", vec![Arc::new(square)]));
        let tiled = Paint::Pattern { pattern: "tile".into(), xf: Affine::IDENTITY };
        vec![path(d, shapes::rectangle(Rect::new(50.0, 60.0, 150.0, 100.0)), tiled, Paint::None, 0.0)]
    });
    // Forty tiles of a square, six each without the bands.
    for (name, o, limit, flat) in [
        ("smooth", EpsOptions { level: Level::Three, ..opts(&d) }, 240, false),
        ("Level 2", EpsOptions { level: Level::Two, ..opts(&d) }, 2400, true),
        ("compatible", EpsOptions { compatible_gradients: true, ..opts(&d) }, 2400, true),
        ("Level 2 with room", EpsOptions { level: Level::Two, ..opts(&d) }, 100_000, false),
    ] {
        let out = crate::scene::Scene::new(&d, &o).with_tile_work(limit).run();
        assert_eq!(out.warnings.iter().any(|w| w == vectorcraft_effects::TILES_TOO_DETAILED), flat, "{name}: {:?}", out.warnings);
    }
}

/// On a page that the output device separates, the art in the tiles of an overprinting pattern fill is
/// drawn once for each of its inks, though it does not overprint itself, and counts that many times.
#[test]
fn art_drawn_in_each_ink_of_an_overprinting_pattern_counts_toward_the_tiles_limit() {
    let flat = |art: &Paint, overprint: bool, o: &dyn Fn(&Document) -> EpsOptions, limit: usize| {
        let d = doc_with(|d| {
            let square = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), art.clone(), Paint::None, 0.0);
            d.patterns.push(vectorcraft_doc::PatternDef::new("tile", vec![Arc::new(square)]));
            let tiled = Paint::Pattern { pattern: "tile".into(), xf: Affine::IDENTITY };
            let mut n = path(d, shapes::rectangle(Rect::new(50.0, 60.0, 150.0, 100.0)), tiled, Paint::None, 0.0);
            n.appearance.fill_mut().unwrap().overprint = overprint;
            vec![n]
        });
        let out = crate::scene::Scene::new(&d, &o(&d)).in_rip(true).with_tile_work(limit).run();
        out.warnings.iter().any(|w| w == vectorcraft_effects::TILES_TOO_DETAILED)
    };
    let level = |level: Level| move |d: &Document| EpsOptions { level, ..opts(d) };
    let discarded = |d: &Document| EpsOptions { level: Level::Two, overprint: Overprint::Discard, ..opts(d) };
    let stops = vec![GradientStop::new(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.0, 1.0, 0.0, 0.0))];
    let shaded = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let solid = Paint::solid(Color::cmyk(0.5, 0.5, 0.5, 0.5));
    // Forty tiles of a square, with about 42 bands for each of the gradient's two inks, where there is
    // room for 60, or with the square's four points in each of the solid color's four inks.
    for (name, art, limit) in [("gradient", &shaded, 40 * (6 + 60 * 5)), ("solid", &solid, 40 * 6)] {
        assert!(!flat(art, false, &level(Level::Two), limit), "{name}");
        assert!(flat(art, true, &level(Level::Two), limit), "{name}, overprinting");
        assert!(!flat(art, true, &discarded, limit), "{name}, overprints discarded");
        assert!(!flat(art, true, &level(Level::Three), limit), "{name}, Level 3");
        assert!(!flat(art, true, &level(Level::Two), 4 * limit), "{name}, with room");
    }
}

/// Type in a pattern's tile that a print job's fonts show counts by its text, and the outlines drawn
/// beside or instead of it count too: those of characters with a gradient or a stroke, and all of it in
/// a job without fonts.
#[test]
fn type_drawn_as_outlines_counts_toward_the_tiles_limit_of_a_job() {
    use crate::print::fonts::{FontJob, PrintFonts};
    use vectorcraft_doc::{CharStyle, TextObject};
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let shaded = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    for (name, fill, stroke, fonts, outlines) in [
        ("solid", &red, &Paint::None, true, false),
        ("shaded", &shaded, &Paint::None, true, true),
        ("stroked", &red, &red, true, true),
        ("no fonts", &red, &Paint::None, false, true),
    ] {
        let area = Rect::new(50.0, 60.0, 150.0, 120.0);
        let mut tiles = 0;
        let d = doc_with(|d| {
            let style = CharStyle { fill: fill.clone(), stroke: stroke.clone(), stroke_width: 1.0, ..CharStyle::default() };
            let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(1.0, 15.0), "gab", style))));
            let tile = Rect::new(0.0, 0.0, 30.0, 20.0);
            let def = vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("tile", vec![Arc::new(text)]) };
            tiles = def.offsets_placed(Affine::IDENTITY, area).len();
            d.patterns.push(def);
            vec![path(d, shapes::rectangle(area), Paint::Pattern { pattern: "tile".into(), xf: Affine::IDENTITY }, Paint::None, 0.0)]
        });
        let job = std::cell::RefCell::new(FontJob::new(PrintFonts::Subset));
        let options = opts(&d);
        let flat = |limit: usize| {
            let scene = crate::scene::Scene::new(&d, &options).with_tile_work(limit).with_fonts(fonts.then_some(&job));
            scene.run().warnings.iter().any(|w| w == vectorcraft_effects::TILES_TOO_DETAILED)
        };
        // The tile, the type, its three bytes and the group of what is drawn beside it.
        assert_eq!([flat(tiles * 6), flat(tiles * 1000)], [outlines, false], "{name}");
        // Tiles that don't fit show no type, so the job says nothing of its font.
        let job = std::cell::RefCell::new(FontJob::new(PrintFonts::Resident));
        let notes = |limit: usize| {
            crate::scene::Scene::new(&d, &options).with_tile_work(limit).with_fonts(Some(&job)).run();
            job.borrow().notes.len()
        };
        assert_eq!(notes(tiles), 0, "{name}");
        assert!(notes(tiles * 1000) == 1 || name != "solid", "{name}");
    }
}

/// When the tiles of a fill that runs off the page don't all fit, those that reach the page are
/// written if they do.
#[test]
fn only_the_tiles_on_the_page_are_written_when_the_others_do_not_fit() {
    let mut page = Rect::ZERO;
    let d = doc_with(|d| {
        page = d.artboards[0].rect;
        let square = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
        d.patterns.push(vectorcraft_doc::PatternDef::new("tile", vec![Arc::new(square)]));
        let wide = Rect::new(page.x0, page.y0, page.x0 + 20.0 * page.width(), page.y0 + 10.0);
        vec![path(d, shapes::rectangle(wide), Paint::Pattern { pattern: "tile".into(), xf: Affine::IDENTITY }, Paint::None, 0.0)]
    });
    // Room for twice the tiles across the page, a tenth of all of them.
    let limit = 6 * 2 * (page.width() / 10.0).ceil() as usize;
    let out = crate::scene::Scene::new(&d, &opts(&d)).with_tile_work(limit).run();
    assert!(out.body.contains("0 0 1 rg") && !out.body.contains("rectfill"), "{}", out.body);
    assert!(!out.warnings.iter().any(|w| w == vectorcraft_effects::TILES_TOO_DETAILED), "{:?}", out.warnings);
}

/// Where a pattern that needs too many tiles has no color to stand in for it, the page is filled
/// gray and a plate, whose gray is ink, is left blank. Overprinting white puts nothing on a plate,
/// and art that paints nothing leaves both blank.
#[test]
fn a_pattern_of_too_many_tiles_inks_a_plate_only_with_its_own_color() {
    let run = |art: Node, overprint: bool, plate: bool| {
        let mut d = doc_with(|_| vec![]);
        let def =
            vectorcraft_doc::PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..vectorcraft_doc::PatternDef::new("tile", vec![Arc::new(art)]) };
        d.patterns.push(def);
        let mut n = red_rect(&mut d);
        let fill = n.appearance.fill_mut().unwrap();
        fill.paint = Paint::Pattern { pattern: "tile".into(), xf: Affine::scale(1e-3) };
        fill.overprint = overprint;
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, n).unwrap();
        let out = crate::scene::Scene::new(&d, &opts(&d)).on_plate(plate).run();
        (out.body.contains("rectfill"), out.warnings.iter().any(|w| w.contains("more tiles")))
    };
    let square = |paint: Paint| {
        let r = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        Node::path(vectorcraft_doc::NodeId(900), r, Appearance::basic(paint, Paint::None, 0.0))
    };
    let symbol = || Node::new(vectorcraft_doc::NodeId(900), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY });
    assert_eq!(run(symbol(), false, false), (true, true));
    assert_eq!(run(symbol(), false, true), (false, true));
    let ink = || square(Paint::solid(Color::gray(0.25)));
    assert_eq!(run(ink(), true, true), (true, true));
    let white = || square(Paint::solid(Color::WHITE));
    assert_eq!(run(white(), true, true), (false, true));
    assert_eq!(run(white(), false, true), (true, true), "white that knocks out is drawn");
    let brushed = || {
        let mut n = square(Paint::None);
        let stroke =
            vectorcraft_doc::StrokeLayer { brush: Some("Missing".into()), ..vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::gray(0.25)), 1.0) };
        n.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(stroke));
        n
    };
    assert_eq!(run(brushed(), false, true), (true, true), "a stroke whose brush the document lacks is a plain line");
    for plate in [false, true] {
        assert_eq!(run(square(Paint::None), false, plate), (false, false));
    }
}

/// The color that stands in for a pattern overprints when the art it comes from does, though the
/// pattern fill itself does not.
#[test]
fn the_color_of_a_pattern_of_too_many_tiles_overprints_as_its_art_does() {
    for overprint in [false, true] {
        let mut d = doc_with(|_| vec![]);
        let mut dot = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Paint::solid(Color::BLACK), Paint::None, 0.0);
        dot.appearance.fill_mut().unwrap().overprint = overprint;
        d.patterns.push(vectorcraft_doc::PatternDef::new("tile", vec![Arc::new(dot)]));
        let mut n = red_rect(&mut d);
        n.appearance.fill_mut().unwrap().paint = Paint::Pattern { pattern: "tile".into(), xf: Affine::scale(1e-3) };
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, n).unwrap();
        let body = crate::scene::Scene::new(&d, &opts(&d)).run().body;
        let (on, filled) = (line_at(&body, |l| l == "true op"), line_at(&body, |l| l.ends_with("rectfill")));
        assert!(filled.is_some(), "{body}");
        assert_eq!(on.is_some_and(|on| on < filled.unwrap()), overprint, "{body}");
    }
}

/// The color that stands in for a pattern is written opaque, with the warning, where the art it
/// comes from is see-through or blends.
#[test]
fn the_color_of_a_pattern_of_too_many_tiles_warns_of_its_arts_transparency() {
    use vectorcraft_doc::color::BlendMode;
    for (opacity, blend, warned) in [(1.0, BlendMode::Normal, false), (0.5, BlendMode::Normal, true), (1.0, BlendMode::Multiply, true)] {
        let mut d = doc_with(|_| vec![]);
        let mut dot = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Paint::solid(Color::rgb8(0, 0, 255)), Paint::None, 0.0);
        let fill = dot.appearance.fill_mut().unwrap();
        (fill.opacity, fill.blend) = (opacity, blend);
        d.patterns.push(vectorcraft_doc::PatternDef::new("tile", vec![Arc::new(dot)]));
        let mut n = red_rect(&mut d);
        n.appearance.fill_mut().unwrap().paint = Paint::Pattern { pattern: "tile".into(), xf: Affine::scale(1e-3) };
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, n).unwrap();
        let (eps, ai) = (export(&d, &opts(&d), None, None).unwrap(), export_legacy_ai(&d, &LegacyAiOptions::default()).unwrap());
        for (name, warnings) in [("EPS", eps.warnings), ("legacy", ai.warnings)] {
            assert!(warnings.iter().any(|w| w == crate::scene::PATTERN_TILES), "{name}: {warnings:?}");
            assert_eq!(warnings.iter().any(|w| w.contains("written opaque")), warned, "{name}: {warnings:?}");
        }
    }
}

#[test]
fn transparency_is_written_opaque_with_a_warning() {
    let d = doc_with(|d| {
        let mut n = red_rect(d);
        n.opacity = 0.5;
        vec![n]
    });
    let out = export(&d, &opts(&d), None, None).unwrap();
    assert!(text(&out).contains("1 0 0 rg"), "drawn, opaque");
    assert!(out.warnings.iter().any(|w| w.contains("written opaque")), "{:?}", out.warnings);
}

/// A fill's raster effect is left out with a warning, and that of a hidden fill or one at 0%
/// opacity, which draw nothing, without one.
#[test]
fn a_hidden_or_clear_fills_raster_effect_gives_no_warning() {
    for (visible, opacity) in [(true, 1.0), (false, 1.0), (true, 0.0)] {
        let d = doc_with(|d| {
            let mut n = red_rect(d);
            let fill = n.appearance.fill_mut().unwrap();
            fill.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: Default::default(), visible: true });
            fill.visible = visible;
            fill.opacity = opacity;
            vec![n]
        });
        let out = export(&d, &opts(&d), None, None).unwrap();
        let warned = out.warnings.iter().any(|w| w.contains("raster effects"));
        assert_eq!(warned, visible && opacity > 0.0, "visible {visible}, opacity {opacity}: {:?}", out.warnings);
    }
}

/// The art of a brush draws under a gradient with only clear stops, so the blur of its stroke is
/// reported. A stroke with no brush, or with one that draws with the stroke's paint, is clear, and
/// so is one on a path too short for the brush's first copy.
#[test]
fn the_blur_of_brush_art_under_a_clear_gradient_gives_a_warning() {
    let clear = |offset| GradientStop { opacity: 0.0, ..GradientStop::new(offset, Color::BLACK) };
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![clear(0.0), clear(1.0)]))));
    for (brush, side, art) in [(Some("Leaves"), 60.0, true), (Some("Leaves"), 1.0, false), (Some("3 pt. Round"), 60.0, false), (None, 60.0, false)] {
        let d = doc_with(|d| {
            let square = shapes::rectangle(Rect::new(50.0, 60.0, 50.0 + side, 60.0 + side));
            let mut n = path(d, square, Paint::solid(Color::BLACK), paint.clone(), 1.0);
            let stroke = n.appearance.stroke_mut().unwrap();
            stroke.brush = brush.map(Into::into);
            stroke.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: Default::default(), visible: true });
            vec![n]
        });
        let out = export(&d, &opts(&d), None, None).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w.contains("raster effects")), art, "{brush:?}, side {side}: {:?}", out.warnings);
    }
}

/// Fills, strokes, objects and layers at opacity 0 draw nothing, and EPS has no opacity: none of
/// them is painted (a path's own fill and stroke, a type object's own fill and stroke, a whole
/// object, the opaque art of a group and of a layer at opacity 0), while the opaque art beside
/// them is (a square, and the same type with an opaque fill of its own).
#[test]
fn art_at_opacity_0_is_not_painted() {
    use vectorcraft_doc::{CharStyle, FillLayer, StrokeLayer, TextObject};
    let green = || Paint::solid(Color::rgb(0.0, 1.0, 0.0));
    let type_at = |d: &mut Document, y: f64, items: Vec<AppearanceItem>| {
        let style = CharStyle { size: 30.0, fill: Paint::None, ..CharStyle::default() };
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, y), "AB", style))));
        n.appearance.items = items;
        n
    };
    let mut d = doc_with(|d| {
        let mut items = path(d, shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)), Paint::None, Paint::None, 0.0);
        items.appearance.items = vec![
            AppearanceItem::Fill(FillLayer { opacity: 0.0, ..FillLayer::new(green()) }),
            AppearanceItem::Stroke(StrokeLayer { opacity: 0.0, ..StrokeLayer::new(green(), 4.0) }),
        ];
        let mut object = path(d, shapes::rectangle(Rect::new(60.0, 10.0, 90.0, 40.0)), green(), Paint::None, 0.0);
        object.opacity = 0.0;
        let opaque = path(d, shapes::rectangle(Rect::new(110.0, 10.0, 140.0, 40.0)), green(), Paint::None, 0.0);
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(opaque)]);
        group.opacity = 0.0;
        let clear_type = type_at(
            d,
            150.0,
            vec![
                AppearanceItem::Fill(FillLayer { opacity: 0.0, ..FillLayer::new(green()) }),
                AppearanceItem::Stroke(StrokeLayer { opacity: 0.0, ..StrokeLayer::new(green(), 2.0) }),
            ],
        );
        let blue_type = type_at(d, 190.0, vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0))))]);
        vec![red_rect(d), items, object, group, clear_type, blue_type]
    });
    let clear = d.add_layer(Some("Clear"));
    let on_clear = path(&mut d, shapes::rectangle(Rect::new(160.0, 10.0, 190.0, 40.0)), green(), Paint::None, 0.0);
    d.insert(Some(clear), usize::MAX, on_clear).unwrap();
    if let Some(l) = d.layers.iter_mut().find(|l| l.id == clear) {
        Arc::make_mut(l).opacity = 0.0;
    }
    let page = page_of(&d, &opts(&d));
    assert!(page.contains("1 0 0 rg"), "the opaque square is painted: {page}");
    assert!(page.contains("0 0 1 rg"), "the type's opaque fill of its own is painted: {page}");
    assert!(!page.contains("0 1 0 rg"), "nothing at opacity 0 is painted: {page}");
}

/// Zero-opacity character paints are omitted independently, but a partial paint still has the opaque EPS fallback.
#[test]
fn invisible_character_paints_do_not_draw_in_eps() {
    use vectorcraft_doc::{CharStyle, TextObject};
    for (fill_opacity, stroke_opacity) in [(0.0, 0.4), (0.4, 0.0)] {
        let d = doc_with(|d| {
            let style = CharStyle {
                size: 30.0,
                fill: Paint::solid(Color::rgb(1.0, 0.0, 0.0)),
                fill_opacity,
                stroke: Paint::solid(Color::rgb(0.0, 1.0, 0.0)),
                stroke_opacity,
                stroke_width: 2.0,
                ..CharStyle::default()
            };
            vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 100.0), "AB", style))))]
        });
        let out = export(&d, &opts(&d), None, None).unwrap();
        let page = checked_page(&text(&out));
        assert_eq!(page.contains("1 0 0 rg"), fill_opacity > 0.0, "{page}");
        assert_eq!(page.contains("0 1 0 rg"), stroke_opacity > 0.0, "{page}");
        assert!(out.warnings.iter().any(|w| w.contains("written opaque")), "{:?}", out.warnings);
    }
}

#[test]
fn spot_colours_are_separations_and_overprints_are_kept_or_dropped() {
    let mut d = doc_with(|_| vec![]);
    let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
    d.swatches.push(Swatch { name: "Gold Ink".into(), paint: Paint::solid(gold), global: true, spot: true });
    let mut n = red_rect(&mut d);
    if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
        f.paint = Paint::Solid { color: gold, swatch: Some("Gold Ink".into()), tint: 0.5 };
        f.overprint = true;
    }
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    let ps = text(&export(&d, &opts(&d), None, None).unwrap());
    assert_eq!(dsc(&ps, "DocumentCustomColors").as_deref(), Some("(Gold Ink)"));
    assert_eq!(dsc(&ps, "CMYKCustomColor").as_deref(), Some("0 0.2 0.8 0.1 (Gold Ink)"));
    assert!(ps.contains("/VCsp0 [/Separation (Gold Ink) cvn /DeviceCMYK {dup 0 mul exch dup 0.2 mul exch dup 0.8 mul exch 0.1 mul}] def"), "{ps}");
    let page = checked_page(&ps);
    assert!(page.contains("true op\nVCsp0 setcolorspace 0.5 setcolor\n") && page.contains("false op"), "{page}");
    assert!(!page_of(&d, &EpsOptions { overprint: Overprint::Discard, ..opts(&d) }).contains("true op"));
}

/// Whether overprinting is on at each fill a page paints, by its `true op` and `false op` lines.
fn overprint_at_fills(page: &str) -> Vec<bool> {
    let mut on = false;
    let mut fills = vec![];
    for line in page.lines() {
        match line {
            "true op" => on = true,
            "false op" => on = false,
            l if l == "f" || l.ends_with(" f") || l.ends_with(" f*") || l == "f*" => fills.push(on),
            _ => {}
        }
    }
    fills
}

#[test]
fn tiles_overprint_with_their_overprinting_pattern() {
    // A rectangle filled with an overprinting pattern whose tile is a white square marked to
    // overprint and then a cyan one that is not.
    let mut d = doc_with(|_| vec![]);
    let square = |d: &mut Document, paint: Paint, overprint: bool| {
        let mut n = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), paint, Paint::None, 0.0);
        if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
            f.overprint = overprint;
        }
        Arc::new(n)
    };
    let tile = vec![square(&mut d, Paint::solid(Color::WHITE), true), square(&mut d, Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), false)];
    d.patterns.push(vectorcraft_doc::PatternDef::new("tile", tile));
    let mut n = red_rect(&mut d);
    if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
        f.paint = Paint::Pattern { pattern: "tile".into(), xf: Affine::IDENTITY };
        f.overprint = true;
    }
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    // The whole pattern overprints, as in PDF export: the white square's own mark does not turn
    // overprinting off for the cyan square after it, and Discard White Overprint applies to the
    // pattern fill, not to its tiles.
    let fills = overprint_at_fills(&page_of(&d, &opts(&d)));
    assert!(!fills.is_empty() && fills.iter().all(|&on| on), "{fills:?}");
    // On a plate too.
    let plate = crate::scene::Scene::new(&d, &opts(&d)).on_plate(true).run();
    let fills = overprint_at_fills(&plate.body);
    assert!(!fills.is_empty() && fills.iter().all(|&on| on), "{fills:?}");
}

/// A white character fill, and a white fill of the type object itself, marked to overprint knock
/// out with Discard White Overprint and overprint without it.
#[test]
fn white_type_fills_knock_out_with_discard_white_overprint() {
    use vectorcraft_doc::{CharStyle, FillLayer, TextObject};
    let white = Paint::solid(Color::WHITE);
    let char_fill = CharStyle { size: 30.0, fill: white.clone(), overprint_fill: true, ..CharStyle::default() };
    let object_fill = CharStyle { size: 30.0, fill: Paint::None, ..CharStyle::default() };
    for (i, style) in [char_fill, object_fill].into_iter().enumerate() {
        let mut d = doc_with(|d| {
            let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 100.0), "AB", style))));
            if i == 1 {
                n.appearance.items = vec![AppearanceItem::Fill(FillLayer { overprint: true, ..FillLayer::new(white.clone()) })];
            }
            vec![n]
        });
        let fills = overprint_at_fills(&page_of(&d, &opts(&d)));
        assert!(!fills.is_empty() && fills.iter().all(|&on| !on), "{i}: {fills:?}");
        d.setup.discard_white_overprint = false;
        let fills = overprint_at_fills(&page_of(&d, &opts(&d)));
        assert!(!fills.is_empty() && fills.iter().all(|&on| on), "{i}: {fills:?}");
    }
}

/// Discard White Overprint applies to paper white only: a white fill linked to a spot swatch
/// still overprints, at 100% and 50%; one linked to a global process swatch, at a 0% tint of a
/// spot swatch, or to a spot swatch without a color (written as process) knocks out.
#[test]
fn spot_white_fills_overprint_with_discard_white_overprint() {
    let white = Paint::solid(Color::WHITE);
    let cases = [
        (true, white.clone(), 1.0, true),
        (true, white.clone(), 0.5, true),
        (false, white.clone(), 1.0, false),
        (true, white.clone(), 0.0, false),
        (true, Paint::None, 1.0, false),
    ];
    for (spot, swatch, tint, overprints) in cases {
        let mut d = doc_with(|_| vec![]);
        d.swatches.push(Swatch { name: "White Ink".into(), paint: swatch, global: true, spot });
        let mut n = red_rect(&mut d);
        if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
            f.paint = Paint::Solid { color: Color::WHITE, swatch: Some("White Ink".into()), tint };
            f.overprint = true;
        }
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, n).unwrap();
        assert!(d.setup.discard_white_overprint);
        let fills = overprint_at_fills(&page_of(&d, &opts(&d)));
        assert_eq!(fills, vec![overprints], "spot: {spot}, tint: {tint}, expected to overprint: {overprints}");
    }
}

const GOLD: Color = Color::Cmyk { c: 0.0, m: 0.2, y: 0.8, k: 0.1 };
const LEAF: Color = Color::Cmyk { c: 1.0, m: 0.0, y: 1.0, k: 0.0 };

/// A stop linked to spot swatch `name` (of color `color`) at `tint`.
fn spot_stop(offset: f32, name: &str, color: Color, tint: f32) -> GradientStop {
    GradientStop { swatch: Some(name.into()), tint, ..GradientStop::new(offset, color.tinted(tint)) }
}

/// A document with the spot swatches Gold Ink and Leaf Ink and a rectangle filled with a linear
/// gradient of `stops`.
fn spot_gradient_doc(stops: Vec<GradientStop>) -> Document {
    spot_gradient_doc_of(Gradient::new(GradientKind::Linear, stops))
}

/// [`spot_gradient_doc`] with the rectangle filled with `gradient`.
fn spot_gradient_doc_of(gradient: Gradient) -> Document {
    let mut d = doc_with(|_| vec![]);
    d.swatches.push(Swatch { name: "Gold Ink".into(), paint: Paint::solid(GOLD), global: true, spot: true });
    d.swatches.push(Swatch { name: "Leaf Ink".into(), paint: Paint::solid(LEAF), global: true, spot: true });
    let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    let n = path(&mut d, shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 120.0)), paint, Paint::None, 0.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    d
}

/// The fills of the objects of `d`, down through groups.
fn fill_paints(d: &Document) -> Vec<Paint> {
    fn walk(n: &Node, out: &mut Vec<Paint>) {
        for i in &n.appearance.items {
            if let AppearanceItem::Fill(f) = i {
                out.push(f.paint.clone());
            }
        }
        for c in n.children().into_iter().flatten() {
            walk(c, out);
        }
    }
    let mut out = vec![];
    for l in &d.layers {
        walk(l, &mut out);
    }
    out
}

/// The solid fill colors of the objects of `d`, down through groups.
fn fill_colors(d: &Document) -> Vec<Color> {
    fill_paints(d).iter().filter_map(Paint::color).collect()
}

/// The solid fill color `d` shows at `p`: that of the topmost object there, down through groups.
fn color_at(d: &Document, p: Point) -> Option<Color> {
    fn walk(n: &Node, p: Point, shown: &mut Option<Color>) {
        if let NodeKind::Path { path, .. } = &n.kind
            && kurbo::Shape::contains(&path.to_bezpath(), p)
        {
            let mut fills = n.appearance.items.iter().filter_map(|i| if let AppearanceItem::Fill(f) = i { f.paint.color() } else { None });
            *shown = fills.next_back().or(*shown);
        }
        for c in n.children().into_iter().flatten() {
            walk(c, p, shown);
        }
    }
    let mut shown = None;
    for l in &d.layers {
        walk(l, p, &mut shown);
    }
    shown
}

/// Whether one of `colors` is CMYK `want`, to within rounding.
fn has_cmyk(colors: &[Color], want: [f32; 4]) -> bool {
    colors.iter().any(|c| matches!(*c, Color::Cmyk { c, m, y, k } if [c, m, y, k].iter().zip(want).all(|(a, b)| (a - b).abs() < 2e-3)))
}

#[test]
fn a_gradient_of_one_spot_ink_is_a_separation_shading() {
    let d = spot_gradient_doc(vec![
        spot_stop(0.0, "Gold Ink", GOLD, 1.0),
        spot_stop(0.5, "Gold Ink", GOLD, 0.2),
        GradientStop::new(1.0, Color::rgb(1.0, 1.0, 1.0)),
    ]);
    let out = export(&d, &opts(&d), None, None).unwrap();
    let ps = text(&out);
    assert_eq!(dsc(&ps, "DocumentCustomColors").as_deref(), Some("(Gold Ink)"));
    assert!(ps.contains("/VCsp0 [/Separation (Gold Ink) cvn /DeviceCMYK"), "{ps}");
    let page = checked_page(&ps);
    assert!(page.contains("/ShadingType 2 /ColorSpace VCsp0 /Coords"), "{page}");
    assert!(page.contains("/C0 [1] /C1 [0.2]") && page.contains("/C0 [0.2] /C1 [0]"), "tints of Gold Ink to paper: {page}");
    assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{:?}", out.warnings);
    // Level 2: bands of the ink's tints.
    let out = export(&d, &EpsOptions { level: Level::Two, ..opts(&d) }, None, None).unwrap();
    let page = checked_page(&text(&out));
    assert!(!page.contains("shfill") && !page.contains(" k\n"), "{page}");
    assert!(page.contains("VCsp0 setcolorspace 1 setcolor\n") && page.contains("VCsp0 setcolorspace 0 setcolor\n"), "{page}");
    assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{:?}", out.warnings);
}

#[test]
fn a_pdf_gradient_between_two_spot_inks_is_a_device_n_shading() {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
    // #12933: 100% Harbor (cyan) to 100% Berry (magenta) in a PDF's DeviceN shading.
    let shading = format!(
        "<< /ShadingType 2 /Coords [0 0 100 0] /Extend [true true] /ColorSpace [/DeviceN [/Harbor /Berry] /DeviceCMYK {} 0 R] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0] /C1 [0 1] /N 1 >> >>",
        first_extra(1)
    );
    let page = PdfPage { resources: format!("/Shading << /Sh0 {shading} >>"), ..PdfPage::new(100.0, 100.0, "/Sh0 sh") };
    let tint = "<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Length 7 >>\nstream\n{ 0 0 }\nendstream";
    let d = vectorcraft_pdf::import(&pdf_with(&[page], &[tint], None)).unwrap();
    let out = export(&d, &opts(&d), None, None).unwrap();
    let ps = text(&out);
    assert!(ps.contains("/VCdn0 [/DeviceN [(Harbor) cvn (Berry) cvn ] /DeviceCMYK"), "{ps}");
    assert!(checked_page(&ps).contains("/C0 [1 0] /C1 [0 1]"), "{ps}");
    assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{:?}", out.warnings);
}

/// The middle of a gradient between two amounts of black ink stays black ink alone when its
/// midpoint is moved.
#[test]
fn a_moved_midpoint_between_blacks_uses_black_ink_alone() {
    let k = |k| Color::cmyk(0.0, 0.0, 0.0, k);
    for (a, b, ramps) in [
        (Color::gray(0.0), Color::gray(1.0), ["/C0 [1] /C1 [0.5]", "/C0 [0.5] /C1 [0]"]),
        (k(0.0), k(1.0), ["/C0 [0 0 0 0] /C1 [0 0 0 0.5]", "/C0 [0 0 0 0.5] /C1 [0 0 0 1]"]),
    ] {
        let d = spot_gradient_doc(vec![GradientStop { midpoint: 0.25, ..GradientStop::new(0.0, a) }, GradientStop::new(1.0, b)]);
        let page = checked_page(&text(&export(&d, &opts(&d), None, None).unwrap()));
        assert!(page.contains("/Bounds [0.25 ]"), "{a:?}: {page}");
        for ramp in ramps {
            assert!(page.contains(ramp), "{a:?}: no {ramp} in {page}");
        }
    }
}

/// A midpoint stored outside 0.01..=0.99 is written where the gradient draws it.
#[test]
fn spot_gradients_write_a_midpoint_out_of_range_where_it_is_drawn() {
    for (midpoint, bounds) in [(0.0, "/Bounds [0.01 ]"), (1.0, "/Bounds [0.99 ]")] {
        let gold = GradientStop { midpoint, ..spot_stop(0.0, "Gold Ink", GOLD, 1.0) };
        let d = spot_gradient_doc(vec![gold, spot_stop(1.0, "Leaf Ink", LEAF, 0.5)]);
        let page = checked_page(&text(&export(&d, &opts(&d), None, None).unwrap()));
        assert!(page.contains("/ColorSpace VCdn0") && page.contains(bounds), "midpoint {midpoint}: {page}");
        assert!(page.contains("/C0 [1 0] /C1 [0.5 0.25]") && page.contains("/C0 [0.5 0.25] /C1 [0 0.5]"), "midpoint {midpoint}: {page}");
    }
}

/// The two inks of a gradient run on the curve of a Smooth midpoint, in more parts than the two of a
/// Straight one, halfway at the midpoint.
#[test]
fn spot_inks_follow_a_smooth_midpoint() {
    let gold = GradientStop { midpoint: 0.8, ..spot_stop(0.0, "Gold Ink", GOLD, 1.0) };
    let straight = Gradient::new(GradientKind::Linear, vec![gold, spot_stop(1.0, "Leaf Ink", LEAF, 1.0)]);
    let smooth = Gradient { midpoints: vectorcraft_color::MidpointCurve::Smooth, ..straight.clone() };
    let [two, many] = [straight, smooth].map(|g| {
        let d = spot_gradient_doc_of(g);
        let page = checked_page(&text(&export(&d, &opts(&d), None, None).unwrap()));
        assert!(page.contains("/ColorSpace VCdn0") && page.contains("/C1 [0.5 0.5]"), "{page}");
        page.matches("/FunctionType 2").count()
    });
    assert!(two == 2 && many > 6, "{two} and {many} parts");
}

/// The curve of a Smooth midpoint between two stops close together has stops closer than the seven
/// decimals of a shading's bounds: the bounds still rise from one to the next, as a stitching
/// function needs.
#[test]
fn a_smooth_midpoint_between_close_stops_keeps_the_bounds_rising() {
    let stops = vec![
        GradientStop::new(0.0, Color::BLACK),
        GradientStop { midpoint: 0.8, ..GradientStop::new(0.25, Color::BLACK) },
        GradientStop::new(0.250_001_5, Color::WHITE),
        GradientStop::new(1.0, Color::BLACK),
    ];
    let d = spot_gradient_doc_of(Gradient { midpoints: vectorcraft_color::MidpointCurve::Smooth, ..Gradient::new(GradientKind::Linear, stops) });
    let page = checked_page(&text(&export(&d, &opts(&d), None, None).unwrap()));
    let bounds: Vec<f64> =
        page.split("/Bounds [").nth(1).and_then(|s| s.split(']').next()).unwrap().split_whitespace().map(|v| v.parse().unwrap()).collect();
    assert!(bounds.len() > 4, "stops along the curve: {bounds:?}");
    assert_eq!((bounds.first(), bounds.last()), (Some(&0.25), Some(&0.250_001_5)));
    assert!(bounds.windows(2).all(|w| w[0] < w[1]), "{bounds:?}");
}

/// A gradient that repeats so often that its runs hold more Smooth midpoints between two inks than
/// are drawn Smooth is written with them Straight, and says so.
#[test]
fn straightened_midpoints_between_repeated_inks_are_reported() {
    let ink = |i: u8| {
        let (name, color) = if i.is_multiple_of(2) { ("Gold Ink", GOLD) } else { ("Leaf Ink", LEAF) };
        GradientStop { midpoint: 0.8, ..spot_stop(f32::from(i) / 3.0, name, color, 1.0) }
    };
    for (repeats, reported) in [(20, false), (100, true)] {
        let g = Gradient {
            midpoints: vectorcraft_color::MidpointCurve::Smooth,
            spread: vectorcraft_color::GradientSpread::Repeat,
            repeats,
            ..Gradient::new(GradientKind::Linear, (0..4).map(ink).collect())
        };
        // Along a stroke, which is written as slices, as well as in a fill.
        let mut along = spot_gradient_doc_of(Gradient::default());
        let paint = Paint::Gradient(Box::new(GradientPaint::new(g.clone())));
        let mut n = path(&mut along, shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 120.0)), Paint::None, paint, 8.0);
        n.appearance.stroke_mut().unwrap().gradient_mode = vectorcraft_doc::StrokeGradientMode::Along;
        along.insert(Some(along.layers[0].id), 0, n).unwrap();
        for (d, what) in [(spot_gradient_doc_of(g), "fill"), (along, "stroke")] {
            let out = export(&d, &opts(&d), None, None).unwrap();
            assert_eq!(out.warnings.iter().any(|w| w == crate::scene::SPREAD_STRAIGHTENED), reported, "{what} {repeats}: {:?}", out.warnings);
        }
    }
}

/// A gradient that repeats so often that its runs have no room for every stop along the curves of
/// its Smooth midpoints is written with fewer of them, and says so.
#[test]
fn simplified_curves_of_repeated_midpoints_are_reported() {
    let stop = |i: u8| {
        let color = if i.is_multiple_of(2) { Color::BLACK } else { Color::WHITE };
        GradientStop { midpoint: 0.8, ..GradientStop::new(f32::from(i) / 129.0, color) }
    };
    // One that mirrors a turn around the hue wheel is repeated from the stops along its curve.
    let (even, mirrored) = (vectorcraft_color::GradientSpread::Repeat, vectorcraft_color::GradientSpread::Reflect);
    let cases =
        [(GradientMethod::Classic, even, 3, false), (GradientMethod::Classic, even, 100, true), (GradientMethod::HueClockwise, mirrored, 100, true)];
    for (method, spread, repeats, reported) in cases {
        let g = Gradient {
            midpoints: vectorcraft_color::MidpointCurve::Smooth,
            method,
            spread,
            repeats,
            ..Gradient::new(GradientKind::Linear, (0..=129).map(stop).collect())
        };
        // Along a stroke, which is written as slices, as well as in a fill.
        let mut along = spot_gradient_doc_of(Gradient::default());
        let paint = Paint::Gradient(Box::new(GradientPaint::new(g.clone())));
        let mut n = path(&mut along, shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 120.0)), Paint::None, paint, 8.0);
        n.appearance.stroke_mut().unwrap().gradient_mode = vectorcraft_doc::StrokeGradientMode::Along;
        along.insert(Some(along.layers[0].id), 0, n).unwrap();
        for (d, what) in [(spot_gradient_doc_of(g), "fill"), (along, "stroke")] {
            let out = export(&d, &opts(&d), None, None).unwrap();
            let warned = out.warnings.iter().any(|w| w == crate::scene::SPREAD_SIMPLIFIED);
            assert_eq!(warned, reported, "{what} {method:?} {repeats}: {:?}", out.warnings);
        }
    }
}

#[test]
fn gradients_mixing_spot_inks_with_other_inks_are_device_n_shadings() {
    // Gold Ink, with its midpoint at 30%, to Leaf Ink at 50%.
    let mut gold = spot_stop(0.0, "Gold Ink", GOLD, 1.0);
    gold.midpoint = 0.3;
    let two = spot_gradient_doc(vec![gold, spot_stop(1.0, "Leaf Ink", LEAF, 0.5)]);
    let out = export(&two, &opts(&two), None, None).unwrap();
    let ps = text(&out);
    assert!(
        ps.contains("%%DocumentCustomColors: (Gold Ink)\n%%+ (Leaf Ink)\n%%CMYKCustomColor: 0 0.2 0.8 0.1 (Gold Ink)\n%%+ 1 0 1 0 (Leaf Ink)\n"),
        "both inks, each list continued right below its comment: {ps}"
    );
    assert!(
        ps.contains(
            "/VCdn0 [/DeviceN [(Gold Ink) cvn (Leaf Ink) cvn ] /DeviceCMYK {2 array astore 0 1 index 1 get 1 mul add \
             0 2 index 0 get 0.2 mul add 0 3 index 0 get 0.8 mul add 3 index 1 get 1 mul add 0 4 index 0 get 0.1 mul add 5 -1 roll pop}] def"
        ),
        "{ps}"
    );
    let page = checked_page(&ps);
    assert!(page.contains("/ShadingType 2 /ColorSpace VCdn0 /Coords") && page.contains("/Bounds [0.3 ]"), "{page}");
    assert!(page.contains("/C0 [1 0] /C1 [0.5 0.25]") && page.contains("/C0 [0.5 0.25] /C1 [0 0.5]"), "the inks through the midpoint: {page}");
    assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{:?}", out.warnings);

    // Gold Ink to 60% process yellow to 40% gray: Yellow, Black and Gold Ink.
    let mixed = spot_gradient_doc(vec![
        spot_stop(0.0, "Gold Ink", GOLD, 1.0),
        GradientStop::new(0.5, Color::cmyk(0.0, 0.0, 0.6, 0.0)),
        GradientStop::new(1.0, Color::Gray { k: 0.4 }),
    ]);
    let out = export(&mixed, &opts(&mixed), None, None).unwrap();
    let ps = text(&out);
    assert!(ps.contains("/VCdn0 [/DeviceN [/Yellow /Black (Gold Ink) cvn ] /DeviceCMYK {3 array astore"), "{ps}");
    let page = checked_page(&ps);
    assert!(page.contains("/C0 [0 0 1] /C1 [0.6 0 0]") && page.contains("/C0 [0.6 0 0] /C1 [0 0.4 0]"), "{page}");
    assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{:?}", out.warnings);

    // Gold Ink 0% to 100% over a constant 30% cyan plate (a DeviceN gradient read from a PDF,
    // #3235): Cyan and Gold Ink.
    let mut over = spot_stop(1.0, "Gold Ink", GOLD, 1.0);
    over.plates = Some([0.3, 0.0, 0.0, 0.0]);
    let plated = spot_gradient_doc(vec![GradientStop::new(0.0, Color::cmyk(0.3, 0.0, 0.0, 0.0)), over]);
    let out = export(&plated, &opts(&plated), None, None).unwrap();
    let ps = text(&out);
    assert!(ps.contains("/VCdn0 [/DeviceN [/Cyan (Gold Ink) cvn ] /DeviceCMYK {2 array astore"), "{ps}");
    assert!(checked_page(&ps).contains("/C0 [0.3 0] /C1 [0.3 1]"), "{ps}");

    // Read back as bands, the tint transforms give each ink's CMYK equivalent.
    for (d, end) in [(&two, [0.5, 0.0, 0.5, 0.0]), (&mixed, [0.0, 0.0, 0.0, 0.4])] {
        let out = export(d, &EpsOptions { compatible_gradients: true, ..opts(d) }, None, None).unwrap();
        let page = checked_page(&text(&out));
        assert!(page.contains("VCdn0 setcolorspace ") && !page.contains("shfill"), "{page}");
        let colors = fill_colors(&import(&out.bytes).unwrap().document);
        assert!(has_cmyk(&colors, [0.0, 0.2, 0.8, 0.1]) && has_cmyk(&colors, end), "{colors:?}");
    }

    // Level 2 has no DeviceN: process colors, with a warning.
    let out = export(&two, &EpsOptions { level: Level::Two, ..opts(&two) }, None, None).unwrap();
    assert!(!text(&out).contains("DeviceN"));
    assert!(out.warnings.iter().any(|w| w.contains("process colors at PostScript Level 2")), "{:?}", out.warnings);
}

/// The warning for RGB and Lab colors written in CMYK beside a spot ink.
const SEPARATED: &str = "written in CMYK, so the spot ink keeps its plate";
/// The warning for a gradient that mixes a spot ink with RGB or Lab colors, or with a spot ink named
/// for a process ink, and leaves the ink out.
const INK_LEFT_OUT: &str = "or with a spot color named for a process ink, are written without the spot ink";

/// How many of `warnings` contain `what`.
fn warned(warnings: &[String], what: &str) -> usize {
    warnings.iter().filter(|w| w.contains(what)).count()
}

/// In an RGB export, a gradient from a spot ink to an RGB or Lab color is a DeviceN shading of the
/// ink and the CMYK amounts of that color, with one warning. An export in CMYK writes the same
/// shading without it.
#[test]
fn spot_gradients_to_rgb_and_lab_stops_keep_the_ink() {
    let source = vectorcraft_color::cms::active();
    for other in [Color::rgb(0.2, 0.7, 0.4), Color::lab(50.0, 40.0, -30.0)] {
        let d = spot_gradient_doc(vec![spot_stop(0.0, "Gold Ink", GOLD, 1.0), GradientStop::new(1.0, other)]);
        let (mut names, mut first, mut last) = (String::new(), String::new(), String::new());
        for (name, v) in ["Cyan", "Magenta", "Yellow", "Black"].into_iter().zip(source.to_cmyk(&other, source.settings().intent)) {
            if v > 0.0 {
                names.push_str(&format!("/{name} "));
                first.push_str("0 ");
                last.push_str(&format!("{} ", crate::ps::num(f64::from(v))));
            }
        }
        assert!(!names.is_empty(), "{other:?} has process ink");
        for cmyk in [false, true] {
            let out = export(&d, &EpsOptions { cmyk, ..opts(&d) }, None, None).unwrap();
            let ps = text(&out);
            let what = format!("{other:?}, cmyk {cmyk}: {:?}\n{ps}", out.warnings);
            assert_eq!(dsc(&ps, "DocumentCustomColors").as_deref(), Some("(Gold Ink)"), "{what}");
            assert!(ps.contains(&format!("/VCdn0 [/DeviceN [{names}(Gold Ink) cvn ] /DeviceCMYK")), "{what}");
            let page = checked_page(&ps);
            assert!(page.contains("/ShadingType 2 /ColorSpace VCdn0 /Coords"), "{what}");
            assert!(page.contains(&format!("/C0 [{first}1] /C1 [{last}0]")), "Gold Ink alone, then {last}of process ink: {what}");
            assert_eq!(warned(&out.warnings, SEPARATED), usize::from(!cmyk), "{what}");
            assert_eq!(warned(&out.warnings, INK_LEFT_OUT), 0, "{what}");
        }
        // Level 2 has no DeviceN: the gradient is in process colors, which its own warning says.
        let out = export(&d, &EpsOptions { level: Level::Two, ..opts(&d) }, None, None).unwrap();
        assert!(!text(&out).contains("/DeviceN"), "{other:?}");
        assert_eq!(warned(&out.warnings, "process colors at PostScript Level 2"), 1, "{:?}", out.warnings);
        assert_eq!(warned(&out.warnings, SEPARATED) + warned(&out.warnings, INK_LEFT_OUT), 0, "{:?}", out.warnings);
    }
}

/// The operands of a gradient from Gold Ink to RGB 0.2, 0.8, 0.4, worked out by hand. In the
/// uncalibrated CMYK space, black is 1 - 0.8 = 0.2, cyan (0.8 - 0.2) / 0.8 = 0.75, magenta 0 and
/// yellow (0.8 - 0.4) / 0.8 = 0.5. At the midpoint each ink is halfway.
#[test]
fn a_spot_gradient_to_an_rgb_stop_is_written_in_the_cmyk_amounts_of_the_active_profile() {
    use vectorcraft_color::cms::{Cms, ColorSettings, DEVICE_CMYK, with_active};
    let settings = ColorSettings { cmyk: DEVICE_CMYK.into(), ..ColorSettings::default() };
    with_active(Arc::new(Cms::new(&settings).unwrap()), || {
        let gold = GradientStop { midpoint: 0.3, ..spot_stop(0.0, "Gold Ink", GOLD, 1.0) };
        let d = spot_gradient_doc(vec![gold, GradientStop::new(1.0, Color::rgb(0.2, 0.8, 0.4))]);
        let ps = text(&export(&d, &opts(&d), None, None).unwrap());
        assert!(ps.contains("/VCdn0 [/DeviceN [/Cyan /Yellow /Black (Gold Ink) cvn ] /DeviceCMYK {4 array astore"), "{ps}");
        let page = checked_page(&ps);
        assert!(page.contains("/Bounds [0.3 ]"), "{page}");
        assert!(page.contains("/C0 [0 0 0 1] /C1 [0.375 0.25 0.1 0.5]"), "{page}");
        assert!(page.contains("/C0 [0.375 0.25 0.1 0.5] /C1 [0.75 0.5 0.2 0]"), "{page}");
        // Read back as bands, the tint transform gives each end's CMYK amounts.
        let out = export(&d, &EpsOptions { compatible_gradients: true, ..opts(&d) }, None, None).unwrap();
        let colors = fill_colors(&import(&out.bytes).unwrap().document);
        assert!(has_cmyk(&colors, [0.0, 0.2, 0.8, 0.1]) && has_cmyk(&colors, [0.75, 0.0, 0.5, 0.2]), "{colors:?}");
    });
}

/// A gradient along or across a stroke that mixes a spot ink with an RGB color has no DeviceN
/// shading and gives a warning. One within the stroke keeps the ink.
#[test]
fn spot_gradients_to_rgb_stops_along_and_across_strokes_leave_the_ink_out() {
    use vectorcraft_doc::StrokeGradientMode;
    for (mode, keeps) in [(StrokeGradientMode::Within, true), (StrokeGradientMode::Along, false), (StrokeGradientMode::Across, false)] {
        let mut d = doc_with(|_| vec![]);
        d.swatches.push(Swatch { name: "Gold Ink".into(), paint: Paint::solid(GOLD), global: true, spot: true });
        let stops = vec![spot_stop(0.0, "Gold Ink", GOLD, 1.0), GradientStop::new(1.0, Color::rgb(0.2, 0.7, 0.4))];
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let mut n = path(&mut d, shapes::ellipse(Rect::new(40.0, 40.0, 160.0, 160.0)), Paint::None, paint, 8.0);
        n.appearance.stroke_mut().unwrap().gradient_mode = mode;
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let out = export(&d, &opts(&d), None, None).unwrap();
        let ps = text(&out);
        assert!(checked_page(&ps).contains("/ShadingType 2"), "{mode:?}: {ps}");
        assert_eq!(ps.contains("/DeviceN ["), keeps, "{mode:?}: {ps}");
        assert_eq!(warned(&out.warnings, SEPARATED), usize::from(keeps), "{mode:?}: {:?}", out.warnings);
        assert_eq!(warned(&out.warnings, INK_LEFT_OUT), usize::from(!keeps), "{mode:?}: {:?}", out.warnings);
    }
}

/// The outline of a square stroked with a gradient of `stops` along or across it (`mode`), in a document with
/// the spot swatches Gold Ink and Leaf Ink.
fn stroked_doc(stops: Vec<GradientStop>, mode: vectorcraft_doc::StrokeGradientMode) -> Document {
    let mut d = doc_with(|_| vec![]);
    d.swatches.extend([spot_swatch("Gold Ink", GOLD), spot_swatch("Leaf Ink", LEAF)]);
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let mut n = path(&mut d, shapes::rectangle(Rect::new(40.0, 40.0, 160.0, 160.0)), Paint::None, paint, 8.0);
    n.appearance.stroke_mut().unwrap().gradient_mode = mode;
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    d
}

/// Each slice of a gradient along or across a stroke is in the spot inks of the whole gradient, with their
/// tints where it ends between two stops and at a midpoint off center. At Level 2 a gradient of one spot ink
/// is a stepped fill in its tints.
#[test]
fn the_slices_of_a_spot_gradient_along_or_across_a_stroke_keep_its_inks() {
    use vectorcraft_doc::StrokeGradientMode::{Across, Along};
    let gold = |offset: f32, tint: f32| spot_stop(offset, "Gold Ink", GOLD, tint);
    let moved = GradientStop { midpoint: 0.25, ..gold(0.0, 1.0) };
    for (case, stops, mode, space, tints) in [
        ("one ink along", vec![gold(0.0, 1.0), gold(1.0, 0.5)], Along, "VCsp0", vec!["/C0 [1] /C1 [0.875]", "/C0 [0.625] /C1 [0.5]"]),
        ("one ink across", vec![moved, gold(1.0, 0.5)], Across, "VCsp0", vec!["/Bounds [0.25 ]", "/C0 [1] /C1 [0.75]", "/C0 [0.75] /C1 [0.5]"]),
        (
            "two inks along",
            vec![gold(0.0, 1.0), spot_stop(1.0, "Leaf Ink", LEAF, 1.0)],
            Along,
            "VCdn0",
            vec!["/C0 [1 0] /C1 [0.75 0.25]", "/C0 [0.75 0.25] /C1 [0.5 0.5]", "/C0 [0.25 0.75] /C1 [0 1]"],
        ),
        (
            "a spot ink and magenta along",
            vec![gold(0.0, 1.0), GradientStop::new(1.0, Color::cmyk(0.0, 1.0, 0.0, 0.0))],
            Along,
            "VCdn0",
            vec!["/C0 [0 1] /C1 [0.25 0.75]", "/C0 [0.5 0.5] /C1 [0.75 0.25]"],
        ),
    ] {
        let d = stroked_doc(stops, mode);
        let out = export(&d, &opts(&d), None, None).unwrap();
        let page = checked_page(&text(&out));
        let missing: Vec<_> = tints.into_iter().filter(|tint| !page.contains(tint)).collect();
        assert!(missing.is_empty(), "{case}: {missing:?} in {page}");
        let shadings = page.matches("/ShadingType 2").count();
        assert!(shadings >= 4, "{case}: {page}");
        assert_eq!(page.matches(&format!("/ColorSpace {space} ")).count(), shadings, "{case}: {page}");
        assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{case}: {:?}", out.warnings);
    }
    // The slices between two spot inks are in RGB there.
    let azure = |offset: f32, tint: f32| spot_stop(offset, "Azure Ink", AZURE, tint);
    let rose = spot_stop(1.0, "Rose Ink", ROSE, 1.0);
    for (stops, rgb) in [(vec![azure(0.0, 1.0), azure(1.0, 0.5)], false), (vec![azure(0.0, 1.0), azure(0.5, 0.5), rose], true)] {
        let mut d = stroked_doc(stops, Along);
        d.swatches.extend([spot_swatch("Azure Ink", AZURE), spot_swatch("Rose Ink", ROSE)]);
        let out = export(&d, &EpsOptions { level: Level::Two, ..opts(&d) }, None, None).unwrap();
        let page = checked_page(&text(&out));
        assert!(page.contains("VCsp0 setcolorspace ") && !page.contains(" k\n"), "{page}");
        assert_eq!(page.contains(" rg\n"), rgb, "{page}");
    }
}

/// Where one color space can't hold the inks of a gradient along a stroke, the slices between two spot stops
/// are in the spot ink, and the others have the colors shown.
#[test]
fn slices_beside_an_rgb_stop_leave_the_spot_ink_out_of_their_own_piece() {
    let gold = |offset: f32, tint: f32| spot_stop(offset, "Gold Ink", GOLD, tint);
    let stops = vec![gold(0.0, 1.0), gold(0.5, 0.5), GradientStop::new(1.0, Color::rgb(0.2, 0.7, 0.4))];
    let d = stroked_doc(stops, vectorcraft_doc::StrokeGradientMode::Along);
    let out = export(&d, &opts(&d), None, None).unwrap();
    let ps = text(&out);
    let page = checked_page(&ps);
    assert!(page.contains("/C0 [1] /C1 [0.75]") && page.contains("/C0 [0.75] /C1 [0.5]"), "{page}");
    assert!(page.contains("/ColorSpace VCsp0 ") && page.contains("/ColorSpace /DeviceRGB "), "{page}");
    assert!(!ps.contains("/DeviceN ["), "{ps}");
}

/// The process inks of an RGB stop count toward the 32 colorants of a DeviceN space, and many RGB
/// stops share one space and one warning.
#[test]
fn spot_gradients_with_rgb_stops_have_one_device_n_space_of_at_most_32_colorants() {
    use vectorcraft_color::cms::{Cms, ColorSettings, DEVICE_CMYK, with_active};
    let settings = ColorSettings { cmyk: DEVICE_CMYK.into(), ..ColorSettings::default() };
    // In the uncalibrated CMYK space this color has cyan, yellow and black.
    let three_inks = Color::rgb(0.2, 0.8, 0.4);
    with_active(Arc::new(Cms::new(&settings).unwrap()), || {
        for (spots, keeps) in [(29, true), (30, false)] {
            let names: Vec<String> = (0..spots).map(|i| format!("Ink {i}")).collect();
            let mut stops: Vec<GradientStop> = names.iter().enumerate().map(|(i, n)| spot_stop(i as f32 / 40.0, n, LEAF, 1.0)).collect();
            stops.push(GradientStop::new(1.0, three_inks));
            let mut d = spot_gradient_doc(stops);
            d.swatches.extend(names.iter().map(|n| Swatch { name: n.clone(), paint: Paint::solid(LEAF), global: true, spot: true }));
            let out = export(&d, &opts(&d), None, None).unwrap();
            let ps = text(&out);
            assert_eq!(ps.contains("/DeviceN [/Cyan /Yellow /Black (Ink 0) cvn "), keeps, "{spots} spot inks: {ps}");
            assert_eq!(warned(&out.warnings, SEPARATED), usize::from(keeps), "{spots} spot inks: {:?}", out.warnings);
            assert_eq!(warned(&out.warnings, "can't share a DeviceN color space"), usize::from(!keeps), "{spots} spot inks: {:?}", out.warnings);
        }
        // 400 stops: Gold Ink and 399 RGB ones, each stretch between two of them one function.
        let mut stops = vec![spot_stop(0.0, "Gold Ink", GOLD, 1.0)];
        stops.extend((1..400).map(|i| GradientStop::new(i as f32 / 399.0, three_inks)));
        let d = spot_gradient_doc(stops);
        let out = export(&d, &opts(&d), None, None).unwrap();
        let ps = text(&out);
        assert_eq!(ps.matches("/DeviceN [").count(), 1, "{ps}");
        assert_eq!(checked_page(&ps).matches("/FunctionType 2").count(), 399, "{ps}");
        assert_eq!(warned(&out.warnings, SEPARATED), 1, "{:?}", out.warnings);
    });
}

#[test]
fn gradients_name_only_the_spot_inks_of_stops_that_color_a_stretch() {
    let black = |offset: f32| GradientStop::new(offset, Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let paper = |offset: f32| GradientStop::new(offset, Color::cmyk(0.0, 0.0, 0.0, 0.0));
    let no_spot_space = |ps: &str| !ps.contains("(Gold Ink) cvn") && !ps.contains("/DeviceN") && !ps.contains("/Separation");
    for level in [Level::Two, Level::Three] {
        // Gold Ink out of order: the stops at 0 and 0.8 cover the stretches next to it, so it
        // colors nothing and has no plate.
        let d = spot_gradient_doc(vec![black(0.0), black(0.8), spot_stop(0.2, "Gold Ink", GOLD, 1.0), black(0.4), black(1.0)]);
        let out = export(&d, &EpsOptions { level, ..opts(&d) }, None, None).unwrap();
        let ps = text(&out);
        assert_eq!(dsc(&ps, "DocumentCustomColors"), None, "{level:?}: {ps}");
        assert!(no_spot_space(&ps), "{level:?}: {ps}");
        assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{level:?}: {:?}", out.warnings);
        checked_page(&ps);
        // Without it, Leaf Ink's tints over paper are a Separation shading.
        let d = spot_gradient_doc(vec![
            spot_stop(0.0, "Leaf Ink", LEAF, 1.0),
            spot_stop(0.8, "Leaf Ink", LEAF, 0.5),
            spot_stop(0.2, "Gold Ink", GOLD, 1.0),
            paper(0.4),
            paper(1.0),
        ]);
        let ps = text(&export(&d, &EpsOptions { level, ..opts(&d) }, None, None).unwrap());
        assert_eq!(dsc(&ps, "DocumentCustomColors").as_deref(), Some("(Leaf Ink)"), "{level:?}: {ps}");
        assert!(ps.contains("/VCsp0 [/Separation (Leaf Ink) cvn /DeviceCMYK") && !ps.contains("(Gold Ink) cvn"), "{level:?}: {ps}");
        checked_page(&ps);
        // An RGB stop out of order colors nothing either, so it keeps no ink out.
        let d = spot_gradient_doc(vec![
            spot_stop(0.0, "Gold Ink", GOLD, 1.0),
            spot_stop(0.8, "Gold Ink", GOLD, 0.5),
            GradientStop::new(0.2, Color::rgb(0.0, 1.0, 0.0)),
            paper(0.4),
            paper(1.0),
        ]);
        let out = export(&d, &EpsOptions { level, ..opts(&d) }, None, None).unwrap();
        let ps = text(&out);
        assert!(ps.contains("/VCsp0 [/Separation (Gold Ink) cvn /DeviceCMYK"), "{level:?}: {ps}");
        assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{level:?}: {:?}", out.warnings);
        // Gold Ink at a tint of 0 prints no ink.
        let d = spot_gradient_doc(vec![spot_stop(0.0, "Gold Ink", GOLD, 0.0), black(1.0)]);
        let ps = text(&export(&d, &EpsOptions { level, ..opts(&d) }, None, None).unwrap());
        assert_eq!(dsc(&ps, "DocumentCustomColors"), None, "{level:?}: {ps}");
        assert!(no_spot_space(&ps), "{level:?}: {ps}");
    }
    // Gold Ink at a tint of 0 over a 30% cyan plate (a DeviceN gradient read from a PDF) keeps
    // its process plate in the same space.
    let plated = GradientStop { plates: Some([0.3, 0.0, 0.0, 0.0]), ..spot_stop(1.0, "Gold Ink", GOLD, 0.0) };
    let d = spot_gradient_doc(vec![GradientStop::new(0.0, Color::cmyk(0.3, 0.0, 0.0, 0.0)), plated]);
    let ps = text(&export(&d, &opts(&d), None, None).unwrap());
    assert!(ps.contains("/VCdn0 [/DeviceN [/Cyan (Gold Ink) cvn ] /DeviceCMYK") && checked_page(&ps).contains("/C0 [0.3 0] /C1 [0.3 0]"), "{ps}");
    // EPS leaves stop opacity out, so a clear Gold Ink stop between clear stops is written opaque
    // and keeps its plate.
    let clear = |s: GradientStop| GradientStop { opacity: 0.0, ..s };
    let d = spot_gradient_doc(vec![black(0.0), clear(black(0.2)), clear(spot_stop(0.4, "Gold Ink", GOLD, 1.0)), clear(black(0.6)), black(1.0)]);
    let ps = text(&export(&d, &opts(&d), None, None).unwrap());
    assert_eq!(dsc(&ps, "DocumentCustomColors").as_deref(), Some("(Gold Ink)"), "{ps}");
    assert!(ps.contains("/VCdn0 [/DeviceN [/Black (Gold Ink) cvn ] /DeviceCMYK"), "{ps}");
}

#[test]
fn spot_inks_named_all_or_none_are_written_under_names_of_their_own() {
    let rect = |d: &mut Document, fill: &str, stroke: &str| {
        let solid = |name: &str| Paint::Solid { color: GOLD, swatch: Some(name.into()), tint: 1.0 };
        path(d, shapes::rectangle(Rect::new(50.0, 60.0, 150.0, 100.0)), solid(fill), solid(stroke), 2.0)
    };
    for (name, colorant) in [("All", "All Spot"), ("None", "None Spot")] {
        // A fill of the spot ink and a Registration stroke.
        let mut d = doc_with(|_| vec![]);
        d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(GOLD), global: true, spot: true });
        let n = rect(&mut d, name, vectorcraft_color::swatch::REGISTRATION);
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let ps = text(&export(&d, &opts(&d), None, None).unwrap());
        assert_eq!(dsc(&ps, "DocumentCustomColors"), Some(format!("({colorant})")), "{ps}");
        assert_eq!(dsc(&ps, "CMYKCustomColor"), Some(format!("0 0.2 0.8 0.1 ({colorant})")), "{ps}");
        assert!(ps.contains(&format!("[/Separation ({colorant}) cvn /DeviceCMYK {{dup 0 mul")), "{name}: {ps}");
        assert!(ps.contains("[/Separation /All /DeviceCMYK {dup dup dup}]"), "Registration prints on every plate: {ps}");
        assert!(!ps.contains(&format!("({name}) cvn")), "{name}: {ps}");
        checked_page(&ps);

        // In a gradient with another spot ink, the DeviceN space has the same colorant.
        let mut d = spot_gradient_doc(vec![spot_stop(0.0, "Gold Ink", GOLD, 1.0), spot_stop(1.0, name, LEAF, 1.0)]);
        d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(LEAF), global: true, spot: true });
        let out = export(&d, &opts(&d), None, None).unwrap();
        let ps = text(&out);
        assert!(ps.contains(&format!("/VCdn0 [/DeviceN [(Gold Ink) cvn ({colorant}) cvn ] /DeviceCMYK")), "{name}: {ps}");
        assert!(ps.contains(&format!("%%DocumentCustomColors: (Gold Ink)\n%%+ ({colorant})\n")), "{name}: {ps}");
        assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{:?}", out.warnings);
    }

    // A spot swatch already named All Spot keeps its name, and All is numbered past it.
    let mut d = doc_with(|_| vec![]);
    for name in ["All", "All Spot"] {
        d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(GOLD), global: true, spot: true });
    }
    let n = rect(&mut d, "All", "All Spot");
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let ps = text(&export(&d, &opts(&d), None, None).unwrap());
    assert!(ps.contains("[/Separation (All Spot 2) cvn ") && ps.contains("[/Separation (All Spot) cvn "), "{ps}");
    assert!(ps.contains("%%DocumentCustomColors: (All Spot 2)\n%%+ (All Spot)\n"), "{ps}");
}

/// [`spot_gradient_doc`] with a spot swatch `name` of the color of Leaf Ink in place of the
/// document's swatch of that name.
fn plate_named_doc(name: &str, stops: Vec<GradientStop>) -> Document {
    let mut d = spot_gradient_doc(stops);
    d.swatches.retain(|s| s.name != name);
    d.swatches.push(spot_swatch(name, LEAF));
    d
}

/// A spot ink named for a process plate prints on that plate, layered over the stop's own amount
/// of it, and Gold Ink keeps its plate beside it.
#[test]
fn a_spot_ink_named_for_a_process_plate_joins_that_plate_in_a_gradient() {
    let gold = || spot_stop(0.0, "Gold Ink", GOLD, 1.0);
    for name in ["Cyan", "Black"] {
        let d = plate_named_doc(name, vec![gold(), spot_stop(1.0, name, LEAF, 0.5)]);
        let out = export(&d, &opts(&d), None, None).unwrap();
        let ps = text(&out);
        assert!(ps.contains(&format!("/VCdn0 [/DeviceN [/{name} (Gold Ink) cvn ] /DeviceCMYK {{2 array astore")), "{name}: {ps}");
        assert!(checked_page(&ps).contains("/C0 [0 1] /C1 [0.5 0]"), "{name}: {ps}");
        assert!(!ps.contains(&format!("({name}) cvn")), "{name} has no plate of its own: {ps}");
        assert_eq!(dsc(&ps, "DocumentCustomColors").as_deref(), Some("(Gold Ink)"), "{name}: {ps}");
        assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{name}: {:?}", out.warnings);
        // Level 2 has no DeviceN, and Gold Ink needs one.
        let out = export(&d, &EpsOptions { level: Level::Two, ..opts(&d) }, None, None).unwrap();
        assert!(!text(&out).contains("/DeviceN") && !text(&out).contains("/Separation"), "{name}");
        assert_eq!(warned(&out.warnings, "process colors at PostScript Level 2"), 1, "{name}: {:?}", out.warnings);
    }
    // 50% over a cyan plate of 50% covers 75%, and magenta comes from a process stop.
    let over = GradientStop { plates: Some([0.5, 0.0, 0.0, 0.0]), ..spot_stop(0.5, "Cyan", LEAF, 0.5) };
    let d = plate_named_doc("Cyan", vec![gold(), over, GradientStop::new(1.0, Color::cmyk(0.0, 0.6, 0.0, 0.0))]);
    let ps = text(&export(&d, &opts(&d), None, None).unwrap());
    assert!(ps.contains("/VCdn0 [/DeviceN [/Cyan /Magenta (Gold Ink) cvn ] /DeviceCMYK {3 array astore"), "{ps}");
    let page = checked_page(&ps);
    assert!(page.contains("/C0 [0 0 1] /C1 [0.75 0 0]") && page.contains("/C0 [0.75 0 0] /C1 [0 0.6 0]"), "{page}");
    // The match is exact: this swatch has a plate of its own.
    let d = plate_named_doc("cyan", vec![gold(), spot_stop(1.0, "cyan", LEAF, 1.0)]);
    let ps = text(&export(&d, &opts(&d), None, None).unwrap());
    assert!(ps.contains("/VCdn0 [/DeviceN [(Gold Ink) cvn (cyan) cvn ] /DeviceCMYK"), "{ps}");
}

/// Mixed with process colors alone, a spot ink named for a process plate needs no spot plate: the
/// gradient is in process inks at both levels, without a warning.
#[test]
fn a_spot_ink_named_for_a_process_plate_and_process_colors_are_process_inks_at_both_levels() {
    let d = plate_named_doc("Cyan", vec![spot_stop(0.0, "Cyan", LEAF, 0.5), GradientStop::new(1.0, Color::cmyk(0.2, 0.0, 0.6, 0.0))]);
    for level in [Level::Two, Level::Three] {
        let out = export(&d, &EpsOptions { level, compatible_gradients: true, ..opts(&d) }, None, None).unwrap();
        let ps = text(&out);
        assert!(!ps.contains("/DeviceN"), "{level:?}: {ps}");
        assert!(!ps.contains("/Separation") && dsc(&ps, "DocumentCustomColors").is_none(), "{level:?}: {ps}");
        assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{level:?}: {:?}", out.warnings);
        let colors = fill_colors(&import(&out.bytes).unwrap().document);
        assert!(has_cmyk(&colors, [0.5, 0.0, 0.0, 0.0]) && has_cmyk(&colors, [0.2, 0.0, 0.6, 0.0]), "{level:?}: {colors:?}");
    }
}

/// In an RGB export, an RGB or Lab stop mixed with a spot ink named for a process plate is written
/// in its CMYK amounts, with one warning. An export in CMYK writes the same shading without it.
#[test]
fn rgb_and_lab_stops_mixed_with_a_spot_ink_named_for_a_process_plate_are_written_in_cmyk() {
    let source = vectorcraft_color::cms::active();
    for other in [Color::rgb(0.2, 0.7, 0.4), Color::lab(50.0, 40.0, -30.0)] {
        let d = plate_named_doc("Cyan", vec![spot_stop(0.0, "Cyan", LEAF, 0.5), GradientStop::new(1.0, other)]);
        let amounts = source.to_cmyk(&other, source.settings().intent);
        let [c, m, y, k] = amounts.map(|v| crate::ps::num(f64::from(v)));
        for (level, cmyk) in [(Level::Two, false), (Level::Two, true), (Level::Three, false), (Level::Three, true)] {
            let out = export(&d, &EpsOptions { level, cmyk, ..opts(&d) }, None, None).unwrap();
            let ps = text(&out);
            let what = format!("{other:?}, {level:?}, cmyk {cmyk}: {:?}\n{ps}", out.warnings);
            assert!(!ps.contains("/DeviceN") && !ps.contains("/Separation"), "{what}");
            assert_eq!(warned(&out.warnings, SEPARATED), usize::from(!cmyk), "{what}");
            assert_eq!(warned(&out.warnings, "spot"), usize::from(!cmyk), "{what}");
            if level == Level::Three {
                assert!(checked_page(&ps).contains(&format!("/C0 [0.5 0 0 0] /C1 [{c} {m} {y} {k}]")), "{what}");
            } else {
                let colors = fill_colors(&import(&out.bytes).unwrap().document);
                assert!(has_cmyk(&colors, [0.5, 0.0, 0.0, 0.0]) && has_cmyk(&colors, amounts), "{colors:?}: {what}");
            }
        }
    }
}

/// A stop without ink linked to such a swatch leaves an RGB export's gradient in RGB.
#[test]
fn rgb_export_keeps_stored_colors_beside_a_zero_coverage_cyan_stop() {
    let cyan = GradientStop { swatch: Some("Cyan".into()), tint: 0.0, plates: Some([0.0; 4]), ..GradientStop::new(0.0, Color::rgb(1.0, 1.0, 1.0)) };
    let d = plate_named_doc("Cyan", vec![cyan, GradientStop::new(1.0, Color::rgb(0.2, 0.7, 0.4))]);
    let out = export(&d, &EpsOptions { level: Level::Three, cmyk: false, ..opts(&d) }, None, None).unwrap();
    let page = checked_page(&text(&out));
    assert!(page.contains("/ColorSpace /DeviceRGB") && page.contains("/C0 [1 1 1] /C1 [0.2 0.7 0.4]"), "{page}");
    assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{:?}", out.warnings);
}

/// A gradient of that ink alone is a Separation shading with the ink's own color, as its fills are.
#[test]
fn a_gradient_of_one_spot_ink_named_for_a_process_plate_keeps_the_color_of_the_ink() {
    let d = plate_named_doc("Cyan", vec![spot_stop(0.0, "Cyan", LEAF, 1.0), spot_stop(1.0, "Cyan", LEAF, 0.2)]);
    for level in [Level::Two, Level::Three] {
        let out = export(&d, &EpsOptions { level, compatible_gradients: true, ..opts(&d) }, None, None).unwrap();
        let ps = text(&out);
        assert!(ps.contains("/VCsp0 [/Separation (Cyan) cvn /DeviceCMYK") && !ps.contains("/DeviceN"), "{level:?}: {ps}");
        assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{level:?}: {:?}", out.warnings);
        let colors = fill_colors(&import(&out.bytes).unwrap().document);
        assert!(has_cmyk(&colors, [1.0, 0.0, 1.0, 0.0]), "{level:?}: {colors:?}");
    }
    // Process plates of a stop are other ink, so the gradient is in process inks: 50% over a cyan
    // plate of 50% covers 75%.
    let over = GradientStop { plates: Some([0.5, 0.0, 0.0, 0.0]), ..spot_stop(1.0, "Cyan", LEAF, 0.5) };
    let d = plate_named_doc("Cyan", vec![spot_stop(0.0, "Cyan", LEAF, 1.0), over]);
    let ps = text(&export(&d, &opts(&d), None, None).unwrap());
    assert!(!ps.contains("/Separation") && !ps.contains("/DeviceN"), "{ps}");
    assert!(checked_page(&ps).contains("/C0 [1 0 0 0] /C1 [0.75 0 0 0]"), "{ps}");
    // At 0% with empty process plates it prints no ink, whatever color the stops store.
    let bare =
        |offset: f32, name: &str| GradientStop { swatch: Some(name.into()), tint: 0.0, plates: Some([0.0; 4]), ..GradientStop::new(offset, LEAF) };
    let d = plate_named_doc("Cyan", vec![bare(0.0, "Cyan"), bare(1.0, "Cyan")]);
    let ps = text(&export(&d, &opts(&d), None, None).unwrap());
    assert!(checked_page(&ps).contains("/C0 [0 0 0 0] /C1 [0 0 0 0]"), "{ps}");
    // Next to a stop of another such ink that prints nothing, it is still the only ink.
    let mut d = plate_named_doc("Cyan", vec![spot_stop(0.0, "Cyan", LEAF, 1.0), bare(1.0, "Magenta")]);
    d.swatches.retain(|s| s.name != "Magenta");
    d.swatches.push(spot_swatch("Magenta", GOLD));
    let ps = text(&export(&d, &opts(&d), None, None).unwrap());
    assert!(ps.contains("/VCsp0 [/Separation (Cyan) cvn /DeviceCMYK") && !ps.contains("/DeviceN"), "{ps}");
}

/// A stop of Gold Ink at 0% with empty process plates adds no ink: beside a spot ink named for a
/// process plate that ink is still the only one, and beside an RGB stop an RGB export keeps the
/// colors the stops store.
#[test]
fn a_spot_stop_with_empty_process_plates_adds_no_ink() {
    let bare = GradientStop { tint: 0.0, plates: Some([0.0; 4]), ..spot_stop(1.0, "Gold Ink", Color::rgb(1.0, 1.0, 1.0), 1.0) };
    let d = plate_named_doc("Cyan", vec![spot_stop(0.0, "Cyan", LEAF, 1.0), bare.clone()]);
    let out = export(&d, &opts(&d), None, None).unwrap();
    let ps = text(&out);
    assert!(ps.contains("/VCsp0 [/Separation (Cyan) cvn /DeviceCMYK") && !ps.contains("/DeviceN"), "{ps}");
    assert_eq!(dsc(&ps, "DocumentCustomColors").as_deref(), Some("(Cyan)"), "{ps}");
    // Beside a process color, whatever color the stop stores.
    let stored = GradientStop { color: LEAF, ..bare.clone() };
    let d = spot_gradient_doc(vec![GradientStop::new(0.0, Color::cmyk(0.2, 0.0, 0.6, 0.0)), stored]);
    let ps = text(&export(&d, &opts(&d), None, None).unwrap());
    assert!(!ps.contains("/DeviceN") && !ps.contains("/Separation"), "{ps}");
    assert!(checked_page(&ps).contains("/C0 [0.2 0 0.6 0] /C1 [0 0 0 0]"), "{ps}");
    let d = spot_gradient_doc(vec![GradientStop::new(0.0, Color::rgb(0.2, 0.7, 0.4)), bare]);
    let out = export(&d, &EpsOptions { level: Level::Three, cmyk: false, ..opts(&d) }, None, None).unwrap();
    let page = checked_page(&text(&out));
    assert!(page.contains("/ColorSpace /DeviceRGB") && page.contains("/C0 [0.2 0.7 0.4] /C1 [1 1 1]"), "{page}");
    assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{:?}", out.warnings);
}

/// The process ink that a spot ink named for its plate prints on counts toward the 32 colorants.
#[test]
fn a_spot_ink_named_for_a_process_plate_counts_toward_the_32_colorants() {
    for (spots, keeps) in [(31, true), (32, false)] {
        let names: Vec<String> = (0..spots).map(|i| format!("Ink {i}")).collect();
        let mut stops: Vec<GradientStop> = names.iter().enumerate().map(|(i, n)| spot_stop(i as f32 / 40.0, n, LEAF, 1.0)).collect();
        stops.push(spot_stop(1.0, "Cyan", LEAF, 1.0));
        let mut d = plate_named_doc("Cyan", stops);
        d.swatches.extend(names.iter().map(|n| spot_swatch(n, LEAF)));
        let out = export(&d, &opts(&d), None, None).unwrap();
        let ps = text(&out);
        assert_eq!(ps.contains("/DeviceN [/Cyan (Ink 0) cvn "), keeps, "{spots} spot inks: {ps}");
        assert_eq!(warned(&out.warnings, "can't share a DeviceN color space"), usize::from(!keeps), "{spots} spot inks: {:?}", out.warnings);
    }
}

/// Without a solid color, a swatch named for a process plate is no ink: a gradient linked to it is
/// in the colors its stops store.
#[test]
fn a_gradient_of_a_plate_named_swatch_without_a_solid_color_keeps_its_stored_colors() {
    let link = spot_stop(1.0, "Cyan", LEAF, 1.0);
    for first in [spot_stop(0.0, "Gold Ink", GOLD, 1.0), GradientStop::new(0.0, GOLD)] {
        let mut d = plate_named_doc("Cyan", vec![first, link.clone()]);
        d.swatches.iter_mut().find(|s| s.name == "Cyan").unwrap().paint = Paint::None;
        let out = export(&d, &opts(&d), None, None).unwrap();
        let ps = text(&out);
        assert!(!ps.contains("/DeviceN") && !ps.contains("/Separation"), "{ps}");
        assert!(checked_page(&ps).contains("/C0 [0 0.2 0.8 0.1] /C1 [1 0 1 0]"), "{ps}");
        assert_eq!(warned(&out.warnings, "can't share a DeviceN color space"), 1, "{:?}", out.warnings);
    }
}

#[test]
fn a_zero_tint_stop_of_a_plate_named_swatch_without_a_solid_color_adds_no_ink() {
    let link = GradientStop { swatch: Some("Cyan".into()), tint: 0.0, plates: None, ..GradientStop::new(1.0, LEAF) };
    let mut d = plate_named_doc("Cyan", vec![spot_stop(0.0, "Gold Ink", GOLD, 1.0), link]);
    d.swatches.iter_mut().find(|s| s.name == "Cyan").unwrap().paint = Paint::None;
    let out = export(&d, &opts(&d), None, None).unwrap();
    let ps = text(&out);
    assert!(ps.contains("/VCsp0 [/Separation (Gold Ink) cvn /DeviceCMYK") && !ps.contains("/DeviceN"), "{ps}");
    let page = checked_page(&ps);
    assert!(page.contains("/ShadingType 2 /ColorSpace VCsp0 /Coords"), "{page}");
    assert!(page.contains("/C0 [1] /C1 [0]"), "{page}");
}

/// Along and across a stroke, a mix with a spot ink named for a process plate keeps the colors
/// shown, with a warning. Within the stroke it is in the inks.
#[test]
fn gradients_with_a_spot_ink_named_for_a_process_plate_keep_their_colors_along_and_across_strokes() {
    use vectorcraft_doc::StrokeGradientMode;
    for (mode, inks) in [(StrokeGradientMode::Within, true), (StrokeGradientMode::Along, false), (StrokeGradientMode::Across, false)] {
        let mut d = doc_with(|_| vec![]);
        d.swatches.retain(|s| s.name != "Cyan");
        d.swatches.push(spot_swatch("Cyan", LEAF));
        let stops = vec![spot_stop(0.0, "Cyan", LEAF, 1.0), GradientStop::new(1.0, Color::cmyk(0.0, 0.6, 0.0, 0.0))];
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let mut n = path(&mut d, shapes::ellipse(Rect::new(40.0, 40.0, 160.0, 160.0)), Paint::None, paint, 8.0);
        n.appearance.stroke_mut().unwrap().gradient_mode = mode;
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let out = export(&d, &opts(&d), None, None).unwrap();
        let ps = text(&out);
        assert!(checked_page(&ps).contains("/ShadingType 2"), "{mode:?}: {ps}");
        assert_eq!(checked_page(&ps).contains("/C0 [1 0 0 0] /C1 [0 0.6 0 0]"), inks, "{mode:?}: {ps}");
        assert_eq!(warned(&out.warnings, INK_LEFT_OUT), usize::from(!inks), "{mode:?}: {:?}", out.warnings);
    }
}

const AZURE: Color = Color::Rgb { r: 0.2, g: 0.6, b: 0.9 };
const ROSE: Color = Color::Rgb { r: 0.9, g: 0.3, b: 0.4 };

fn spot_swatch(name: &str, color: Color) -> Swatch {
    Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true }
}

/// A document with spot swatch `name` of `color`, a rectangle filled with `tint` of it, and one
/// filled with the same color without a link to the swatch.
fn spot_and_plain_doc(name: &str, color: Color, tint: f32) -> Document {
    let mut d = doc_with(|d| {
        let mut rect = |y: f64, fill: Paint| path(d, shapes::rectangle(Rect::new(20.0, y, 180.0, y + 40.0)), fill, Paint::None, 0.0);
        let plain = color.tinted(tint);
        vec![rect(20.0, Paint::Solid { color: plain, swatch: Some(name.into()), tint }), rect(100.0, Paint::solid(plain))]
    });
    d.swatches.retain(|s| s.name != name);
    d.swatches.push(spot_swatch(name, color));
    d
}

/// Whether `color` is RGB `want`, to within rounding.
fn is_rgb(color: Color, want: [f32; 3]) -> bool {
    matches!(color, Color::Rgb { r, g, b } if [r, g, b].iter().zip(want).all(|(a, b)| (a - b).abs() < 2e-3))
}

#[test]
fn a_spot_ink_defined_in_rgb_has_the_color_of_a_plain_fill_in_an_rgb_document() {
    for level in [Level::Two, Level::Three] {
        for tint in [1.0, 0.4] {
            let d = spot_and_plain_doc("Azure Ink", AZURE, tint);
            let out = export(&d, &EpsOptions { level, ..opts(&d) }, None, None).unwrap();
            let ps = text(&out);
            assert!(ps.contains("/VCsp0 [/Separation (Azure Ink) cvn /DeviceRGB {"), "{ps}");
            assert_eq!(dsc(&ps, "DocumentCustomColors").as_deref(), Some("(Azure Ink)"), "still an ink of its own");
            let colors = fill_colors(&import(&out.bytes).unwrap().document);
            let [spot, plain] = colors[..] else { panic!("two fills: {colors:?}") };
            let Color::Rgb { r, g, b } = plain else { panic!("the plain fill is RGB: {plain:?}") };
            assert!(is_rgb(spot, [r, g, b]), "{level:?} at {tint}: {spot:?}, plain {plain:?}");
        }
    }
    // Plain Lab fills are written in RGB here, so a Lab ink has their color too.
    let d = spot_and_plain_doc("Lab Ink", Color::Lab { l: 55.0, a: 30.0, b: -20.0 }, 1.0);
    let colors = fill_colors(&import(&export(&d, &opts(&d), None, None).unwrap().bytes).unwrap().document);
    let [spot, Color::Rgb { r, g, b }] = colors[..] else { panic!("two fills, the plain one RGB: {colors:?}") };
    assert!(is_rgb(spot, [r, g, b]), "{colors:?}");
}

#[test]
fn a_spot_ink_whose_plain_fill_is_not_rgb_keeps_its_cmyk_alternate() {
    let cmyk = |d: &Document, o: EpsOptions, why: &str| {
        let ps = text(&export(d, &o, None, None).unwrap());
        assert!(ps.contains(") cvn /DeviceCMYK {dup ") && !ps.contains(") cvn /DeviceRGB"), "{why}: {ps}");
    };
    let azure = spot_and_plain_doc("Azure Ink", AZURE, 1.0);
    cmyk(&azure, EpsOptions { cmyk: true, ..opts(&azure) }, "RGB colors written as CMYK");
    let mut d = azure;
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    cmyk(&d, opts(&d), "a CMYK document");
    let d = spot_and_plain_doc("Cyan", AZURE, 1.0);
    cmyk(&d, opts(&d), "an ink that prints on a process plate");
    let d = spot_and_plain_doc("Gold Ink", GOLD, 1.0);
    cmyk(&d, opts(&d), "an ink defined in CMYK");
    let mut d = spot_and_plain_doc("Lab Ink", Color::Lab { l: 55.0, a: 30.0, b: -20.0 }, 1.0);
    d.spot_use_lab = false;
    cmyk(&d, opts(&d), "a Lab ink that uses its CMYK values");
}

#[test]
fn a_device_n_space_has_an_rgb_alternate_only_when_every_ink_has_one() {
    let doc = |stops: Vec<GradientStop>| {
        let mut d = spot_gradient_doc(stops);
        d.swatches.extend([spot_swatch("Azure Ink", AZURE), spot_swatch("Rose Ink", ROSE)]);
        d
    };
    let azure = || spot_stop(0.0, "Azure Ink", AZURE, 1.0);
    let d = doc(vec![azure(), spot_stop(1.0, "Rose Ink", ROSE, 1.0)]);
    let ps = text(&export(&d, &opts(&d), None, None).unwrap());
    assert!(ps.contains("/VCdn0 [/DeviceN [(Azure Ink) cvn (Rose Ink) cvn ] /DeviceRGB {2 array astore"), "{ps}");
    assert!(checked_page(&ps).contains("/C0 [1 0] /C1 [0 1]"), "{ps}");
    // Read back as bands: each ink's own color at its end, and halfway the light that half of one
    // ink and half of the other leave.
    let out = export(&d, &EpsOptions { compatible_gradients: true, ..opts(&d) }, None, None).unwrap();
    let bands = import(&out.bytes).unwrap().document;
    // The rectangle runs from 20 to 180 across.
    for (x, want) in [(20.5, [0.2, 0.6, 0.9]), (100.0, [0.6 * 0.95, 0.8 * 0.65, 0.95 * 0.7]), (179.5, [0.9, 0.3, 0.4])] {
        let color = color_at(&bands, Point::new(x, 70.0));
        let near = matches!(color, Some(Color::Rgb { r, g, b }) if [r, g, b].iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-2));
        assert!(near, "at {x}: {color:?}, not {want:?}");
    }

    // With a process ink, or a spot ink defined in CMYK, the inks share a CMYK alternate.
    for (last, colorants) in [
        (GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.6, 0.0)), "/Yellow (Azure Ink) cvn "),
        (spot_stop(1.0, "Gold Ink", GOLD, 1.0), "(Azure Ink) cvn (Gold Ink) cvn "),
    ] {
        let d = doc(vec![azure(), last]);
        let ps = text(&export(&d, &opts(&d), None, None).unwrap());
        assert!(ps.contains(&format!("/VCdn0 [/DeviceN [{colorants}] /DeviceCMYK {{2 array astore")), "{ps}");
        checked_page(&ps);
    }
}

/// The tint transform of two spot inks with an RGB alternate multiplies the light each leaves, so
/// the colors between two stops are not the mix of the stops' colors. The reader keeps them.
#[test]
fn a_gradient_between_two_spot_inks_defined_in_rgb_opens_with_its_colors_between_the_stops() {
    let (navy, moss) = (Color::rgb(0.0, 0.0, 0.3), Color::rgb(0.0, 0.3, 0.0));
    let read = |gradient: Gradient| {
        let mut d = spot_gradient_doc_of(gradient);
        d.swatches.extend([spot_swatch("Navy Ink", navy), spot_swatch("Moss Ink", moss)]);
        let out = export(&d, &opts(&d), None, None).unwrap();
        let ps = text(&out);
        assert!(ps.contains("/DeviceN [") && checked_page(&ps).contains("shfill"), "{ps}");
        let mut gradients: Vec<Gradient> = fill_paints(&import(&out.bytes).unwrap().document)
            .into_iter()
            .filter_map(|p| if let Paint::Gradient(g) = p { Some(g.gradient) } else { None })
            .collect();
        assert_eq!(gradients.len(), 1, "{gradients:?}");
        gradients.remove(0)
    };
    let near = |g: &Gradient, t: f32, want: [f32; 3]| {
        let (color, _) = g.sample(t);
        assert!(is_rgb(color, want), "{:?} at {t}: {color:?}, not {want:?}", g.kind);
    };
    for kind in [GradientKind::Linear, GradientKind::Radial] {
        // Halfway, half of each ink leaves 0.5 × 0.5, 0.5 × 0.65 and 0.65 × 0.5 of the light.
        let g = read(Gradient::new(kind, vec![spot_stop(0.0, "Navy Ink", navy, 1.0), spot_stop(1.0, "Moss Ink", moss, 1.0)]));
        near(&g, 0.0, [0.0, 0.0, 0.3]);
        near(&g, 0.5, [0.25, 0.325, 0.325]);
        near(&g, 1.0, [0.0, 0.3, 0.0]);
    }
    // A stretch in one ink stays two stops, the hard change after it stays hard, and a short
    // stretch keeps its colors away from its middle too.
    let stops = vec![
        spot_stop(0.0, "Navy Ink", navy, 1.0),
        spot_stop(0.5, "Navy Ink", navy, 0.5),
        spot_stop(0.5, "Navy Ink", navy, 1.0),
        spot_stop(0.5625, "Moss Ink", moss, 1.0),
    ];
    let g = read(Gradient::new(GradientKind::Linear, stops));
    let offsets: Vec<f32> = g.stops.iter().map(|s| s.offset).collect();
    assert!(offsets.starts_with(&[0.0, 0.5, 0.5]) && offsets[3] > 0.5, "{offsets:?}");
    assert!(is_rgb(g.stops[1].color, [0.5, 0.5, 0.65]) && is_rgb(g.stops[2].color, [0.0, 0.0, 0.3]), "{:?}", g.stops);
    // A quarter of the way, 0.75 of Navy Ink and 0.25 of Moss Ink.
    near(&g, 0.515625, [0.25 * 0.75, 0.25 * 0.825, 0.475 * 0.75]);
    // With CMYK alternates the inks add up, so the colors are the mix of the stops' colors.
    let g = read(Gradient::new(GradientKind::Linear, vec![spot_stop(0.0, "Gold Ink", GOLD, 1.0), spot_stop(1.0, "Leaf Ink", LEAF, 0.5)]));
    assert_eq!(g.stops.len(), 2, "{:?}", g.stops);
}

/// Level 2 writes a gradient between two spot inks in process colors, and Level 3 in a DeviceN
/// space. All along it both show the inks printed over each other, as the document does, for inks
/// defined in RGB or Lab. For inks defined in CMYK Level 2 does too, and Level 3 has the even mix of
/// the inks' amounts.
#[test]
fn a_gradient_between_two_spot_inks_has_the_same_middle_at_both_levels() {
    let (navy, moss) = (Color::rgb(0.0, 0.0, 0.3), Color::rgb(0.0, 0.3, 0.0));
    let channels = |c: Color| match c {
        Color::Rgb { r, g, b } => vec![r, g, b],
        Color::Cmyk { c, m, y, k } => vec![c, m, y, k],
        _ => vec![],
    };
    let near = |a: &[f32], b: &[f32]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 2e-2);
    // Points of the rectangle near the start, halfway and near the end, and between them.
    let across = |xs: [f64; 5]| xs.map(|x| Point::new(x, 70.0));
    let around = [0.01, 0.25, 0.5, 0.75, 0.99].map(|t: f64| Point::new(100.0, 70.0) + 30.0 * Vec2::from_angle(t * std::f64::consts::TAU));
    for (kind, points) in [
        (GradientKind::Linear, across([21.0, 60.0, 100.0, 140.0, 179.0])),
        (GradientKind::Radial, across([101.0, 120.0, 140.0, 160.0, 179.0])),
        (GradientKind::Conic, around),
    ] {
        for level in [Level::Two, Level::Three] {
            let bands = |stops: Vec<GradientStop>| {
                let mut d = spot_gradient_doc_of(Gradient::new(kind, stops));
                d.swatches.extend([spot_swatch("Navy Ink", navy), spot_swatch("Moss Ink", moss)]);
                let out = export(&d, &EpsOptions { level, compatible_gradients: true, ..opts(&d) }, None, None).unwrap();
                assert_eq!(text(&out).contains("/DeviceN ["), level == Level::Three, "{kind:?} at {level:?}");
                (import(&out.bytes).unwrap().document, d)
            };
            let (read, d) = bands(vec![spot_stop(0.0, "Navy Ink", navy, 1.0), spot_stop(1.0, "Moss Ink", moss, 1.0)]);
            let Some(Paint::Gradient(g)) = fill_paints(&d).pop() else { panic!("the document has the gradient") };
            let shown = vectorcraft_doc::inks::shown_gradient(&d, &g.gradient).unwrap();
            assert!(is_rgb(shown.sample(0.5).0, [0.25, 0.325, 0.325]), "the document's middle: {shown:?}");
            let geom = g.resolve(Rect::new(20.0, 20.0, 180.0, 120.0));
            let offsets = points.map(|p| geom.param_at(kind, p) as f32);
            assert!(near(&offsets, &[0.01, 0.25, 0.5, 0.75, 0.99]), "{kind:?}: {offsets:?}");
            let holds = |read: &Document, want: &dyn Fn(f32) -> Vec<f32>| {
                for (p, t) in points.iter().zip(offsets) {
                    let color = color_at(read, *p).map(channels).unwrap_or_default();
                    assert!(near(&color, &want(t)), "{kind:?} at {level:?}, {t}: {color:?}, not {:?}", want(t));
                }
            };
            holds(&read, &|t| channels(shown.sample(t).0));

            // Two Lab inks multiply their light (X, Y and Z), and the file has the canvas's RGB colors.
            // So it does where that light is past the range of b, and where a third ink, defined in
            // RGB, has all three multiply their RGB colors.
            let (coral, sage) = (Color::lab(55.0, 60.0, 40.0), Color::lab(70.0, -30.0, 25.0));
            let (violet, azure) = (Color::lab(90.0, 100.0, -128.0), Color::lab(90.0, -20.0, -128.0));
            for (inks, in_lab) in [
                (vec![("Coral Ink", coral), ("Sage Ink", sage)], true),
                (vec![("Violet Ink", violet), ("Deep Azure Ink", azure)], true),
                (vec![("Coral Ink", coral), ("Sage Ink", sage), ("Navy Ink", navy)], false),
            ] {
                let last = (inks.len() - 1) as f32;
                let stops = inks.iter().enumerate().map(|(i, (name, color))| spot_stop(i as f32 / last, name, *color, 1.0)).collect();
                let mut d = spot_gradient_doc_of(Gradient::new(kind, stops));
                d.swatches.extend(inks.iter().map(|(name, color)| spot_swatch(name, *color)));
                let Some(Paint::Gradient(g)) = fill_paints(&d).pop() else { panic!("the document has the gradient") };
                let shown = vectorcraft_doc::inks::shown_gradient(&d, &g.gradient).unwrap();
                // Halfway between the first two inks.
                assert_eq!(matches!(shown.sample_keep_model(0.5 / last).0, Color::Lab { .. }), in_lab, "{shown:?}");
                let out = export(&d, &EpsOptions { level, compatible_gradients: true, ..opts(&d) }, None, None).unwrap();
                holds(&import(&out.bytes).unwrap().document, &|t| shown.sample(t).0.to_rgb().to_vec());
            }

            let (read, d) = bands(vec![spot_stop(0.0, "Gold Ink", GOLD, 1.0), spot_stop(1.0, "Leaf Ink", LEAF, 1.0)]);
            let even = |t: f32| -> Vec<f32> { channels(GOLD).iter().zip(channels(LEAF)).map(|(a, b)| a + (b - a) * t).collect() };
            if level == Level::Three {
                holds(&read, &even);
            } else {
                let Some(Paint::Gradient(g)) = fill_paints(&d).pop() else { panic!("the document has the gradient") };
                let shown = vectorcraft_doc::inks::shown_gradient(&d, &g.gradient).unwrap();
                holds(&read, &|t| channels(shown.sample_keep_model(t).0));
            }
        }
    }
}

/// Two spot inks that Level 2 can't keep have a stop halfway with half of each printed over the
/// other: 0.5 × 0.8 of the first and 0.5 × 1 of the second leave 0.6 × 0.5 of the light on the yellow
/// plate, where the even mix of the two colors has 0.9 of the ink.
#[test]
fn two_spot_inks_in_process_colors_have_a_stop_with_both_inks_halfway() {
    let d = spot_gradient_doc(vec![spot_stop(0.0, "Gold Ink", GOLD, 1.0), spot_stop(1.0, "Leaf Ink", LEAF, 1.0)]);
    let out = export(&d, &EpsOptions { level: Level::Two, compatible_gradients: true, ..opts(&d) }, None, None).unwrap();
    assert!(!text(&out).contains("/DeviceN ["));
    let color = color_at(&import(&out.bytes).unwrap().document, Point::new(100.0, 70.0));
    let Some(Color::Cmyk { c, m, y, k }) = color else { panic!("CMYK halfway, not {color:?}") };
    for (amount, want) in [(c, 0.5), (m, 0.1), (y, 0.7), (k, 0.05)] {
        assert!((amount - want).abs() < 2e-2, "{amount}, not {want}, in {color:?}");
    }
}

/// A stop of Registration at `offset`.
fn registration_stop(offset: f32, tint: f32) -> GradientStop {
    let swatch = Some(vectorcraft_color::swatch::REGISTRATION.into());
    GradientStop { swatch, tint, ..GradientStop::new(offset, Color::cmyk(tint, tint, tint, tint)) }
}

/// A gradient from Registration to a spot ink prints Registration on the plate of every spot ink of
/// the document, also those that no other stop names.
#[test]
fn a_registration_gradient_stop_prints_on_every_plate() {
    let d = spot_gradient_doc(vec![registration_stop(0.0, 0.5), spot_stop(1.0, "Gold Ink", GOLD, 1.0)]);
    let out = export(&d, &opts(&d), None, None).unwrap();
    let ps = text(&out);
    assert!(ps.contains("/VCdn0 [/DeviceN [/Cyan /Magenta /Yellow /Black (Gold Ink) cvn (Leaf Ink) cvn ]"), "{ps}");
    assert!(checked_page(&ps).contains("/C0 [0.5 0.5 0.5 0.5 0.5 0.5] /C1 [0 0 0 0 1 0]"), "{ps}");
    assert_eq!(warned(&out.warnings, REGISTRATION_WARNING), 0, "{:?}", out.warnings);

    // Level 2 has no DeviceN space.
    let out = export(&d, &EpsOptions { level: Level::Two, ..opts(&d) }, None, None).unwrap();
    assert!(!text(&out).contains("/DeviceN ["));
    assert_eq!(warned(&out.warnings, REGISTRATION_WARNING), 1, "{:?}", out.warnings);
}

const REGISTRATION_WARNING: &str = "gradients with a Registration stop are written without it";
const REGISTRATION_ALTERNATE_WARNING: &str = crate::scene::REGISTRATION_GRADIENT_ALTERNATE;

/// Without plates, a gradient from Registration to a spot ink shows the colors of its stops: 50%
/// Registration is 50% of each process ink, and halfway is the mix of it and Gold Ink. The tints on the
/// plates of Gold Ink and Leaf Ink add nothing to it.
#[test]
fn a_registration_gradient_shows_the_mix_of_its_stops_without_plates() {
    let d = spot_gradient_doc(vec![registration_stop(0.0, 0.5), spot_stop(1.0, "Gold Ink", GOLD, 1.0)]);
    let out = export(&d, &EpsOptions { compatible_gradients: true, ..opts(&d) }, None, None).unwrap();
    assert_eq!(warned(&out.warnings, REGISTRATION_ALTERNATE_WARNING), 0, "{:?}", out.warnings);
    assert!(text(&out).contains("/Black (Gold Ink) cvn (Leaf Ink) cvn ]"), "{}", text(&out));
    let read = import(&out.bytes).unwrap().document;
    let colors = fill_colors(&read);
    assert!(has_cmyk(&colors, [0.5; 4]) && has_cmyk(&colors, [0.0, 0.2, 0.8, 0.1]), "{colors:?}");
    let color = color_at(&read, Point::new(100.0, 70.0));
    let Some(Color::Cmyk { c, m, y, k }) = color else { panic!("CMYK halfway, not {color:?}") };
    for (amount, want) in [(c, 0.25), (m, 0.35), (y, 0.65), (k, 0.3)] {
        assert!((amount - want).abs() < 2e-2, "{amount}, not {want}, in {color:?}");
    }
}

/// CMYK and Gold Ink can leave out different inks on opposite sides of Registration. The band that ends
/// at the Registration stop has a color within 1% of 50% of each process ink.
#[test]
fn a_registration_stop_between_cmyk_and_a_spot_keeps_its_color_without_plates() {
    for cmyk in [Color::cmyk(0.8, 0.0, 0.0, 0.0), Color::cmyk(0.8, 0.8, 0.8, 0.8)] {
        let process = GradientStop::new(0.0, cmyk);
        let mut d = spot_gradient_doc(vec![process, registration_stop(0.5, 0.5), spot_stop(1.0, "Gold Ink", GOLD, 1.0)]);
        d.swatches.retain(|s| s.name != "Leaf Ink");
        let out = export(&d, &EpsOptions { compatible_gradients: true, ..opts(&d) }, None, None).unwrap();
        assert_eq!(warned(&out.warnings, REGISTRATION_ALTERNATE_WARNING), 0, "{:?}", out.warnings);
        let color = color_at(&import(&out.bytes).unwrap().document, Point::new(99.9, 70.0));
        let Some(Color::Cmyk { c, m, y, k }) = color else { panic!("CMYK beside Registration, not {color:?}") };
        for amount in [c, m, y, k] {
            assert!((amount - 0.5).abs() < 1e-2, "{amount} in {color:?}");
        }
    }
}

/// A pair of stops at the same written offset does not mix its inks across a stretch.
#[test]
fn a_hard_stop_beside_registration_keeps_its_color_without_plates() {
    let rich = GradientStop::new(0.5, Color::cmyk(0.8, 0.8, 0.8, 0.8));
    let mut d = spot_gradient_doc(vec![registration_stop(0.0, 0.5), rich, spot_stop(0.5, "Gold Ink", GOLD, 1.0), registration_stop(1.0, 0.5)]);
    d.swatches.retain(|s| s.name != "Leaf Ink");
    let out = export(&d, &EpsOptions { compatible_gradients: true, ..opts(&d) }, None, None).unwrap();
    assert_eq!(warned(&out.warnings, REGISTRATION_ALTERNATE_WARNING), 0, "{:?}", out.warnings);
    let colors = fill_colors(&import(&out.bytes).unwrap().document);
    assert!(has_cmyk(&colors, [0.5; 4]), "{colors:?}");
}

/// Between two stops beside Registration that have every ink between them, the color is the mix of
/// theirs: halfway from 80% of each process ink to Gold Ink, both at half.
#[test]
fn a_mix_with_every_ink_beside_registration_shows_all_of_its_inks() {
    let rich = GradientStop::new(0.5, Color::cmyk(0.8, 0.8, 0.8, 0.8));
    let mut d = spot_gradient_doc(vec![registration_stop(0.0, 0.5), rich, spot_stop(1.0, "Gold Ink", GOLD, 1.0)]);
    d.swatches.retain(|s| s.name != "Leaf Ink");
    let o = EpsOptions { compatible_gradients: true, ..opts(&d) };
    let out = export(&d, &o, None, None).unwrap();
    assert_eq!(warned(&out.warnings, REGISTRATION_ALTERNATE_WARNING), 1, "{:?}", out.warnings);
    let page = crate::scene::Scene::new(&d, &o).in_rip(true).run();
    assert_eq!(warned(&page.warnings, REGISTRATION_ALTERNATE_WARNING), 0, "{:?}", page.warnings);
    let color = color_at(&import(&out.bytes).unwrap().document, Point::new(140.0, 70.0));
    let Some(Color::Cmyk { c, m, y, k }) = color else { panic!("CMYK, not {color:?}") };
    for (amount, want) in [(c, 0.4), (m, 0.5), (y, 0.8), (k, 0.45)] {
        assert!((amount - want).abs() < 2e-2, "{amount}, not {want}, in {color:?}");
    }
}

/// Beside Registration, a stop with some of every ink keeps the color of all of its inks: 60% Gold Ink
/// over 40% of each process ink.
#[test]
fn a_stop_with_every_ink_beside_registration_shows_all_of_its_inks() {
    let gold = GradientStop { plates: Some([0.4; 4]), ..spot_stop(1.0, "Gold Ink", GOLD, 0.6) };
    let mut d = spot_gradient_doc(vec![registration_stop(0.0, 0.5), gold]);
    d.swatches.retain(|s| s.name != "Leaf Ink");
    let out = export(&d, &EpsOptions { compatible_gradients: true, ..opts(&d) }, None, None).unwrap();
    assert_eq!(warned(&out.warnings, REGISTRATION_ALTERNATE_WARNING), 1, "{:?}", out.warnings);
    assert!(text(&out).contains("/Black (Gold Ink) cvn ]"), "{}", text(&out));
    let colors = fill_colors(&import(&out.bytes).unwrap().document);
    assert!(has_cmyk(&colors, [0.4, 0.52, 0.88, 0.46]), "{colors:?}");
}

/// A last stop with every ink triggers the preview warning even when it shares the previous offset.
#[test]
fn a_last_stop_with_every_ink_at_a_shared_offset_warns_without_plates() {
    let gold = GradientStop { plates: Some([0.4; 4]), ..spot_stop(1.0, "Gold Ink", GOLD, 0.6) };
    let mut d = spot_gradient_doc(vec![registration_stop(0.0, 0.5), registration_stop(1.0, 0.5), gold]);
    d.swatches.retain(|s| s.name != "Leaf Ink");
    let out = export(&d, &EpsOptions { compatible_gradients: true, ..opts(&d) }, None, None).unwrap();
    assert_eq!(warned(&out.warnings, REGISTRATION_ALTERNATE_WARNING), 1, "{:?}", out.warnings);
}

/// A gradient from Registration to a swatch named for a process plate prints Registration on the plate
/// of every spot ink, and the swatch's tint on the plate of its name. Without plates, 50% Registration
/// is 50% of each process ink there too.
#[test]
fn a_registration_gradient_to_a_process_named_swatch_keeps_every_plate() {
    let mut d = spot_gradient_doc(vec![registration_stop(0.0, 0.5), spot_stop(1.0, "Cyan", LEAF, 0.5)]);
    d.swatches.retain(|s| s.name != "Cyan");
    d.swatches.push(spot_swatch("Cyan", LEAF));
    let out = export(&d, &opts(&d), None, None).unwrap();
    let ps = text(&out);
    assert!(ps.contains("/VCdn0 [/DeviceN [/Cyan /Magenta /Yellow /Black (Gold Ink) cvn (Leaf Ink) cvn ]"), "{ps}");
    assert!(checked_page(&ps).contains("/C0 [0.5 0.5 0.5 0.5 0.5 0.5] /C1 [0.5 0 0 0 0 0]"), "{ps}");
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let out = export(&d, &EpsOptions { compatible_gradients: true, ..opts(&d) }, None, None).unwrap();
    let colors = fill_colors(&import(&out.bytes).unwrap().document);
    assert!(has_cmyk(&colors, [0.5; 4]), "{colors:?}");
}

/// Where Registration reaches the process plates alone, the export warns: a freeform gradient whose
/// points come from the stops, a gradient that reflects and is mixed around the hue wheel, a
/// Perceptual one, and the slices of one along a stroke. No stop has a spot ink, so the warnings
/// about gradients of spot colors are left out.
#[test]
fn a_registration_gradient_in_process_colors_warns() {
    let stops = || vec![registration_stop(0.0, 1.0), GradientStop::new(1.0, Color::cmyk(1.0, 0.0, 0.0, 0.0))];
    let freeform = Gradient::new(GradientKind::Freeform, stops());
    let reflected = Gradient {
        method: GradientMethod::HueClockwise,
        spread: vectorcraft_color::GradientSpread::Reflect,
        repeats: 2,
        ..Gradient::new(GradientKind::Linear, stops())
    };
    let perceptual = Gradient { method: GradientMethod::Perceptual, ..Gradient::new(GradientKind::Linear, stops()) };
    let mut along = spot_gradient_doc(vec![]);
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops()))));
    let mut ring = path(&mut along, shapes::ellipse(Rect::new(40.0, 40.0, 160.0, 160.0)), Paint::None, paint, 8.0);
    ring.appearance.stroke_mut().unwrap().gradient_mode = vectorcraft_doc::StrokeGradientMode::Along;
    let layer = along.layers[0].id;
    along.insert(Some(layer), 0, ring).unwrap();
    for (d, what) in [
        (spot_gradient_doc_of(freeform), "freeform"),
        (spot_gradient_doc_of(reflected), "reflected, around the hue wheel"),
        (spot_gradient_doc_of(perceptual), "Perceptual"),
        (along, "along a stroke"),
    ] {
        let out = export(&d, &opts(&d), None, None).unwrap();
        assert_eq!(warned(&out.warnings, REGISTRATION_WARNING), 1, "{what}: {:?}", out.warnings);
        assert_eq!(warned(&out.warnings, "gradients of spot colors"), 0, "{what}: {:?}", out.warnings);
    }
}

/// Each run of a repeated gradient between two spot inks shows them printed over each other.
#[test]
fn a_repeated_gradient_in_process_colors_overlaps_its_spot_inks_in_each_run() {
    let mut g = GradientPaint::new(Gradient {
        spread: vectorcraft_color::GradientSpread::Repeat,
        ..Gradient::new(GradientKind::Linear, vec![spot_stop(0.0, "Gold Ink", GOLD, 1.0), spot_stop(1.0, "Leaf Ink", LEAF, 1.0)])
    });
    let geom = vectorcraft_color::GradientGeom { start: Point::new(20.0, 70.0), end: Point::new(100.0, 70.0), aspect: 1.0, focal: None };
    g.geom = Some(geom);
    let mut d = spot_gradient_doc(vec![]);
    let runs = path(&mut d, shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 120.0)), Paint::Gradient(Box::new(g)), Paint::None, 0.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), usize::MAX, runs).unwrap();
    let out = export(&d, &EpsOptions { level: Level::Two, compatible_gradients: true, ..opts(&d) }, None, None).unwrap();
    let read = import(&out.bytes).unwrap().document;
    for x in [60.0, 140.0] {
        let color = color_at(&read, Point::new(x, 70.0));
        let Some(Color::Cmyk { c, m, y, k }) = color else { panic!("CMYK at {x}, not {color:?}") };
        for (amount, want) in [(c, 0.5), (m, 0.1), (y, 0.7), (k, 0.05)] {
            assert!((amount - want).abs() < 3e-2, "at {x}: {amount}, not {want}, in {color:?}");
        }
    }
}

/// With more spot inks in the document than one space holds beside the process inks, the gradient
/// keeps the inks of its own stops, with a warning. Without a spot ink there is no plate to miss.
#[test]
fn a_registration_gradient_stop_keeps_the_gradients_own_inks_when_the_document_has_too_many() {
    for (inks, plates) in [(28, 28), (29, 1)] {
        let mut d = spot_gradient_doc(vec![registration_stop(0.0, 1.0), spot_stop(1.0, "Ink 00", LEAF, 1.0)]);
        d.swatches.retain(|s| !s.spot);
        d.swatches.extend((0..inks).map(|i| spot_swatch(&format!("Ink {i:02}"), LEAF)));
        let out = export(&d, &opts(&d), None, None).unwrap();
        // Without the line ends that keep a long definition within 255 characters a line.
        let ps = text(&out).replace('\n', " ");
        let names: String = (0..plates).map(|i| format!("(Ink {i:02}) cvn ")).collect();
        assert!(ps.contains(&format!("/VCdn0 [/DeviceN [/Cyan /Magenta /Yellow /Black {names}]")), "{inks} inks: {ps}");
        assert_eq!(warned(&out.warnings, REGISTRATION_WARNING), usize::from(inks > plates), "{inks} inks: {:?}", out.warnings);
    }
    let mut d = spot_gradient_doc(vec![registration_stop(0.0, 1.0), GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 0.0))]);
    d.swatches.retain(|s| !s.spot);
    let out = export(&d, &opts(&d), None, None).unwrap();
    assert!(!text(&out).contains("/DeviceN ["));
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

/// A 200 × 200 pt document with a gradient mesh whose left points have the paint `left` and whose right
/// points have `right`, and the spot swatch Gold Ink when `spot` is true. The mesh has a geometry
/// effect when `baked` is true.
pub(super) fn mesh_doc(left: &Paint, right: &Paint, spot: bool, baked: bool) -> Document {
    let bounds = shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 180.0));
    let appearance = vectorcraft_doc::live::MeshAppearance::Flat;
    let mut mesh = vectorcraft_doc::live::GradientMesh::for_path(&bounds, 1, 1, GOLD, appearance, 0.0).unwrap();
    for r in 0..=1 {
        for (c, paint) in [left, right].into_iter().enumerate() {
            let i = mesh.idx(r, c);
            mesh.points[i].set_paint(paint);
        }
    }
    let mut d = doc_with(|d| {
        let mut n = Node::new(d.alloc_id(), NodeKind::Mesh(mesh));
        if baked {
            let params = serde_json::json!({"offset": 1});
            n.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params, visible: true });
        }
        vec![n]
    });
    d.swatches.retain(|s| !s.spot);
    if spot {
        d.swatches.push(spot_swatch("Gold Ink", GOLD));
    }
    d
}

pub(super) const REGISTRATION_MESH_WARNING: &str = "gradient meshes that mix Registration with other colors are written without it";
const SPOT_MESH_WARNING: &str = "gradient meshes that mix a spot color with other colors are written without the spot ink";

/// A gradient mesh is written as flat pieces. Where a patch mixes Registration or a spot ink with
/// another color its pieces are in process colors, with a warning, also when a geometry effect made
/// them. Registration needs a spot plate to miss, and a patch in one swatch keeps it.
#[test]
fn a_gradient_mesh_warns_about_the_inks_its_pieces_lose() {
    let gold = Paint::Solid { color: GOLD, swatch: Some("Gold Ink".into()), tint: 1.0 };
    let (registration, cyan) = (Paint::registration(), Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
    for baked in [false, true] {
        for (left, right, spot, warns) in [
            (&registration, &cyan, true, (1, 0)),
            (&registration, &cyan, false, (0, 0)),
            (&registration, &registration, true, (0, 0)),
            (&registration, &gold, true, (1, 1)),
            (&gold, &cyan, true, (0, 1)),
            (&gold, &gold, true, (0, 0)),
            (&cyan, &cyan, true, (0, 0)),
        ] {
            let d = mesh_doc(left, right, spot, baked);
            let out = export(&d, &opts(&d), None, None).unwrap();
            let found = (warned(&out.warnings, REGISTRATION_MESH_WARNING), warned(&out.warnings, SPOT_MESH_WARNING));
            assert_eq!(found, warns, "{left:?} to {right:?}, spot {spot}, baked {baked}: {:?}", out.warnings);
            let kept = left == right && left != &cyan;
            assert_eq!(text(&out).contains("/Separation"), kept, "{left:?} to {right:?}, spot {spot}, baked {baked}");
        }
    }
}

/// A mesh that mixes Registration with another color warns on a page that the output device
/// separates, and not in a composite print job or on a plate that is separated already.
#[test]
fn a_registration_mesh_warns_only_where_the_page_has_plates() {
    let d = mesh_doc(&Paint::registration(), &Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), true, false);
    let o = opts(&d);
    let scene = || crate::scene::Scene::new(&d, &o);
    for (scene, warns, what) in [
        (scene(), 1, "export"),
        (scene().in_rip(true), 1, "in-RIP"),
        (scene().on_composite(true), 0, "composite"),
        (scene().on_plate(true), 0, "plate"),
    ] {
        let page = scene.run();
        assert!(!page.body.is_empty(), "{what}: the mesh is drawn");
        assert_eq!(warned(&page.warnings, REGISTRATION_MESH_WARNING), warns, "{what}: {:?}", page.warnings);
    }
}

#[test]
fn a_mesh_that_does_not_fit_warns_about_the_page_size_only() {
    let gold = Paint::Solid { color: GOLD, swatch: Some("Gold Ink".into()), tint: 1.0 };
    let d = mesh_doc(&Paint::registration(), &gold, true, false);
    let o = opts(&d);
    let scene = || crate::scene::Scene::new(&d, &o);
    let full = scene().run();
    assert_eq!(warned(&full.warnings, REGISTRATION_MESH_WARNING), 1);
    assert_eq!(warned(&full.warnings, SPOT_MESH_WARNING), 1);

    let limited = scene().with_max_body(1).run();
    assert!(limited.body.is_empty());
    assert_eq!(warned(&limited.warnings, "the artwork is too large for EPS"), 1);
    assert_eq!(warned(&limited.warnings, REGISTRATION_MESH_WARNING), 0);
    assert_eq!(warned(&limited.warnings, SPOT_MESH_WARNING), 0);
}

#[test]
fn an_image_colorized_with_a_spot_ink_defined_in_rgb_has_the_color_of_a_plain_one() {
    let image = |paint: Paint, level: Level| {
        let mut d = colorized_doc(vec![0, 255, 128], Some(paint));
        d.swatches.push(spot_swatch("Azure Ink", AZURE));
        let out = export(&d, &EpsOptions { level, ..opts(&d) }, None, None).unwrap();
        let [pixels] = <[Vec<u8>; 1]>::try_from(imported_images(&out.bytes)).unwrap();
        pixels
    };
    for level in [Level::Two, Level::Three] {
        let spot = image(Paint::Solid { color: AZURE, swatch: Some("Azure Ink".into()), tint: 1.0 }, level);
        let plain = image(Paint::solid(AZURE), level);
        assert_eq!(spot.len(), plain.len());
        // A clear pixel's color shows nowhere.
        for (s, p) in spot.chunks(4).zip(plain.chunks(4)).filter(|(s, p)| s[3] > 0 || p[3] > 0) {
            assert!(s.iter().zip(p).all(|(a, b)| a.abs_diff(*b) <= 2), "{level:?}: {spot:?}, plain {plain:?}");
        }
    }
}

#[test]
fn a_device_n_space_has_at_most_32_colorants() {
    for (inks, device_n) in [(32, true), (33, false)] {
        let names: Vec<String> = (0..inks).map(|i| format!("Ink {i}")).collect();
        let stops = names.iter().enumerate().map(|(i, n)| spot_stop(i as f32 / (inks - 1) as f32, n, LEAF, 1.0)).collect();
        let mut d = spot_gradient_doc(stops);
        d.swatches.extend(names.iter().map(|n| Swatch { name: n.clone(), paint: Paint::solid(LEAF), global: true, spot: true }));
        let out = export(&d, &opts(&d), None, None).unwrap();
        let ps = text(&out);
        assert_eq!(ps.contains("/DeviceN [(Ink 0) cvn "), device_n, "{inks} inks: {ps}");
        assert_eq!(out.warnings.iter().any(|w| w.contains("can't share a DeviceN color space")), !device_n, "{:?}", out.warnings);
    }
}

#[test]
fn gradients_of_more_than_32_spot_inks_are_written_in_process_colors_at_every_level() {
    // 400 stops over 40 inks.
    let names: Vec<String> = (0..40).map(|i| format!("Ink {i}")).collect();
    let stops = (0..400).map(|i| spot_stop(i as f32 / 399.0, &names[i % names.len()], LEAF, 1.0)).collect();
    let mut d = spot_gradient_doc(stops);
    d.swatches.extend(names.iter().map(|n| Swatch { name: n.clone(), paint: Paint::solid(LEAF), global: true, spot: true }));
    for level in [Level::Three, Level::Two] {
        let out = export(&d, &EpsOptions { level, ..opts(&d) }, None, None).unwrap();
        let ps = text(&out);
        assert!(!ps.contains("/DeviceN") && !ps.contains("VCsp"), "{level:?}: {ps}");
        assert!(out.warnings.iter().any(|w| w.contains("can't share a DeviceN color space")), "{level:?}: {:?}", out.warnings);
        assert!(!out.warnings.iter().any(|w| w.contains("PostScript Level 2")), "{level:?}: {:?}", out.warnings);
    }
}

#[test]
fn near_white_stops_next_to_a_spot_ink_keep_their_ink() {
    let d = spot_gradient_doc(vec![spot_stop(0.0, "Gold Ink", GOLD, 1.0), GradientStop::new(1.0, Color::Gray { k: 0.001 })]);
    let out = export(&d, &opts(&d), None, None).unwrap();
    let ps = text(&out);
    assert!(ps.contains("/VCdn0 [/DeviceN [/Black (Gold Ink) cvn ]"), "{ps}");
    assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{:?}", out.warnings);
    // A near-white RGB stop is RGB, not paper.
    let d = spot_gradient_doc(vec![spot_stop(0.0, "Gold Ink", GOLD, 1.0), GradientStop::new(1.0, Color::rgb(1.0, 1.0, 0.999))]);
    let out = export(&d, &opts(&d), None, None).unwrap();
    assert_eq!(dsc(&text(&out), "DocumentCustomColors").as_deref(), Some("(Gold Ink)"));
    assert_eq!(warned(&out.warnings, SEPARATED), 1, "{:?}", out.warnings);
}

#[test]
fn a_white_stop_linked_to_a_process_swatch_is_paper_next_to_a_spot_ink() {
    let white = Color::rgb(1.0, 1.0, 1.0);
    let mut d = spot_gradient_doc(vec![
        spot_stop(0.0, "Gold Ink", GOLD, 1.0),
        GradientStop { swatch: Some("Paper".into()), ..GradientStop::new(1.0, white) },
    ]);
    d.swatches.push(Swatch { name: "Paper".into(), paint: Paint::solid(white), global: true, spot: false });
    let out = export(&d, &opts(&d), None, None).unwrap();
    let page = checked_page(&text(&out));
    assert!(page.contains("/ShadingType 2 /ColorSpace VCsp0 /Coords"), "{page}");
    assert!(!out.warnings.iter().any(|w| w.contains("spot")), "{:?}", out.warnings);
}

#[test]
fn perceptual_gradients_of_spot_inks_are_written_in_process_colors() {
    let stops = vec![spot_stop(0.0, "Gold Ink", GOLD, 1.0), spot_stop(1.0, "Leaf Ink", LEAF, 1.0)];
    let mut perceptual = Gradient::new(GradientKind::Linear, stops.clone());
    perceptual.method = GradientMethod::Perceptual;
    let d = spot_gradient_doc_of(perceptual);
    let out = export(&d, &opts(&d), None, None).unwrap();
    let page = checked_page(&text(&out));
    assert!(!page.contains("VCdn") && !page.contains("VCsp"), "{page}");
    assert!(page.contains("/ColorSpace /DeviceCMYK"), "{page}");
    assert!(out.warnings.iter().any(|w| w.contains("Perceptual gradients of spot colors are written in process colors")), "{:?}", out.warnings);
    // The in-between stops follow the Perceptual mix, as for a gradient without spot inks.
    let process = |c: Color| GradientStop::new(0.0, c);
    let mut plain = Gradient::new(GradientKind::Linear, vec![process(GOLD), GradientStop { offset: 1.0, ..process(LEAF) }]);
    plain.method = GradientMethod::Perceptual;
    let p = spot_gradient_doc_of(plain);
    let plain_page = checked_page(&text(&export(&p, &opts(&p), None, None).unwrap()));
    let shading = |s: &str| -> Option<String> {
        let i = s.find("/ShadingType")?;
        Some(s[i..i + s[i..].find("shfill")?].to_string())
    };
    assert!(shading(&page).is_some_and(|s| s.contains("/Bounds")), "{page}");
    assert_eq!(shading(&page), shading(&plain_page));
    // Classic keeps the inks.
    let d = spot_gradient_doc(stops);
    assert!(text(&export(&d, &opts(&d), None, None).unwrap()).contains("/ColorSpace VCdn0"));
}

/// The colors between two stops mixed around the hue wheel are not mixes of the stops' inks: a
/// gradient of spot inks mixed that way is written in process colors, with its own warning, as
/// the same gradient without spot inks is.
#[test]
fn hue_wheel_gradients_of_spot_inks_are_written_in_process_colors() {
    for method in [GradientMethod::HueClockwise, GradientMethod::HueCounterclockwise] {
        let stops = vec![spot_stop(0.0, "Gold Ink", GOLD, 1.0), spot_stop(1.0, "Leaf Ink", LEAF, 1.0)];
        let mut hue = Gradient::new(GradientKind::Linear, stops.clone());
        hue.method = method;
        // Reflecting, it is written from the stops on its curve, and warns all the same.
        let reflected = Gradient { spread: vectorcraft_color::GradientSpread::Reflect, repeats: 2, ..hue.clone() };
        let r = spot_gradient_doc_of(reflected);
        let reflected_out = export(&r, &opts(&r), None, None).unwrap();
        let reflected_page = checked_page(&text(&reflected_out));
        assert!(!reflected_page.contains("VCdn") && !reflected_page.contains("VCsp"), "{method:?} reflected: {reflected_page}");
        assert!(
            reflected_out.warnings.iter().any(|w| w.contains("mixed around the hue wheel are written in process colors")),
            "{method:?} reflected: {:?}",
            reflected_out.warnings
        );
        let d = spot_gradient_doc_of(hue);
        let out = export(&d, &opts(&d), None, None).unwrap();
        let page = checked_page(&text(&out));
        assert!(!page.contains("VCdn") && !page.contains("VCsp"), "{method:?}: {page}");
        assert!(page.contains("/ColorSpace /DeviceCMYK"), "{method:?}: {page}");
        assert!(
            out.warnings.iter().any(|w| w.contains("gradients of spot colors mixed around the hue wheel are written in process colors")),
            "{method:?}: {:?}",
            out.warnings
        );
        assert!(!out.warnings.iter().any(|w| w.contains("Perceptual")), "{method:?}: {:?}", out.warnings);
        let process = |c: Color| GradientStop::new(0.0, c);
        let mut plain = Gradient::new(GradientKind::Linear, vec![process(GOLD), GradientStop { offset: 1.0, ..process(LEAF) }]);
        plain.method = method;
        let p = spot_gradient_doc_of(plain);
        let plain_out = export(&p, &opts(&p), None, None).unwrap();
        assert!(!plain_out.warnings.iter().any(|w| w.contains("hue wheel")), "{method:?}: {:?}", plain_out.warnings);
        let plain_page = checked_page(&text(&plain_out));
        let shading = |s: &str| -> Option<String> {
            let i = s.find("/ShadingType")?;
            Some(s[i..i + s[i..].find("shfill")?].to_string())
        };
        assert!(shading(&page).is_some_and(|s| s.contains("/Bounds")), "{method:?}: {page}");
        assert_eq!(shading(&page), shading(&plain_page), "{method:?}");
    }
}

#[test]
fn rgb_is_written_as_cmyk_when_asked_and_in_cmyk_documents() {
    let d = doc_with(|d| vec![red_rect(d)]);
    assert!(page_of(&d, &opts(&d)).contains("1 0 0 rg"));
    let cmyk = page_of(&d, &EpsOptions { cmyk: true, ..opts(&d) });
    assert!(!cmyk.contains(" rg\n") && cmyk.lines().any(|l| l.ends_with(" k") && l.split(' ').count() == 5), "{cmyk}");
    let mut c = d.clone();
    c.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    assert!(!page_of(&c, &opts(&c)).contains(" rg\n"));
}

/// A 4 × 2 PNG placed 10 pt a pixel: the left half opaque green, the right half transparent.
fn png_doc() -> Document {
    let mut img = image::RgbaImage::new(4, 2);
    for (x, _, p) in img.enumerate_pixels_mut() {
        *p = if x < 2 { image::Rgba([0, 200, 0, 255]) } else { image::Rgba([0, 0, 0, 0]) };
    }
    image_doc(&img, 10.0)
}

/// A 200 × 200 pt document holding `img` as a PNG, its pixels `scale` points wide, at (10, 10).
fn image_doc(img: &image::RgbaImage, scale: f64) -> Document {
    let mut png = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut d = Document::new(200.0, 200.0);
    d.images.insert("pic".into(), ImageBlob::new("image/png", png));
    let im = ImageObject {
        key: "pic".into(),
        width: img.width(),
        height: img.height(),
        xf: Affine::translate((10.0, 10.0)) * Affine::scale(scale),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    d
}

/// An image tagged with an RGB profile is written in the colors it shows, which carry no profile:
/// the ProPhoto RGB gray 109, linear 0.217 at its gamma of 1.8, is sRGB 128. EPS and older `.ai`
/// files alike.
#[test]
fn tagged_images_are_written_in_srgb() {
    let icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::PROPHOTO_RGB).unwrap().to_vec();
    let img = craft_image_codecs::Image::from_u8(1, 1, craft_image_codecs::ChannelLayout::Rgb, vec![109; 3]).unwrap().with_icc(Some(icc));
    let encode = craft_image_codecs::EncodeOptions { embed_icc: true, ..Default::default() };
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &encode).unwrap();
    let mut d = image_doc(&image::RgbaImage::new(1, 1), 40.0);
    d.images.insert("pic".into(), ImageBlob::new("image/png", png));
    let page = text(&export(&d, &opts(&d), None, None).unwrap());
    let eps = ps::inflate(&image_data(&page), 1 << 20).unwrap();
    let ai = String::from_utf8(export_legacy_ai(&d, &LegacyAiOptions::default()).unwrap().bytes).unwrap();
    let hex = ai.split_once("XI\n%").and_then(|(_, rest)| rest.lines().next()).unwrap();
    let ai: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    for (what, px) in [("EPS", eps), (".ai", ai)] {
        assert_eq!(px.len(), 3, "{what}: {px:?}");
        assert!(px[0].abs_diff(128) <= 1 && px[1].abs_diff(128) <= 1 && px[2].abs_diff(128) <= 1, "{what}: {px:?}");
    }
}

/// The image data after the first image procedure, ASCII85-decoded.
pub(crate) fn image_data(page: &str) -> Vec<u8> {
    let at = page.find("} exec\n").unwrap() + 7;
    let end = page[at..].find("~>").unwrap() + at + 2;
    ps::ascii85_decode(&page[at..end]).unwrap()
}

/// A square filled with a freeform gradient of `a` on the left and `b` on the right, with those
/// points at `opacity`, exported: (the page, the middle pixel's samples, the warnings).
fn freeform_mid(a: Color, b: Color, opacity: f32, n: usize) -> (String, Vec<u8>, Vec<String>) {
    let p = |x, c| FreeformPoint { opacity, ..FreeformPoint::new(Point::new(x, 100.0), c) };
    let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
    g.freeform = Some(Freeform { points: vec![p(40.0, a), p(160.0, b)], ..Default::default() });
    let d = doc_with(|d| vec![path(d, shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Paint::Gradient(Box::new(g)), Paint::None, 0.0)]);
    let out = export(&d, &opts(&d), None, None).unwrap();
    let page = text(&out);
    let size = |key: &str| {
        let at = page.find(key).unwrap() + key.len();
        page[at..].split(' ').next().unwrap().parse::<usize>().unwrap()
    };
    let (w, h) = (size("/Width "), size("/Height "));
    let pixels = ps::inflate(&image_data(&page), 1 << 28).unwrap();
    let at = (h / 2 * w + w / 2) * n;
    (page, pixels[at..at + n].to_vec(), out.warnings)
}

#[test]
fn freeform_gradients_keep_the_inks_of_cmyk_points_and_mix_in_the_points_model() {
    let (cyan, black) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let (page, mid, _) = freeform_mid(cyan, black, 1.0, 4);
    assert!(page.contains("/DeviceCMYK setcolorspace"), "{page}");
    // test-lint: allow all-unguarded freeform_mid gives the 4 inks asked for
    assert!(mid.iter().zip([128, 0, 0, 128]).all(|(g, w): (&u8, i32)| (i32::from(*g) - w).abs() <= 6), "{mid:?}");
    // A partly transparent point lays down that share of each ink.
    let (_, mid, warnings) = freeform_mid(cyan, black, 0.5, 4);
    // test-lint: allow all-unguarded freeform_mid gives the 4 inks asked for
    assert!(mid.iter().zip([64, 0, 0, 64]).all(|(g, w): (&u8, i32)| (i32::from(*g) - w).abs() <= 6), "{mid:?}");
    assert!(warnings.iter().any(|w| w.contains("partly transparent")), "{warnings:?}");
    // Lab points go out as RGB, mixed first in Lab.
    let (page, mid, _) = freeform_mid(Color::lab(90.0, -60.0, 40.0), Color::lab(30.0, 60.0, -40.0), 1.0, 3);
    assert!(page.contains("/DeviceRGB setcolorspace"), "{page}");
    let want = Color::lab(60.0, 0.0, 0.0).to_rgba8(1.0);
    // test-lint: allow all-unguarded freeform_mid gives the 3 channels asked for
    assert!(mid.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 6), "{mid:?} vs {want:?}");
}

#[test]
fn gray_freeform_points_are_written_as_black_ink_in_a_cmyk_document() {
    let p = |x, c| FreeformPoint::new(Point::new(x, 100.0), c);
    let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
    g.freeform = Some(Freeform { points: vec![p(40.0, Color::gray(0.2)), p(160.0, Color::gray(0.8))], ..Default::default() });
    let mut d = doc_with(|d| vec![path(d, shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Paint::Gradient(Box::new(g)), Paint::None, 0.0)]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let page = text(&export(&d, &opts(&d), None, None).unwrap());
    let size = |key: &str| {
        let at = page.find(key).unwrap() + key.len();
        page[at..].split(' ').next().unwrap().parse::<usize>().unwrap()
    };
    let (w, h) = (size("/Width "), size("/Height "));
    let pixels = ps::inflate(&image_data(&page), 1 << 28).unwrap();
    let at = (h / 2 * w + w / 2) * 4;
    assert!(pixels[at..at + 3] == [0, 0, 0] && pixels[at + 3].abs_diff(128) <= 6, "{:?}", &pixels[at..at + 4]);
}

#[test]
fn images_are_flate_with_masked_pixels_at_level_3_and_run_length_at_level_2() {
    let d = png_doc();
    let l3 = export(&d, &opts(&d), None, None).unwrap();
    let ps = text(&l3);
    checked_page(&ps);
    assert!(ps.contains("[40 0 0 20 10 10] cm\n/DeviceRGB setcolorspace"), "the pixel grid on its placement: {ps}");
    assert!(
        ps.contains(
            "/ImageType 4 /Width 4 /Height 2 /BitsPerComponent 8 /Decode [0 1 0 1 0 1] /ImageMatrix [4 0 0 2 0 0] /MaskColor [255 255 0 0 255 255]"
        ),
        "{ps}"
    );
    assert!(ps.contains("/DataSource VCsrc /FlateDecode filter >> image\nVCsrc flushfile } exec\n"), "{ps}");
    assert!(l3.warnings.is_empty(), "{:?}", l3.warnings);
    let pixels = ps::inflate(&image_data(&ps), 1 << 20).unwrap();
    let (g, key) = ([0, 200, 0], [255, 0, 255]);
    let row = [g, g, key, key].concat();
    assert_eq!(pixels, [row.clone(), row].concat());
    let l2 = export(&d, &EpsOptions { level: Level::Two, ..opts(&d) }, None, None).unwrap();
    let ps = text(&l2);
    checked_page(&ps);
    assert!(ps.contains("/ImageType 1") && ps.contains("/RunLengthDecode filter") && !ps.contains("MaskColor"), "{ps}");
    let row = [g, g, [255; 3], [255; 3]].concat();
    assert_eq!(unpack(&image_data(&ps)), [row.clone(), row].concat());
    assert!(l2.warnings.iter().any(|w| w.contains("written white at PostScript Level 2")), "{:?}", l2.warnings);
}

/// An image marked pixelated is written with `Interpolate false`, one that isn't without the entry,
/// though both place the same pixels; opening the file again marks the same one. So are images
/// colorized by an ink, one drawing for each ink of an overprinting color included.
#[test]
fn a_pixelated_image_comes_back_pixelated_from_eps() {
    let marks = |d: &Document, level: Level| {
        let ps = page_of(d, &EpsOptions { level, ..opts(d) });
        let back = import(&export(d, &EpsOptions { level, ..opts(d) }, None, None).unwrap().bytes).unwrap();
        let mut marks = vec![];
        back.document.walk(|n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                marks.push(n.extras().pixelated);
            }
        });
        (ps.matches("/Interpolate false").count(), ps.matches("/Interpolate").count(), marks)
    };
    let tints = overprinting_colorized_doc(vec![0, 128, 255], Color::cmyk(0.4, 1.0, 0.0, 0.0), true);
    for (what, mut d, inks) in [
        ("image", png_doc(), 1),
        ("stencil", colorized_doc(vec![0, 255, 0], Some(Paint::solid(Color::rgb8(255, 0, 0)))), 1),
        ("tints of two inks", tints, 2),
    ] {
        // A second placement of the image, marked, over the first.
        let first = d.layers[0].children().unwrap()[0].clone();
        let mut second = (*first).clone();
        second.id = d.alloc_id();
        second.extras_mut().pixelated = true;
        d.insert(d.default_layer(), 1, second).unwrap();
        for level in [Level::Two, Level::Three] {
            // Overprinting tints are one image an ink at Level 2, one image of both at Level 3.
            let drawn = if level == Level::Two { inks } else { 1 };
            let (hard, any, marks) = marks(&d, level);
            assert_eq!((hard, any), (drawn, drawn), "{what}, {level:?}");
            assert_eq!(marks, [vec![false; drawn], vec![true; drawn]].concat(), "{what}, {level:?}");
        }
    }
}

/// An image is written with its own pixels and marking whatever its key is: two images, one of them
/// marked pixelated, are never taken for one another.
#[test]
fn an_image_key_never_stands_for_another_image_marked_pixelated() {
    for key in ["\u{0}pixelated\u{0}pic", "pixelatedpic", "pic\u{0}pixelated"] {
        let mut d = png_doc();
        let other = image_doc(&image::RgbaImage::from_pixel(4, 2, image::Rgba([200, 0, 0, 255])), 10.0);
        let first = d.layers[0].children().unwrap()[0].id;
        d.node_mut(first).unwrap().extras_mut().pixelated = true;
        d.images.insert(key.into(), other.images["pic"].clone());
        let mut second = (*other.layers[0].children().unwrap()[0]).clone();
        second.id = d.alloc_id();
        let NodeKind::Image(im) = &mut second.kind else { panic!("an image") };
        im.key = key.into();
        d.insert(d.default_layer(), 1, second).unwrap();
        for level in Level::ALL {
            let o = EpsOptions { level, ..opts(&d) };
            let (_, encodes) = crate::scene::Scene::new(&d, &o).run_counting_encodes();
            assert_eq!(encodes, 2, "{key:?}, {level:?}");
            let back = import(&export(&d, &o, None, None).unwrap().bytes).unwrap().document;
            let mut drawn = vec![];
            back.walk(|n| {
                if let NodeKind::Image(im) = &n.kind {
                    let px = image::load_from_memory(&back.images[&im.key].bytes).unwrap().to_rgba8();
                    drawn.push((n.extras().pixelated, px.get_pixel(0, 0)[0] > px.get_pixel(0, 0)[1]));
                }
            });
            // The green image is marked, the red one over it isn't.
            assert_eq!(drawn, [(true, false), (false, true)], "{key:?}, {level:?}");
        }
    }
}

/// Run-length data decoded up to its end marker.
fn unpack(data: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    let mut i = 0;
    while let Some(&n) = data.get(i) {
        match n {
            128 => break,
            0..=127 => {
                out.extend(&data[i + 1..i + 2 + n as usize]);
                i += 2 + n as usize;
            }
            _ => {
                out.extend(std::iter::repeat_n(data[i + 1], 257 - n as usize));
                i += 2;
            }
        }
    }
    out
}

fn colorized_doc(gray: Vec<u8>, paint: Option<Paint>) -> Document {
    let mut d = Document::new(200.0, 200.0);
    d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), global: true, spot: true });
    let mut png = Vec::new();
    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(gray.len() as u32, 1, gray).unwrap())
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    d.images.insert("gray".into(), ImageBlob::png(png));
    let im = ImageObject {
        key: "gray".into(),
        width: 3,
        height: 1,
        xf: Affine::translate((10.0, 10.0)) * Affine::scale(10.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.extras_mut().colorize = paint.map(Box::new);
    d.insert(d.default_layer(), 0, n).unwrap();
    d
}

fn one_bit_blob() -> ImageBlob {
    // Uncompressed two-pixel TIFF, BlackIsZero; black then white.
    let entries: [(u16, u16, u32); 9] =
        [(256, 3, 2), (257, 3, 1), (258, 3, 1), (259, 3, 1), (262, 3, 1), (273, 4, 122), (277, 3, 1), (278, 3, 1), (279, 4, 1)];
    let mut bytes = b"II*\0".to_vec();
    bytes.extend_from_slice(&8u32.to_le_bytes());
    bytes.extend_from_slice(&9u16.to_le_bytes());
    for (tag, kind, value) in entries {
        bytes.extend_from_slice(&tag.to_le_bytes());
        bytes.extend_from_slice(&kind.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.push(0b0100_0000);
    ImageBlob::new("image/tiff", bytes)
}

fn colorized_samples(d: &Document, level: Level) -> (String, Vec<u8>, Vec<String>) {
    let out = export(d, &EpsOptions { level, ..opts(d) }, None, None).unwrap();
    let ps = text(&out);
    checked_page(&ps);
    let encoded = image_data(&ps);
    let samples = if level == Level::Three { ps::inflate(&encoded, 1 << 20).unwrap() } else { unpack(&encoded) };
    (ps, samples, out.warnings)
}

#[test]
fn binary_colorized_images_are_ink_stencils_at_both_levels() {
    for (paint, setup) in [
        (Paint::solid(Color::rgb8(255, 0, 0)), "1 0 0 rg"),
        (Paint::Solid { color: Color::rgb8(255, 0, 0), swatch: Some("Ink".into()), tint: 0.5 }, "VCsp0 setcolorspace 0.5 setcolor"),
        (Paint::registration(), "VCsp0 setcolorspace 1 setcolor"),
    ] {
        let d = colorized_doc(vec![0, 255, 0], Some(paint.clone()));
        for level in [Level::Two, Level::Three] {
            let (ps, samples, warnings) = colorized_samples(&d, level);
            assert!(ps.contains("imagemask") && ps.contains("/BitsPerComponent 1 /Decode [1 0]"), "{ps}");
            assert!(ps.contains(setup), "{ps}");
            assert_eq!(samples, vec![0b1010_0000]);
            assert!(warnings.is_empty(), "{warnings:?}");
            assert!(ps.contains(if level == Level::Two { "/RunLengthDecode" } else { "/FlateDecode" }));
            if matches!(paint, Paint::Solid { swatch: Some(_), .. }) {
                assert!(ps.contains("/Separation"));
            }
            if paint.is_registration() {
                assert!(ps.contains("/All /DeviceCMYK"));
                assert!(dsc(&ps, "DocumentCustomColors").is_none());
            } else if matches!(paint, Paint::Solid { swatch: Some(_), .. }) {
                assert_eq!(dsc(&ps, "DocumentCustomColors").as_deref(), Some("(Ink)"));
            }
        }
    }
}

/// An opaque colorized image is an image of its ink's tints at both levels, black and white pixels
/// included: no stencil, no color key and no transparency warning, so its white pixels knock out.
#[test]
fn an_opaque_colorized_image_writes_every_pixel_as_a_sample() {
    let mut d = colorized_doc(vec![0, 255, 128], Some(Paint::Solid { color: Color::rgb8(255, 0, 0), swatch: Some("Ink".into()), tint: 1.0 }));
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
    for level in [Level::Two, Level::Three] {
        let (ps, samples, warnings) = colorized_samples(&d, level);
        assert!(!ps.contains("imagemask") && ps.contains("/ImageType 1") && !ps.contains("/MaskColor"), "{level:?}: {ps}");
        assert_eq!(samples, vec![255, 0, 127], "{level:?}");
        assert!(warnings.is_empty(), "{level:?}: {warnings:?}");
    }
}

/// An opaque image colorized with a spot ink has the same gray samples and the same ink when it is read back.
#[test]
fn an_opaque_image_in_a_spot_ink_reads_back_in_the_ink() {
    let gray = vec![0, 255, 128];
    let mut d = colorized_doc(gray.clone(), Some(Paint::Solid { color: Color::rgb8(255, 0, 0), swatch: Some("Ink".into()), tint: 1.0 }));
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
    for level in [Level::Two, Level::Three] {
        let back = import(&export(&d, &EpsOptions { level, ..opts(&d) }, None, None).unwrap().bytes).unwrap().document;
        let mut images = vec![];
        back.walk(|n| {
            if let NodeKind::Image(im) = &n.kind {
                images.push((im.key.clone(), n.extras().colorize.clone(), n.colorize_opaque()));
            }
        });
        let [(key, Some(ink), true)] = &images[..] else { panic!("{level:?}: {images:?}") };
        assert!(matches!(&**ink, Paint::Solid { swatch: Some(s), tint, .. } if s == "Ink" && *tint == 1.0), "{level:?}: {ink:?}");
        assert_eq!(image::load_from_memory(&back.images[key].bytes).unwrap().to_luma8().into_raw(), gray, "{level:?}");
    }
}

#[test]
fn one_bit_source_uses_the_same_stencil_coverage() {
    let mut d = colorized_doc(vec![0, 255, 255], Some(Paint::solid(Color::rgb8(0, 0, 255))));
    d.images.insert("gray".into(), one_bit_blob());
    let id = d.layers[0].children().unwrap()[0].id;
    if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
        im.width = 2;
    }
    assert!(d.images["gray"].gray_source().unwrap().one_bit);
    let (_, samples, warnings) = colorized_samples(&d, Level::Three);
    assert_eq!(samples, vec![0b1000_0000]);
    assert!(warnings.is_empty());
}

#[test]
fn one_source_with_two_spot_tints_writes_two_inks() {
    let first = Paint::Solid { color: Color::rgb8(255, 0, 0), swatch: Some("Ink".into()), tint: 1.0 };
    let mut d = colorized_doc(vec![0, 255, 0], Some(first));
    let mut n = (*d.layers[0].children().unwrap()[0]).clone();
    n.id = d.alloc_id();
    n.extras_mut().colorize = Some(Box::new(Paint::Solid { color: Color::rgb8(255, 128, 128), swatch: Some("Ink".into()), tint: 0.5 }));
    d.insert(d.default_layer(), 1, n).unwrap();
    let ps = page_of(&d, &opts(&d));
    assert!(ps.contains("VCsp0 setcolorspace 1 setcolor") && ps.contains("VCsp0 setcolorspace 0.5 setcolor"), "{ps}");
    assert_eq!(ps.matches("imagemask").count(), 2);
}

#[test]
fn gray_colorized_ramp_scales_process_and_spot_inks_over_paper() {
    for level in [Level::Two, Level::Three] {
        let process = colorized_doc(vec![0, 128, 255], Some(Paint::solid(Color::rgb8(255, 0, 0))));
        let (ps, pixels, warnings) = colorized_samples(&process, level);
        assert!(ps.contains("/DeviceRGB setcolorspace") && !ps.contains("imagemask"));
        if level == Level::Three {
            assert!(ps.contains("/ImageType 4") && ps.contains("/MaskColor [255 255 0 0 255 255]"));
            assert_eq!(pixels, vec![255, 0, 0, 255, 128, 128, 255, 0, 255]);
            assert_eq!(warnings, vec!["partly transparent image pixels are written over white"]);
        } else {
            assert!(ps.contains("/ImageType 1") && !ps.contains("/MaskColor"));
            assert_eq!(pixels, vec![255, 0, 0, 255, 128, 128, 255, 255, 255]);
            assert_eq!(
                warnings,
                vec![
                    "partly transparent image pixels are written over white",
                    "transparent image pixels are written white at PostScript Level 2 (Level 3 masks them out)"
                ]
            );
        }

        let gray = colorized_doc(vec![0, 128, 255], Some(Paint::solid(Color::gray(0.5))));
        let (ps, pixels, warnings) = colorized_samples(&gray, level);
        assert!(ps.contains("/DeviceGray setcolorspace"));
        assert_eq!(pixels, if level == Level::Three { vec![128, 192, 0] } else { vec![128, 192, 255] });
        assert_eq!(ps.contains("/MaskColor [0 0]"), level == Level::Three);
        assert_eq!(warnings.len(), if level == Level::Three { 1 } else { 2 });

        let spot = colorized_doc(vec![0, 128, 255], Some(Paint::Solid { color: Color::rgb8(255, 128, 128), swatch: Some("Ink".into()), tint: 0.5 }));
        let (ps, pixels, warnings) = colorized_samples(&spot, level);
        assert!(ps.contains("/Separation (Ink) cvn") && ps.contains("VCsp0 setcolorspace"));
        assert_eq!(dsc(&ps, "DocumentCustomColors").as_deref(), Some("(Ink)"));
        assert_eq!(pixels, vec![128, 64, 0]);
        assert_eq!(ps.contains("/MaskColor [0 0]"), level == Level::Three);
        assert_eq!(warnings.len(), if level == Level::Three { 1 } else { 2 });

        let mut cmyk = process.clone();
        cmyk.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        let (ps, pixels, _) = colorized_samples(&cmyk, level);
        assert!(ps.contains("/DeviceCMYK setcolorspace"));
        assert_eq!(pixels.len(), 12);
        assert_eq!(&pixels[8..], if level == Level::Three { &[255, 0, 255, 0][..] } else { &[0, 0, 0, 0][..] });
    }
}

#[test]
fn continuous_colorized_coverage_without_clear_pixels_only_warns_for_midtones() {
    let d = colorized_doc(vec![0, 128, 254], Some(Paint::solid(Color::rgb8(255, 0, 255))));
    for level in [Level::Two, Level::Three] {
        let (ps, pixels, warnings) = colorized_samples(&d, level);
        assert!(ps.contains("/ImageType 1") && !ps.contains("/MaskColor"));
        assert_eq!(&pixels[..3], &[255, 0, 255]);
        assert_eq!(warnings, vec!["partly transparent image pixels are written over white"]);
    }
    let d = colorized_doc(vec![0, 128, 255], Some(Paint::solid(Color::rgb8(255, 0, 255))));
    let (ps, pixels, _) = colorized_samples(&d, Level::Three);
    assert!(ps.contains("/MaskColor [255 255 0 0 255 255]"));
    assert_eq!(&pixels[..3], &[255, 1, 255]);
    assert_eq!(&pixels[6..], &[255, 0, 255]);
}

/// A CMYK document holding [`colorized_doc`]'s image of `gray` colorized with `color`, its color
/// overprinting or not.
fn overprinting_colorized_doc(gray: Vec<u8>, color: Color, overprint: bool) -> Document {
    let mut d = colorized_doc(gray, Some(Paint::solid(color)));
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().extras_mut().colorize_overprint = overprint;
    d
}

/// A Repeater whose copies have a distortion that the page cannot hold, as a writer that did not
/// bake it meets it.
pub(crate) fn distorted_repeater(d: &mut Document) -> Node {
    let (art, boundary) = (red_rect(d), red_rect(d));
    let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(art)], Arc::new(boundary));
    let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.distorted = true;
    let effects = vec![vectorcraft_doc::Effect { id: "distort.transform".into(), params: Default::default(), visible: true }];
    grid.boundary_distortion = Some(Box::new(vectorcraft_doc::repeater::BoundaryDistortion { outline: None, effects }));
    Node::new(d.alloc_id(), NodeKind::Repeat(spec))
}

/// Clip the copies of Repeater `n` to its boundary.
pub(crate) fn clip_copies(n: &mut Node) {
    let NodeKind::Repeat(spec) = &mut n.kind else { panic!("a Repeater") };
    let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.clipped = true;
}

/// A Grid Repeat of one cell that shows a black path and then `n`.
pub(crate) fn after_a_path(d: &mut Document, n: Node) -> Node {
    let black = path(d, shapes::rectangle(Rect::new(50.0, 60.0, 150.0, 100.0)), Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(black), Arc::new(n)], 0.0, 0.0);
    let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a Grid Repeat") };
    (*rows, *cols) = (1, 1);
    Node::new(d.alloc_id(), NodeKind::Repeat(spec))
}

/// A placed document, read as `key`, whose art is a black path in a group with a geometry effect and
/// then `n`.
pub(crate) fn placed_after_an_effect(d: &mut Document, key: &str, n: Node) -> Node {
    use vectorcraft_doc::placed_document::{PlacedDocument, prime};
    let black = path(d, shapes::rectangle(Rect::new(50.0, 60.0, 150.0, 100.0)), Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut moved = Node::group(d.alloc_id(), vec![Arc::new(black)]);
    moved.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: Default::default(), visible: true });
    let art = Node::group(d.alloc_id(), vec![Arc::new(moved), Arc::new(n)]);
    let placed = PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("repeater.vectorcraft"),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width: 200.0,
        height: 200.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let blob = ImageBlob::new("application/json", vec![48]);
    prime(&placed, blob.bytes.clone(), (Document::new(200.0, 200.0), art, Rect::new(0.0, 0.0, 200.0, 200.0)));
    d.images.insert(placed.key.clone(), blob);
    Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)))
}

/// The page reports a Repeater written without its distortion only when it holds art of one: not
/// when that art, or the object that the Repeater is in, is taken back at the page limit.
#[test]
fn a_distorted_repeater_left_out_at_the_page_limit_is_not_reported() {
    for what in [
        "alone",
        "clipped",
        "in a clipping group",
        "after a path in a Grid Repeat",
        "after a path in an envelope",
        "after a group with an effect in a placed document",
    ] {
        let d = doc_with(|d| {
            let mut n = distorted_repeater(d);
            match what {
                "clipped" => clip_copies(&mut n),
                "in a clipping group" => {
                    // The end of a clipping group can pass the limit after its art fit.
                    let mut clip = red_rect(d);
                    let NodeKind::Path { clipping, .. } = &mut clip.kind else { panic!("a path") };
                    *clipping = true;
                    clip.appearance = Appearance::default().into();
                    n = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(n)], clip: true });
                }
                "after a path in a Grid Repeat" => n = after_a_path(d, n),
                "after a path in an envelope" => {
                    let black = path(d, shapes::rectangle(Rect::new(50.0, 60.0, 150.0, 100.0)), Paint::solid(Color::BLACK), Paint::None, 0.0);
                    let warp = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
                    let envelope = NodeKind::Envelope {
                        content: vec![Arc::new(black), Arc::new(n)],
                        kind: Box::new(warp),
                        frame: Box::new(Affine::IDENTITY),
                        options: Default::default(),
                        fidelity: 0.0,
                        editing: false,
                    };
                    n = Node::new(d.alloc_id(), envelope);
                }
                "after a group with an effect in a placed document" => n = placed_after_an_effect(d, "eps-repeater-page-limit", n),
                _ => {}
            }
            vec![n]
        });
        let page = |max| crate::scene::Scene::new(&d, &opts(&d)).with_max_body(max).run();
        let warned = |p: &crate::scene::Page| p.warnings.iter().any(|w| w == vectorcraft_effects::REPEATER_UNDISTORTED);
        let full = page(usize::MAX);
        assert!(warned(&full) && full.body.contains("1 0 0 rg\n"), "{what}: {}", full.body);
        for max in 1..full.body.len() {
            let page = page(max);
            assert_eq!(warned(&page), page.body.contains("1 0 0 rg\n"), "{what}, up to {max}: {:?}\n{}", page.warnings, page.body);
        }
    }
}

/// A Repeater whose copies pass what live art may generate is left out of the page, which then gives
/// no warning about it, whatever else the object that holds it draws.
#[test]
fn a_distorted_repeater_past_the_generation_limit_is_not_reported() {
    let d = doc_with(|d| {
        let n = distorted_repeater(d);
        vec![after_a_path(d, n)]
    });
    let mut seen = vec![];
    for limit in 0..64 {
        let page = vectorcraft_doc::live::with_generation_budget(limit, || crate::scene::Scene::new(&d, &opts(&d)).run());
        let warned = page.warnings.iter().any(|w| w == vectorcraft_effects::REPEATER_UNDISTORTED);
        let copies = page.body.contains("1 0 0 rg\n");
        assert_eq!(warned, copies, "room for {limit}: {:?}\n{}", page.warnings, page.body);
        seen.push((page.body.contains("0 0 0 rg\n"), copies));
    }
    assert!(seen.contains(&(true, false)) && seen.contains(&(true, true)), "the path alone, then with the copies: {seen:?}");
}

/// At the page limit the Level 2 passes of an overprinting colorized image are left out
/// together: the image is never written with some of its inks.
#[test]
fn an_overprinting_colorized_image_at_the_page_limit_keeps_all_its_inks_or_none() {
    let gray: Vec<u8> = (0..2000u32).map(|i| (i * 37 % 251) as u8).collect();
    let one = overprinting_colorized_doc(gray.clone(), Color::cmyk(0.0, 0.0, 0.0, 1.0), true);
    let two = overprinting_colorized_doc(gray, Color::cmyk(0.4, 0.0, 0.0, 1.0), true);
    let o = EpsOptions { level: Level::Two, ..opts(&two) };
    let (one, all) = (crate::scene::Scene::new(&one, &o).run().body.len(), crate::scene::Scene::new(&two, &o).run().body.len());
    assert!(all > one + 1000, "{one} {all}");
    let page = crate::scene::Scene::new(&two, &o).with_max_body(one + (all - one) / 2).run();
    assert!(page.warnings.iter().any(|w| w.contains("too large")), "{:?}", page.warnings);
    assert!(!page.body.contains("image") && !page.body.contains("VCdn"), "{}", page.body);
}

/// An overprinting colorized image in a CMYK color is written in only the process inks it puts
/// down, so the plates it leaves at zero keep the inks below: one DeviceN image at Level 3, a
/// Separation image for each ink at Level 2. Not overprinting, it stays one CMYK image.
#[test]
fn an_overprinting_colorized_image_writes_only_its_process_inks() {
    let doc = overprinting_colorized_doc;
    let ink = Color::cmyk(0.4, 0.0, 0.0, 1.0);
    let d = doc(vec![0, 128, 255], ink, true);

    let (ps, pixels, _) = colorized_samples(&d, Level::Three);
    assert!(ps.contains("/VCdn0 [/DeviceN [/Cyan /Black ] /DeviceCMYK") && ps.contains("VCdn0 setcolorspace"), "{ps}");
    assert!(!ps.contains("/DeviceCMYK setcolorspace") && ps.contains("/MaskColor [0 0 0 0]"), "{ps}");
    assert_eq!(pixels, vec![102, 255, 51, 127, 0, 0]);

    let (ps, pixels, _) = colorized_samples(&d, Level::Two);
    assert!(ps.contains("/VCdn0 [/Separation /Cyan /DeviceCMYK {0 0 0}] def"), "{ps}");
    assert!(ps.contains("/VCdn1 [/Separation /Black /DeviceCMYK {0 0 0 4 -1 roll}] def"), "{ps}");
    assert!(ps.contains("VCdn0 setcolorspace") && ps.contains("VCdn1 setcolorspace") && !ps.contains("/DeviceN"), "{ps}");
    assert_eq!(pixels, vec![102, 51, 0], "the cyan pass first");
    assert_eq!(ps.matches("/ImageType 1").count(), 2, "one image per ink: {ps}");

    // A gray color is black ink alone.
    let gray = doc(vec![0, 128, 255], Color::Gray { k: 0.6 }, true);
    for level in Level::ALL {
        let (ps, ..) = colorized_samples(&gray, level);
        assert!(ps.contains("/Black") && !ps.contains("/DeviceGray setcolorspace") && !ps.contains("/Cyan"), "{ps}");
    }

    // A stencil sets the pass's inks as its color.
    let (ps, ..) = colorized_samples(&doc(vec![0, 255, 0], ink, true), Level::Three);
    assert!(ps.contains("VCdn0 setcolorspace 0.4 1 setcolor") && ps.contains("imagemask"), "{ps}");

    // Without overprinting, and with overprints discarded, one CMYK image as before.
    let off = doc(vec![0, 128, 255], ink, false);
    let discarded = |d: &Document, level| text(&export(d, &EpsOptions { level, overprint: Overprint::Discard, ..opts(d) }, None, None).unwrap());
    for level in Level::ALL {
        for ps in [colorized_samples(&off, level).0, discarded(&d, level)] {
            assert!(ps.contains("/DeviceCMYK setcolorspace") && !ps.contains("VCdn"), "{ps}");
        }
    }

    // Paper white that overprints (Discard White Overprint off) puts no ink down.
    let mut white = doc(vec![0, 128, 255], Color::cmyk(0.0, 0.0, 0.0, 0.0), true);
    white.setup.discard_white_overprint = false;
    for level in Level::ALL {
        let ps = page_of(&white, &EpsOptions { level, ..opts(&white) });
        assert!(!ps.contains("image"), "{ps}");
    }
    // With Discard White Overprint on, it knocks out: one CMYK image, drawn without overprinting.
    white.setup.discard_white_overprint = true;
    for level in Level::ALL {
        let ps = text(&export(&white, &EpsOptions { level, ..opts(&white) }, None, None).unwrap());
        assert!(ps.contains("/DeviceCMYK setcolorspace") && !ps.contains("VCdn") && !ps.contains("true op"), "{ps}");
    }

    // The same image and color placed overprinting and not keeps two encodings.
    let mut both = d.clone();
    let mut n = (*both.layers[0].children().unwrap()[0]).clone();
    n.id = both.alloc_id();
    n.extras_mut().colorize_overprint = false;
    both.insert(both.default_layer(), usize::MAX, n).unwrap();
    let ps = text(&export(&both, &EpsOptions { level: Level::Three, ..opts(&both) }, None, None).unwrap());
    assert!(ps.contains("VCdn0 setcolorspace") && ps.contains("/DeviceCMYK setcolorspace"), "{ps}");
}

/// An overprinting colorized image in the tile of an overprinting pattern fill is written in only
/// the process inks it puts down, as it is outside a pattern, so the inks below it stay.
#[test]
fn an_overprinting_colorized_image_in_an_overprinting_pattern_writes_only_its_process_inks() {
    let mut d = overprinting_colorized_doc(vec![0, 128, 255], Color::cmyk(1.0, 0.0, 0.0, 0.0), true);
    let id = d.layers[0].children().unwrap()[0].id;
    let image = d.remove(id).unwrap();
    d.patterns.push(vectorcraft_doc::PatternDef::new("tile", vec![image]));
    let mut n = red_rect(&mut d);
    if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
        f.paint = Paint::Pattern { pattern: "tile".into(), xf: Affine::IDENTITY };
        f.overprint = true;
    }
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    for level in Level::ALL {
        let ps = page_of(&d, &EpsOptions { level, ..opts(&d) });
        assert!(ps.contains("true op") && ps.contains("VCdn0 setcolorspace") && !ps.contains("/DeviceCMYK setcolorspace"), "{level:?}: {ps}");
    }
}

/// On a separation plate, an overprinting colorized image whose color puts none of the plate's ink
/// down is drawn as nothing, so the ink below stays; one that knocks out, or whose overprint is
/// discarded, is drawn as paper. (The plate's colors come from the separator, which has already
/// applied Discard White Overprint.)
#[test]
fn a_plate_leaves_out_an_overprinting_image_without_its_ink() {
    let body = |overprint: bool, preserve: bool| {
        let mut d = colorized_doc(vec![0, 128, 255], Some(Paint::solid(Color::WHITE)));
        d.setup.discard_white_overprint = false;
        let id = d.layers[0].children().unwrap()[0].id;
        d.node_mut(id).unwrap().extras_mut().colorize_overprint = overprint;
        let o = EpsOptions { overprint: if preserve { Overprint::Preserve } else { Overprint::Discard }, ..opts(&d) };
        crate::scene::Scene::new(&d, &o).on_plate(true).run().body
    };
    assert!(!body(true, true).contains("image"), "{}", body(true, true));
    assert!(body(false, true).contains("image"), "{}", body(false, true));
    assert!(body(true, false).contains("image"), "{}", body(true, false));
}

#[test]
fn a_contour_gradient_leaves_its_zero_ink_cells_clear_only_when_overprinting() {
    let page = |overprint| {
        let mut d = doc_with(|d| {
            let stops = [GradientStop::new(0.0, Color::WHITE), GradientStop::new(0.4, Color::WHITE), GradientStop::new(1.0, Color::BLACK)];
            let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops.to_vec()))));
            let shape = shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 180.0));
            let mut node = path(d, shape, paint, Paint::None, 0.0);
            if let Some(AppearanceItem::Fill(fill)) = node.appearance.items.first_mut() {
                fill.overprint = overprint;
            }
            vec![node]
        });
        d.setup.discard_white_overprint = false;
        let o = EpsOptions { level: Level::Three, ..opts(&d) };
        crate::scene::Scene::new(&d, &o).on_plate(true).run().body
    };
    assert!(page(true).contains("/ImageType 4"), "the plate's zero-ink cells are keyed out");
    assert!(!page(false).contains("/ImageType 4"), "the same cells knock out without overprint");
}

/// The noise of a dithered contour gradient puts no ink on a plate where the gradient has none: one that
/// is white throughout and overprints has no image, and the art below it stays.
#[test]
fn a_dithered_contour_gradient_adds_no_ink_to_a_plate() {
    let page = |end| {
        let mut d = doc_with(|d| {
            let stops = vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, end)];
            let gradient = Gradient { dither: true, ..Gradient::new(GradientKind::Contour, stops) };
            let shape = shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 180.0));
            let mut node = path(d, shape, Paint::Gradient(Box::new(GradientPaint::new(gradient))), Paint::None, 0.0);
            if let Some(AppearanceItem::Fill(fill)) = node.appearance.items.first_mut() {
                fill.overprint = true;
            }
            vec![node]
        });
        d.setup.discard_white_overprint = false;
        let o = EpsOptions { level: Level::Three, ..opts(&d) };
        crate::scene::Scene::new(&d, &o).on_plate(true).run().body
    };
    assert_eq!([Color::BLACK, Color::WHITE].map(|end| page(end).contains("/ImageType ")), [true, false]);
}

/// A contour gradient on a page that has no room for its whole image takes a coarser one, which stays
/// within the page. Only a page without room for that takes the gradient's first color.
#[test]
fn a_contour_gradient_on_a_nearly_full_page_takes_a_coarser_image() {
    let d = doc_with(|d| {
        let stops = vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::BLACK)];
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))));
        vec![path(d, shapes::ellipse(Rect::new(20.0, 20.0, 180.0, 180.0)), paint, Paint::None, 0.0)]
    });
    for level in [Level::Two, Level::Three] {
        let o = EpsOptions { level, ..opts(&d) };
        let page = |max| crate::scene::Scene::new(&d, &o).with_max_body(max).run();
        let width = |body: &str| body.split("/Width ").nth(1).and_then(|rest| rest.split(' ').next()?.parse::<u32>().ok());
        let whole = page(1 << 28).body;
        let full = width(&whole).expect("the page has an image");
        let limit = whole.len() / 2;
        let half = page(limit);
        let coarse = width(&half.body).expect("half of the room still holds an image");
        assert!(coarse < full && half.body.len() <= limit, "{coarse} of {full} pixels in {} of {limit} bytes", half.body.len());
        assert!(!half.warnings.iter().any(|w| w.contains("could not be rasterized")), "{:?}", half.warnings);
        let small = page(500);
        assert_eq!(width(&small.body), None);
        assert!(small.warnings.iter().any(|w| w.contains("first color stop")), "{:?}", small.warnings);
    }
}

/// Ink in a thin band of a contour gradient that larger cells would miss is not dropped from a
/// nearly full plate without a warning.
#[test]
fn a_contour_gradient_does_not_lose_a_band_of_ink_on_a_nearly_full_plate() {
    use vectorcraft_color::{ContourDirection, ContourGradient};

    let d = doc_with(|d| {
        // Ink for 0.16 points of the 40 that the gradient spans.
        let stop = GradientStop::new;
        let stops = vec![stop(0.0, Color::WHITE), stop(0.498, Color::WHITE), stop(0.5, Color::BLACK), stop(0.502, Color::WHITE)];
        let contour = Some(ContourGradient { distance: 40.0, direction: ContourDirection::Inward, ..Default::default() });
        let paint = Paint::Gradient(Box::new(GradientPaint { contour, ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops)) }));
        let mut node = path(d, shapes::ellipse(Rect::new(20.0, 20.0, 180.0, 180.0)), paint, Paint::None, 0.0);
        if let Some(AppearanceItem::Fill(fill)) = node.appearance.items.first_mut() {
            fill.overprint = true;
        }
        vec![node]
    });
    let o = EpsOptions { level: Level::Three, ..opts(&d) };
    let page = |max| crate::scene::Scene::new(&d, &o).on_plate(true).with_max_body(max).run();
    let whole = page(1 << 28);
    assert!(whole.body.contains("/ImageType 4"), "the finest image has the band");
    let half = page(whole.body.len() / 2);
    assert!(half.warnings.iter().any(|w| w.contains("could not be rasterized")), "{:?}", half.warnings);
}

/// The image of a contour gradient between two spot inks shows them printed over each other, as the
/// canvas draws it; with a process color at one end the two mix evenly.
#[test]
fn a_contour_gradient_between_two_spot_inks_prints_them_over_each_other() {
    let halfway = |spot| {
        let stops = vec![spot_stop(0.0, "Gold Ink", GOLD, 1.0), spot_stop(1.0, "Leaf Ink", LEAF, 1.0)];
        let mut d = spot_gradient_doc_of(Gradient::new(GradientKind::Contour, stops));
        d.raster_effects_ppi = 144.0;
        d.swatches.iter_mut().filter(|w| w.name == "Leaf Ink").for_each(|w| w.spot = spot);
        let page = text(&export(&d, &EpsOptions { level: Level::Three, ..opts(&d) }, None, None).unwrap());
        assert!(page.contains("/Width 320 /Height 200"), "two pixels a point: {page}");
        let pixels = ps::inflate(&image_data(&page), 1 << 28).unwrap();
        // About halfway from the left edge to the contour's 12 points, in three channels.
        let at = (100 * 320 + 12) * 3;
        [pixels[at], pixels[at + 1], pixels[at + 2]]
    };
    // The pixel's center is 6.25 points from the edge.
    let v = 6.25 / 12.0;
    // What the inks leave of the paper: yellow is in both, the others in one.
    let overprint = Color::cmyk(v, 0.2 * (1.0 - v), 1.0 - (1.0 - 0.8 * (1.0 - v)) * (1.0 - v), 0.1 * (1.0 - v)).to_rgba8(1.0);
    let (gold, leaf) = (GOLD.to_rgb(), LEAF.to_rgb());
    let mix = [0, 1, 2].map(|i| ((gold[i] + (leaf[i] - gold[i]) * v) * 255.0).round() as u8);
    let (over, even) = (halfway(true), halfway(false));
    let near = |got: [u8; 3], want: &[u8]| got.iter().zip(want).all(|(g, w)| g.abs_diff(*w) <= 4);
    assert!(!near(mix, &overprint), "the two mixes are apart: {mix:?}, {overprint:?}");
    assert!(near(over, &overprint), "between spot inks: {over:?}, not {overprint:?}");
    assert!(near(even, &mix), "to a process color: {even:?}, not {mix:?}");
}

/// With Discard White Overprint on, an overprinting colorized image in a tint of a spot ink whose
/// color is white still overprints: it is written as that ink, which is not paper white.
#[test]
fn a_white_spot_ink_colorized_image_overprints_with_discard_white_overprint() {
    let mut d = overprinting_colorized_doc(vec![0, 128, 255], Color::WHITE, true);
    d.swatches.push(Swatch { name: "White Ink".into(), paint: Paint::solid(Color::WHITE), global: true, spot: true });
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(Paint::Solid { color: Color::WHITE, swatch: Some("White Ink".into()), tint: 0.5 }));
    d.setup.discard_white_overprint = true;
    for level in Level::ALL {
        let ps = text(&export(&d, &EpsOptions { level, ..opts(&d) }, None, None).unwrap());
        assert!(ps.contains("(White Ink) cvn") && ps.contains("true op"), "{ps}");
    }
}

#[test]
fn uncolorized_image_stays_on_original_eps_path() {
    let d = colorized_doc(vec![0, 128, 255], None);
    let ps = page_of(&d, &opts(&d));
    assert!(!ps.contains("imagemask") && ps.contains("/ImageType 1"));
    let patterned = colorized_doc(vec![0, 128, 255], Some(Paint::Pattern { pattern: "missing".into(), xf: Affine::IDENTITY }));
    assert_eq!(page_of(&patterned, &opts(&patterned)), ps);
    let mut color = png_doc();
    let original = page_of(&color, &opts(&color));
    let id = color.layers[0].children().unwrap()[0].id;
    color.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb8(255, 0, 0))));
    assert_eq!(page_of(&color, &opts(&color)), original);
}

/// A copy of the first layer's object `i`, moved by `xf`, added on top.
fn place_again(d: &mut Document, i: usize, xf: Affine) {
    let mut n = (*d.layers[0].children().unwrap()[i]).clone();
    n.id = d.alloc_id();
    if let NodeKind::Image(im) = &mut n.kind {
        im.xf = xf * im.xf;
    }
    d.insert(d.default_layer(), usize::MAX, n).unwrap();
}

/// Pixels of noise, opaque.
fn noise(w: u32, h: u32) -> image::RgbaImage {
    let mut seed = 1u32;
    image::RgbaImage::from_fn(w, h, |_, _| {
        let mut px = [255u8; 4];
        for v in &mut px[..3] {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            *v = (seed >> 16) as u8;
        }
        image::Rgba(px)
    })
}

/// The pixels of each image an EPS file's page draws, read back from the page. Those of a gray image
/// colorized by an ink are the tints of the ink that they show, and as clear as its opacity mask makes them.
fn imported_images(bytes: &[u8]) -> Vec<Vec<u8>> {
    fn walk(n: &Node, d: &Document, out: &mut Vec<Vec<u8>>) {
        if let NodeKind::Image(im) = &n.kind {
            let mut pixels = image::load_from_memory(&d.images[&im.key].bytes).unwrap().to_rgba8();
            if let Some(ink) = n.extras().colorize.as_deref().and_then(Paint::color) {
                for p in pixels.pixels_mut() {
                    let [r, g, b, _] = ink.tinted(f32::from(255 - p[0]) / 255.0).to_rgba8(1.0);
                    *p = image::Rgba([r, g, b, p[3]]);
                }
            }
            if let Some(NodeKind::Image(mask)) = n.extras().mask.as_ref().map(|mask| &mask.art.kind) {
                let mask = image::load_from_memory(&d.images[&mask.key].bytes).unwrap().to_luma8();
                assert_eq!(mask.dimensions(), pixels.dimensions());
                for (p, m) in pixels.pixels_mut().zip(mask.pixels()) {
                    p[3] = m[0];
                }
            }
            out.push(pixels.into_raw());
        }
        for c in n.children().into_iter().flatten() {
            walk(c, d, out);
        }
    }
    let r = import_with(bytes, false).unwrap();
    assert!(!r.preview, "{:?}", r.warnings);
    let mut out = vec![];
    for l in &r.document.layers {
        walk(l, &r.document, &mut out);
    }
    out
}

/// The samples of an image placed more than once, from the setup that defines them: inflated at
/// Level 3, each string run-length decoded in turn at Level 2.
fn reused_samples(ps: &str, level: Level) -> Vec<u8> {
    let setup = &ps[ps.find("%%BeginSetup").unwrap()..ps.find("%%EndSetup").unwrap()];
    match level {
        Level::Three => ps::inflate(&image_data(setup), 1 << 28).unwrap(),
        Level::Two => {
            let mut data = vec![];
            for s in setup.split("<~").skip(1) {
                let chunk = ps::ascii85_decode(&s[..s.find("~>").unwrap() + 2]).unwrap();
                assert!(chunk.len() <= 65_535, "a string holds at most 65,535 bytes: {}", chunk.len());
                data.extend(chunk);
            }
            unpack(&data)
        }
    }
}

/// The samples of a single image written where it is drawn.
fn inline_samples(ps: &str, level: Level) -> Vec<u8> {
    match level {
        Level::Three => ps::inflate(&image_data(ps), 1 << 28).unwrap(),
        Level::Two => unpack(&image_data(ps)),
    }
}

/// How many placements draw the image the setup defines as `VCim<i>`.
fn reuses(ps: &str, i: usize, level: Level) -> usize {
    match level {
        Level::Three => ps.matches(&format!("VCim{i} resetfile\n")).count(),
        Level::Two => ps.matches(&format!("{{VCi VCim{i} length lt")).count(),
    }
}

#[test]
fn an_image_placed_twice_writes_its_samples_once_at_both_levels() {
    let single = png_doc();
    let mut d = single.clone();
    place_again(&mut d, 0, Affine::translate((60.0, 80.0)) * Affine::rotate(0.5));
    for level in Level::ALL {
        let one = export(&single, &EpsOptions { level, ..opts(&single) }, None, None).unwrap();
        let one_ps = text(&one);
        assert!(!one_ps.contains("VCim"), "an image placed once is written where it is drawn: {one_ps}");
        let out = export(&d, &EpsOptions { level, ..opts(&d) }, None, None).unwrap();
        let ps = text(&out);
        checked_page(&ps);
        assert_eq!(reuses(&ps, 0, level), 2, "{ps}");
        assert!(!ps.contains("VCim1"), "{ps}");
        let body = &ps[ps.find("%%EndSetup").unwrap()..];
        assert!(!body.contains("currentfile") && !body.contains("~>"), "no samples in the page: {ps}");
        match level {
            Level::Three => {
                assert_eq!(ps.matches("/ReusableStreamDecode filter def").count(), 1, "{ps}");
                assert!(ps.contains("/Intent 0 /AsyncRead false /CloseSource false"), "{ps}");
                assert!(body.contains("/DataSource VCim0 /FlateDecode filter >> image\n"), "{ps}");
            }
            Level::Two => {
                assert!(ps.contains("/VCim0 [\n<~") && !ps.contains("ReusableStreamDecode"), "{ps}");
                assert!(body.contains("/VCi 0 def\n") && body.contains("/RunLengthDecode filter >> image\n"), "{ps}");
            }
        }
        assert_eq!(reused_samples(&ps, level), inline_samples(&one_ps, level));
        assert_eq!(out.warnings, one.warnings);
        // Read back, each placement draws the image the single placement draws.
        let once = imported_images(&one.bytes);
        assert_eq!(once.len(), 1);
        assert_eq!(imported_images(&out.bytes), vec![once[0].clone(); 2], "{level:?}");
    }
}

/// An image in an envelope is drawn as clipped pieces, all from one copy of its samples, which the
/// image placed beside the envelope also draws.
#[test]
fn an_envelopes_image_pieces_draw_one_copy_of_its_samples() {
    let mut d = png_doc();
    let mut content = (*d.layers[0].children().unwrap()[0]).clone();
    content.id = d.alloc_id();
    let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
    let envelope = Node::new(
        d.alloc_id(),
        NodeKind::Envelope {
            content: vec![Arc::new(content)],
            kind: Box::new(kind),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(Affine::IDENTITY),
        },
    );
    d.insert(d.default_layer(), usize::MAX, envelope).unwrap();
    for level in Level::ALL {
        let out = export(&d, &EpsOptions { level, ..opts(&d) }, None, None).unwrap();
        let ps = text(&out);
        checked_page(&ps);
        // The plain image and 200 pieces: 10 × 10 cells of two triangles.
        assert_eq!(reuses(&ps, 0, level), 201, "{ps}");
        assert!(!ps.contains("VCim1"), "{ps}");
        assert_eq!(ps.matches(if level == Level::Three { "/ReusableStreamDecode" } else { "<~" }).count(), 1, "{ps}");
        assert!(!out.warnings.iter().any(|w| w.contains("too large")), "{:?}", out.warnings);
    }
}

/// The pieces of a warped image reach far enough past their triangles that a viewer that draws the
/// file at a pixel a point shows no page between them, in EPS files and in legacy `.ai` files.
#[test]
fn a_warped_images_pieces_read_back_without_seams() {
    let black = image::RgbaImage::from_pixel(64, 64, image::Rgba([0, 0, 0, 255]));
    let mut d = image_doc(&black, 2.0);
    let mut photo = (*d.layers[0].children().unwrap()[0]).clone();
    let NodeKind::Image(im) = &mut photo.kind else { panic!("not an image") };
    // Cells of 8 pt that meet in the middle of pixels.
    im.xf = Affine::translate((20.5, 10.5)) * Affine::scale(2.0);
    let im = im.clone();
    *d.node_mut(photo.id).unwrap() = vectorcraft_doc::live::mesh_warp_image(&photo, &im, &|p| p, 16, false, false);
    // A legacy file's page is the box of its art: white art over the artboard keeps the image where
    // it is on the page.
    let page = shapes::rectangle(d.artboards[0].rect);
    let page = path(&mut d, page, Paint::solid(Color::rgb(1.0, 1.0, 1.0)), Paint::None, 0.0);
    d.insert(d.default_layer(), 0, page).unwrap();
    let eps = export(&d, &opts(&d), None, None).unwrap().bytes;
    let legacy = export_legacy_ai(&d, &LegacyAiOptions::default()).unwrap().bytes;
    for (what, bytes) in [("EPS", eps), ("legacy .ai", legacy)] {
        let drawn = vectorcraft_testkit::raster::render_artboard(&import_with(&bytes, false).unwrap().document);
        assert_eq!((drawn.width, drawn.height), (200, 200), "{what}");
        for (x, y) in [(19, 74), (150, 74), (84, 9), (84, 140)] {
            let beside = drawn.over_white(x, y);
            assert!(beside[0] > 240, "{what}: {beside:?} beside the image at ({x}, {y})");
        }
        let mut light = vec![];
        for y in 13..136 {
            for x in 23..146 {
                let [r, ..] = drawn.over_white(x, y);
                if r > 24 && light.len() < 8 {
                    light.push((x, y, r));
                }
            }
        }
        assert_eq!(light, vec![], "{what}");
    }
}

/// An image changed by Perspective Distort is written as the pieces of its mesh, placed so that
/// its pixel rectangle's corners land on its corners: read back, each corner of the quad is a
/// corner of one of the pieces' images.
#[test]
fn a_distorted_image_is_written_with_its_corners_on_its_quad() {
    let mut d = png_doc();
    let id = d.layers[0].children().unwrap()[0].id;
    let q = [(40.0, 10.0), (60.0, 10.0), (90.0, 90.0), (10.0, 90.0)].map(|(x, y)| Point::new(x, y));
    d.node_mut(id).unwrap().set_image_corners(q).unwrap();
    for level in Level::ALL {
        let out = export(&d, &EpsOptions { level, ..opts(&d) }, None, None).unwrap();
        let back = import::import(&out.bytes).unwrap().document;
        let (mut seen, mut pieces) = ([false; 4], 0);
        back.walk(|n| {
            if let NodeKind::Image(im) = &n.kind {
                pieces += 1;
                let (w, h) = (f64::from(im.width), f64::from(im.height));
                for p in [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)] {
                    let at = im.xf * Point::new(p.0, p.1);
                    for (i, c) in q.iter().enumerate() {
                        seen[i] |= at.distance(*c) < 0.01;
                    }
                }
            }
        });
        assert!(pieces > 2, "{level:?}: {pieces}");
        assert_eq!(seen, [true; 4], "{level:?}");
        // The pieces are clipped by the quad: a clipping path with its bounds and its area.
        let mut quad_clips = 0;
        back.walk(|n| {
            if let NodeKind::Group { children, clip: true } = &n.kind
                && let Some(p) = children.first().and_then(|c| c.path_data())
                && let Some(b) = p.bounds()
            {
                let area: f64 = p.subpaths.iter().map(|s| s.area()).sum::<f64>().abs();
                if [b.x0 - 10.0, b.y0 - 10.0, b.x1 - 90.0, b.y1 - 90.0].iter().all(|v| v.abs() < 0.01) && (area - 4000.0).abs() < 1.0 {
                    quad_clips += 1;
                }
            }
        });
        assert!(quad_clips >= 1, "{level:?}: no clipping path on the quad");
    }
}

#[test]
fn each_ink_of_a_colorized_image_placed_twice_is_written_once() {
    let first = Paint::Solid { color: Color::rgb8(255, 0, 0), swatch: Some("Ink".into()), tint: 1.0 };
    let mut d = colorized_doc(vec![0, 255, 0], Some(first));
    let mut n = (*d.layers[0].children().unwrap()[0]).clone();
    n.id = d.alloc_id();
    n.extras_mut().colorize = Some(Box::new(Paint::Solid { color: Color::rgb8(255, 128, 128), swatch: Some("Ink".into()), tint: 0.5 }));
    d.insert(d.default_layer(), usize::MAX, n).unwrap();
    place_again(&mut d, 0, Affine::translate((0.0, 50.0)));
    place_again(&mut d, 1, Affine::translate((0.0, 100.0)));
    for level in Level::ALL {
        let ps = page_of(&d, &EpsOptions { level, ..opts(&d) });
        assert_eq!((reuses(&ps, 0, level), reuses(&ps, 1, level)), (2, 2), "{ps}");
        assert_eq!(ps.matches("VCsp0 setcolorspace 1 setcolor\n").count(), 2, "{ps}");
        assert_eq!(ps.matches("VCsp0 setcolorspace 0.5 setcolor\n").count(), 2, "{ps}");
        assert_eq!(ps.matches("imagemask").count(), 4, "{ps}");
        if level == Level::Three {
            assert_eq!(ps.matches("/Intent 1 ").count(), 2, "image masks: {ps}");
        }
    }
}

/// Samples longer than PostScript's longest string: one stream at Level 3, several strings at
/// Level 2, each placement reading all of them.
#[test]
fn samples_longer_than_a_string_are_reused_at_both_levels() {
    let single = image_doc(&noise(160, 160), 1.0);
    let mut d = single.clone();
    place_again(&mut d, 0, Affine::translate((20.0, 0.0)));
    for level in Level::ALL {
        let one = export(&single, &EpsOptions { level, ..opts(&single) }, None, None).unwrap();
        let out = export(&d, &EpsOptions { level, ..opts(&d) }, None, None).unwrap();
        let ps = text(&out);
        checked_page(&ps);
        assert_eq!(reuses(&ps, 0, level), 2);
        if level == Level::Two {
            assert_eq!(ps.matches("<~").count(), 2, "160 × 160 × 3 run-length bytes take two strings");
        }
        let samples = reused_samples(&ps, level);
        assert_eq!(samples.len(), 160 * 160 * 3);
        assert_eq!(samples, inline_samples(&text(&one), level));
        let once = imported_images(&one.bytes);
        assert_eq!(imported_images(&out.bytes), vec![once[0].clone(); 2], "{level:?}");
    }
}

/// The limit on the page body counts the samples of an image placed many times once. Art taken
/// back for passing the limit takes its image placements with it.
#[test]
fn the_page_limit_counts_a_repeated_images_samples_once() {
    let single = image_doc(&noise(40, 40), 1.0);
    let o = opts(&single);
    let inline = crate::scene::Scene::new(&single, &o).run().body.len();
    let mut d = single.clone();
    for k in 1..20 {
        place_again(&mut d, 0, Affine::translate((f64::from(k), 0.0)));
    }
    let page = crate::scene::Scene::new(&d, &o).with_max_body(inline * 3).run();
    assert!(page.warnings.is_empty(), "{:?}", page.warnings);
    assert_eq!(reuses(&page.body, 0, Level::Three), 20);
    assert!(page.setup.contains("/VCim0 VCsrc"));
    // Past the limit, the placements that don't fit are left out with a warning.
    let page = crate::scene::Scene::new(&d, &o).with_max_body(inline + 1000).run();
    assert!(page.warnings.iter().any(|w| w.contains("too large")), "{:?}", page.warnings);
    let placed = reuses(&page.body, 0, Level::Three);
    assert!((2..20).contains(&placed), "{placed}");
    assert!(page.body.len() + page.setup.len() <= inline + 1000 + 400, "{}", page.body.len());
}

/// Type whose color bitmap glyphs fit under the page limit but whose run fill passes it is left
/// out with its glyph image placements: the page is the page without that type. A glyph image
/// that other art draws once more is written inline there again, and an image that other art
/// draws twice keeps its shared samples.
#[test]
fn type_taken_back_for_the_page_limit_takes_its_glyph_images_with_it() {
    use vectorcraft_doc::{CharStyle, TextObject};
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_family, colour_bitmap_font};
    vectorcraft_text::FontDb::global().add_font(colour_bitmap_font(false).unwrap());
    let black = Paint::solid(Color::rgb(0.0, 0.0, 0.0));
    let type_node = |d: &mut Document, at: Point, text: &str, fill: Paint| {
        let st = CharStyle { font_family: colour_bitmap_family(false).into(), size: 32.0, fill, ..CharStyle::default() };
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(at, text, st))))
    };
    // Six glyph images, then outlines enough for the fill to pass the limit.
    let target = format!("{}{}", COLOUR_CHAR.to_string().repeat(6), "W".repeat(40));
    // `shared`: an image drawn twice comes first; `before`: one glyph drawn with the type's image;
    // `fill`: the type's run fill (`None`: no type). A red rectangle comes last.
    let build = |shared: bool, before: bool, fill: Option<Paint>| {
        let mut d = if shared {
            let mut d = image_doc(&noise(8, 8), 1.0);
            place_again(&mut d, 0, Affine::translate((40.0, 0.0)));
            d
        } else {
            Document::new(200.0, 200.0)
        };
        let mut nodes = vec![];
        if before {
            nodes.push(type_node(&mut d, Point::new(20.0, 40.0), &COLOUR_CHAR.to_string(), black.clone()));
        }
        if let Some(fill) = fill {
            nodes.push(type_node(&mut d, Point::new(20.0, 100.0), &target, fill));
        }
        nodes.push(red_rect(&mut d));
        for n in nodes {
            d.insert(d.default_layer(), usize::MAX, n).unwrap();
        }
        d
    };
    for shared in [false, true] {
        for before in [false, true] {
            let case = format!("shared {shared}, before {before}");
            let (without, unfilled, filled) =
                (build(shared, before, None), build(shared, before, Some(Paint::None)), build(shared, before, Some(black.clone())));
            let o = opts(&filled);
            let glyph = usize::from(shared);
            let fits = crate::scene::Scene::new(&unfilled, &o).run();
            let full = crate::scene::Scene::new(&filled, &o).run();
            assert!(fits.warnings.is_empty() && full.warnings.is_empty(), "{case}: {:?} {:?}", fits.warnings, full.warnings);
            assert_eq!(reuses(&fits.body, glyph, o.level), 6 + usize::from(before), "{case}: {}", fits.body);
            assert_eq!(reuses(&full.body, glyph, o.level), 6 + usize::from(before), "{case}: {}", full.body);
            let (fits_len, full_len) = (fits.body.len() + fits.setup.len(), full.body.len() + full.setup.len());
            assert!(full_len > fits_len + 2000, "{case}: {fits_len} {full_len}");
            let limit = (fits_len + full_len) / 2;
            // Without its fill the type fits, every glyph image with it.
            let page = crate::scene::Scene::new(&unfilled, &o).with_max_body(limit).run();
            assert!(page.warnings.is_empty(), "{case}: {:?}", page.warnings);
            assert_eq!((page.setup, page.body), (fits.setup, fits.body), "{case}");
            // With it the type is taken back after its glyph images were placed.
            let page = crate::scene::Scene::new(&filled, &o).with_max_body(limit).run();
            assert!(page.warnings.iter().any(|w| w.contains("too large")), "{case}: {:?}", page.warnings);
            let alone = crate::scene::Scene::new(&without, &o).run();
            assert!(alone.warnings.is_empty(), "{case}: {:?}", alone.warnings);
            assert_eq!(reuses(&page.body, glyph, o.level), 0, "{case}: {}", page.body);
            assert!(!page.setup.contains(&format!("/VCim{glyph} ")), "{case}: {}", page.setup);
            assert_eq!(page.body.matches("/Width 16 /Height 16").count(), usize::from(before), "{case}: {}", page.body);
            assert_eq!(reuses(&page.body, 0, o.level), if shared { 2 } else { 0 }, "{case}: {}", page.body);
            assert_eq!((&page.setup, &page.body), (&alone.setup, &alone.body), "{case}");
            checked_page(&page.body);
        }
    }
}

/// A freeform gradient of `points` (x, y and color).
fn freeform(points: &[(f64, f64, Color)]) -> Paint {
    let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
    g.freeform = Some(Freeform { points: points.iter().map(|&(x, y, c)| FreeformPoint::new(Point::new(x, y), c)).collect(), ..Default::default() });
    Paint::Gradient(Box::new(g))
}

/// A square at (`x`, `y`) of side `side`, filled with a freeform gradient of `a` and `b` at a
/// fifth and four fifths of its width.
fn freeform_square(d: &mut Document, x: f64, y: f64, side: f64, a: Color, b: Color) -> Node {
    let mid = y + side / 2.0;
    let paint = freeform(&[(x + side / 5.0, mid, a), (x + side * 0.8, mid, b)]);
    path(d, shapes::rectangle(Rect::new(x, y, x + side, y + side)), paint, Paint::None, 0.0)
}

/// The image of a freeform fill ten times as wide and high as the page has the pixels a point of one
/// the page's size, and shows the same part of the gradient as the canvas.
#[test]
fn a_freeform_fill_larger_than_the_page_keeps_the_images_resolution() {
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let page_size = doc_with(|d| vec![freeform_square(d, 0.0, 0.0, 200.0, red, blue)]);
    assert!(page_of(&page_size, &opts(&page_size)).contains("/Width 200 /Height 200"));
    let large = doc_with(|d| vec![freeform_square(d, -900.0, -900.0, 2000.0, red, blue)]);
    let out = export(&large, &opts(&large), None, None).unwrap();
    // The page and a point on each side.
    let ps = text(&out);
    assert!(checked_page(&ps).contains("/Width 202 /Height 202"), "{ps}");
    vectorcraft_testkit::raster::assert_similar(
        &vectorcraft_testkit::raster::render_artboard(&large),
        &vectorcraft_testkit::raster::render_artboard(&import(&out.bytes).unwrap().document),
        6.0,
        0.02,
    );
}

/// The image of a contour gradient in a fill twenty times as wide and high as the page covers what
/// the page shows, with the samples a point of one the page's size. A fill within the limit on
/// samples is covered whole.
#[test]
fn a_contour_fill_larger_than_the_page_keeps_the_images_resolution() {
    let square = |x: f64, y: f64, side: f64| {
        let mut d = doc_with(|d| {
            let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
            let mut g = GradientPaint::new(Gradient::new(GradientKind::Contour, stops));
            g.contour = Some(ContourGradient { distance: 80.0, ..ContourGradient::default() });
            vec![path(d, shapes::rectangle(Rect::new(x, y, x + side, y + side)), Paint::Gradient(Box::new(g)), Paint::None, 0.0)]
        });
        d.raster_effects_ppi = 72.0;
        d
    };
    let within = square(100.0, -400.0, 1000.0);
    assert!(page_of(&within, &opts(&within)).contains("/Width 1000 /Height 1000"));
    // Its left edge is in the middle of the page. The other sides are a sample past the page.
    let large = square(100.0, -1900.0, 4000.0);
    let out = export(&large, &opts(&large), None, None).unwrap();
    let ps = text(&out);
    assert!(checked_page(&ps).contains("/Width 101 /Height 202"), "{ps}");
    vectorcraft_testkit::raster::assert_similar(
        &vectorcraft_testkit::raster::render_artboard(&large),
        &vectorcraft_testkit::raster::render_artboard(&import(&out.bytes).unwrap().document),
        6.0,
        0.05,
    );
}

/// A freeform gradient on a shape and on a moved copy of it is sampled the same for both: its
/// image's samples are written once, at both levels, in RGB and in CMYK.
#[test]
fn a_freeform_gradients_image_drawn_twice_writes_its_samples_once() {
    let rgb = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let cmyk = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    for (a, b) in [rgb, cmyk] {
        let single = doc_with(|d| vec![freeform_square(d, 0.0, 0.0, 64.0, a, b)]);
        let twice = doc_with(|d| vec![freeform_square(d, 0.0, 0.0, 64.0, a, b), freeform_square(d, 64.0, 64.0, 64.0, a, b)]);
        for level in Level::ALL {
            let one = export(&single, &EpsOptions { level, ..opts(&single) }, None, None).unwrap();
            let one_ps = text(&one);
            assert!(!one_ps.contains("VCim"), "a field drawn once is written where it is drawn: {one_ps}");
            let out = export(&twice, &EpsOptions { level, ..opts(&twice) }, None, None).unwrap();
            let ps = text(&out);
            checked_page(&ps);
            assert_eq!(reuses(&ps, 0, level), 2, "{ps}");
            assert!(!ps.contains("VCim1"), "{ps}");
            let body = &ps[ps.find("%%EndSetup").unwrap()..];
            assert!(!body.contains("currentfile") && !body.contains("~>"), "no samples in the page: {ps}");
            assert_eq!(reused_samples(&ps, level), inline_samples(&one_ps, level), "{level:?}");
            assert_eq!(out.warnings, one.warnings);
        }
    }
}

/// The outer band of an outside stroke lies past the box its freeform gradient is painted on: it
/// has the colors the canvas gives it, those at the box's edge, also beside a gradient point there.
#[test]
fn a_freeform_gradient_past_its_box_has_the_colors_of_the_canvas() {
    let d = doc_with(|d| {
        let paint = freeform(&[(18.0, 100.0, Color::rgb(0.0, 1.0, 0.0)), (44.0, 100.0, Color::rgb(1.0, 0.0, 0.0))]);
        let mut n = path(d, shapes::rectangle(Rect::new(40.0, 40.0, 160.0, 160.0)), Paint::None, paint, 20.0);
        n.appearance.stroke_mut().unwrap().align = vectorcraft_doc::StrokeAlign::Outside;
        vec![n]
    });
    let page = text(&export(&d, &opts(&d), None, None).unwrap());
    let size = |key: &str| {
        let at = page.find(key).unwrap() + key.len();
        page[at..].split(' ').next().unwrap().parse::<usize>().unwrap()
    };
    let (w, h) = (size("/Width "), size("/Height "));
    let pixels = ps::inflate(&image_data(&page), 1 << 28).unwrap();
    // The image covers the stroke, 20 to 180 pt each way, and the gradient's box starts at 30.
    let along = |v: f64, n: usize| ((v - 20.0) / 160.0 * n as f64) as usize;
    let at = (along(100.5, h) * w + along(22.5, w)) * 3;
    let got = &pixels[at..at + 3];
    let want = vectorcraft_testkit::raster::render_artboard(&d).over_white(22, 100);
    assert!(want[0] > 80 && want[1] > 80, "the canvas mixes both points there: {want:?}");
    assert!((0..3).all(|i| got[i].abs_diff(want[i]) <= 24), "{got:?}, not {want:?}");
}

/// The canvas draws a tile at most 2,048 pixels wide, so the edge of a freeform gradient in a larger
/// one has the colors of larger cells than the gradient's size on the page asks for, and so has the
/// image.
#[test]
fn a_freeform_gradient_in_a_large_tile_has_the_edge_colors_of_the_canvas() {
    let d = doc_with(|d| {
        // The gradient's box is 100 units wide from x 1. The canvas draws the tile at 2 pixels a
        // unit, so the box is 64 cells wide, and the center of the first is halfway between the
        // points. At the tile's size on the page it would be 256 cells wide.
        let paint = freeform(&[(1.0, 8.0, Color::rgb(0.0, 1.0, 0.0)), (2.5625, 8.0, Color::rgb(1.0, 0.0, 0.0))]);
        let art = path(d, shapes::rectangle(Rect::new(1.0, 1.0, 101.0, 101.0)), paint, Paint::None, 0.0);
        let mut def = vectorcraft_doc::PatternDef::new("large", vec![Arc::new(art)]);
        def.tile = Rect::new(0.0, 0.0, 1024.0, 1024.0);
        d.patterns.push(def);
        let tiles = Paint::Pattern { pattern: "large".into(), xf: Affine::scale(8.0) };
        vec![path(d, shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), tiles, Paint::None, 0.0)]
    });
    let page = text(&export(&d, &opts(&d), None, None).unwrap());
    let size = |key: &str| {
        let at = page.find(key).unwrap() + key.len();
        page[at..].split(' ').next().unwrap().parse::<usize>().unwrap()
    };
    let (w, h) = (size("/Width "), size("/Height "));
    let pixels = ps::inflate(&image_data(&page), 1 << 28).unwrap();
    // The image covers the gradient's box, 8 to 808 pt each way.
    let along = |v: f64, n: usize| ((v - 8.0) / 800.0 * n as f64) as usize;
    let at = (along(64.5, h) * w + along(11.5, w)) * 3;
    let got = &pixels[at..at + 3];
    let want = vectorcraft_testkit::raster::render_artboard(&d).over_white(11, 64);
    assert!(want[0] > 80 && want[1] > 80, "the canvas mixes both points there: {want:?}");
    assert!((0..3).all(|i| got[i].abs_diff(want[i]) <= 24), "{got:?}, not {want:?}");
}

/// The canvas rounds the scale it draws a tile at up to a power of two, so the edge of a freeform
/// gradient in the tile has the colors of smaller cells than the gradient's size on the page asks
/// for, and so has the image.
#[test]
fn a_freeform_gradient_in_a_tile_has_the_edge_colors_of_the_scale_the_canvas_rounds_to() {
    let d = doc_with(|d| {
        // The gradient's box is 40 units wide from x 8. At two pixels a point the canvas draws the
        // tile at 4 pixels a unit, so the box is 64 cells wide, and the center of the first is halfway
        // between the points. At the 3 pixels a unit the page asks for it would be 32 cells wide, the
        // first centered on the red point.
        let paint = freeform(&[(8.0, 28.625, Color::rgb(0.0, 1.0, 0.0)), (8.625, 28.625, Color::rgb(1.0, 0.0, 0.0))]);
        let mut art = path(d, shapes::rectangle(Rect::new(12.0, 12.0, 44.0, 44.0)), Paint::None, paint, 8.0);
        art.appearance.stroke_mut().unwrap().align = vectorcraft_doc::StrokeAlign::Outside;
        let mut def = vectorcraft_doc::PatternDef::new("rounded", vec![Arc::new(art)]);
        def.tile = Rect::new(0.0, 0.0, 200.0, 200.0);
        d.patterns.push(def);
        let tiles = Paint::Pattern { pattern: "rounded".into(), xf: Affine::scale(1.5) };
        vec![path(d, shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), tiles, Paint::None, 0.0)]
    });
    let page = text(&export(&d, &opts(&d), None, None).unwrap());
    let size = |key: &str| {
        let at = page.find(key).unwrap() + key.len();
        page[at..].split(' ').next().unwrap().parse::<usize>().unwrap()
    };
    let (w, h) = (size("/Width "), size("/Height "));
    let pixels = ps::inflate(&image_data(&page), 1 << 28).unwrap();
    // The image covers the stroke, 6 to 78 pt each way: a spot in its outer band, past the box.
    let along = |v: f64, n: usize| ((v - 6.0) / 72.0 * n as f64) as usize;
    let at = (along(43.25, h) * w + along(9.25, w)) * 3;
    let got = &pixels[at..at + 3];
    let want = vectorcraft_testkit::raster::render_region(&d, d.artboards[0].rect, 2.0).over_white(18, 86);
    assert!(want[0] > 80 && want[1] > 80, "the canvas mixes both points there: {want:?}");
    assert!((0..3).all(|i| got[i].abs_diff(want[i]) <= 24), "{got:?}, not {want:?}");
}

/// In a CMYK document the canvas draws a gradient of Lab points in larger cells, so its colors past
/// the box come from farther in, and so do the image's.
#[test]
fn lab_points_past_the_box_take_the_larger_cells_of_a_cmyk_document() {
    let mut d = doc_with(|d| {
        // The gradient's box is 512 points wide from x 40: the center of its first cell is halfway
        // between the points in cells of 8 points, and beside the black one in cells of 2.
        let paint = freeform(&[(40.0, 296.0, Color::lab(0.0, 0.0, 0.0)), (48.0, 296.0, Color::lab(100.0, 0.0, 0.0))]);
        let mut n = path(d, shapes::rectangle(Rect::new(60.0, 60.0, 532.0, 532.0)), Paint::None, paint, 40.0);
        n.appearance.stroke_mut().unwrap().align = vectorcraft_doc::StrokeAlign::Outside;
        vec![n]
    });
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    d.artboards[0].rect = Rect::new(0.0, 0.0, 600.0, 600.0);
    let page = text(&export(&d, &opts(&d), None, None).unwrap());
    let size = |key: &str| {
        let at = page.find(key).unwrap() + key.len();
        page[at..].split(' ').next().unwrap().parse::<usize>().unwrap()
    };
    let (w, h) = (size("/Width "), size("/Height "));
    let pixels = ps::inflate(&image_data(&page), 1 << 28).unwrap();
    // The image covers the stroke, 20 to 572 pt each way.
    let along = |v: f64, n: usize| ((v - 20.0) / 552.0 * n as f64) as usize;
    let at = (along(296.0, h) * w + along(30.0, w)) * 4;
    let [c, m, y, k] = [0, 1, 2, 3].map(|i| f32::from(pixels[at + i]) / 255.0);
    let shown = Color::cmyk(c, m, y, k).to_rgb();
    let want = Color::lab(50.0, 0.0, 0.0).to_rgb();
    assert!((0..3).all(|i| (shown[i] - want[i]).abs() < 0.1), "{shown:?}, not {want:?}");
}

/// Fields sampled differently are each written where they are drawn: different gradients, and one
/// gradient on shapes of different sizes.
#[test]
fn freeform_gradients_sampled_differently_dont_share_an_image() {
    let (red, blue, green) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0), Color::rgb(0.0, 1.0, 0.0));
    let colors = doc_with(|d| vec![freeform_square(d, 0.0, 0.0, 64.0, red, blue), freeform_square(d, 0.0, 0.0, 64.0, red, green)]);
    let sizes = doc_with(|d| {
        let paint = freeform(&[(20.0, 50.0, red), (80.0, 50.0, blue)]);
        vec![
            path(d, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), paint.clone(), Paint::None, 0.0),
            path(d, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 100.0)), paint, Paint::None, 0.0),
        ]
    });
    for d in [colors, sizes] {
        for level in Level::ALL {
            let ps = page_of(&d, &EpsOptions { level, ..opts(&d) });
            assert!(!ps.contains("VCim"), "{ps}");
            assert_eq!(ps.matches("} exec\n").count(), 2, "{ps}");
        }
    }
}

/// A field's second placement that passes the page limit is left out, and the first is written
/// where it is drawn. A field taken back with the shape that passed the limit leaves nothing in the
/// setup.
#[test]
fn a_field_taken_back_at_the_page_limit_leaves_no_image_behind() {
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let single = doc_with(|d| vec![freeform_square(d, 0.0, 0.0, 64.0, red, blue)]);
    let o = opts(&single);
    let inline = crate::scene::Scene::new(&single, &o).run().body;
    let twice = doc_with(|d| vec![freeform_square(d, 0.0, 0.0, 64.0, red, blue), freeform_square(d, 0.0, 0.0, 64.0, red, blue)]);
    let page = crate::scene::Scene::new(&twice, &o).with_max_body(inline.len() + 50).run();
    assert!(page.warnings.iter().any(|w| w.contains("too large")), "{:?}", page.warnings);
    assert!(page.body.starts_with(&inline), "{}", page.body);
    assert_eq!(page.body.matches("} exec\n").count(), 1, "{}", page.body);
    assert!(!page.setup.contains("VCim"), "{}", page.setup);
    // A many-sided shape whose stroke passes the limit after its fill's field was placed.
    let big = |d: &mut Document, stroke: Paint| {
        let paint = freeform(&[(60.0, 100.0, Color::rgb(0.0, 1.0, 0.0)), (140.0, 100.0, red)]);
        path(d, many_sided_outline(), paint, stroke, 1.0)
    };
    let filled = doc_with(|d| vec![big(d, Paint::None)]);
    let stroked = doc_with(|d| vec![big(d, Paint::solid(Color::rgb(0.0, 0.0, 0.0)))]);
    let fill = crate::scene::Scene::new(&filled, &o).run().body.len();
    let both = crate::scene::Scene::new(&stroked, &o).run().body.len();
    assert!(both > fill + 20_000, "{fill} {both}");
    let d = doc_with(|d| {
        let s = big(d, Paint::solid(Color::rgb(0.0, 0.0, 0.0)));
        vec![s, freeform_square(d, 0.0, 0.0, 64.0, red, blue), freeform_square(d, 0.0, 0.0, 64.0, red, blue)]
    });
    let page = crate::scene::Scene::new(&d, &o).with_max_body(fill + (both - fill) / 2).run();
    assert!(page.warnings.iter().any(|w| w.contains("too large")), "{:?}", page.warnings);
    assert_eq!(reuses(&page.body, 0, Level::Three), 2, "{}", page.body);
    assert!(page.setup.contains("/VCim0 VCsrc") && !page.setup.contains("VCim1"), "{}", page.setup);
}

/// On a plate at Level 2, an overprinting field drawn again inside the clip of its inked cells
/// is charged the reference to the image already kept against the page limit, not its samples a
/// second time: a page with room for that reference keeps both placements.
#[test]
fn a_repeated_field_clipped_on_a_plate_is_charged_its_reference_at_the_page_limit() {
    let square = |d: &mut Document| {
        // Wide spreads of pure color: paper white around the left point.
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
        let pure = |x: f64, c: Color| FreeformPoint { spread: 0.9, ..FreeformPoint::new(Point::new(x, 32.0), c) };
        g.freeform = Some(Freeform { points: vec![pure(12.0, Color::gray(0.0)), pure(52.0, Color::gray(0.6))], ..Default::default() });
        let mut n = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 64.0, 64.0)), Paint::Gradient(Box::new(g)), Paint::None, 0.0);
        for it in &mut n.appearance.items {
            *it.overprint_mut() = true;
        }
        n
    };
    let twice = doc_with(|d| vec![square(d), square(d)]);
    let o = EpsOptions { level: Level::Two, ..opts(&twice) };
    let full = crate::scene::Scene::new(&twice, &o).on_plate(true).run();
    assert!(full.warnings.is_empty(), "{:?}", full.warnings);
    assert_eq!(reuses(&full.body, 0, Level::Two), 2, "{}", full.body);
    assert!(full.body.contains("\nW\n"), "the inked cells clip the image: {}", full.body);
    // The image's samples are in the setup and the body draws them twice. The limit leaves room
    // for the body and the samples twice over (the clip is charged more than it writes), though
    // not for the samples charged again at the second placement.
    assert!(full.setup.len() > 2_000, "{}", full.setup.len());
    let limit = full.body.len() + 2 * full.setup.len();
    let page = crate::scene::Scene::new(&twice, &o).on_plate(true).with_max_body(limit).run();
    assert!(page.warnings.is_empty(), "{:?}", page.warnings);
    assert_eq!((&page.setup, &page.body), (&full.setup, &full.body));
}

/// On a plate, an overprinting freeform gradient whose cells are translucent enough that their
/// opacity takes every sample to no ink (or to paper white in RGB) draws no image at either level.
#[test]
fn a_translucent_field_whose_samples_write_no_ink_on_a_plate_draws_no_image() {
    let faint = [Color::cmyk(0.004, 0.0, 0.0, 0.0), Color::rgb(254.0 / 255.0, 254.0 / 255.0, 254.0 / 255.0)];
    for color in faint {
        let d = doc_with(|d| {
            let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
            let point = |x: f64| FreeformPoint { opacity: 0.25, ..FreeformPoint::new(Point::new(x, 32.0), color) };
            g.freeform = Some(Freeform { points: vec![point(12.0), point(52.0)], ..Default::default() });
            let mut n = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 64.0, 64.0)), Paint::Gradient(Box::new(g)), Paint::None, 0.0);
            for it in &mut n.appearance.items {
                *it.overprint_mut() = true;
            }
            vec![n]
        });
        for level in [Level::Three, Level::Two] {
            let o = EpsOptions { level, ..opts(&d) };
            let out = crate::scene::Scene::new(&d, &o).on_plate(true).run();
            assert!(!out.body.contains("image"), "{color:?} at {level:?}: {}", out.body);
        }
    }
}

/// A 200 × 200 pt document holding 8 × 8 pixels of noise as image `pic` and a three-pixel gray ramp
/// as image `gray`, its first layer holding what `nodes` makes.
fn image_doc_with(nodes: impl FnOnce(&mut Document) -> Vec<Node>) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let mut png = vec![];
    noise(8, 8).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    d.images.insert("pic".into(), ImageBlob::new("image/png", png));
    let mut gray = vec![];
    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(3, 1, vec![0, 128, 255]).unwrap())
        .write_to(&mut std::io::Cursor::new(&mut gray), image::ImageFormat::Png)
        .unwrap();
    d.images.insert("gray".into(), ImageBlob::png(gray));
    let nodes = nodes(&mut d);
    let layer = d.layers[0].id;
    for n in nodes {
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    d
}

/// One of [`image_doc_with`]'s images: `pic`, or `gray` colorized in process red.
#[derive(Clone, Copy, Debug)]
enum Pic {
    Placed,
    Colorized,
}

/// An image of `pic` at (`x`, `y`), its pixels `scale` points wide.
fn pic_node(d: &mut Document, pic: Pic, x: f64, y: f64, scale: f64) -> Node {
    let (key, width, height) = match pic {
        Pic::Placed => ("pic", 8, 8),
        Pic::Colorized => ("gray", 3, 1),
    };
    let im = ImageObject {
        key: key.into(),
        width,
        height,
        xf: Affine::translate((x, y)) * Affine::scale(scale),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    if let Pic::Colorized = pic {
        n.extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
    }
    n
}

/// A pattern whose tile is an image of `pic` about 60 points wide.
fn pic_pattern(d: &mut Document, pic: Pic) -> Paint {
    let scale = match pic {
        Pic::Placed => 8.0,
        Pic::Colorized => 20.0,
    };
    let tile = pic_node(d, pic, 0.0, 0.0, scale);
    d.patterns.push(vectorcraft_doc::PatternDef::new("tile", vec![Arc::new(tile)]));
    Paint::Pattern { pattern: "tile".into(), xf: Affine::IDENTITY }
}

/// Two overlapping 1000-sided contours, enough stroke data to cross the rollback tests' page limit. Each polygon
/// stays within the shape builder's side limit.
fn many_sided_outline() -> PathData {
    let mut outline = shapes::polygon(Point::new(100.0, 100.0), 90.0, 1000, 0.0);
    outline.subpaths.extend(shapes::polygon(Point::new(100.0, 100.0), 90.0, 1000, 0.18).subpaths);
    outline
}

/// A shape with two many-sided contours filled with each of `fills` in turn, and stroked in black when `stroked`.
fn many_sided(d: &mut Document, fills: &[Paint], stroked: bool) -> Node {
    let stroke = if stroked { Paint::solid(Color::rgb(0.0, 0.0, 0.0)) } else { Paint::None };
    let mut n = path(d, many_sided_outline(), fills[0].clone(), stroke, 1.0);
    let Some(AppearanceItem::Fill(first)) = n.appearance.items.first().cloned() else { panic!("a filled shape") };
    for (k, paint) in fills.iter().enumerate().skip(1) {
        let mut fill = first.clone();
        fill.paint = paint.clone();
        n.appearance.items.insert(k, AppearanceItem::Fill(fill));
    }
    n
}

/// A page limit that the many-sided shape of `build` (`true`: stroked) passes with its stroke and
/// not without it.
fn stroke_passes_the_limit(build: impl Fn(bool) -> Document, o: &EpsOptions) -> usize {
    let fill = crate::scene::Scene::new(&build(false), o).run().body.len();
    let both = crate::scene::Scene::new(&build(true), o).run().body.len();
    assert!(both > fill + 20_000, "{fill} {both}");
    fill + (both - fill) / 2
}

/// Art taken back for passing the page limit after it placed an image (a placed or a colorized
/// one) keeps no encoding of that image, and no cache entry names one. A later placement of the
/// image is encoded again and written where it is drawn, at both levels.
#[test]
fn a_rolled_back_node_frees_its_image_codes() {
    for pic in [Pic::Placed, Pic::Colorized] {
        for level in Level::ALL {
            let case = format!("{pic:?}, {level:?}");
            let build = |stroked: bool, after: bool| {
                image_doc_with(|d| {
                    let fill = pic_pattern(d, pic);
                    let mut nodes = vec![many_sided(d, &[fill], stroked)];
                    if after {
                        nodes.push(pic_node(d, pic, 20.0, 20.0, 4.0));
                    }
                    nodes
                })
            };
            let o = EpsOptions { level, ..opts(&build(false, false)) };
            let limit = stroke_passes_the_limit(|stroked| build(stroked, false), &o);
            let (page, uses, cached) = crate::scene::Scene::new(&build(true, false), &o).with_max_body(limit).run_with_codes();
            assert!(page.warnings.iter().any(|w| w.contains("too large")), "{case}: {:?}", page.warnings);
            assert_eq!((uses, cached), (vec![], vec![]), "{case}");
            assert!(page.body.is_empty() && page.setup.is_empty(), "{case}: {} {}", page.setup, page.body);
            let (page, uses, cached) = crate::scene::Scene::new(&build(true, true), &o).with_max_body(limit).run_with_codes();
            assert_eq!((uses, cached), (vec![1], vec![0]), "{case}");
            let alone = crate::scene::Scene::new(&image_doc_with(|d| vec![pic_node(d, pic, 20.0, 20.0, 4.0)]), &o).run();
            assert_eq!(alone.body.matches("} exec\n").count(), 1, "{case}: {}", alone.body);
            assert_eq!((&page.setup, &page.body), (&alone.setup, &alone.body), "{case}");
        }
    }
}

/// A field encoded before an image in art taken back for passing the page limit is forgotten with
/// it. Two later fields sampled the same share one image, the first one the page keeps.
#[test]
fn a_rolled_back_image_does_not_pin_an_earlier_field_code() {
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    for pic in [Pic::Placed, Pic::Colorized] {
        for level in Level::ALL {
            let case = format!("{pic:?}, {level:?}");
            let build = |stroked: bool, after: bool| {
                image_doc_with(|d| {
                    let field = freeform(&[(60.0, 100.0, Color::rgb(0.0, 1.0, 0.0)), (140.0, 100.0, red)]);
                    let fills = [field, pic_pattern(d, pic)];
                    let mut nodes = vec![many_sided(d, &fills, stroked)];
                    if after {
                        nodes.extend([freeform_square(d, 0.0, 0.0, 64.0, red, blue), freeform_square(d, 0.0, 0.0, 64.0, red, blue)]);
                    }
                    nodes
                })
            };
            let o = EpsOptions { level, ..opts(&build(false, false)) };
            let limit = stroke_passes_the_limit(|stroked| build(stroked, false), &o);
            let (page, uses, cached) = crate::scene::Scene::new(&build(true, false), &o).with_max_body(limit).run_with_codes();
            assert!(page.warnings.iter().any(|w| w.contains("too large")), "{case}: {:?}", page.warnings);
            assert_eq!((uses, cached), (vec![], vec![]), "{case}");
            let (page, uses, cached) = crate::scene::Scene::new(&build(true, true), &o).with_max_body(limit).run_with_codes();
            assert_eq!((uses, cached), (vec![2], vec![0]), "{case}");
            assert_eq!(reuses(&page.body, 0, level), 2, "{case}: {}", page.body);
            let alone = doc_with(|d| vec![freeform_square(d, 0.0, 0.0, 64.0, red, blue), freeform_square(d, 0.0, 0.0, 64.0, red, blue)]);
            let alone = crate::scene::Scene::new(&alone, &o).run();
            assert_eq!((&page.setup, &page.body), (&alone.setup, &alone.body), "{case}");
        }
    }
}

/// An image whose first placement doesn't fit under the page limit is left out with a warning and
/// keeps no encoding, though the object that draws it fits. The art before it is written.
#[test]
fn an_image_rejected_by_the_page_limit_keeps_no_unused_code() {
    for pic in [Pic::Placed, Pic::Colorized] {
        for level in Level::ALL {
            let case = format!("{pic:?}, {level:?}");
            let d = image_doc_with(|d| vec![red_rect(d), pic_node(d, pic, 20.0, 20.0, 4.0)]);
            let o = EpsOptions { level, ..opts(&d) };
            let rect = crate::scene::Scene::new(&image_doc_with(|d| vec![red_rect(d)]), &o).run();
            let full = crate::scene::Scene::new(&d, &o).run().body.len();
            let (page, uses, cached) = crate::scene::Scene::new(&d, &o).with_max_body(full - 1).run_with_codes();
            assert!(page.warnings.iter().any(|w| w.contains("too large")), "{case}: {:?}", page.warnings);
            assert_eq!((uses, cached), (vec![], vec![]), "{case}");
            assert_eq!((&page.setup, &page.body), (&rect.setup, &rect.body), "{case}");
        }
    }
}

/// An image turned away at the page limit is encoded once, not again at each later placement
/// that doesn't fit either.
#[test]
fn an_image_rejected_by_the_page_limit_is_encoded_once() {
    for pic in [Pic::Placed, Pic::Colorized] {
        for level in Level::ALL {
            let case = format!("{pic:?}, {level:?}");
            let d = image_doc_with(|d| {
                let mut nodes = vec![red_rect(d)];
                nodes.extend((0..50).map(|k| pic_node(d, pic, f64::from(k), 20.0, 4.0)));
                nodes
            });
            let o = EpsOptions { level, ..opts(&d) };
            let rect = crate::scene::Scene::new(&image_doc_with(|d| vec![red_rect(d)]), &o).run();
            let (page, encodes) = crate::scene::Scene::new(&d, &o).with_max_body(rect.body.len() + 64).run_counting_encodes();
            assert!(page.warnings.iter().any(|w| w.contains("too large")), "{case}: {:?}", page.warnings);
            assert_eq!(encodes, 1, "{case}");
            assert_eq!((&page.setup, &page.body), (&rect.setup, &rect.body), "{case}");
        }
    }
}

/// An image turned away at the page limit inside art that is then taken back is encoded again
/// once the page has room for it, and written where it is drawn.
#[test]
fn an_image_rejected_in_art_taken_back_is_encoded_again_when_it_fits() {
    for pic in [Pic::Placed, Pic::Colorized] {
        for level in Level::ALL {
            let case = format!("{pic:?}, {level:?}");
            let build = |stroked: bool, after: bool| {
                image_doc_with(|d| {
                    let fill = pic_pattern(d, pic);
                    let mut nodes = vec![many_sided(d, &[fill], stroked)];
                    if after {
                        nodes.push(pic_node(d, pic, 20.0, 20.0, 4.0));
                    }
                    nodes
                })
            };
            let o = EpsOptions { level, ..opts(&build(false, false)) };
            let solid = image_doc_with(|d| vec![many_sided(d, &[Paint::solid(Color::rgb(1.0, 0.0, 0.0))], false)]);
            // The shape's outline fits under this limit, and its first tile of the image doesn't.
            let limit = crate::scene::Scene::new(&solid, &o).run().body.len() + 64;
            let (page, encodes) = crate::scene::Scene::new(&build(false, false), &o).with_max_body(limit).run_counting_encodes();
            assert!(page.warnings.iter().any(|w| w.contains("too large")), "{case}: {:?}", page.warnings);
            assert_eq!((encodes, page.body.matches("} exec\n").count()), (1, 0), "{case}: {}", page.body);
            let (page, encodes) = crate::scene::Scene::new(&build(true, true), &o).with_max_body(limit).run_counting_encodes();
            assert_eq!(encodes, 2, "{case}");
            let alone = crate::scene::Scene::new(&image_doc_with(|d| vec![pic_node(d, pic, 20.0, 20.0, 4.0)]), &o).run();
            assert_eq!((&page.setup, &page.body), (&alone.setup, &alone.body), "{case}");
        }
    }
}

#[test]
fn run_length_and_ascii85_round_trip() {
    let cycle: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
    for data in [vec![], vec![7], vec![1, 2, 3], vec![9; 300], cycle, [vec![0; 9], vec![1, 2, 2, 2, 2, 3]].concat()] {
        let mut rl = vec![];
        ps::packbits(&data, &mut rl);
        rl.push(128);
        assert_eq!(unpack(&rl), data);
        let a85 = ps::ascii85(&data);
        // No data still writes the end marker.
        assert!(!a85.is_empty());
        assert!(a85.lines().all(|l| !l.starts_with('%') && l.len() <= 80), "{a85}");
        assert_eq!(ps::ascii85_decode(&a85).unwrap(), data);
    }
    assert_eq!(ps::ascii85(b"Man "), "9jqo^~>\n");
    assert_eq!(ps::ascii85(&[0, 0, 0, 0]), "z~>\n");
    assert!(ps::ascii85_decode("9jqo^").is_none(), "no end marker");
    // #1715: the result is bounded while it is made, not by the length of the text.
    assert_eq!(ps::ascii85_decode_within("zz~>", 8), Some(vec![0; 8]));
    assert!(ps::ascii85_decode_within("zzz~>", 8).is_none(), "three `z` are 12 bytes");
    assert!(ps::ascii85_decode_within("zz9jqo^~>", 8).is_none());
    assert!(ps::ascii85_decode_within(&format!("{}~>", "z".repeat(1 << 16)), 1 << 10).is_none());
    assert!(ps::ascii85_decode("9jqo^v~>").is_none(), "not base 85");
    assert_eq!(ps::num(1.0 / 3.0), "0.3333");
    assert_eq!((ps::num(-0.00001), ps::num(f64::NAN), ps::num(2.5)), ("0".into(), "0".into(), "2.5".into()));
    assert_eq!(ps::string("a(b)\\é"), "(a\\(b\\)\\\\\\303\\251)");
}

/// A 3 × 2 preview: black, white, transparent; then red, green, blue.
fn preview() -> Raster {
    let rgba = vec![0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 0, 255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255];
    Raster { width: 3, height: 2, rgba }
}

#[test]
fn a_tiff_preview_sits_behind_the_binary_header() {
    let d = doc_with(|d| vec![red_rect(d)]);
    for (kind, transparent) in [(Preview::TiffColor, true), (Preview::TiffColor, false), (Preview::TiffBlackWhite, true)] {
        let out = export(&d, &EpsOptions { preview: kind, transparent_preview: transparent, ..opts(&d) }, Some(&preview()), None).unwrap();
        let b = &out.bytes;
        let word = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!(&b[..4], &[0xC5, 0xD0, 0xD3, 0xC6]);
        let (ps_at, ps_len, tiff_at, tiff_len) = (word(4), word(8), word(20), word(24));
        assert_eq!((ps_at, word(12), word(16)), (30, 0, 0), "PostScript right after the header; no metafile");
        assert_eq!(tiff_at, ps_at + ps_len, "the TIFF follows the PostScript");
        assert_eq!(tiff_at + tiff_len, b.len());
        assert_eq!(&b[28..30], &[0xFF, 0xFF], "no checksum");
        assert!(b[ps_at..].starts_with(b"%!PS-Adobe-3.0 EPSF-3.0") && b[..tiff_at].ends_with(b"%%EOF\n"));
        let tiff = &b[tiff_at..];
        assert!(tiff.starts_with(b"II*\0"));
        assert_eq!(sections(b).unwrap().1, Some(tiff));
        if kind == Preview::TiffBlackWhite {
            // A bit a pixel, a byte a row, always opaque: black, white, (transparent) white; red
            // and blue are darker than mid-grey, green isn't. The strip is the file's end.
            let strip = &tiff[tiff.len() - 4..];
            assert_eq!(unpack(&[strip, &[128]].concat()), [0b1000_0000, 0b1010_0000]);
            continue;
        }
        let img = image::load_from_memory_with_format(tiff, image::ImageFormat::Tiff).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (3, 2));
        let expect: [u8; 4] = if transparent { [0, 0, 0, 0] } else { [255; 4] };
        assert_eq!(img.get_pixel(2, 0).0, expect, "transparent, or on white");
        assert_eq!(img.get_pixel(0, 1).0, [255, 0, 0, 255]);
    }
    // Asked for but not rendered: the file has no preview, and says so.
    let out = export(&d, &EpsOptions { preview: Preview::TiffColor, ..opts(&d) }, None, None).unwrap();
    assert!(out.bytes.starts_with(b"%!PS") && out.setting_notes.iter().any(|w| w.contains("preview")));
}

#[test]
fn the_native_document_and_thumbnail_come_back() {
    let d = doc_with(|d| vec![red_rect(d)]);
    let native: Vec<u8> = (0..20_000u32).flat_map(|i| (i % 251).to_le_bytes()).collect();
    for kind in [Preview::None, Preview::TiffColor] {
        let o = EpsOptions { native: Some(native.clone()), preview: kind, ..opts(&d) };
        let out = export(&d, &o, Some(&preview()), Some(&preview())).unwrap();
        assert_eq!(super::native(&out.bytes).as_deref(), Some(&native[..]));
        let png = super::thumbnail(&out.bytes).unwrap();
        assert_eq!(image::load_from_memory(&png).unwrap().to_rgba8().dimensions(), (3, 2));
        let ps = text(&out);
        checked_page(&ps);
        assert!(ps.find("%VectorCraft_BeginData: thumbnail").unwrap() < ps.find("%%BeginProlog").unwrap());
        assert!(ps.find("%VectorCraft_BeginData: native").unwrap() > ps.find("%%Trailer").unwrap());
        // test-lint: allow all-unguarded the sections found above are lines of ps
        assert!(ps.lines().all(|l| l.len() <= 255));
    }
    let plain = export(&d, &opts(&d), None, None).unwrap();
    assert_eq!((super::native(&plain.bytes), super::thumbnail(&plain.bytes)), (None, None));
    // Damaged files give nothing back.
    assert_eq!(super::native(b"%VectorCraft_BeginData: native\n% 9jqo^\n%VectorCraft_EndData\n"), None);
    let mut bad = vec![0xC5, 0xD0, 0xD3, 0xC6];
    bad.extend([0xFF; 26]);
    assert_eq!(sections(&bad), None);
}

#[test]
fn clipping_groups_clip_and_hidden_or_template_art_is_left_out() {
    let mut d = doc_with(|d| {
        let clip = path(d, shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)), Paint::None, Paint::None, 0.0);
        let inside = red_rect(d);
        let mut hidden = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
        hidden.visible = false;
        let id = d.alloc_id();
        vec![Node::new(id, NodeKind::Group { children: vec![Arc::new(clip), Arc::new(inside)], clip: true }), hidden]
    });
    let mut t = Node::layer(d.alloc_id(), "Template", vectorcraft_doc::LayerColor::Preset(0));
    if let NodeKind::Layer { template, .. } = &mut t.kind {
        *template = true;
    }
    let blue = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
    *t.children_mut().unwrap() = vec![Arc::new(blue)];
    d.layers.push(Arc::new(t));
    // The clipping path below the art it clips, and above it.
    let mut above = d.clone();
    above.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    assert_eq!(above.layers[0].children().unwrap()[0].clipping_path_index(), Some(1));
    for d in [d, above] {
        let page = page_of(&d, &opts(&d));
        let clip = page.find("W\n").unwrap();
        assert!(page[..clip].contains("q\n") && page[clip..].contains("1 0 0 rg"), "{page}");
        assert!(!page.contains("0 0 1 rg"), "hidden and template art: {page}");
    }
}

#[test]
fn an_instance_whose_art_reaches_the_region_is_written() {
    // The symbol's red rectangle, (100, 100) to (140, 140), drawn from (-50, -50): on the artboard,
    // while the 20 × 20 square around the origin, moved to (-60, -60) to (-40, -40), is off it.
    let mut d = doc_with(|d| vec![Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Far".into(), xf: Affine::translate((-50.0, -50.0)) })]);
    let art = path(&mut d, shapes::rectangle(Rect::new(100.0, 100.0, 140.0, 140.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Far".into(), art: Arc::new(art) });
    let page = page_of(&d, &opts(&d));
    assert!(page.contains("1 0 0 rg"), "{page}");
}

/// An instance stained blue by its fill writes its symbol's red art in blue, as the canvas draws it.
#[test]
fn a_stained_instance_is_written_in_its_stained_color() {
    let mut d = doc_with(|d| {
        let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((50.0, 50.0)) });
        n.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).into();
        vec![n]
    });
    let art = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
    let page = page_of(&d, &opts(&d));
    assert!(page.contains("0 0 1 rg") && !page.contains("1 0 0 rg"), "{page}");
}

#[test]
fn an_instance_whose_brush_art_reaches_the_region_is_written() {
    // The symbol's art: a line from (0, 40) to (0, 60) with a 1 pt red stroke painted by a 20 pt
    // round nib. Drawn from (-5, 0), the line lies left of the artboard, and the nib paints 10 pt
    // either side of it, onto the artboard.
    let mut d = doc_with(|d| vec![Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf: Affine::translate((-5.0, 0.0)) })]);
    let mut lib = vectorcraft_brush::library(&d);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    c.size = 20.0;
    vectorcraft_brush::store(&mut d, &lib);
    let mut art = path(&mut d, shapes::line((0.0, 40.0).into(), (0.0, 60.0).into()), Paint::None, Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 1.0);
    art.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(art) });
    let page = page_of(&d, &opts(&d));
    assert!(page.contains("1 0 0 rg"), "{page}");
}

#[test]
fn a_path_whose_brush_art_reaches_the_region_is_written() {
    // A line from (-5, 40) to (-5, 60) with a 1 pt red stroke painted by a 20 pt round nib lies
    // left of the artboard, and the nib paints 10 pt either side of it, onto the artboard: alone, in
    // a group and as a compound path. A 100 pt nib ("wide path") paints onto the artboard from 40 pt
    // left of it. Without its brush, or 100 pt left of the artboard, where the
    // nib does not reach it, the line is left out.
    let red = |x: f64, brushed: bool| {
        let mut n = Node::path(
            vectorcraft_doc::NodeId(0),
            shapes::line((x, 40.0).into(), (x, 60.0).into()),
            Appearance::basic(Paint::None, Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 1.0),
        );
        if brushed {
            n.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        }
        n
    };
    let cases: [(&str, f64, bool, bool); 6] = [
        ("path", -5.0, true, true),
        ("wide path", -40.0, true, true),
        ("group", -5.0, true, true),
        ("compound path", -5.0, true, true),
        ("unbrushed path", -5.0, false, false),
        ("far path", -100.0, true, false),
    ];
    for (what, x, brushed, written) in cases {
        let mut d = Document::new(200.0, 200.0);
        let mut lib = vectorcraft_brush::library(&d);
        let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
            panic!("the 3 pt. Round brush")
        };
        c.size = if what == "wide path" { 100.0 } else { 20.0 };
        vectorcraft_brush::store(&mut d, &lib);
        let line = red(x, brushed);
        let mut n = match what {
            "group" => Node::group(vectorcraft_doc::NodeId(0), vec![Arc::new(line)]),
            "compound path" => {
                let mut c = Node::new(
                    vectorcraft_doc::NodeId(0),
                    NodeKind::Compound { children: vec![Arc::new(red(x, false))], rule: craft_geom::FillRule::NonZero },
                );
                c.appearance = line.appearance;
                c
            }
            _ => line,
        };
        n.id = d.alloc_id();
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, n).unwrap();
        let page = page_of(&d, &opts(&d));
        assert_eq!(page.contains("1 0 0 rg") || page.contains("1 0 0 RG"), written, "{what}: {page}");
    }
}

/// Area type right of the artboard whose line starts 50 pt left of its frame, with a 1 pt red stroke
/// painted by a 40 pt round nib, is written when only the brush art along its letters reaches the
/// artboard: alone, in a group and as a symbol's art. Without the brush, or with the frame 12 pt
/// farther right, where the brush art stops short of the artboard, no red is written.
#[test]
fn area_type_whose_brush_art_along_hanging_glyphs_reaches_the_region_is_written() {
    use vectorcraft_doc::{CharStyle, TextKind, TextObject};
    let mut d = Document::new(200.0, 200.0);
    let mut lib = vectorcraft_brush::library(&d);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    c.size = 40.0;
    vectorcraft_brush::store(&mut d, &lib);
    let layer = d.layers[0].id;
    for (left, brushed, written) in [(260.0, true, true), (260.0, false, false), (272.0, true, false)] {
        for what in ["type", "group", "symbol"] {
            let mut d = d.clone();
            let mut t = TextObject::point(Point::ZERO, "Plan A", CharStyle { size: 20.0, ..Default::default() });
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(left, 10.0, left + 90.0, 60.0)) };
            t.para.left_indent = -50.0;
            t.cached_bounds = None;
            let mut stroke = Appearance::basic(Paint::None, Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 1.0);
            stroke.stroke_mut().unwrap().brush = brushed.then(|| "3 pt. Round".into());
            let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
            text.appearance = stroke.into();
            let n = match what {
                "group" => Node::group(d.alloc_id(), vec![Arc::new(text)]),
                "symbol" => {
                    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Type".into(), art: Arc::new(text) });
                    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::IDENTITY })
                }
                _ => text,
            };
            d.insert(Some(layer), usize::MAX, n).unwrap();
            let page = page_of(&d, &opts(&d));
            let red = page.contains("1 0 0 rg") || page.contains("1 0 0 RG");
            assert_eq!(red, written, "{what} at {left}, brushed={brushed}: {page}");
        }
    }
}

/// Type left of the artboard whose character stroke's miter spike reaches onto it is written,
/// alone and in a group and a symbol. Without the stroke, the type is left out.
#[test]
fn type_whose_miter_spike_reaches_the_region_is_written() {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    for (what, mitered) in [("type", true), ("group", true), ("symbol", true), ("type", false), ("group", false), ("symbol", false)] {
        let stroke = if mitered { red.clone() } else { Paint::None };
        let style = vectorcraft_doc::CharStyle { fill: red.clone(), stroke, stroke_width: 8.0, stroke_miter_limit: 10.0, ..Default::default() };
        // The wedge's tip is at x = -15 and the spike's point at about x = 13.
        let t = vectorcraft_text::test_fonts::wedge_type(Point::new(-85.0, 60.0), style).unwrap();
        let mut d = Document::new(200.0, 200.0);
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let n = match what {
            "group" => Node::group(d.alloc_id(), vec![Arc::new(text)]),
            "symbol" => {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Wedge".into(), art: Arc::new(text) });
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Wedge".into(), xf: Affine::IDENTITY })
            }
            _ => text,
        };
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, n).unwrap();
        let page = page_of(&d, &opts(&d));
        assert_eq!(page.contains("1 0 0 rg"), mitered, "{what}: {page}");
    }
}

#[test]
fn symbol_art_effects_are_written_where_they_draw() {
    // The symbol's square at (10, 40), which a Transform effect moves 100 pt right, is drawn from
    // x = 110 and not from x = 10.
    let mut d = doc_with(|d| vec![Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Moved".into(), xf: Affine::IDENTITY })]);
    let mut art = path(&mut d, shapes::rectangle(Rect::new(10.0, 40.0, 20.0, 50.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    art.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": 100.0}),
        visible: true,
    });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Moved".into(), art: Arc::new(art) });
    let page = page_of(&d, &opts(&d));
    let starts: Vec<f64> = page.lines().filter(|l| l.ends_with(" m")).map(|l| l.split_whitespace().next().unwrap().parse().unwrap()).collect();
    assert!(!starts.is_empty() && starts.iter().all(|x| (110.0..=120.0).contains(x)), "{starts:?}\n{page}");
}

#[test]
fn level_preview_and_overprint_ids_read_back() {
    assert_eq!(Level::from_id("3"), Some(Level::Three));
    assert_eq!(Level::from_id("LanguageLevel 2"), Some(Level::Two));
    assert_eq!(Level::from_id("1"), None);
    assert_eq!(Level::from_id("23"), None);
    assert_eq!(Preview::from_id(" TIFFCOLOR "), Some(Preview::TiffColor));
    assert_eq!(Preview::from_id("tiffBw"), Some(Preview::TiffBlackWhite));
    assert_eq!(Preview::from_id("tiff"), None);
    assert_eq!(Overprint::from_id("DISCARD"), Some(Overprint::Discard));
    assert_eq!(Overprint::from_id(""), None);
}

/// A colour bitmap glyph (emoji) is written as an image where it sits; the type's fill doesn't
/// paint it.
#[test]
fn colour_bitmap_glyphs_are_images() {
    use vectorcraft_doc::{CharStyle, TextObject};
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_family, colour_bitmap_font};
    vectorcraft_text::FontDb::global().add_font(colour_bitmap_font(false).unwrap());
    let d = doc_with(|d| {
        let st = CharStyle { font_family: colour_bitmap_family(false).into(), size: 32.0, ..CharStyle::default() };
        vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 100.0), &COLOUR_CHAR.to_string(), st))))]
    });
    let ps = text(&export(&d, &opts(&d), None, None).unwrap());
    checked_page(&ps);
    assert!(ps.contains("/Width 16 /Height 16"), "{ps}");
    // One em (32 pt) square, its top 24 pt above the baseline (12 of 16 px), 4 pt right of the
    // origin (2 px), in text space.
    assert!(ps.contains("[32 0 0 32 4 -24] cm"), "{ps}");
}

#[test]
fn colr_glyphs_are_vector_art() {
    use vectorcraft_doc::{CharStyle, TextObject};
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colr_family, colr_font};
    vectorcraft_text::FontDb::global().add_font(colr_font(false).unwrap());
    let d = doc_with(|d| {
        let fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0));
        let st = CharStyle { font_family: colr_family(false).into(), size: 32.0, fill, ..CharStyle::default() };
        vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 100.0), &COLOUR_CHAR.to_string(), st))))]
    });
    let ps = text(&export(&d, &opts(&d), None, None).unwrap());
    checked_page(&ps);
    assert!(!ps.contains("/Width"), "no image: {ps}");
    assert!(ps.contains("1 0 0 rg"), "the red layer: {ps}");
    assert!(ps.contains("0 0 1 rg"), "the foreground layer in the fill: {ps}");
}

/// The symbols shown in type are drawn as their art where the type places them, on a layer and in the tile
/// of a pattern.
#[test]
fn the_symbols_in_type_are_drawn_as_their_art() {
    use vectorcraft_doc::{CharStyle, InlineArt, PatternDef, Symbol, TextObject, TextRun};
    use vectorcraft_testkit::raster::{channel_diff, render_artboard};
    let red_box = |d: &Document| {
        let img = render_artboard(d);
        let red = |x: u32, y: u32| channel_diff(img.pixel(x, y), [255, 0, 0, 255]) < 24;
        let found: Vec<(u32, u32)> = (0..200).flat_map(|x| (0..200).map(move |y| (x, y))).filter(|&(x, y)| red(x, y)).collect();
        let columns = found.iter().map(|p| p.0);
        let rows = found.iter().map(|p| p.1);
        Some((columns.clone().min()?, columns.max()?, rows.clone().min()?, rows.max()?))
    };
    for in_tile in [false, true] {
        let mut d = doc_with(|d| {
            let mark = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
            d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
            let mut t = TextObject::point(Point::new(20.0, 100.0), "", CharStyle::default());
            t.runs = vec![TextRun::inline(InlineArt::new("Mark"), CharStyle::default())];
            let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
            if !in_tile {
                return vec![text];
            }
            let page = Rect::new(0.0, 0.0, 200.0, 200.0);
            d.patterns.push(PatternDef { tile: page, ..PatternDef::new("Tile", vec![Arc::new(text)]) });
            vec![path(d, shapes::rectangle(page), vectorcraft_doc::pattern::pattern_paint("Tile"), Paint::None, 0.0)]
        });
        d.resolve_inline_art();
        let drawn = red_box(&d);
        assert!(drawn.is_some(), "in a tile: {in_tile}");
        let out = export(&d, &opts(&d), None, None).unwrap();
        checked_page(&text(&out));
        assert_eq!(red_box(&import(&out.bytes).unwrap().document), drawn, "in a tile: {in_tile}");
    }
}

/// The steps of a blend in a symbol that type shows are drawn with the fills that their groups have of
/// their own: the first step, a clipping group with the last key's fill, covers its red member.
#[test]
fn the_group_fills_of_blend_steps_in_type_are_drawn() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, CharStyle, InlineArt, Symbol, TextObject, TextRun};

    let mut d = doc_with(|d| {
        let left = Rect::new(0.0, 0.0, 20.0, 20.0);
        let clip = path(d, shapes::rectangle(left), Paint::None, Paint::None, 0.0);
        let member = path(d, shapes::rectangle(left), Paint::solid(Color::rgb8(200, 0, 0)), Paint::None, 0.0);
        let mut window = Node::group(d.alloc_id(), vec![clip.into(), member.into()]);
        window.set_clips(true);
        let blue = Paint::solid(Color::rgb8(0, 0, 200));
        let last = path(d, shapes::rectangle(Rect::new(100.0, 0.0, 120.0, 20.0)), blue, Paint::None, 0.0);
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
        let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![window.into(), last.into()], spec });
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(blend) });
        let style = CharStyle { size: 30.0, ..Default::default() };
        let mut t = TextObject::point(Point::new(10.0, 100.0), "", style.clone());
        t.runs = vec![TextRun::inline(InlineArt::new("Mark"), style)];
        vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))]
    });
    d.resolve_inline_art();
    let out = export(&d, &opts(&d), None, None).unwrap();
    assert!(!out.warnings.iter().any(|w| w == vectorcraft_effects::GROUP_PAINT_LEFT_OUT), "{:?}", out.warnings);
    let back = import_with(&out.bytes, false).unwrap().document;
    let (page, canvas) = (vectorcraft_testkit::raster::render_artboard(&back), vectorcraft_testkit::raster::render_artboard(&d));
    vectorcraft_testkit::raster::assert_similar(&canvas, &page, 24.0, 0.003);
}

/// Type whose symbols hold type with symbols of its own, nested deeper than they are drawn, keeps its
/// characters in EPS and in an older `.ai` file, without the symbols and with a warning. One level less is
/// written whole.
#[test]
fn symbols_in_type_nested_too_deep_are_left_out_with_a_warning() {
    use vectorcraft_doc::{CharStyle, InlineArt, MAX_INLINE_DEPTH, Symbol, TextObject, TextRun};
    use vectorcraft_testkit::raster::{channel_diff, render_artboard};
    let [red, blue] = [Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0)].map(Paint::solid);
    // An H in `fill` before the graphic of `symbol`.
    let typed = |d: &mut Document, fill: &Paint, symbol: &str| {
        let style = CharStyle { size: 40.0, fill: fill.clone(), ..CharStyle::default() };
        let mut t = TextObject::point(Point::new(20.0, 100.0), "H", style.clone());
        t.runs.push(TextRun::inline(InlineArt::new(symbol), style));
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
    };
    let shows = |d: &Document, color: [u8; 4]| {
        let img = render_artboard(d);
        (0..200).any(|x| (0..200).any(|y| channel_diff(img.pixel(x, y), color) < 24))
    };
    for (levels, left_out) in [(MAX_INLINE_DEPTH - 1, false), (MAX_INLINE_DEPTH, true)] {
        let mut d = doc_with(|d| {
            let mark = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), blue.clone(), Paint::None, 0.0);
            d.symbols.push(Symbol { dynamic: false, name: "Level 0".into(), art: Arc::new(mark) });
            for level in 1..=levels {
                let art = typed(d, &blue, &format!("Level {}", level - 1));
                d.symbols.push(Symbol { dynamic: false, name: format!("Level {level}"), art: Arc::new(art) });
            }
            vec![typed(d, &red, &format!("Level {levels}"))]
        });
        d.resolve_inline_art();
        let eps = export(&d, &opts(&d), None, None).unwrap();
        let ai = export_legacy_ai(&d, &LegacyAiOptions::default()).unwrap();
        for (what, bytes, warnings) in [("EPS", eps.bytes, eps.warnings), ("an older .ai", ai.bytes, ai.warnings)] {
            let warned = warnings.iter().any(|w| w == crate::scene::TYPE_GRAPHICS);
            assert_eq!(warned, left_out, "{what}, {levels} levels: {warnings:?}");
            let read = import(&bytes).unwrap().document;
            assert!(shows(&read, [255, 0, 0, 255]), "{what}, {levels} levels: the characters");
            assert_eq!(shows(&read, [0, 0, 255, 255]), !left_out, "{what}, {levels} levels: the symbols");
        }
    }
}

/// The layers of a COLR glyph and the grouped tiles of a character's pattern, both drawn in text
/// space, are written the same on an artboard away from the document's origin as on one at it, for
/// type that is moved, and for type that is turned and scaled too.
#[test]
fn art_in_text_space_is_the_same_on_an_artboard_away_from_the_origin() {
    use vectorcraft_doc::{CharStyle, TextObject};
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colr_family, colr_font};
    for v1 in [false, true] {
        vectorcraft_text::FontDb::global().add_font(colr_font(v1).unwrap());
    }
    let colr = |v1: bool| CharStyle { font_family: colr_family(v1).into(), size: 24.0, ..CharStyle::default() };
    let pattern = Paint::Pattern { pattern: "tile".into(), xf: Affine::IDENTITY };
    let tiled = CharStyle { size: 24.0, fill: pattern, ..CharStyle::default() };
    // The page's art without the type's own matrix, for an artboard with its corner at `corner`.
    let page = |corner: Point, text: &str, style: &CharStyle, turned: Affine| {
        let mut t = TextObject::point(corner + Vec2::new(150.0, 150.0), text, style.clone());
        t.xf *= turned;
        let place = format!("{} cm\n", crate::ps::matrix(t.xf));
        let mut d = doc_with(|d| {
            let square = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
            let group = Node::group(d.alloc_id(), vec![Arc::new(square)]);
            d.patterns.push(vectorcraft_doc::PatternDef::new("tile", vec![Arc::new(group)]));
            vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))]
        });
        d.artboards[0].rect = Rect::from_origin_size(corner, (300.0, 300.0));
        let body = crate::scene::Scene::new(&d, &opts(&d)).run().body;
        assert!(body.contains(&place), "the type is placed by {place}: {body}");
        body.replace(&place, "")
    };
    let glyph = COLOUR_CHAR.to_string();
    let cases = [("COLR v0", &*glyph, colr(false)), ("COLR v1", &*glyph, colr(true)), ("pattern", "AB", tiled)];
    for (case, text, style) in &cases {
        for turned in [Affine::IDENTITY, Affine::rotate(std::f64::consts::FRAC_PI_2) * Affine::scale(1.5)] {
            let near = page(Point::ZERO, text, style, turned);
            assert!(near.contains("1 0 0 rg"), "{case} is drawn in red ({turned:?}): {near}");
            assert_eq!(page(Point::new(700.0, 400.0), text, style, turned), near, "{case} ({turned:?})");
        }
    }
}

/// Ruby (furigana) is written with its base text, as the canvas draws it: one more `m` per contour
/// of the reading's glyphs.
#[test]
fn ruby_is_written_with_its_type() {
    use vectorcraft_doc::{CharStyle, RubySpan, TextObject};
    let typed = |ruby: bool| {
        let mut t = TextObject::point(Point::new(20.0, 100.0), "AB", CharStyle { size: 30.0, ..CharStyle::default() });
        if ruby {
            t.ruby = vec![RubySpan::new(0, 2, "xyz")];
        }
        t
    };
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &typed(true));
    let reading = lay.ruby.iter().flat_map(|g| g.outline.elements()).filter(|e| matches!(e, kurbo::PathEl::MoveTo(_))).count();
    assert!(reading >= 3, "the reading has ink: {reading}");
    let moves = |ruby: bool| {
        let d = doc_with(|d| vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(typed(ruby))))]);
        page_of(&d, &opts(&d)).lines().filter(|l| l.ends_with(" m")).count()
    };
    assert_eq!(moves(true), moves(false) + reading, "the reading's contours are written");
}

/// The middle of each underline and strikethrough bar of `t`, in the document.
pub(crate) fn bar_middles(t: &vectorcraft_doc::TextObject) -> Vec<Point> {
    use kurbo::Shape;
    let db = vectorcraft_text::FontDb::global();
    vectorcraft_text::decorations(&vectorcraft_text::layout(db, t), db, t).iter().map(|(_, bar)| t.xf * bar.bounding_box().center()).collect()
}

/// Underline and strikethrough bars are written in the paint the canvas draws them in: the
/// characters' fill, the characters' stroke, and the type object's own fill and stroke.
#[test]
fn underline_and_strikethrough_are_written_with_their_type() {
    use vectorcraft_doc::{CharStyle, FillLayer, StrokeLayer, TextObject};
    let red = || Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let plain = CharStyle { size: 40.0, fill: Paint::None, ..CharStyle::default() };
    let cases = [
        ("characters' fill", CharStyle { fill: red(), ..plain.clone() }, vec![]),
        ("characters' stroke", CharStyle { stroke: red(), stroke_width: 4.0, ..plain.clone() }, vec![]),
        ("object's fill", plain.clone(), vec![AppearanceItem::Fill(FillLayer::new(red()))]),
        ("object's stroke", plain, vec![AppearanceItem::Stroke(StrokeLayer::new(red(), 4.0))]),
    ];
    for (case, style, items) in cases {
        // Wide spaces: the middle of a bar is clear of the letters.
        let mut t = TextObject::point(Point::new(20.0, 100.0), "I        I", CharStyle { underline: true, strikethrough: true, ..style });
        t.xf *= Affine::rotate(0.2);
        let middles = bar_middles(&t);
        assert_eq!(middles.len(), 2, "an underline and a strikethrough");
        let red_at = |t: &TextObject, exported: bool| -> Vec<bool> {
            let mut d = doc_with(|d| {
                let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t.clone())));
                n.appearance.items.clone_from(&items);
                vec![n]
            });
            if exported {
                d = import_with(&export(&d, &opts(&d), None, None).unwrap().bytes, false).unwrap().document;
            }
            let img = vectorcraft_testkit::raster::render_region(&d, Rect::new(0.0, 0.0, 200.0, 200.0), 4.0);
            let is_red =
                |p: &Point| vectorcraft_testkit::raster::channel_diff(img.pixel((p.x * 4.0) as u32, (p.y * 4.0) as u32), [255, 0, 0, 255]) < 24;
            middles.iter().map(is_red).collect()
        };
        assert_eq!(red_at(&t, false), [true, true], "{case}: the canvas");
        assert_eq!(red_at(&t, true), [true, true], "{case}: the EPS");
        t.runs[0].style.underline = false;
        let canvas = red_at(&t, false);
        assert_eq!(canvas.iter().filter(|&&on| on).count(), 1, "{case}: the canvas, struck through alone");
        assert_eq!(red_at(&t, true), canvas, "{case}: the EPS, struck through alone");
    }
}

/// Where a strikethrough crosses a letter, a stroke outside the type leaves the fill clear, as on
/// the canvas: a stroke of the characters and one of the type object itself.
#[test]
fn an_outside_stroke_stays_off_where_a_strikethrough_crosses_a_letter() {
    use vectorcraft_doc::{CharStyle, StrokeAlign, StrokeLayer, TextObject};
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let fill = CharStyle { size: 120.0, fill: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), strikethrough: true, ..CharStyle::default() };
    let characters = CharStyle { stroke: blue.clone(), stroke_width: 6.0, stroke_align: StrokeAlign::Outside, ..fill.clone() };
    let object = StrokeLayer { align: StrokeAlign::Outside, ..StrokeLayer::new(blue, 6.0) };
    for (case, style, items) in [("characters", characters, vec![]), ("object", fill, vec![AppearanceItem::Stroke(object)])] {
        // The middle of the bar is in the stem of the letter.
        let t = TextObject::point(Point::new(60.0, 150.0), "I", style);
        let middles = bar_middles(&t);
        assert_eq!(middles.len(), 1, "a strikethrough");
        let d = doc_with(|d| {
            let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
            n.appearance.items = items;
            vec![n]
        });
        let back = import_with(&export(&d, &opts(&d), None, None).unwrap().bytes, false).unwrap().document;
        for (name, d) in [("canvas", &d), ("EPS", &back)] {
            let img = vectorcraft_testkit::raster::render_region(d, Rect::new(0.0, 0.0, 200.0, 200.0), 4.0);
            assert!(img.count(|p| p == [0, 0, 255, 255]) > 1000, "{case}, {name}: the stroke shows");
            let got = img.pixel((middles[0].x * 4.0) as u32, (middles[0].y * 4.0) as u32);
            assert!(vectorcraft_testkit::raster::channel_diff(got, [255, 0, 0, 255]) < 24, "{case}, {name}: the crossing is filled: {got:?}");
        }
    }
}

/// An underline reaches under trailing spaces, past the type's bounds: a stroke outside the type
/// leaves its fill clear there too.
#[test]
fn an_outside_stroke_reaches_an_underline_under_trailing_spaces() {
    use kurbo::Shape;
    use vectorcraft_doc::{CharStyle, StrokeAlign, TextObject};
    let style = CharStyle {
        size: 60.0,
        fill: Paint::solid(Color::rgb(1.0, 0.0, 0.0)),
        stroke: Paint::solid(Color::rgb(0.0, 0.0, 1.0)),
        stroke_width: 6.0,
        stroke_align: StrokeAlign::Outside,
        underline: true,
        ..CharStyle::default()
    };
    let t = TextObject::point(Point::new(20.0, 100.0), "I        ", style);
    let db = vectorcraft_text::FontDb::global();
    let lay = vectorcraft_text::layout(db, &t);
    let bars = vectorcraft_text::decorations(&lay, db, &t);
    assert_eq!(bars.len(), 1, "an underline");
    let bar = t.xf.transform_rect_bbox(bars[0].1.bounding_box());
    assert!(t.xf.transform_rect_bbox(lay.bounds).x1 + 20.0 < bar.x1, "the underline passes the type's bounds: {bar:?}, {:?}", lay.bounds);
    let d = doc_with(|d| vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))]);
    let back = import_with(&export(&d, &opts(&d), None, None).unwrap().bytes, false).unwrap().document;
    let (inside, below) = (Point::new(bar.x1 - 10.0, bar.center().y), Point::new(bar.x1 - 10.0, bar.y1 + 3.0));
    for (name, d) in [("canvas", &d), ("EPS", &back)] {
        let img = vectorcraft_testkit::raster::render_region(d, Rect::new(0.0, 0.0, 200.0, 200.0), 4.0);
        for (p, want) in [(inside, [255, 0, 0, 255]), (below, [0, 0, 255, 255])] {
            let got = img.pixel((p.x * 4.0) as u32, (p.y * 4.0) as u32);
            assert!(vectorcraft_testkit::raster::channel_diff(got, want) < 24, "{name} at {p:?}: {got:?}, want {want:?}");
        }
    }
}

/// Type in 60 runs reads as many of its glyphs and ruby as the same type in one run, in an EPS and
/// as outlines in a legacy `.ai` file.
#[test]
fn type_in_many_runs_reads_its_glyphs_as_often_as_in_one() {
    use vectorcraft_doc::{CharStyle, RubySpan, TextObject, TextRun};
    const CHARS: usize = 60;
    let typed = |runs: usize| {
        let st = CharStyle { size: 3.0, ..CharStyle::default() };
        let mut t = TextObject::point(Point::new(10.0, 100.0), "n", st.clone());
        t.runs = (0..runs).map(|_| TextRun::new("n".repeat(CHARS / runs), st.clone())).collect();
        t.ruby = vec![RubySpan::new(0, 1, "x")];
        doc_with(|d| vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))])
    };
    let reads = |d: &Document, write: &dyn Fn(&Document)| {
        let before = vectorcraft_text::test_fonts::run_items_on_this_thread();
        write(d);
        vectorcraft_text::test_fonts::run_items_on_this_thread() - before
    };
    let eps = |d: &Document| drop(export(d, &opts(d), None, None).unwrap());
    let legacy = |d: &Document| drop(export_legacy_ai(d, &LegacyAiOptions { outline_text: true, ..LegacyAiOptions::default() }).unwrap());
    for (name, write) in [("EPS", &eps as &dyn Fn(&Document)), ("legacy .ai", &legacy)] {
        let one = reads(&typed(1), write);
        assert!(one >= 2 * (CHARS as u64 + 1), "{name}: every glyph and the ruby are read into the index and out of it: {one}");
        assert_eq!(reads(&typed(CHARS), write), one, "{name}");
    }
}

#[test]
fn tiff_preview_round_trips_when_postscript_is_unreadable() {
    let d = doc_with(|d| vec![red_rect(d)]);
    for kind in [Preview::TiffColor, Preview::TiffBlackWhite] {
        let out = export(&d, &EpsOptions { preview: kind, ..opts(&d) }, Some(&preview()), None).unwrap();
        let (ps, tiff) = sections(&out.bytes).unwrap();
        let tiff = tiff.unwrap();
        // Corrupt the PostScript body while keeping the binary header and TIFF preview intact.
        let bad_ps = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\nunknown_op\n%%EOF\n";
        let wrapped = craft_eps::wrap(bad_ps, Some(tiff), None).unwrap();
        let imported = import_with(&wrapped, false).unwrap();
        assert!(imported.preview, "{kind:?}: expected TIFF preview fallback");
        let mut has_image = false;
        imported.document.walk(|n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                has_image = true;
            }
        });
        assert!(has_image, "{kind:?}: expected preview image node");
        assert!(ps.starts_with(b"%!PS-Adobe-3.0 EPSF-3.0"));
    }
}

#[test]
fn edit_payloads_and_bounded_malformed_inputs_preserve_benign_fixtures() {
    // Ordinary benign fixture with native edit payload + TIFF preview round-trips cleanly.
    let d = doc_with(|d| vec![red_rect(d)]);
    let payload = b"vectorcraft-native-edit-payload".to_vec();
    let out = export(&d, &EpsOptions { native: Some(payload.clone()), preview: Preview::TiffColor, ..opts(&d) }, Some(&preview()), None).unwrap();
    assert!(super::has_native(&out.bytes));
    assert_eq!(super::native(&out.bytes).as_deref(), Some(payload.as_slice()));
    let benign = import_with(&out.bytes, false).unwrap();
    assert!(!benign.preview);

    // Truncated DOS EPS binary header is refused cleanly without panicking.
    let mut bad_header = vec![0xC5, 0xD0, 0xD3, 0xC6];
    bad_header.extend_from_slice(&[0xFF; 26]);
    assert!(sections(&bad_header).is_none());
    assert!(import_with(&bad_header, false).is_err());

    // Bounded malformed currentfile filter hitting EOF early does not panic or hang.
    let truncated_inline = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 10 10\n%%EndComments\n2 2 8 [2 0 0 -2 0 2] currentfile /ASCII85Decode filter false 3 colorimage\n9jqo^";
    let _ = import_with(truncated_inline, false);

    // Unterminated PostScript string at EOF is refused cleanly.
    let unterminated = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 10 10\n%%EndComments\n(unterminated";
    assert!(import_with(unterminated, false).is_err());
}

/// Process tint midtones are converted after mixing in their source model.
#[test]
fn opaque_process_tints_mix_before_eps_color_conversion() {
    // GUARDS: Lab midtones were mixed between converted output endpoints.
    let color = Color::lab(50.0, 80.0, 70.0);
    let mut d = colorized_doc(vec![127, 255, 0], Some(Paint::solid(color)));
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
    let want: Vec<_> =
        [128.0 / 255.0, 0.0, 1.0].into_iter().flat_map(|t| color.tinted(t).to_rgb().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)).collect();
    for level in [Level::Two, Level::Three] {
        let (_, samples, warnings) = colorized_samples(&d, level);
        assert_eq!(samples, want, "{level:?}");
        assert!(warnings.is_empty(), "{warnings:?}");
    }
}

/// RGB process tints flatten alpha after conversion, as explicit RGB pixels do at both levels.
#[test]
fn opaque_process_alpha_flattens_in_the_output_color_space() {
    // GUARDS: source alpha changed Lab tint conversion instead of mixing the converted tint with paper.
    let color = Color::lab(50.0, 80.0, 70.0);
    for alpha in [96, 255] {
        let mut d = colorized_doc(vec![0, 127, 255], Some(Paint::solid(color)));
        let id = d.layers[0].children().unwrap()[0].id;
        d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
        let mut png = Vec::new();
        image::GrayAlphaImage::from_raw(3, 1, vec![0, alpha, 127, alpha, 255, alpha])
            .unwrap()
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        d.images.insert("gray".into(), ImageBlob::png(png));
        let mut control = d.clone();
        control.node_mut(id).unwrap().extras_mut().colorize = None;
        let rgba: Vec<_> = [255u8, 128, 0]
            .into_iter()
            .flat_map(|dark| {
                let [r, g, b] = color.tinted(f32::from(dark) / 255.0).to_rgb().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
                [r, g, b, alpha]
            })
            .collect();
        let mut png = Vec::new();
        image::RgbaImage::from_raw(3, 1, rgba).unwrap().write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        control.images.insert("gray".into(), ImageBlob::png(png));
        for level in [Level::Two, Level::Three] {
            let (_, actual, _) = colorized_samples(&d, level);
            let (_, expected, _) = colorized_samples(&control, level);
            assert_eq!(actual.len(), 9);
            assert_eq!(actual.len(), expected.len());
            assert!(actual.iter().zip(&expected).all(|(a, b)| a.abs_diff(*b) <= 1), "{level:?} alpha {alpha}: {actual:?} vs {expected:?}");
        }
    }
}

/// Selected process plates use the converted source tint before alpha is flattened.
#[test]
fn opaque_overprint_process_tints_are_converted_before_plate_selection() {
    // GUARDS: process overprint passes scaled converted endpoints instead of converting each tint.
    use vectorcraft_color::cms;
    let intent = cms::active().settings().intent;
    for color in [Color::lab(50.0, 20.0, 30.0), Color::gray(0.7), Color::cmyk(0.2, 0.8, 0.4, 0.1)] {
        let full = color.to_cmyk_managed(intent);
        let channels: Vec<_> = (0..4).filter(|&i| full[i] > 0.0).collect();
        assert!(!channels.is_empty());
        for alpha in [96, 255] {
            let mut d = colorized_doc(vec![127], Some(Paint::solid(color)));
            d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
            let id = d.layers[0].children().unwrap()[0].id;
            let node = d.node_mut(id).unwrap();
            node.extras_mut().colorize_opaque = true;
            node.extras_mut().colorize_overprint = true;
            let mut png = Vec::new();
            image::GrayAlphaImage::from_raw(1, 1, vec![127, alpha])
                .unwrap()
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            d.images.insert("gray".into(), ImageBlob::png(png));
            let converted = color.tinted(128.0 / 255.0).to_cmyk_managed(intent);
            for level in [Level::Two, Level::Three] {
                let (_, actual, _) = colorized_samples(&d, level);
                let selected = if level == Level::Two { &channels[..1] } else { channels.as_slice() };
                let expected: Vec<_> = selected.iter().map(|&i| (converted[i] * f32::from(alpha)).round() as u8).collect();
                assert!(!actual.is_empty());
                assert_eq!(actual.len(), expected.len());
                assert!(
                    actual.iter().zip(&expected).all(|(a, b)| a.abs_diff(*b) <= 1),
                    "{color:?} {level:?} alpha {alpha}: {actual:?} vs {expected:?}"
                );
            }
        }
    }
}

#[test]
fn eps_contour_falls_back_to_the_first_stop_for_an_over_budget_outline() {
    let make = |count, contour| {
        doc_with(|d| {
            let mut shape = shapes::rectangle(Rect::new(10.0, 10.0, 18.0, 18.0));
            for i in 1..count {
                let x = 10.0 + f64::from(i % 35) * 12.0;
                let y = 10.0 + f64::from(i / 35) * 12.0;
                shape.subpaths.extend(shapes::rectangle(Rect::new(x, y, x + 8.0, y + 8.0)).subpaths);
            }
            let red = Color::rgb8(200, 40, 20);
            let paint = if contour {
                let stops = vec![GradientStop::new(0.0, red), GradientStop::new(1.0, Color::BLACK)];
                Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))))
            } else {
                Paint::solid(red)
            };
            vec![path(d, shape, paint, Paint::None, 0.0), red_rect(d)]
        })
    };
    let complex = make(1100, true);
    let solid = make(1100, false);
    assert!(page_of(&complex, &opts(&complex)) == page_of(&solid, &opts(&solid)), "the complex contour keeps its first stop");
    let mut simple = make(1, true);
    let solid = make(1, false);
    for level in [Level::Two, Level::Three] {
        let options = EpsOptions { level, ..opts(&simple) };
        assert!(page_of(&simple, &options).contains("/ImageType"));
        let expected = crate::scene::Scene::new(&solid, &options).run().body;
        simple.raster_effects_ppi = 720.0;
        let bounded = crate::scene::Scene::new(&simple, &options).with_max_body(expected.len() + 8).run();
        assert_eq!(bounded.body, expected, "the first stop fits when the image placement exceeds the page budget");
        assert!(bounded.warnings.iter().any(|w| w.contains("uses its first color stop")), "{:?}", bounded.warnings);
        assert!(bounded.warnings.iter().all(|w| !w.contains("was left out")), "{:?}", bounded.warnings);
        let omitted = crate::scene::Scene::new(&simple, &options).with_max_body(0).run();
        assert!(omitted.warnings.iter().any(|w| w.contains("PostScript was left out")), "{:?}", omitted.warnings);
    }
}

#[test]
fn eps_over_budget_contour_fallback_leaves_other_paint_rows_intact() {
    let build = |contour: bool, stroke: bool| {
        let mut doc = doc_with(|d| {
            let mut first = GradientStop::new(0.0, Color::BLACK);
            first.swatch = Some("Fallback Ink".into());
            let gradient = Gradient::new(GradientKind::Contour, vec![first, GradientStop::new(1.0, Color::WHITE)]);
            let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
            let stroke_paint = match (stroke, contour) {
                (false, _) => Paint::solid(Color::BLACK),
                (true, true) => paint.clone(),
                (true, false) => Paint::None,
            };
            let mut n = path(d, shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)), Paint::solid(Color::gray(0.5)), stroke_paint, 2.0);
            if contour && !stroke {
                let mut fill = n.appearance.fill_mut().unwrap().clone();
                fill.paint = paint;
                fill.overprint = true;
                n.appearance.items.push(AppearanceItem::Fill(fill));
            }
            vec![n]
        });
        doc.raster_effects_ppi = 720.0;
        doc.swatches.push(Swatch { name: "Fallback Ink".into(), paint: Paint::solid(Color::BLACK), global: true, spot: true });
        doc
    };
    for level in Level::ALL {
        for stroke in [false, true] {
            let doc = build(true, stroke);
            let options = EpsOptions { level, overprint: Overprint::Preserve, ..opts(&doc) };
            let expected = crate::scene::Scene::new(&build(false, stroke), &options).run();
            let actual = crate::scene::Scene::new(&doc, &options).with_max_body(expected.body.len() + 1).run();
            assert_eq!(actual.body, expected.body, "{level:?}, stroke={stroke}");
            assert_eq!(actual.setup, expected.setup, "an omitted contour adds no spot ink");
            assert!(actual.warnings.iter().any(|w| w.contains("contour gradient") && w.contains("was left out")), "{:?}", actual.warnings);
            assert!(!actual.warnings.iter().any(|w| w.contains("first color stop")), "{:?}", actual.warnings);
        }
    }
}

fn over_budget_plate_contour(first: GradientStop, overprint: bool) -> Document {
    doc_with(|d| {
        let mut shape = shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 180.0));
        for _ in 0..1000 {
            shape.subpaths.extend(shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 180.0)).subpaths);
        }
        let under = path(d, shapes::rectangle(Rect::new(10.0, 10.0, 190.0, 190.0)), Paint::solid(Color::gray(1.0)), Paint::None, 0.0);
        let gradient = Gradient::new(GradientKind::Contour, vec![first, GradientStop::new(1.0, Color::gray(1.0))]);
        let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
        let mut node = path(d, shape, paint, Paint::None, 0.0);
        node.appearance.fill_mut().unwrap().overprint = overprint;
        vec![under, node]
    })
}

#[test]
fn eps_contour_fallback_preserves_overprinted_plate_ink() {
    for (coverage, overprint, fills) in [(0.0, true, 1), (0.0, false, 2), (0.7, true, 2)] {
        let doc = over_budget_plate_contour(GradientStop::new(0.0, Color::gray(coverage)), overprint);
        let page = crate::scene::Scene::new(&doc, &opts(&doc)).on_plate(true).run();
        assert_eq!(page.body.lines().filter(|line| *line == "f").count(), fills, "coverage={coverage}, overprint={overprint}");
        let outcome = if fills == 1 { "puts no ink on the plate" } else { "uses its first color stop" };
        assert!(page.warnings.iter().any(|w| w.contains(outcome)), "{:?}", page.warnings);
    }
}

#[test]
fn eps_contour_fallback_uses_discard_white_overprint_in_composite_output() {
    let white = Color::cmyk(0.0, 0.0, 0.0, 0.0);
    for (spot, discard, overprints) in [(false, true, false), (false, false, true), (true, true, true)] {
        let mut first = GradientStop::new(0.0, white);
        first.swatch = spot.then(|| "Opaque White".into());
        first.tint = if spot { 0.5 } else { 1.0 };
        let mut doc = over_budget_plate_contour(first, true);
        doc.setup.discard_white_overprint = discard;
        doc.swatches.push(vectorcraft_color::Swatch { name: "Opaque White".into(), paint: Paint::solid(white), global: true, spot: true });
        let options = EpsOptions { overprint: Overprint::Preserve, ..opts(&doc) };
        let page = crate::scene::Scene::new(&doc, &options).run();
        assert_eq!(page.body.lines().filter(|line| *line == "f").count(), 2, "both paths are written");
        assert_eq!(page.body.lines().any(|line| line == "true op"), overprints, "spot={spot}, discard={discard}");
    }
}

#[test]
fn eps_contour_fallback_warns_about_mixed_inks() {
    let first = GradientStop { plates: Some([0.3, 0.0, 0.0, 0.0]), ..spot_stop(0.0, "Gold Ink", GOLD, 0.5) };
    let mut doc = over_budget_plate_contour(first, false);
    doc.swatches.push(vectorcraft_color::Swatch { name: "Gold Ink".into(), paint: Paint::solid(GOLD), global: true, spot: true });
    let page = crate::scene::Scene::new(&doc, &opts(&doc)).run();
    assert!(page.warnings.iter().any(|w| w.contains("cannot preserve mixed inks")), "{:?}", page.warnings);
}

#[test]
fn eps_contour_failure_warns_even_with_a_transparent_first_stop() {
    let mut first = GradientStop::new(0.0, Color::gray(1.0));
    first.opacity = 0.0;
    let doc = over_budget_plate_contour(first, false);
    let page = crate::scene::Scene::new(&doc, &opts(&doc)).on_plate(true).run();
    assert_eq!(page.body.lines().filter(|line| *line == "f").count(), 1, "only the backing artwork is drawn");
    assert!(page.warnings.iter().any(|w| w.contains("contour gradient") && w.contains("left out")), "{:?}", page.warnings);
}

#[test]
fn eps_transparent_contour_strokes_skip_outline_failures() {
    for opacity in [1.0, 0.0] {
        let doc = doc_with(|d| {
            let stops = [Color::BLACK, Color::WHITE]
                .into_iter()
                .enumerate()
                .map(|(i, color)| GradientStop { opacity, ..GradientStop::new(i as f32, color) })
                .collect();
            let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))));
            let points: Vec<_> = (0..3200)
                .map(|i| {
                    let x = if i % 2 == 0 { 15.0 } else { 85.0 };
                    Point::new(x, 20.0 + f64::from(i * 73 % 601) / 10.0)
                })
                .collect();
            let shape = PathData::single(craft_geom::SubPath::polyline(&points, false));
            let mut stroke = path(d, shape, Paint::None, paint, 4.0);
            stroke.appearance.stroke_mut().unwrap().profile = Some(vectorcraft_doc::WidthProfile::lens());
            let backing = path(d, shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), Paint::solid(Color::BLACK), Paint::None, 0.0);
            vec![backing, stroke]
        });
        let page = crate::scene::Scene::new(&doc, &opts(&doc)).run();
        assert_eq!(page.body.lines().filter(|line| *line == "f").count(), 1);
        assert_eq!(page.warnings.iter().any(|w| w.contains("contour stroke outline")), opacity > 0.0, "{:?}", page.warnings);
    }
}

#[test]
fn eps_empty_contour_exports_without_a_fallback() {
    let doc = doc_with(|d| {
        let mut shape = shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 180.0));
        shape.subpaths.extend(shape.subpaths.clone());
        let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
        let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
        let mut node = path(d, shape, paint, Paint::None, 0.0);
        node.appearance.fill_mut().unwrap().overprint = true;
        let NodeKind::Path { rule, .. } = &mut node.kind else { panic!("expected a path") };
        *rule = craft_geom::FillRule::EvenOdd;
        vec![node]
    });
    let options = EpsOptions { overprint: Overprint::Preserve, ..opts(&doc) };
    let page = crate::scene::Scene::new(&doc, &options).with_max_body(1).run();
    assert!(page.body.is_empty());
    assert!(!page.warnings.iter().any(|w| w.contains("contour gradient")), "{:?}", page.warnings);
    assert!(!page.warnings.iter().any(|w| w.contains("was left out")), "{:?}", page.warnings);
}

#[test]
fn eps_clear_contour_samples_do_not_draw_the_first_stop_under_a_tight_budget() {
    let make = |last_opacity| {
        doc_with(|d| {
            let stops = vec![
                GradientStop::new(0.0, Color::BLACK),
                GradientStop { opacity: last_opacity, ..GradientStop::new(0.0, Color::WHITE) },
                GradientStop { opacity: last_opacity, ..GradientStop::new(1.0, Color::WHITE) },
            ];
            let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))));
            vec![path(d, shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 180.0)), paint, Paint::None, 0.0)]
        })
    };
    for level in Level::ALL {
        let visible = make(1.0);
        let options = EpsOptions { level, ..opts(&visible) };
        let limited = |doc| crate::scene::Scene::new(doc, &options).with_max_body(96).run();
        assert!(crate::scene::Scene::new(&visible, &options).run().warnings.iter().any(|w| w.contains("as raster images")));
        let fallback = limited(&visible);
        assert!(fallback.body.lines().any(|line| line == "f"));
        assert!(fallback.warnings.iter().any(|w| w.contains("uses its first color stop")));
        let clear = limited(&make(0.0));
        assert!(clear.body.is_empty(), "{level:?}: {}", clear.body);
        assert!(clear.warnings.iter().all(|w| !w.contains("contour gradient")), "{:?}", clear.warnings);
    }
}

/// A page that limits a contour image to 1024 cells a side still shows a band of the gradient that
/// falls between those cells, whether its opacity or its ink on a plate makes the band.
#[test]
fn eps_contour_keeps_a_band_that_falls_between_the_cells_a_page_allows() {
    // 4096 by 128 cells at the document's resolution. Their centers are at 0.4922 and 0.5078 of the
    // ramp, and those of 1024 by 32 cells at 0.4688 and 0.5313.
    let make = |stops: Vec<GradientStop>, overprint: bool| {
        let mut doc = doc_with(|d| {
            let contour = vectorcraft_color::ContourGradient { distance: 2.0, ..Default::default() };
            let paint = GradientPaint { contour: Some(contour), ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops)) };
            let rect = Rect::from_origin_size((20.0, 20.0), (128.0, 4.0));
            let mut node = path(d, shapes::rectangle(rect), Paint::Gradient(Box::new(paint)), Paint::None, 0.0);
            node.appearance.fill_mut().unwrap().overprint = overprint;
            vec![node]
        });
        doc.raster_effects_ppi = 72.0 * 32.0;
        doc
    };
    let band = |center: f32, plate: bool| {
        let clear = |offset| {
            if plate { GradientStop::new(offset, Color::gray(0.0)) } else { GradientStop { opacity: 0.0, ..GradientStop::new(offset, Color::BLACK) } }
        };
        let ink = |offset| GradientStop::new(offset, Color::BLACK);
        make(vec![clear(0.0), clear(center - 0.006), ink(center - 0.003), ink(center + 0.003), clear(center + 0.006), clear(1.0)], plate)
    };
    for (level, plate) in Level::ALL.into_iter().flat_map(|level| [(level, false), (level, true)]) {
        let page = |doc: &Document| crate::scene::Scene::new(doc, &EpsOptions { level, ..opts(doc) }).with_max_body(16 << 20).on_plate(plate).run();
        let has = |page: &crate::scene::Page, text: &str| page.body.contains(text) || page.setup.contains(text);
        let reduced = |page: &crate::scene::Page| page.warnings.iter().any(|w| w == vectorcraft_effects::contour::ContourRaster::REDUCED_WARNING);
        let thin = page(&band(0.5078, plate));
        assert!(has(&thin, "/Width 4096 "), "{level:?}, plate={plate}: {:?}", thin.warnings);
        assert!(!reduced(&thin), "{level:?}, plate={plate}");
        let unseen = page(&band(0.5, plate));
        assert!(unseen.body.is_empty(), "{level:?}, plate={plate}: {}", unseen.body);
        assert!(!reduced(&unseen), "{level:?}, plate={plate}");
        let whole = page(&make(vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::gray(0.5))], plate));
        assert!(has(&whole, "/Width 1024 ") && reduced(&whole), "{level:?}, plate={plate}: {:?}", whole.warnings);
    }
}

/// An object that passes the page limit takes back the image of its contour gradient and the note on
/// the lower resolution of that image. An object after it leaves the note.
#[test]
fn eps_takes_back_the_note_on_a_coarser_contour_with_its_image() {
    use vectorcraft_doc::FillLayer;

    // A contour gradient, with so many fills over it in the same object or in one of their own.
    let make = |same: usize, after: usize| {
        let mut doc = doc_with(|d| {
            let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::gray(0.5))];
            let contour = vectorcraft_color::ContourGradient { distance: 2.0, ..Default::default() };
            let paint = GradientPaint { contour: Some(contour), ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops)) };
            let rect = shapes::rectangle(Rect::from_origin_size((20.0, 20.0), (128.0, 4.0)));
            let fills = |n| (0..n).map(|_| AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))));
            let mut node = path(d, rect.clone(), Paint::Gradient(Box::new(paint)), Paint::None, 0.0);
            node.appearance.items.extend(fills(same));
            let mut next = path(d, rect, Paint::None, Paint::None, 0.0);
            next.appearance.items.extend(fills(after));
            vec![node, next]
        });
        doc.raster_effects_ppi = 72.0 * 32.0;
        doc
    };
    let page = |doc: &Document, max| crate::scene::Scene::new(doc, &EpsOptions { level: Level::Three, ..opts(doc) }).with_max_body(max).run();
    let told = |page: &crate::scene::Page| {
        let has = |note: &str| page.warnings.iter().any(|w| w.contains(note));
        (page.body.contains("/Width "), has(vectorcraft_effects::contour::ContourRaster::REDUCED_WARNING), has("too large"))
    };
    let alone = page(&make(0, 0), 16 << 20);
    assert_eq!(told(&alone), (true, true, false), "{:?}", alone.warnings);
    let max = alone.body.len() + 2000;
    let (same, after) = (page(&make(400, 0), max), page(&make(0, 400), max));
    assert_eq!(told(&same), (false, false, true), "{:?}", same.warnings);
    assert_eq!(told(&after), (true, true, true), "{:?}", after.warnings);
}

#[test]
fn eps_clear_contour_stops_skip_an_oversized_fill_outline() {
    let make = |opacity| {
        doc_with(|d| {
            let mut shape = shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 180.0));
            shape.subpaths = vec![shape.subpaths[0].clone(); 1100];
            let stops = vec![
                GradientStop { opacity, ..GradientStop::new(0.0, Color::BLACK) },
                GradientStop { opacity, ..GradientStop::new(1.0, Color::WHITE) },
            ];
            let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))));
            vec![path(d, shape, paint, Paint::None, 0.0)]
        })
    };
    for opacity in [0.0, 1.0] {
        let doc = make(opacity);
        let page = crate::scene::Scene::new(&doc, &opts(&doc)).run();
        assert_eq!(page.body.lines().any(|line| line == "f"), opacity > 0.0);
        assert_eq!(page.warnings.iter().any(|w| w.contains("contour gradient")), opacity > 0.0, "{:?}", page.warnings);
    }
}

/// A live effect or a compound shape in a pattern's tile is written as what it draws: as in the
/// document whose tile holds that art as plain paths.
#[test]
fn live_art_in_tiles_is_written_as_it_draws() {
    for (what, art) in vectorcraft_testkit::fixtures::live_art() {
        let mut scratch = Document::new(200.0, 200.0);
        scratch.raise_next_id(10_000);
        let drawn = vectorcraft_effects::bake_art(&mut scratch, &art).unwrap_or_else(|| panic!("{what} is live"));
        let live = vectorcraft_testkit::fixtures::tiled(art);
        let mut plain = live.clone();
        plain.patterns[0].art = vec![Arc::new(drawn)];
        assert_eq!(page_of(&live, &opts(&live)), page_of(&plain, &opts(&plain)), "{what}");
    }
}

/// The live effects in a brush's art are written as what they draw in each copy the brush makes: as in
/// the document that holds those copies as objects.
#[test]
fn live_art_in_brushes_is_written_as_it_draws() {
    use vectorcraft_testkit::fixtures::{brushed, live_brush_art, path_lines};
    for (what, art) in live_brush_art() {
        for (kind, live, pieces) in brushed(&art) {
            let (page, want) = (page_of(&live, &opts(&live)), page_of(&pieces, &opts(&pieces)));
            assert!(!path_lines(&want).is_empty(), "{what} in a {kind} brush: {want}");
            assert_eq!(path_lines(&page), path_lines(&want), "{what} in a {kind} brush");
        }
    }
}

/// Brush art that reaches the page only by its live effects is written, though its path and the art
/// without them lie off the page.
#[test]
fn live_effects_bring_brush_art_onto_the_page() {
    use vectorcraft_testkit::fixtures::{brushed_from_off_the_page, path_lines};
    for (kind, live, pieces) in brushed_from_off_the_page() {
        let (page, want) = (page_of(&live, &opts(&live)), page_of(&pieces, &opts(&pieces)));
        assert!(!path_lines(&want).is_empty(), "{kind}: {want}");
        assert_eq!(path_lines(&page), path_lines(&want), "{kind}");
    }
}

#[test]
fn eps_contour_retries_with_the_whole_image_when_the_page_image_exceeds_the_budget() {
    let bounds = Rect::new(100.0, -100.0, 51_300.0, 300.0);
    let mut d = doc_with(|d| {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let mut g = GradientPaint::new(Gradient::new(GradientKind::Contour, stops));
        g.contour = Some(ContourGradient { distance: 80.0, ..ContourGradient::default() });
        vec![path(d, shapes::rectangle(bounds), Paint::Gradient(Box::new(g)), Paint::None, 0.0)]
    });
    d.raster_effects_ppi = 72.0;
    let o = EpsOptions { level: Level::Two, ..opts(&d) };
    let full_region = EpsOptions { region: bounds, ..o.clone() };
    let fine = crate::scene::Scene::new(&d, &o).run();
    // A page with little room limits an image to 1024 cells a side.
    let coarse = crate::scene::Scene::new(&d, &full_region).with_max_body(1 << 20).run();
    assert!(fine.body.contains("/Width 101 /Height 202"));
    assert!(coarse.body.contains("/Width 1024 /Height 8"));
    assert!(fine.body.len() > coarse.body.len());
    let budget = coarse.body.len().midpoint(fine.body.len());
    let retried = crate::scene::Scene::new(&d, &o).with_max_body(budget).run();
    assert!(retried.body == coarse.body, "{:?}", retried.warnings);
    assert_eq!(retried.warnings, coarse.warnings);
}

#[test]
fn eps_contour_coverage_budgets_the_cached_image_reference() {
    let build = |count| {
        let mut doc = doc_with(|d| {
            let stops = vec![GradientStop::new(0.0, Color::rgb8(220, 80, 10)), GradientStop::new(1.0, Color::BLACK)];
            let mut gradient = Gradient::new(GradientKind::Contour, stops);
            gradient.dither = true;
            let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
            (0..count).map(|_| path(d, shapes::ellipse(Rect::new(10.0, 10.0, 74.0, 74.0)), paint.clone(), Paint::None, 0.0)).collect()
        });
        doc.raster_effects_ppi = 144.0;
        doc
    };
    let one = build(1);
    let two = build(2);
    let o = EpsOptions { level: Level::Two, ..opts(&two) };
    let single = crate::scene::Scene::new(&one, &o).run();
    let full = crate::scene::Scene::new(&two, &o).run();
    // The second ellipse clips up to 128 rows of five path elements at two pixels per point.
    let coverage_bytes = 128 * 5 * 12;
    let budget = (full.body.len() + full.setup.len()).max(single.body.len() + coverage_bytes) + 1024;
    let reused = crate::scene::Scene::new(&two, &o).with_max_body(budget).run();
    assert!(reused.body == full.body && reused.setup == full.setup, "both placements fit as references: {:?}", reused.warnings);
    assert!(reused.body.matches("VCim").count() > single.body.matches("VCim").count());
    // A page with room for little more than one ellipse at that resolution draws both as images of
    // larger cells: the check before an image is placed keeps some bytes free, so not even the first
    // one takes the finest image.
    let budget = single.body.len() + 1;
    let (coarser, uses, _) = crate::scene::Scene::new(&two, &o).with_max_body(budget).run_with_codes();
    assert_eq!(uses.iter().sum::<usize>(), 2, "each ellipse is an image: {uses:?}");
    assert!(coarser.body.len() <= budget, "{} of {budget} bytes", coarser.body.len());
    assert!(!coarser.body.contains("/Width 128 ") && !coarser.setup.contains("/Width 128 "));
    assert!(coarser.warnings.iter().any(|w| w.contains("lower resolution")), "{:?}", coarser.warnings);
    assert!(!coarser.warnings.iter().any(|w| w.contains("uses its first color stop")), "{:?}", coarser.warnings);
}

/// Three steps between a clipping group with a red member and a blue path. The first is the clipping
/// group with the path's fill as its own, which covers its red member on the page as on the canvas.
#[test]
fn a_step_that_is_a_group_with_a_fill_of_its_own_is_painted() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    let blue = Color::rgb8(0, 0, 200);
    let d = doc_with(|d| {
        let left = Rect::new(10.0, 10.0, 30.0, 30.0);
        let clip = path(d, shapes::rectangle(left), Paint::None, Paint::None, 0.0);
        let member = path(d, shapes::rectangle(left), Paint::solid(Color::rgb8(200, 0, 0)), Paint::None, 0.0);
        let mut window = Node::group(d.alloc_id(), vec![clip.into(), member.into()]);
        window.set_clips(true);
        let last = path(d, shapes::rectangle(Rect::new(150.0, 10.0, 170.0, 30.0)), Paint::solid(blue), Paint::None, 0.0);
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
        vec![Node::new(d.alloc_id(), NodeKind::Blend { children: vec![window.into(), last.into()], spec })]
    });
    let out = export(&d, &opts(&d), None, None).unwrap();
    assert!(!out.warnings.iter().any(|w| w == vectorcraft_effects::GROUP_PAINT_LEFT_OUT), "{:?}", out.warnings);
    let back = import_with(&out.bytes, false).unwrap().document;
    let (page, canvas) = (vectorcraft_testkit::raster::render_artboard(&back), vectorcraft_testkit::raster::render_artboard(&d));
    let of_step = canvas.over_white(55, 20);
    assert!(of_step[2] > 150 && of_step[0] < 50, "the first step is blue on the canvas: {of_step:?}");
    vectorcraft_testkit::raster::assert_similar(&canvas, &page, 24.0, 0.003);
}

/// A CMYK image keeps its inks where the file's colors are CMYK, and has the colors a fill of them
/// has where they are RGB.
#[test]
fn cmyk_images_keep_their_inks_or_the_colors_the_canvas_shows() {
    let ink = [204, 51, 0, 26];
    let mut d = png_doc();
    let inks = vectorcraft_doc::cmyk::Inks::new(4, 2, ink.repeat(8)).unwrap();
    d.images.insert("pic".into(), ImageBlob::cmyk_tiff(&inks).unwrap());
    vectorcraft_color::cms::with_active(Arc::new(vectorcraft_color::cms::Cms::default()), || {
        let samples = |cmyk| {
            let page = text(&export(&d, &EpsOptions { cmyk, ..opts(&d) }, None, None).unwrap());
            let mut raw = vec![];
            std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(image_data(&page).as_slice()), &mut raw).unwrap();
            raw
        };
        assert_eq!(samples(true), ink.repeat(8));
        let (rgb, fill) = (samples(false), Color::cmyk(0.8, 0.2, 0.0, 26.0 / 255.0).to_rgba8(1.0));
        assert_eq!(rgb.len(), 3 * 8);
        assert!(rgb[..3].iter().zip(fill).all(|(a, b)| a.abs_diff(b) <= 2), "{:?}, not {fill:?}", &rgb[..3]);
    });
}

/// Type of a hundredth of a point stretched to 84 by 42 looks as the same type set at 14 pt does on
/// the canvas: its fitted dashes and its pattern stroke are outlined at the size they are shown at.
/// A pattern's art shows the same with strokes and without.
#[test]
fn tiny_stretched_type_keeps_its_outlined_strokes() {
    use vectorcraft_doc::{CharStyle, PatternDef, TextObject};
    // The size the type is shown at, and whether the art of its pattern has a stroke, for a pattern.
    let shown = |size: f64, (w, h): (f64, f64), stroked: Option<bool>| {
        let patterned = stroked.is_some();
        let mut d = doc_with(|d| {
            let stroke =
                if patterned { Paint::Pattern { pattern: "Dots".into(), xf: Affine::scale(size / 14.0) } } else { Paint::solid(Color::BLACK) };
            let dash = Dash { pattern: vec![0.3 * size, 0.4 * size], offset: 0.0, align_corners: true };
            let stroke_dash = (!patterned).then_some(dash);
            let style = CharStyle { size, fill: Paint::None, stroke, stroke_width: 0.15 * size, stroke_dash, ..Default::default() };
            let mut text = TextObject::point(Point::new(40.0, 120.0), "O", style);
            text.xf *= Affine::scale_non_uniform(w / size, h / size);
            vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)))]
        });
        // A filled square of 3, with its stroke when it has one, which is as heavy for its size however
        // large the tiles are.
        let black = Paint::solid(Color::BLACK);
        let (inset, line) = if stroked == Some(true) { (0.5, black.clone()) } else { (0.0, Paint::None) };
        let dot = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 3.0, 3.0).inset(-inset)), black, line, 1.0);
        let mut dots = PatternDef::new("Dots", vec![Arc::new(dot)]);
        dots.tile = Rect::new(0.0, 0.0, 6.0, 6.0);
        d.patterns.push(dots);
        d
    };
    for (at, stroked) in [((84.0, 42.0), None), ((84.0, 42.0), Some(false)), ((84.0, 84.0), Some(true)), ((84.0, 42.0), Some(true))] {
        let tiny = shown(0.014, at, stroked);
        let back = import_with(&export(&tiny, &opts(&tiny), None, None).unwrap().bytes, false).unwrap().document;
        let canvas = vectorcraft_testkit::raster::render_artboard(&shown(14.0, at, stroked));
        assert!(canvas.ink() > 200, "the stroke shows on the canvas");
        vectorcraft_testkit::raster::assert_similar(&canvas, &vectorcraft_testkit::raster::render_artboard(&back), 24.0, 0.003);
    }
}

/// An "O" set at `size` in `style`, whose lengths are in sizes, and shown at 84 pt.
fn enlarged_o(size: f64, style: vectorcraft_doc::CharStyle) -> Document {
    use vectorcraft_doc::{CharStyle, TextObject};
    doc_with(|d| {
        let style = CharStyle { size, stroke_width: style.stroke_width * size, ..style };
        let mut text = TextObject::point(Point::new(40.0, 120.0), "O", style);
        text.xf *= Affine::scale(84.0 / size);
        vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)))]
    })
}

/// The fill and the plain stroke of type set at a thousandth of a point and enlarged 60,000 times
/// look as those of the same type set at 14 pt: their numbers keep the page's precision.
#[test]
fn tiny_enlarged_type_keeps_its_fill_and_plain_stroke() {
    use vectorcraft_doc::CharStyle;
    use vectorcraft_testkit::raster::{assert_similar, render_artboard};
    let black = || Paint::solid(Color::BLACK);
    let filled = CharStyle { fill: black(), ..CharStyle::default() };
    let outlined = CharStyle { fill: Paint::None, stroke: black(), stroke_width: 0.1, ..CharStyle::default() };
    for style in [filled, outlined] {
        let tiny = enlarged_o(0.0014, style.clone());
        let back = import_with(&export(&tiny, &opts(&tiny), None, None).unwrap().bytes, false).unwrap().document;
        let canvas = render_artboard(&enlarged_o(14.0, style));
        assert!(canvas.ink() > 200, "the type shows on the canvas");
        assert_similar(&canvas, &render_artboard(&back), 24.0, 0.003);
    }
}

/// The image of a contour gradient in enlarged type has the pixels of the size the type is shown at.
#[test]
fn a_contour_image_in_enlarged_type_is_sampled_for_the_page() {
    let width = |size: f64| {
        let mut g = GradientPaint::new(Gradient::new(
            GradientKind::Contour,
            vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)],
        ));
        g.contour = Some(vectorcraft_color::ContourGradient { distance: size / 10.0, ..Default::default() });
        let mut d = enlarged_o(size, vectorcraft_doc::CharStyle { fill: Paint::Gradient(Box::new(g)), ..Default::default() });
        d.raster_effects_ppi = 144.0;
        let page = page_of(&d, &opts(&d));
        let digits = page.split("/Width ").nth(1).expect("an image").split(' ').next().unwrap().to_string();
        digits.parse::<u32>().unwrap()
    };
    let (tiny, set, large) = (width(0.014), width(14.0), width(84.0));
    assert!(large > 60, "{large} pixels");
    assert!(tiny.abs_diff(large) <= 2 && set.abs_diff(large) <= 2, "{tiny} and {set} pixels, {large} at the shown size");
}
