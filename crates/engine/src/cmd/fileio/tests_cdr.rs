//! `.cdr` drawings: Open, Place and New from Template, by extension and by content, mapped to
//! artboards, layers, guides, live shapes, solid paint and strokes.

use super::*;
use craft_cdr::synth::{self, V, chunk, list};
use serde_json::json;
use vectorcraft_doc::{LiveShape, Node, NodeKind};

include!("../../tests/support/cmd/fileio/tests_cdr.rs");
include!("../../tests/support/cmd/fileio/tests_cdr_import.rs");

#[test]
fn versions_3_and_4_open_and_place_as_editable_art() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::appearance::{AppearanceItem, LineCap, LineJoin};
    for version in [300, 400] {
        let bytes = synth::sample(version, false);
        let mut s = Session::new();
        // By its name, and by its content under another name.
        for name in ["drawing.cdr", "renamed.bin"] {
            let r = open_bytes(&mut s, name, &bytes, None).unwrap();
            assert_eq!(r["format"], "cdr", "{version} {name}");
            let w: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(|w| w.as_str()).collect();
            assert!(w.iter().any(|w| w.contains("CDR drop shadows, extrusions")) && !w.iter().any(|w| w.contains("damaged")), "{version}: {w:?}");
            // The object left out lies in no PowerClip frame.
            assert!(!w.iter().any(|w| w.contains("PowerClip")), "{version}: {w:?}");
        }
        let doc = &s.doc().unwrap().doc;
        assert_eq!((doc.artboards[0].rect.width().round(), doc.artboards[0].rect.height().round()), (612.0, 792.0), "{version}");
        let names: Vec<String> = doc.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect();
        assert_eq!(names.last().map(String::as_str), Some("Art"), "{version}: {names:?}");
        assert_eq!(paths(doc).len(), 6, "{version}");
        let rect = sample_rect(doc);
        let NodeKind::Path { live: Some(live), path, .. } = &rect.kind else { unreachable_in_test() };
        let LiveShape::Rectangle { radii, .. } = **live else { unreachable_in_test() };
        assert!(radii.iter().all(|r| (r - 5.0).abs() < 0.1), "{version}: {radii:?}");
        // 100 pt left of and above the page centre, y pointing down in the document.
        let b = path.bounds().unwrap();
        assert!((b.x0 - 206.0).abs() < 0.2 && (b.y1 - 296.0).abs() < 0.2, "{version}: {b:?}");
        let [AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)] = rect.appearance.items.as_slice() else {
            panic!("{version}: {:?}", rect.appearance.items)
        };
        assert_eq!(fill.paint, Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), "{version}");
        assert!((stroke.width - 2.0).abs() < 0.05, "{version}: {}", stroke.width);
        assert_eq!((stroke.cap, stroke.join), (LineCap::Round, LineJoin::Round), "{version}");
        s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
        s.execute("file.place", &json!({"name":"art.cdr", "dataBase64":vectorcraft_format::base64_encode(&bytes)})).unwrap();
        assert!(s.doc().unwrap().doc.layers.iter().any(|l| !l.children().unwrap().is_empty()), "{version}");
    }
}

/// Artistic text of a version 8 or 13 drawing opens as point type and paragraph text as area type
/// in its frame, in the font, size and color its style gives, and the warnings do not say that
/// text was left out.
#[test]
fn text_opens_as_point_and_area_type() {
    use synth::{TxPara, TxText};
    let family = "Beside CDR Test Sans";
    let dir = vectorcraft_testkit::TempDir::new("cdr-font-notes");
    std::fs::create_dir(dir.join("Fonts")).unwrap();
    std::fs::write(dir.join("Fonts").join("broken.ttf"), b"not a font").unwrap();
    for version in [800, 1300] {
        let v = V(version);
        let settings = vec![
            synth::mcfg(v, 612.0, 792.0),
            list(b"fntt", vec![synth::font_record(v, 2, 0, family)]),
            list(b"filt", vec![chunk(b"fild", v.fill(7, &synth::color(5, [0, 0, 255, 0])))]),
            synth::stlt_text(
                v,
                &[(0x40, 7)],
                &[synth::FontRow { id: 0x10, font: 2, charset: 0, size: 18.0, style: 0x40 }],
                &[(0x20, 2)],
                &[synth::TextStyle { id: 0x30, parent: 0, fill: 0x40, font: 0x10, align: 0x20 }],
            ),
        ];
        let style = (200, 0x30u32.to_le_bytes().to_vec());
        let artistic = TxText { frame: 9, artistic: true, on_path: false, frame_34: false, paras: vec![TxPara::plain(0x30, "Hi")] };
        let point = synth::text_object(v, 4, std::slice::from_ref(&style), Some([1.0, 0.0, 0.0, 1.0, 10.0, -20.0]), &artistic);
        let flowed = TxText { frame: 10, artistic: false, on_path: false, frame_34: false, paras: vec![TxPara::plain(0x30, "one")] };
        let area = synth::text_object(v, 6, &[style, synth::frame_arg(v, 200.0, 100.0)], None, &flowed);
        let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![point, area])]);
        let bytes = synth::file_of(version, vec![list(b"doc ", settings), page]);
        let (doc, warnings) = super::cdr::import(&bytes).unwrap();
        assert!(!warnings.iter().any(|w| w.contains("left out")), "{version}: {warnings:?}");
        let texts: Vec<vectorcraft_doc::TextObject> =
            paths(&doc).into_iter().filter_map(|n| if let NodeKind::Text(t) = n.kind { Some(*t) } else { None }).collect();
        // Bottom to top: the paragraph text, then the artistic text in front of it.
        let [flowed, artistic] = texts.as_slice() else { panic!("{version}: {texts:?}") };
        assert_eq!((artistic.plain_text(), flowed.plain_text()), ("Hi".to_string(), "one".to_string()), "{version}");
        assert_eq!(artistic.kind, vectorcraft_doc::TextKind::Point, "{version}");
        // 10 pt right of and 20 pt below the centre of the 612 × 792 page.
        let start = artistic.xf * kurbo::Point::ZERO;
        assert!((start.x - 316.0).abs() < 0.01 && (start.y - 416.0).abs() < 0.01, "{version}: {start:?}");
        let frame = flowed.area_frame().and_then(|f| f.bounds()).unwrap_or_else(|| panic!("{version}: {:?}", flowed.kind));
        assert!((frame.width() - 200.0).abs() < 0.01 && (frame.height() - 100.0).abs() < 0.01, "{version}: {frame:?}");
        let style = &artistic.runs[0].style;
        assert_eq!((style.font_family.as_str(), (style.size * 100.0).round() / 100.0), (family, 18.0), "{version}");
        assert_eq!(artistic.para.justify, vectorcraft_doc::Justify::Center, "{version}");
        let vectorcraft_color::Paint::Solid { color, .. } = &style.fill else { panic!("{version}: {:?}", style.fill) };
        let [r, _, b] = color.to_rgb();
        assert!(r > 0.99 && b < 0.01, "{version}: {color:?}");

        let path = dir.join(format!("drawing-{version}.cdr"));
        std::fs::write(&path, &bytes).unwrap();
        let mut s = Session::new();
        // test-lint: allow shared-state the one font file cannot be read, so the fonts stay as they are
        let opened = s.execute("document.open", &json!({"path": path, "loadDocumentFonts": true})).unwrap();
        assert!(opened["warnings"].to_string().contains("broken.ttf wasn't loaded"), "{version}: {opened}");
        assert!(s.doc().unwrap().import_losses.is_empty(), "{version}: {opened}");
    }
}

/// Shapes filled with one picture share its swatch and its stored image, each placing the tiles at
/// its own corner. A turned and scaled shape has upright tiles of the same size at the corner of
/// its box. A fill with tiles of another size scales the swatch.
#[test]
fn shapes_filled_with_one_picture_share_its_swatch_and_image() {
    let v = V(1300);
    let gray = bitmap(5, 8, vec![0, 128, 255], vec![1, 2, 3]);
    let larger = synth::Tile { size: [254_000, 127_000], ..TILE };
    let bytes = tiled_drawing(
        vec![v.tiles(1, TILE, None), v.tiles(2, larger, None)],
        vec![synth::bmp(v, 9, &gray, None)],
        vec![
            filled_square(1, Some([1.0, 0.0, 0.0, 1.0, 100.0, 50.0]), vec![]),
            // Turned a quarter and doubled: a box of 80 points from (-80, 0).
            filled_square(1, Some([0.0, 2.0, -2.0, 0.0, 0.0, 0.0]), vec![]),
            filled_square(2, None, vec![]),
        ],
    );
    let (doc, warnings) = super::cdr::import(&bytes).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let fills: Vec<_> = paths(&doc).iter().flat_map(pattern_fills).collect();
    // Bottom to top.
    let [large, turned, moved] = fills.as_slice() else { panic!("{fills:?}") };
    assert_eq!([&turned.0, &large.0], [&moved.0; 2]);
    // Each fill's first tile, twice as large on the last shape.
    let tile = doc.pattern(&moved.0).unwrap().tile;
    for (fill, at) in [(moved, [406.0, 328.0, 442.0, 346.0]), (turned, [226.0, 378.0, 262.0, 396.0]), (large, [306.0, 360.0, 378.0, 396.0])] {
        let first = fill.1.transform_rect_bbox(tile);
        let got = [first.x0, first.y0, first.x1, first.y1];
        for (a, b) in got.iter().zip(at) {
            assert!((a - b).abs() < 1e-2, "{got:?} is not {at:?}");
        }
    }
    assert_eq!((doc.patterns.len(), doc.images.len()), (1, 1));
    // Placed in another document, the art brings its swatches and the image along.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
    s.execute("file.place", &json!({"name":"art.cdr", "dataBase64":vectorcraft_format::base64_encode(&bytes)})).unwrap();
    let placed = &s.doc().unwrap().doc;
    let used: Vec<_> = paths(placed).iter().flat_map(pattern_fills).collect();
    assert_eq!(used.len(), 3);
    for (name, _) in &used {
        assert!(placed.pattern(name).is_some(), "{name}");
    }
}

fn fountain_inks() -> [(u16, [u8; 12]); 2] {
    [(0, synth::color(5, [0, 0, 255, 0])), (100, synth::color(2, [100, 0, 0, 0]))]
}

/// A synthetic v16 file, with a tagged fill and an optional matrix placing the filled shape.
fn fountain_drawing(radial: bool, angle: i32, matrix: Option<[f64; 6]>, stops: &[(u16, [u8; 12])]) -> Vec<u8> {
    fountain_fixture(radial, angle, matrix, stops, &[], None)
}

fn fountain_fixture(
    radial: bool,
    angle: i32,
    matrix: Option<[f64; 6]>,
    stops: &[(u16, [u8; 12])],
    extra: &[(u32, Vec<u8>)],
    placement: Option<([f64; 8], &[u8])>,
) -> Vec<u8> {
    fn tagged(out: &mut Vec<u8>, tag: u32, body: &[u8]) {
        out.extend(tag.to_le_bytes());
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
    }
    let mut ramp = vec![0; 42];
    ramp[0] = if radial { 2 } else { 1 };
    ramp[20..24].copy_from_slice(&(angle * 1_000_000).to_le_bytes());
    // Keep the midpoint off center on two-color ramps. It does not apply to multi-stop ramps.
    ramp[38] = if stops.len() == 2 { 70 } else { 50 };
    ramp[40..42].copy_from_slice(&(stops.len() as u16).to_le_bytes());
    for &(offset, color) in stops {
        ramp.extend([1]);
        ramp.extend(12u32.to_le_bytes());
        ramp.extend(color);
        ramp.extend([7]);
        ramp.extend(16u32.to_le_bytes());
        ramp.extend([0; 21]);
        ramp.extend(offset.to_le_bytes());
    }
    let mut body = 2u16.to_le_bytes().to_vec();
    tagged(&mut body, 1300, &ramp);
    if let Some((frame, opacity)) = placement {
        let mut placement: Vec<_> = frame.into_iter().flat_map(f64::to_le_bytes).collect();
        if opacity.is_empty() {
            placement.extend([0; 26]);
        } else {
            placement.extend(1u32.to_le_bytes());
            placement.extend([0; 12]);
            for &alpha in opacity {
                placement.extend([alpha, 0, 0, 50, 0]);
            }
        }
        tagged(&mut body, 1700, &placement);
    }
    body.extend([0; 8]);
    let mut fill = 1u32.to_le_bytes().to_vec();
    tagged(&mut fill, 1300, &body);
    let v = V(1600);
    let mut args = vec![(20, 1u32.to_le_bytes().to_vec()), (30, v.rect(100.0, 60.0, 0.0))];
    args.extend_from_slice(extra);
    let one = synth::object(v, 1, &args, matrix);
    let styles = list(b"doc ", vec![list(b"filt", vec![chunk(b"fild", fill)])]);
    let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![one])]);
    synth::file_of(v.0, vec![styles, page])
}

fn fountain_paint(node: &Node) -> &vectorcraft_color::GradientPaint {
    use vectorcraft_color::Paint;
    use vectorcraft_doc::appearance::AppearanceItem;
    node.appearance
        .items
        .iter()
        .find_map(|item| match item {
            AppearanceItem::Fill(fill) => match &fill.paint {
                Paint::Gradient(paint) => Some(&**paint),
                _ => None,
            },
            _ => None,
        })
        .expect("an editable gradient fill")
}

#[test]
fn a_linear_cdr_fountain_opens_and_places_with_its_original_inks_and_midpoint() {
    use vectorcraft_color::{Color, GradientKind};
    let file = fountain_drawing(false, 0, None, &fountain_inks());
    let mut s = Session::new();
    let opened = open_bytes(&mut s, "gradient.cdr", &file, None).unwrap();
    assert!(opened["warnings"].as_array().is_none_or(|w| w.is_empty()), "{opened}");
    let p = paths(&s.doc().unwrap().doc);
    let [shape] = p.as_slice() else { panic!("expected just the filled shape") };
    let opened = fountain_paint(shape);
    assert_eq!(opened.gradient.kind, GradientKind::Linear);
    assert_eq!(opened.gradient.stops[0].color, Color::rgb(1.0, 0.0, 0.0));
    assert_eq!(opened.gradient.stops[1].color, Color::cmyk(1.0, 0.0, 0.0, 0.0));
    assert!((opened.gradient.stops[0].midpoint - 0.7).abs() < 1e-6);
    let geom = opened.geom.expect("document placement");
    assert!(geom.end.x > geom.start.x);

    s.execute("file.new", &json!({"width":160,"height":100})).unwrap();
    s.execute("file.place", &json!({"name":"gradient.cdr", "dataBase64":vectorcraft_format::base64_encode(&file)})).unwrap();
    let p = paths(&s.doc().unwrap().doc);
    let [shape, clip] = p.as_slice() else { panic!("expected the filled shape and a page clip above it") };
    assert!(matches!(clip.kind, NodeKind::Path { clipping: true, .. }));
    let placed = fountain_paint(shape);
    assert_eq!(placed.gradient, opened.gradient);
    let geom = placed.geom.expect("placement passed to the new document");
    let bounds = match &shape.kind {
        NodeKind::Path { path, .. } => path.bounds().unwrap(),
        _ => panic!("expected a path"),
    };
    assert!((geom.start.x - bounds.x0).abs() < 0.01);
    assert!((geom.end.x - bounds.x1).abs() < 0.01);
}

#[test]
fn a_linear_fountain_spans_the_box_along_its_angle() {
    use kurbo::{Affine, Point};
    use vectorcraft_color::GradientKind;
    for angle in [90, 45] {
        let file = fountain_drawing(false, angle, None, &fountain_inks());
        let (doc, warnings) = super::cdr::import(&file).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let p = paths(&doc);
        let geom = fountain_paint(&p[0]).geom.expect("document placement");
        let xf = Affine::translate(doc.artboards[0].rect.center().to_vec2()) * Affine::FLIP_Y;
        for (x, y, level) in [(0.0, 0.0, 0.0), (50.0, 30.0, 0.5), (100.0, 60.0, 1.0)] {
            assert!((geom.param_at(GradientKind::Linear, xf * Point::new(x, y)) - level).abs() < 1e-4, "{angle}°: {geom:?}");
        }
    }
}

#[test]
fn a_linear_fountain_uses_the_objects_recorded_endpoints() {
    use kurbo::{Affine, Point};
    use vectorcraft_color::GradientKind;
    let v = V(1600);
    let mut endpoints = 5u32.to_le_bytes().to_vec();
    endpoints.extend([1, 0, 0, 0]);
    for x in [45.0, 30.0, 45.0, 80.0] {
        endpoints.extend(v.coord(x));
    }
    let file = fountain_fixture(false, 90, None, &fountain_inks(), &[(12010, endpoints)], None);
    let (doc, warnings) = super::cdr::import(&file).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let p = paths(&doc);
    let geom = fountain_paint(&p[0]).geom.unwrap();
    let page = Affine::translate(doc.artboards[0].rect.center().to_vec2()) * Affine::FLIP_Y;
    for (y, level) in [(30.0, 0.0), (55.0, 0.5), (80.0, 1.0)] {
        assert!((geom.param_at(GradientKind::Linear, page * Point::new(45.0, y)) - level).abs() < 1e-4, "{geom:?}");
    }
}

#[test]
fn a_tagged_linear_fountain_keeps_its_off_axis_color_bands() {
    use kurbo::{Affine, Point};
    use vectorcraft_color::GradientKind;
    // The tagged frame's x axis places the run, and its unaligned y axis runs along a color band.
    let frame = [0.1, -0.1, 0.4, 0.3, 0.0, 0.2, 0.8, 0.0];
    let file = fountain_fixture(false, 0, None, &fountain_inks(), &[], Some((frame, &[])));
    let (doc, warnings) = super::cdr::import(&file).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let p = paths(&doc);
    let geom = fountain_paint(&p[0]).geom.unwrap();
    let page = Affine::translate(doc.artboards[0].rect.center().to_vec2()) * Affine::FLIP_Y;
    for (x, y, level) in [(40.0, 18.0, 0.0), (75.0, 48.0, 0.5), (80.0, 30.0, 1.0)] {
        assert!((geom.param_at(GradientKind::Linear, page * Point::new(x, y)) - level).abs() < 1e-4, "{geom:?}");
    }
}

#[test]
fn a_radial_cdr_fountain_tracks_the_ellipse_through_a_sheared_mirror() {
    use kurbo::{Affine, Point};
    use vectorcraft_color::{Color, GradientKind};
    let matrix = [-1.4, 0.2, 0.6, 0.8, 5.0, 11.0];
    let file = fountain_drawing(true, 0, Some(matrix), &fountain_inks());
    let (doc, warnings) = super::cdr::import(&file).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let p = paths(&doc);
    let placed = fountain_paint(&p[0]);
    assert_eq!(placed.gradient.kind, GradientKind::Radial);
    assert_eq!(placed.gradient.stops[0].color, Color::cmyk(1.0, 0.0, 0.0, 0.0));
    assert_eq!(placed.gradient.stops[1].color, Color::rgb(1.0, 0.0, 0.0));
    assert!((placed.gradient.stops[0].midpoint - 0.3).abs() < 1e-6);
    let geom = placed.geom.expect("document placement");
    let xf = Affine::translate(doc.artboards[0].rect.center().to_vec2()) * Affine::FLIP_Y * Affine::new(matrix);
    for (x, y, level) in [(50.0, 30.0, 0.0), (100.0, 30.0, 1.0), (50.0, 60.0, 1.0), (50.0, 45.0, 0.5)] {
        assert!((geom.param_at(GradientKind::Radial, xf * Point::new(x, y)) - level).abs() < 1e-4, "{geom:?}");
    }
}

#[test]
fn a_thin_radial_fountain_keeps_its_ellipse_in_the_renderer() {
    use kurbo::{Affine, Point};
    let matrix = [1.0, 0.0, 0.0, 0.0006, 5.0, 11.0];
    let file = fountain_drawing(true, 0, Some(matrix), &fountain_inks());
    let (doc, warnings) = super::cdr::import(&file).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let p = paths(&doc);
    let geom = fountain_paint(&p[0]).geom.expect("document placement");
    let xf = Affine::translate(doc.artboards[0].rect.center().to_vec2()) * Affine::FLIP_Y * Affine::new(matrix);
    // The renderer and PDF export apply this map to a circular gradient.
    let to_circle = geom.radial_squash().inverse();
    for (x, y, level) in [(100.0, 30.0, 1.0), (50.0, 60.0, 1.0), (50.0, 45.0, 0.5)] {
        let radius = (to_circle * (xf * Point::new(x, y))).distance(geom.start);
        assert!((radius / geom.length() - level).abs() < 1e-4, "{geom:?}");
    }
}

#[test]
fn a_cdr_fountain_keeps_editable_stop_opacity_through_open_place_and_render() {
    let frame = [0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let stops = [(0, synth::color(5, [0, 0, 255, 0])), (50, synth::color(5, [0, 255, 0, 0])), (100, synth::color(5, [255, 0, 0, 0]))];
    let file = fountain_fixture(false, 0, None, &stops, &[], Some((frame, &[255, 128, 0])));
    let mut s = Session::new();
    let opened = open_bytes(&mut s, "alpha.cdr", &file, None).unwrap();
    assert!(opened["warnings"].as_array().is_none_or(|w| w.is_empty()), "{opened}");
    let doc = &s.doc().unwrap().doc;
    let p = paths(doc);
    let paint = fountain_paint(&p[0]);
    let opacity: Vec<_> = paint.gradient.stops.iter().map(|stop| stop.opacity).collect();
    assert_eq!(opacity, [1.0, 128.0 / 255.0, 0.0]);
    assert_eq!(p[0].opacity, 1.0, "stop opacity is not object opacity");
    let bounds = p[0].geometric_bounds().unwrap();
    let saved = vectorcraft_format::save_with(doc, &vectorcraft_format::SaveOptions::for_doc(doc)).unwrap();
    let reopened = vectorcraft_format::load(&saved).unwrap();
    let after = paths(&reopened);
    assert_eq!(paint, fountain_paint(&after[0]));

    let render = vectorcraft_render::Renderer::new().render_region(&reopened, bounds, 1.0, false);
    let rgba = render.to_straight();
    let alpha = |x: usize| rgba[(30 * render.width as usize + x) * 4 + 3];
    assert!(alpha(4) > 230 && (112..=144).contains(&alpha(49)) && alpha(95) < 22, "{} {} {}", alpha(4), alpha(49), alpha(95));

    s.execute("file.new", &json!({"width":160,"height":100})).unwrap();
    s.execute("file.place", &json!({"name":"alpha.cdr","dataBase64":vectorcraft_format::base64_encode(&file)})).unwrap();
    let placed = paths(&s.doc().unwrap().doc);
    let [shape, mask] = placed.as_slice() else { panic!("expected the gradient and a page clip above it") };
    assert!(matches!(mask.kind, NodeKind::Path { clipping: true, .. }));
    assert_eq!(fountain_paint(shape).gradient, paint.gradient);
}

#[test]
fn radial_fountain_stop_opacity_stays_with_the_color_when_the_ramp_is_reversed() {
    let frame = [0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let file = fountain_fixture(true, 0, None, &fountain_inks(), &[], Some((frame, &[38, 212])));
    let (doc, warnings) = super::cdr::import(&file).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let p = paths(&doc);
    let paint = fountain_paint(&p[0]);
    let [center, edge] = paint.gradient.stops.as_slice() else { panic!("expected two editable stops") };
    assert_eq!((center.offset, center.color, center.opacity), (0.0, vectorcraft_color::Color::cmyk(1.0, 0.0, 0.0, 0.0), 212.0 / 255.0));
    assert_eq!((edge.offset, edge.color, edge.opacity), (1.0, vectorcraft_color::Color::rgb(1.0, 0.0, 0.0), 38.0 / 255.0));
}

#[test]
fn an_imported_fountain_keeps_its_geometry_stops_and_spot_tint_in_a_native_save() {
    let stops = [(25, synth::color(25, [7, 0, 40, 0])), (100, synth::color(5, [0, 0, 255, 0]))];
    let file = fountain_drawing(true, 0, Some([-1.4, 0.2, 0.6, 0.8, 5.0, 11.0]), &stops);
    let (doc, warnings) = super::cdr::import(&file).unwrap();
    let p = paths(&doc);
    let paint = fountain_paint(&p[0]);
    let last = &paint.gradient.stops[1];
    assert_eq!(last.offset, 0.75);
    assert_eq!(last.swatch.as_deref(), Some("Spot 0:7"));
    assert!((last.tint - 0.4).abs() < 1e-6);
    assert!(warnings.iter().any(|w| w.contains("library colors")), "{warnings:?}");

    let saved = vectorcraft_format::save_with(&doc, &vectorcraft_format::SaveOptions::for_doc(&doc)).unwrap();
    let reopened = vectorcraft_format::load(&saved).unwrap();
    let p = paths(&reopened);
    assert_eq!(fountain_paint(&p[0]), paint);
    let swatch = reopened.swatch("Spot 0:7").unwrap();
    assert!(swatch.global && swatch.spot);
}

#[test]
fn an_over_limit_fountain_keeps_its_shape_and_does_not_warn_about_a_clip() {
    let stops = vec![(0, synth::color(5, [0, 0, 255, 0])); 1024];
    let file = fountain_drawing(false, 0, None, &stops);
    let (doc, warnings) = super::cdr::import(&file).unwrap();
    let p = paths(&doc);
    let [shape] = p.as_slice() else { panic!("expected the unpainted shape") };
    assert!(matches!(shape.kind, NodeKind::Path { live: Some(_), .. }));
    assert!(shape.appearance.items.is_empty());
    assert!(warnings.iter().any(|w| w.contains("past the import limits")), "{warnings:?}");
    assert!(!warnings.iter().any(|w| w.contains("PowerClip")), "{warnings:?}");
}

#[test]
fn a_cropped_bitmap_does_not_cover_art_in_a_neighboring_page() {
    use kurbo::Rect;
    let v = V(1700);
    let gray = bitmap(5, 8, vec![25; 3], vec![25; 3]);
    let center_rect = synth::object(v, 1, &[(30, v.rect(30.0, 30.0, 0.0))], None);
    let tall = [(0.0, 20.0, 0x0c), (28.0, 20.0, 0x44), (28.0, -6.0, 0x44), (0.0, -6.0, 0x48)];
    let crop = synth::cropped_bitmap(v, 1, (-640.0, 40.0), (40.0, -40.0), Some([1.0, 0.0, 0.2, 1.0, -15.0, 4.0]), &tall);
    let pages = [vec![center_rect], vec![crop]].map(|art| synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "Art", art)]));
    let file = synth::file_of(v.0, vec![list(b"doc ", vec![synth::bmp(v, 1, &gray, None)]), pages[0].clone(), pages[1].clone()]);
    let (doc, warnings) = super::cdr::import(&file).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let kids = doc.layers[0].children().unwrap();
    let [_, group] = kids.as_slice() else { panic!("expected the original shape and image group") };
    let NodeKind::Group { children, clip: true } = &group.kind else { panic!("the CDR crop stays editable") };
    let [mask, image] = children.as_slice() else { panic!("expected the clip and image") };
    assert!(matches!(mask.kind, NodeKind::Path { clipping: true, .. }));
    assert!(matches!(image.kind, NodeKind::Image(_)));
    let board1 = doc.artboards[0].rect;
    let board2 = doc.artboards[1].rect;
    assert!(image.geometric_bounds().unwrap().intersect(board1).area() > 0.0);
    let clip = group.geometric_bounds().unwrap();
    assert!(clip.intersect(board1).area() <= 0.0);
    let c = board2.center();
    let expect = Rect::new(c.x - 16.2, c.y - 24.0, c.x + 17.0, c.y + 2.0);
    for (x, y) in [clip.x0, clip.y0, clip.x1, clip.y1].into_iter().zip([expect.x0, expect.y0, expect.x1, expect.y1]) {
        assert!((x - y).abs() < 0.01, "{clip:?}");
    }
    let bytes = vectorcraft_format::save_file(&doc);
    let reopened = vectorcraft_format::load(&bytes).unwrap();
    assert_eq!(reopened.node(group.id).unwrap().geometric_bounds(), Some(clip));

    let mut s = Session::new();
    s.execute("file.new", &json!({"width":160,"height":100})).unwrap();
    s.execute("file.place", &json!({"name":"crop.cdr", "dataBase64":vectorcraft_format::base64_encode(&file), "page":1})).unwrap();
    assert!(!paths(&s.doc().unwrap().doc).iter().any(|n| matches!(n.kind, NodeKind::Image(_))), "the other page's clipped bitmap must not be placed");
}

/// A v15 CDR with one red rectangle carrying a linear grayscale transparency (R93): the opaque
/// endpoint is 25 pt across the object, the clear endpoint 75 pt across it.
fn graded_transparency_fixture() -> Vec<u8> {
    graded_transparency_fixture_with(None)
}

/// The same fixture with a shape matrix.
fn graded_transparency_fixture_with(matrix: Option<[f64; 6]>) -> Vec<u8> {
    fn tagged(out: &mut Vec<u8>, tag: u32, body: &[u8]) {
        out.extend(tag.to_le_bytes());
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
    }
    let v = V(1500);
    let mut ramp = vec![0; 42];
    ramp[0] = 1;
    ramp[38] = 50;
    ramp[40..42].copy_from_slice(&2u16.to_le_bytes());
    for (offset, color) in [(0u16, synth::color(9, [255, 0, 0, 0])), (100, synth::color(9, [0, 0, 0, 0]))] {
        ramp.extend([1]);
        ramp.extend(12u32.to_le_bytes());
        ramp.extend(color);
        ramp.extend([7]);
        ramp.extend(16u32.to_le_bytes());
        ramp.extend([0; 21]);
        ramp.extend(offset.to_le_bytes());
    }
    let mut mask_fill = 2u16.to_le_bytes().to_vec();
    tagged(&mut mask_fill, 1300, &ramp);
    mask_fill.extend([0; 8]);
    let mut mask_fill_record = 2u32.to_le_bytes().to_vec();
    tagged(&mut mask_fill_record, 1300, &mask_fill);

    let mut body = vec![0u8; 117];
    body[0] = 5;
    body[9..13].copy_from_slice(&1u32.to_le_bytes());
    body[29..33].copy_from_slice(&1u32.to_le_bytes());
    body[37..39].copy_from_slice(&1u16.to_le_bytes());
    body[41..49].copy_from_slice(&[v.coord(25.0), v.coord(30.0)].concat());
    body[49..57].copy_from_slice(&[v.coord(75.0), v.coord(30.0)].concat());
    body[57..61].copy_from_slice(&125u32.to_le_bytes());
    body[61..69].copy_from_slice(&0f64.to_le_bytes());
    body[69..77].copy_from_slice(&100f64.to_le_bytes());
    body[81..85].copy_from_slice(&2u32.to_le_bytes());
    body[105..109].copy_from_slice(&2u32.to_le_bytes());
    let mut arg = Vec::new();
    tagged(&mut arg, 1300, &body);
    let args = vec![(20, 1u32.to_le_bytes().to_vec()), (30, v.rect(100.0, 60.0, 0.0)), (8000, arg)];
    let object = synth::object(v, 1, &args, matrix);
    let doc = list(b"doc ", vec![list(b"filt", vec![chunk(b"fild", v.fill(1, &synth::color(5, [255, 0, 0, 0]))), chunk(b"fild", mask_fill_record)])]);
    let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![object])]);
    synth::file_of(1500, vec![doc, page])
}

fn masked_node(doc: &vectorcraft_doc::Document) -> Node {
    paths(doc).into_iter().find(|n| n.extras().mask.is_some()).expect("a node with an opacity mask")
}

#[test]
fn a_cdr_graded_transparency_keeps_an_editable_opacity_mask_through_open_place_and_render() {
    use vectorcraft_color::{Color, GradientKind};
    let file = graded_transparency_fixture();
    let mut s = Session::new();
    let opened = open_bytes(&mut s, "mask.cdr", &file, None).unwrap();
    assert!(opened["warnings"].as_array().is_none_or(|w| w.is_empty()), "{opened}");
    let doc = &s.doc().unwrap().doc;
    let art = paths(doc);
    let [shape] = art.as_slice() else { panic!("expected one shape") };
    assert_eq!(shape.opacity, 1.0, "graded transparency is not a uniform opacity");
    let mask = shape.extras().mask.as_ref().expect("a graded object opacity mask");
    let paint = fountain_paint(&mask.art);
    assert_eq!(paint.gradient.kind, GradientKind::Linear);
    let stops: Vec<_> = paint.gradient.stops.iter().map(|stop| (stop.offset, stop.color)).collect();
    assert_eq!(stops, [(0.0, Color::rgb(1.0, 1.0, 1.0)), (1.0, Color::rgb(0.0, 0.0, 0.0))]);
    let geom = paint.geom.expect("mask placement");
    let bounds = match &shape.kind {
        NodeKind::Path { path, .. } => path.bounds().unwrap(),
        _ => panic!("expected a path"),
    };
    // The endpoints are in the object's own space and follow the page map and shape matrix.
    assert!((geom.start.x - (bounds.x0 + 25.0)).abs() < 0.01 && (geom.end.x - (bounds.x0 + 75.0)).abs() < 0.01, "{geom:?}");
    assert!((geom.start.y - bounds.center().y).abs() < 0.01 && (geom.end.y - bounds.center().y).abs() < 0.01, "{geom:?}");

    let saved = vectorcraft_format::save_with(doc, &vectorcraft_format::SaveOptions::for_doc(doc)).unwrap();
    let reopened = vectorcraft_format::load(&saved).unwrap();
    let after = masked_node(&reopened);
    let saved_mask = after.extras().mask.as_ref().unwrap();
    assert_eq!(fountain_paint(&saved_mask.art).gradient, paint.gradient);
    assert_eq!(fountain_paint(&saved_mask.art).geom, paint.geom);
    let render = vectorcraft_render::Renderer::new().render_region(&reopened, bounds, 1.0, false);
    let rgba = render.to_straight();
    let alpha = |x: usize| rgba[(30 * render.width as usize + x) * 4 + 3];
    assert!(alpha(10) > 235 && (95..=160).contains(&alpha(50)) && alpha(90) < 20, "{} {} {}", alpha(10), alpha(50), alpha(90));

    s.execute("file.new", &json!({"width":160,"height":100})).unwrap();
    s.execute("file.place", &json!({"name":"mask.cdr","dataBase64":vectorcraft_format::base64_encode(&file)})).unwrap();
    let placed = masked_node(&s.doc().unwrap().doc);
    let placed_mask = placed.extras().mask.as_ref().unwrap();
    assert_eq!(fountain_paint(&placed_mask.art).gradient, paint.gradient);
    let placed_geom = fountain_paint(&placed_mask.art).geom.expect("placed mask placement");
    let original_geom = paint.geom.expect("original mask placement");
    assert!((placed_geom.end.x - placed_geom.start.x - (original_geom.end.x - original_geom.start.x)).abs() < 0.01);
    assert!((placed_geom.end.y - placed_geom.start.y - (original_geom.end.y - original_geom.start.y)).abs() < 0.01);
}

/// A version 13 CDR with one red rectangle carrying a linear grayscale transparency: the opaque
/// endpoint is 25 pt across the object and the clear endpoint 75 pt across it. Its grayscale
/// fountain and the object's fill use the legacy 24-byte stop layout (R94).
fn graded_transparency_fixture_v13() -> Vec<u8> {
    fn tagged(out: &mut Vec<u8>, tag: u32, body: &[u8]) {
        out.extend(tag.to_le_bytes());
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
    }
    fn ramp13(kind: u8, stops: &[(u16, [u8; 12])]) -> Vec<u8> {
        let mut body = vec![0; 42];
        body[0] = kind;
        body[38] = 50;
        body[40..42].copy_from_slice(&(stops.len() as u16).to_le_bytes());
        for (offset, color) in stops {
            body.push(1);
            body.extend(12u32.to_le_bytes());
            body.extend(color);
            body.extend([0; 5]);
            body.extend(offset.to_le_bytes());
        }
        body.extend([0; 8]);
        body
    }
    fn record13(id: u32, body: &[u8]) -> Vec<u8> {
        let mut outer = 2u16.to_le_bytes().to_vec();
        tagged(&mut outer, 1300, body);
        outer.extend([0; 8]);
        let mut out = id.to_le_bytes().to_vec();
        tagged(&mut out, 1300, &outer);
        out
    }
    let v = V(1300);
    let grays = [(0u16, synth::color(9, [255, 0, 0, 0])), (100, synth::color(9, [0, 0, 0, 0]))];
    let colors = [(0u16, synth::color(5, [255, 0, 0, 0])), (100, synth::color(5, [0, 0, 255, 0]))];
    let ramp = record13(2, &ramp13(1, &grays));
    let own = record13(1, &ramp13(1, &colors));
    let mut body = vec![0u8; 117];
    body[0] = 5;
    body[9..13].copy_from_slice(&1u32.to_le_bytes());
    body[29..33].copy_from_slice(&1u32.to_le_bytes());
    body[37..39].copy_from_slice(&1u16.to_le_bytes());
    body[41..49].copy_from_slice(&[v.coord(25.0), v.coord(30.0)].concat());
    body[49..57].copy_from_slice(&[v.coord(75.0), v.coord(30.0)].concat());
    body[61..69].copy_from_slice(&0f64.to_le_bytes());
    body[69..77].copy_from_slice(&100f64.to_le_bytes());
    body[81..85].copy_from_slice(&2u32.to_le_bytes());
    body[105..109].copy_from_slice(&2u32.to_le_bytes());
    let mut arg = Vec::new();
    tagged(&mut arg, 1300, &body);
    let args = vec![(20, 1u32.to_le_bytes().to_vec()), (30, v.rect(100.0, 60.0, 0.0)), (8000, arg)];
    let object = synth::object(v, 1, &args, None);
    let doc = list(b"doc ", vec![list(b"filt", vec![chunk(b"fild", own), chunk(b"fild", ramp)])]);
    let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "L", vec![object])]);
    synth::file_of(1300, vec![doc, page])
}

#[test]
fn a_version_13_graded_transparency_keeps_an_editable_opacity_mask_through_open_and_render() {
    use vectorcraft_color::{Color, GradientKind};
    let file = graded_transparency_fixture_v13();
    let mut s = Session::new();
    let opened = open_bytes(&mut s, "mask13.cdr", &file, None).unwrap();
    assert!(opened["warnings"].as_array().is_none_or(|w| w.is_empty()), "{opened}");
    let doc = &s.doc().unwrap().doc;
    let art = paths(doc);
    let [shape] = art.as_slice() else { panic!("expected one shape") };
    let mask = shape.extras().mask.as_ref().expect("a graded object opacity mask");
    let paint = fountain_paint(&mask.art);
    assert_eq!(paint.gradient.kind, GradientKind::Linear);
    let stops: Vec<_> = paint.gradient.stops.iter().map(|stop| (stop.offset, stop.color)).collect();
    assert_eq!(stops, [(0.0, Color::rgb(1.0, 1.0, 1.0)), (1.0, Color::rgb(0.0, 0.0, 0.0))]);
    let bounds = match &shape.kind {
        NodeKind::Path { path, .. } => path.bounds().unwrap(),
        _ => panic!("expected a path"),
    };
    let geom = paint.geom.expect("mask placement");
    assert!((geom.start.x - (bounds.x0 + 25.0)).abs() < 0.01 && (geom.end.x - (bounds.x0 + 75.0)).abs() < 0.01, "{geom:?}");
    assert!((geom.start.y - bounds.center().y).abs() < 0.01 && (geom.end.y - bounds.center().y).abs() < 0.01, "{geom:?}");
    let render = vectorcraft_render::Renderer::new().render_region(doc, bounds, 1.0, false);
    let rgba = render.to_straight();
    let alpha = |x: usize| rgba[(30 * render.width as usize + x) * 4 + 3];
    assert!(alpha(10) > 235 && (95..=160).contains(&alpha(50)) && alpha(90) < 20, "{} {} {}", alpha(10), alpha(50), alpha(90));
}

#[test]
fn a_sheared_cdr_opacity_mask_keeps_its_bands() {
    use kurbo::{Affine, Point};
    use vectorcraft_color::GradientKind;
    let matrix = [1.0, 0.0, 1.0, 1.0, 0.0, 0.0];
    let file = graded_transparency_fixture_with(Some(matrix));
    let (doc, warnings) = super::cdr::import(&file).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let shape = masked_node(&doc);
    let mask = shape.extras().mask.as_ref().expect("a graded object opacity mask");
    let geom = fountain_paint(&mask.art).geom.expect("mask placement");
    let page = Affine::translate(doc.artboards[0].rect.center().to_vec2()) * Affine::FLIP_Y * Affine::new(matrix);
    // Both points had x = 50 in the object's space; the shear keeps the same band parameter.
    for p in [Point::new(50.0, 0.0), Point::new(50.0, 60.0)] {
        assert!((geom.param_at(GradientKind::Linear, page * p) - 0.5).abs() < 1e-4, "{geom:?}");
    }
}
