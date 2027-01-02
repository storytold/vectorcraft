//! File → Print as a PDF: paper, scale, placement, tiles, artboard ranges, copies, layers,
//! separations, marks and the page turns.

use std::sync::Arc;

use craft_geom::{Rect, shapes};
use serde_json::json;
use vectorcraft_color::{BlendMode, Color, Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::{Appearance, Artboard, Document, LayerColor, Node, NodeKind};
use vectorcraft_testkit::raster::render_region;

use crate::*;

/// A `w` × `h` document with filled rectangles `(rect, paint)` on its one layer.
fn doc(w: f64, h: f64, shapes_: &[(Rect, Paint)]) -> Document {
    let mut d = Document::new(w, h);
    let layer = d.default_layer().unwrap();
    for (r, p) in shapes_ {
        let id = d.alloc_id();
        d.insert(Some(layer), 0, Node::path(id, shapes::rectangle(*r), Appearance::basic(p.clone(), Paint::None, 0.0))).unwrap();
    }
    d
}

fn artboard(id: u32, x: f64) -> Artboard {
    Artboard {
        id,
        name: format!("Artboard {id}"),
        rect: Rect::new(x, 0.0, x + 100.0, 100.0),
        locked: false,
        show_center_mark: false,
        show_cross_hairs: false,
        show_video_safe_areas: false,
        video_ruler_pixel_aspect_ratio: 1.0,
        color: None,
        guide_label: None,
    }
}

fn rgb(r: f32, g: f32, b: f32) -> Paint {
    Paint::solid(Color::rgb(r, g, b))
}

fn settings(v: serde_json::Value) -> PrintSettings {
    serde_json::from_value(v).unwrap()
}

#[test]
fn canceled_print_returns_no_pdf_and_the_next_print_succeeds() {
    let d = doc(100.0, 100.0, &[(Rect::new(10.0, 10.0, 90.0, 90.0), rgb(1.0, 0.0, 0.0))]);
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    let result = vectorcraft_doc::cancel::scope(&token, None, || print(&d, &PrintOptions::default()));
    assert!(matches!(result, Err(PdfError::Cancelled)));
    let plans = [false, true].map(|postscript| {
        let opts = PrintOptions { postscript, ..Default::default() };
        let result = vectorcraft_doc::cancel::scope(&token, None, || plan(&d, &opts));
        matches!(result, Err(PdfError::Cancelled))
    });
    assert_eq!(plans, [true, true]);
    let report = print(&d, &PrintOptions::default()).unwrap();
    assert!(!report.bytes.is_empty());
}

fn job(d: &Document, v: serde_json::Value) -> PrintReport {
    let opts = PrintOptions { settings: settings(v), created: Some(1_791_200_000), uncompressed: true, ..Default::default() };
    print(d, &opts).unwrap()
}

/// A printed page read back: its size and every filled path on it (bounds in page space, y
/// down; paint), left to right.
type Page = ((f64, f64), Vec<(Rect, Paint)>);

fn pages(bytes: &[u8]) -> Vec<Page> {
    let back = import(bytes).unwrap();
    back.artboards
        .iter()
        .map(|ab| {
            let r = ab.rect;
            let mut paths = vec![];
            back.walk(|n| {
                if let (Some(b), Some(f)) = (n.path_data().and_then(|p| p.bounds()), n.appearance.fill())
                    && f.paint.color().is_some()
                    && b.intersect(r).area() > 0.0
                {
                    paths.push((b - r.origin().to_vec2(), f.paint.clone()));
                }
            });
            paths.sort_by(|a, b| a.0.x0.total_cmp(&b.0.x0));
            ((r.width(), r.height()), paths)
        })
        .collect()
}

fn near(a: Rect, b: Rect) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(x, y)| (x - y).abs() < 0.05)
}

fn rgb8(p: &Paint) -> [u8; 3] {
    let c = p.color().unwrap().to_rgba8(1.0);
    [c[0], c[1], c[2]]
}

#[test]
fn defaults_and_json() {
    let s = PrintSettings::default();
    assert_eq!(
        (s.copies, s.collate, s.media, s.scaling, s.print_layers),
        (1, true, Media::Letter, PrintScaling::None, PrintLayers::VisiblePrintable)
    );
    assert!(s.auto_rotate && s.bleed.use_document && s.check().is_ok());
    let v = serde_json::to_value(&s).unwrap();
    assert_eq!(v["printLayers"], "visiblePrintable");
    assert_eq!(v["output"]["mode"], "composite");
    assert_eq!(serde_json::from_value::<PrintSettings>(v).unwrap(), s);
    // Every field is optional.
    let s = settings(json!({"scaling": "tileFull", "placement": {"origin": "topLeft"}, "color": {"intent": "perceptual"}}));
    assert_eq!((s.scaling, s.placement.origin, s.copies), (PrintScaling::TileFull, Origin::TopLeft, 1));
    for bad in [json!({"copies": 0}), json!({"scale": {"width": 0}}), json!({"media": "custom", "width": 2}), json!({"marks": {"weight": 9}})] {
        assert!(matches!(settings(bad.clone()).check(), Err(PdfError::BadSetting(_))), "{bad}");
    }
    assert_eq!(Media::A4.size().map(|(w, h)| (w.round(), h.round())), Some((595.0, 842.0)));
}

#[test]
fn the_scale_link_is_on_for_new_settings_and_off_for_a_saved_scale_without_it() {
    let s = PrintSettings::default();
    assert!(s.scale.linked, "new settings keep W and H equal");
    assert_eq!(serde_json::to_value(&s).unwrap()["scale"], json!({"width": 100.0, "height": 100.0, "linked": true}));
    // Settings without a scale are new settings; a scale saved before the link reads as unlinked,
    // so its width and height print as they did.
    assert!(settings(json!({"copies": 2})).scale.linked);
    let old = settings(json!({"scaling": "custom", "scale": {"width": 50, "height": 200}}));
    assert_eq!((old.scale.width, old.scale.height, old.scale.linked), (50.0, 200.0, false));
    assert!(old.check().is_ok());
    // Linked, the two must be equal; the range still holds for both.
    let apart = settings(json!({"scale": {"width": 50, "height": 200, "linked": true}}));
    assert!(matches!(apart.check(), Err(PdfError::BadSetting(_))));
    for bad in
        [json!({"width": 0, "height": 0, "linked": true}), json!({"width": 1001, "height": 1001, "linked": true}), json!({"width": -5, "height": 50})]
    {
        assert!(matches!(settings(json!({ "scale": bad })).check(), Err(PdfError::BadSetting(_))), "{bad}");
    }
    assert!(settings(json!({"scale": {"width": 1000, "height": 1000, "linked": true}})).check().is_ok());
}

#[test]
fn japanese_paper_sizes() {
    // The Japanese papers: JIS B4, B5 and B6 are the sizes Japanese printing uses (JIS X 6310),
    // a little larger than ISO's; the others are はがき, 往復はがき, 封筒 and 四六判.
    let near = |m: Media, w: f64, h: f64| {
        let (mw, mh) = m.size().unwrap();
        assert!((mw - w).abs() < 0.01 && (mh - h).abs() < 0.01, "{m:?} is {mw} × {mh}, not {w} × {h}");
    };
    near(Media::B4Jis, 728.50, 1031.81);
    near(Media::B5Jis, 515.91, 728.50);
    near(Media::B6Jis, 362.83, 515.91);
    near(Media::A6, 297.64, 419.53);
    near(Media::JapanesePostcard, 283.46, 419.53);
    near(Media::JapaneseDoublePostcard, 419.53, 566.93);
    near(Media::JapaneseEnvelope3, 340.16, 666.14);
    near(Media::JapaneseEnvelope4, 255.12, 637.80);
    near(Media::Kaku2, 680.31, 941.10);
    near(Media::Kaku3, 612.28, 785.20);
    near(Media::YonrokuBan, 360.0, 532.91);
    // The ISO B sizes keep the dimensions settings and presets saved before the Japanese papers
    // existed: they are not the JIS sizes.
    near(Media::B4, 708.66, 1000.63);
    near(Media::B5, 498.90, 708.66);

    // A paper is named by its JSON id or its dialog label, any case and spacing.
    for (name, want) in [
        ("b4 (jis)", Media::B4Jis),
        ("B4 (JIS)", Media::B4Jis),
        ("b4jis", Media::B4Jis),
        ("b5", Media::B5),
        ("B5 (ISO)", Media::B5),
        ("b5 (jis)", Media::B5Jis),
        ("japanese postcard", Media::JapanesePostcard),
        ("Japanese Postcard", Media::JapanesePostcard),
        ("Japanese Envelope #3", Media::JapaneseEnvelope3),
        ("kaku #2", Media::Kaku2),
        ("yonroku-ban", Media::YonrokuBan),
    ] {
        assert_eq!(Media::from_name(name), Some(want), "{name}");
    }
    assert_eq!(Media::from_name("b7"), None);
    assert_eq!(Media::from_name("  "), None);
    for m in Media::ALL {
        assert_eq!(Media::from_name(m.id()), Some(*m), "id {:?}", m.id());
        assert_eq!(Media::from_name(m.label()), Some(*m), "label {:?}", m.label());
        assert_eq!(serde_json::to_value(m).unwrap(), json!(m.id()));
        assert_eq!(serde_json::from_value::<Media>(json!(m.id())).unwrap(), *m);
    }
    assert!(serde_json::from_value::<Media>(json!("b7")).is_err(), "an unknown paper is refused");

    // Every paper prints as a page of its own size, the added ones included.
    let d = doc(50.0, 50.0, &[(Rect::new(0.0, 0.0, 50.0, 50.0), rgb(0.0, 0.0, 0.0))]);
    for (media, w, h) in [
        ("japanese postcard", 283.46, 419.53),
        ("japanese double postcard", 419.53, 566.93),
        ("B5 (JIS)", 515.91, 728.50),
        ("kaku #2", 680.31, 941.10),
        ("yonroku-ban", 360.0, 532.91),
        // The ISO B sizes keep their page size.
        ("b5", 498.90, 708.66),
    ] {
        let r = job(&d, json!({"media": media, "autoRotate": false}));
        assert_eq!(r.pages, 1, "{media}");
        let p = pages(&r.bytes);
        assert_eq!(p.len(), 1, "{media}");
        assert!((p[0].0.0 - w).abs() < 0.01 && (p[0].0.1 - h).abs() < 0.01, "{media}: {:?}, not {w} × {h}", p[0].0);
    }
}

#[test]
fn a_custom_paper_smaller_than_an_inch_prints() {
    // 25 mm label stock: about 70.9 pt a side.
    let label = 25.0 * 72.0 / 25.4;
    let custom = |w: f64, h: f64| json!({"media": "custom", "width": w, "height": h});
    assert!(settings(custom(label, label)).check().is_ok());
    assert!(settings(custom(MIN_PAPER_SIDE, MAX_PAPER_SIDE)).check().is_ok(), "both ends of the range");
    for (w, h) in [(MIN_PAPER_SIDE - 0.1, label), (label, MIN_PAPER_SIDE - 0.1), (0.0, label), (label, MAX_PAPER_SIDE + 1.0)] {
        assert!(matches!(settings(custom(w, h)).check(), Err(PdfError::BadSetting(_))), "{w} × {h}");
    }
    // A 20 mm artboard prints at full size on one label, and the printed page is the label.
    let side = 20.0 * 72.0 / 25.4;
    let d = doc(side, side, &[(Rect::new(0.0, 0.0, side, side), rgb(1.0, 0.0, 0.0))]);
    let pv = preview(&d, &settings(custom(label, label))).unwrap();
    assert_eq!(pv.sheets.len(), 1);
    let sheet = &pv.sheets[0];
    assert!((sheet.width - label).abs() < 1e-9 && (sheet.height - label).abs() < 1e-9, "{} × {}", sheet.width, sheet.height);
    assert_eq!(sheet.scale, [100.0, 100.0]);
    let p = pages(&job(&d, custom(label, label)).bytes);
    assert_eq!(p.len(), 1);
    assert!((p[0].0.0 - label).abs() < 0.01 && (p[0].0.1 - label).abs() < 0.01, "{:?}", p[0].0);
    assert_eq!(p[0].1.len(), 1, "the artboard's square: {:?}", p[0].1);
    // Copies per sheet fit 30 pt art two across and two down on the label.
    let small = doc(30.0, 30.0, &[(Rect::new(0.0, 0.0, 30.0, 30.0), rgb(0.0, 0.0, 1.0))]);
    let mut set = custom(label, label);
    set["copiesPerSheet"] = json!(true);
    let pv = preview(&small, &settings(set)).unwrap();
    assert_eq!(pv.sheets[0].copies.len(), 4, "{:?}", pv.sheets[0].copies);
    // A margin wider than half the label leaves no room to print, as on larger paper.
    let mut set = custom(label, label);
    set["margin"] = json!(36);
    assert!(matches!(preview(&d, &settings(set)), Err(PdfError::BadSetting(_))));
}

#[test]
fn fit_to_letter_scales_the_artboard_into_the_paper() {
    // Twice Letter, landscape, a red square in its top-left quarter.
    let d = doc(1584.0, 1224.0, &[(Rect::new(0.0, 0.0, 792.0, 612.0), rgb(1.0, 0.0, 0.0))]);
    let r = job(&d, json!({"scaling": "fit"}));
    assert_eq!(r.pages, 1);
    let p = pages(&r.bytes);
    assert_eq!(p[0].0, (792.0, 612.0), "auto-rotate turns Letter landscape");
    assert!(near(p[0].1[0].0, Rect::new(0.0, 0.0, 396.0, 306.0)), "half size from the corner: {:?}", p[0].1);
    // Without auto-rotate a portrait Letter fits it smaller, centred.
    let r = job(&d, json!({"scaling": "fit", "autoRotate": false}));
    let p = pages(&r.bytes);
    assert_eq!(p[0].0, (612.0, 792.0));
    let s = 612.0 / 1584.0;
    let top = (792.0 - 1224.0 * s) / 2.0;
    assert!(near(p[0].1[0].0, Rect::new(0.0, top, 792.0 * s, top + 612.0 * s)), "{:?}", p[0].1);
    let pv = preview(&d, &settings(json!({"scaling": "fit", "autoRotate": false}))).unwrap();
    assert!((pv.sheets[0].scale[0] - s * 100.0).abs() < 1e-9 && pv.sheets[0].orientation == Orientation::Portrait);
    // With marks the artboard shrinks to leave them room on the paper.
    let pv = preview(&d, &settings(json!({"scaling": "fit", "marks": {"trim": true}}))).unwrap();
    assert!(pv.sheets[0].scale[0] < 50.0 && pv.warnings.is_empty(), "{pv:?}");
}

#[test]
fn fit_to_page_finds_the_largest_scale_that_fits_bleed_and_marks() {
    let mut doc = doc(200.0, 100.0, &[(Rect::new(0.0, 0.0, 200.0, 100.0), rgb(1.0, 0.0, 0.0))]);
    let asymmetric_bleed = [49.0, 10.0, 60.0, 55.0];
    let roman_trim = json!({"trim": true, "offset": 6, "kind": "roman"});
    let japanese_trim = json!({"trim": true, "kind": "japanese"});
    let cases = [
        (asymmetric_bleed, json!({}), (100.0, 140.0), true, false),
        (asymmetric_bleed, roman_trim, (100.0, 140.0), true, false),
        (asymmetric_bleed, japanese_trim.clone(), (100.0, 140.0), true, false),
        // A narrow sheet can still fit when the scaled bleed is smaller than the zero-bleed gap.
        (asymmetric_bleed, japanese_trim.clone(), (50.0, 140.0), true, false),
        (asymmetric_bleed, json!({"pageInfo": true}), (650.0, 350.0), false, true),
        ([0.0; 4], japanese_trim, (100.0, 140.0), true, false),
    ];
    let margin = 5.0;
    for (bleed, marks, (width, height), width_limits_scale, enlarges) in cases {
        doc.setup.bleed = bleed;
        let opts = json!({
            "media": "custom", "width": width, "height": height, "autoRotate": false,
            "scaling": "fit", "margin": margin, "marks": marks
        });
        let set = settings(opts.clone());
        let pv = preview(&doc, &set).expect("the art and scaled bleed fit onto the sheet");
        let sheet = &pv.sheets[0];
        let s = sheet.scale[0] / 100.0;
        assert_eq!(sheet.scale[0], sheet.scale[1]);
        assert!(s > 0.0 && (s > 1.0) == enlarges, "{opts}: {s}");
        let trim = Rect::from_points((sheet.trim[0], sheet.trim[1]), (sheet.trim[2], sheet.trim[3]));
        let bleed = doc.setup.bleed.map(|side| side * s);
        let reach = printer_marks(&set.marks).reach(bleed);
        let room = Rect::new(margin, margin, set.width - margin, set.height - margin);
        let extent = vectorcraft_doc::marks::outset(trim, std::array::from_fn(|i| bleed[i].max(reach[i])));
        assert!(room.inflate(0.000001, 0.000001).contains_rect(extent), "{opts}: {extent:?} fits {room:?}");
        let remaining = if width_limits_scale { room.width() - extent.width() } else { room.height() - extent.height() };
        assert!(remaining.abs() < 0.000001, "{opts}: {extent:?} fills {room:?}");
        assert!(pv.warnings.is_empty(), "{opts}: {:?}", pv.warnings);
        assert_eq!(job(&doc, opts).pages, 1);
    }

    doc.setup.bleed = asymmetric_bleed;
    let too_small = settings(json!({
        "media": "custom", "width": 100, "height": 100, "autoRotate": false,
        "scaling": "fit", "margin": 35, "marks": {"trim": true}
    }));
    let preview_error = preview(&doc, &too_small).expect_err("fixed marks alone cannot fit");
    assert!(matches!(preview_error, PdfError::BadSetting(message) if message.contains("doesn't fit the paper with its bleed and marks")));
    let opts = PrintOptions { settings: too_small, ..Default::default() };
    assert!(matches!(print(&doc, &opts), Err(PdfError::BadSetting(_))));
}

#[test]
fn placement_and_custom_scale() {
    let d = doc(100.0, 100.0, &[(Rect::new(0.0, 0.0, 100.0, 100.0), rgb(0.0, 0.0, 1.0))]);
    let at = |v| pages(&job(&d, v).bytes)[0].1[0].0;
    assert!(near(at(json!({})), Rect::new(256.0, 346.0, 356.0, 446.0)), "centred");
    assert!(near(at(json!({"placement": {"origin": "topLeft", "x": 10, "y": 20}})), Rect::new(10.0, 20.0, 110.0, 120.0)));
    assert!(near(at(json!({"placement": {"origin": "bottomRight"}, "margin": 18})), Rect::new(494.0, 674.0, 594.0, 774.0)), "inside the margin");
    assert!(near(
        at(json!({"placement": {"origin": "topLeft"}, "scaling": "custom", "scale": {"width": 200, "height": 50}})),
        Rect::new(0.0, 0.0, 200.0, 50.0)
    ));
    // Art larger than the paper is cut off, with a warning.
    let big = doc(1000.0, 100.0, &[]);
    assert!(job(&big, json!({"autoRotate": false})).warnings.iter().any(|w| w.contains("larger than the imageable area")));
}

/// The top-left corners of the copies on the first page of `pv`.
fn corners(pv: &PrintPreview) -> Vec<(f64, f64)> {
    pv.sheets[0].copies.iter().map(|c| (c[0], c[1])).collect()
}

/// Every `(x, y)` of `xs` and `ys`, across then down.
fn grid(xs: &[f64], ys: &[f64]) -> Vec<(f64, f64)> {
    ys.iter().flat_map(|y| xs.iter().map(move |x| (*x, *y))).collect()
}

#[test]
fn copies_per_sheet_fill_the_page_in_a_grid() {
    // A 2 × 3.5 in card (144 × 252 pt) on Letter (612 × 792 pt): 4 across and 3 down, the
    // 576 × 756 pt grid centered.
    let d = doc(144.0, 252.0, &[(Rect::new(0.0, 0.0, 144.0, 252.0), rgb(1.0, 0.0, 0.0))]);
    let pv = preview(&d, &settings(json!({"copiesPerSheet": true}))).unwrap();
    assert_eq!((pv.pages, pv.sheets.len(), pv.sheets[0].orientation), (1, 1, Orientation::Portrait));
    assert_eq!(corners(&pv), grid(&[18.0, 162.0, 306.0, 450.0], &[18.0, 270.0, 522.0]));
    assert!(pv.sheets[0].copies.iter().all(|c| (c[2] - c[0], c[3] - c[1]) == (144.0, 252.0)), "{:?}", pv.sheets[0].copies);
    assert_eq!(pv.sheets[0].trim, [18.0, 18.0, 594.0, 774.0], "the TrimBox holds every copy");
    assert!(pv.warnings.is_empty(), "{:?}", pv.warnings);
    // The printed page holds the twelve cards there.
    let p = pages(&job(&d, json!({"copiesPerSheet": true})).bytes);
    assert_eq!(p.len(), 1);
    let mut printed: Vec<(f64, f64)> = p[0].1.iter().map(|(r, _)| (r.x0.round(), r.y0.round())).collect();
    printed.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
    assert_eq!(printed, grid(&[18.0, 162.0, 306.0, 450.0], &[18.0, 270.0, 522.0]), "{:?}", p[0].1);
    assert!(p[0].1.iter().all(|(r, paint)| rgb8(paint) == [255, 0, 0] && near(*r, Rect::new(r.x0, r.y0, r.x0 + 144.0, r.y0 + 252.0))));
    // An 18 pt gutter: 3 across and 3 down, the 468 × 792 pt grid centered.
    let pv = preview(&d, &settings(json!({"copiesPerSheet": true, "gutter": 18}))).unwrap();
    assert_eq!(corners(&pv), grid(&[72.0, 234.0, 396.0], &[0.0, 270.0, 540.0]));
    // The placement places the grid, inside the margin.
    let pv = preview(&d, &settings(json!({"copiesPerSheet": true, "margin": 9, "placement": {"origin": "topLeft"}}))).unwrap();
    assert_eq!(corners(&pv), grid(&[9.0, 153.0, 297.0, 441.0], &[9.0, 261.0, 513.0]));
    // Moved 400 pt right, two columns leave the paper: the TrimBox holds the copies still on it.
    let pv = preview(&d, &settings(json!({"copiesPerSheet": true, "placement": {"origin": "topLeft", "x": 400}}))).unwrap();
    assert_eq!(pv.sheets[0].trim, [400.0, 0.0, 612.0, 756.0]);
}

#[test]
fn turned_copy_offsets_follow_page_axes_and_ignore_placement() {
    let d = doc(144.0, 252.0, &[]);
    let mut set =
        settings(json!({"copiesPerSheet": true, "autoRotate": false, "transverse": true, "orientation": "portraitFlipped", "gutter": 1.49}));
    let first = preview(&d, &set).unwrap();
    set.placement.x = 200.01;
    set.placement.y = -400.03;
    let moved = preview(&d, &set).unwrap();
    let (first, moved) = (&first.sheets[0], &moved.sheets[0]);
    assert_ne!(first.copies, moved.copies, "placement moves every outline, including copies past the paper");
    assert_eq!(first.copy_offsets, moved.copy_offsets);
    assert_eq!(moved.copy_offsets.len(), moved.copies.len());
    assert!(moved.copy_offsets.iter().any(|offset| offset[0] > 0.0));
    assert!(moved.copy_offsets.iter().any(|offset| offset[1] < 0.0));
    let origin = moved.copies[0];
    for (offset, trim) in moved.copy_offsets.iter().zip(&moved.copies) {
        assert!((offset[0] - (trim[0] - origin[0])).abs() < 1e-9);
        assert!((offset[1] - (trim[1] - origin[1])).abs() < 1e-9);
    }
}

#[test]
fn copies_per_sheet_is_off_by_default_and_off_prints_as_before() {
    let s = PrintSettings::default();
    assert_eq!((s.copies_per_sheet, s.gutter), (false, 0.0));
    let v = serde_json::to_value(&s).unwrap();
    assert_eq!((&v["copiesPerSheet"], &v["gutter"]), (&json!(false), &json!(0.0)));
    assert!(settings(json!({"gutter": -1})).check().is_err() && settings(json!({"gutter": 721})).check().is_err());
    // Off, the job is the same file whatever the gutter, and its pages list no copies.
    let d = doc(144.0, 252.0, &[(Rect::new(0.0, 0.0, 144.0, 252.0), rgb(1.0, 0.0, 0.0))]);
    assert_eq!(job(&d, json!({})).bytes, job(&d, json!({"copiesPerSheet": false, "gutter": 36})).bytes);
    let pv = serde_json::to_value(preview(&d, &settings(json!({}))).unwrap()).unwrap();
    assert!(pv["sheets"][0].get("copies").is_none() && pv["sheets"][0].get("copyOffsets").is_none(), "{pv}");
    // Tiles print one artboard across pages: copies per sheet is left out.
    let pv = preview(&d, &settings(json!({"copiesPerSheet": true, "scaling": "tileFull"}))).unwrap();
    assert!(pv.sheets[0].copies.is_empty() && pv.sheets[0].copy_offsets.is_empty() && pv.sheets[0].tile.is_some());
}

#[test]
fn an_artboard_that_does_not_fit_prints_one_copy_per_sheet() {
    // 700 × 900 pt is larger than Letter either way round.
    let d = doc(700.0, 900.0, &[(Rect::new(0.0, 0.0, 700.0, 900.0), rgb(0.0, 0.0, 1.0))]);
    let r = job(&d, json!({"copiesPerSheet": true}));
    assert_eq!(r.pages, 1);
    // A note on the options; the art that doesn't print is what the job loses.
    assert_eq!(r.setting_notes, ["Artboard 1 with its bleed and marks doesn't fit the imageable area: it prints one copy per sheet"]);
    assert!(r.warnings.iter().any(|w| w.contains("larger than the imageable area")), "{:?}", r.warnings);
    assert_eq!(r.bytes, job(&d, json!({})).bytes, "printed as without copies per sheet");
    assert!(preview(&d, &settings(json!({"copiesPerSheet": true}))).unwrap().sheets[0].copies.is_empty());
    // When one copy fits, it prints alone, centered, whatever the gutter.
    let d = doc(400.0, 500.0, &[]);
    let pv = preview(&d, &settings(json!({"copiesPerSheet": true, "gutter": 300}))).unwrap();
    assert_eq!(corners(&pv), [(106.0, 146.0)]);
    // More copies than a sheet takes are refused.
    let tiny = doc(1.0, 1.0, &[]);
    assert!(preview(&tiny, &settings(json!({"copiesPerSheet": true}))).is_err_and(|e| e.to_string().contains("more than 1000 copies")));
}

#[test]
fn each_copy_prints_with_its_marks() {
    let d = doc(100.0, 100.0, &[(Rect::new(0.0, 0.0, 100.0, 100.0), rgb(1.0, 0.0, 0.0))]);
    let set = json!({"copiesPerSheet": true, "marks": {"trim": true}});
    let pv = preview(&d, &settings(set.clone())).unwrap();
    let copies = pv.sheets[0].copies.len();
    assert!(copies > 1, "{pv:?}");
    let back = import(&job(&d, set).bytes).unwrap();
    let mut marks = 0;
    back.walk(|n| marks += usize::from(n.appearance.stroke().is_some_and(|s| s.paint.is_registration())));
    assert_eq!(marks, 8 * copies, "8 trim marks around each copy");
}

#[test]
fn every_copy_on_a_sheet_draws_the_same_symbol_instances() {
    // A symbol of three squares (4 objects with its group), placed twice.
    let mut d = doc(100.0, 100.0, &[]);
    let squares = (0..3)
        .map(|i| {
            let r = Rect::new(f64::from(i) * 10.0, 0.0, f64::from(i) * 10.0 + 5.0, 5.0);
            Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(rgb(1.0, 0.0, 0.0), Paint::None, 0.0)))
        })
        .collect();
    let art = Node::group(d.alloc_id(), squares);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Squares".into(), art: Arc::new(art) });
    let layer = d.default_layer().unwrap();
    for y in [10.0, 50.0] {
        let instance = NodeKind::SymbolInstance { symbol: "Squares".into(), xf: craft_geom::Affine::translate((10.0, y)) };
        let id = d.alloc_id();
        d.insert(Some(layer), 0, Node::new(id, instance)).unwrap();
    }
    let set = PdfSettings { compression: CompressionSettings { compress_text: false, ..Default::default() }, ..Default::default() };
    let mut w = crate::export::Writer::new(&d, &set, "Copies", None, false).unwrap();
    let mut ex = crate::export::Exporter::new(&d, &set);
    // Room for 10 symbol objects: the first copy could write both instances (8) and leave the
    // second copy none.
    ex.symbol_limit = 10;
    let copies = [craft_geom::Vec2::ZERO, craft_geom::Vec2::new(200.0, 0.0)];
    let page = Rect::new(0.0, 0.0, 300.0, 100.0);
    let sheet = crate::export::Sheet {
        size: (300.0, 100.0),
        unit: 1.0,
        trim: page,
        bleed: page,
        view: craft_geom::Affine::IDENTITY,
        window: None,
        place: craft_geom::Affine::IDENTITY,
        copies: &copies,
        area: Rect::new(0.0, 0.0, 100.0, 100.0),
        clip: false,
        marks: None,
        negative: false,
        links: false,
    };
    w.page(&mut ex, &sheet).unwrap();
    assert_eq!(ex.symbol_limit, 10, "the limit is the export's again after the sheet");
    w.absorb(ex);
    let (bytes, ..) = w.finish(&mut std::collections::HashSet::new(), false).unwrap();
    let p = pages(&bytes);
    let left = p[0].1.iter().filter(|(r, _)| r.x0 < 200.0).count();
    assert_eq!((left, p[0].1.len() - left), (3, 3), "one instance in each copy: {:?}", p[0].1);
}

/// Each copy on a sheet has an equal share of what the tiles of pattern fills may hold, so that every
/// copy writes the same fills as tiles.
#[test]
fn every_copy_on_a_sheet_writes_the_same_pattern_tiles() {
    // Two fills with a tile too large for a tiling pattern: the tile, a square and its four points.
    let large = Paint::Pattern { pattern: "Large".into(), xf: craft_geom::Affine::IDENTITY };
    let mut d = doc(100.0, 100.0, &[(Rect::new(0.0, 0.0, 40.0, 40.0), large.clone()), (Rect::new(50.0, 0.0, 90.0, 40.0), large)]);
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 20.0));
    let art = Node::path(d.alloc_id(), square, Appearance::basic(rgb(1.0, 0.0, 0.0), Paint::None, 0.0));
    let tile = Rect::new(0.0, 0.0, 2e9, 2e9);
    d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Large", vec![Arc::new(art)]) });
    let set = PdfSettings::default();
    let mut w = crate::export::Writer::new(&d, &set, "Copies", None, false).unwrap();
    let mut ex = crate::export::Exporter::new(&d, &set);
    // Room for three of the four fills: one in each copy.
    ex.tile_work = vectorcraft_effects::TileWork::with_limit(20);
    let copies = [craft_geom::Vec2::ZERO, craft_geom::Vec2::new(200.0, 0.0)];
    let page = Rect::new(0.0, 0.0, 300.0, 100.0);
    let sheet = crate::export::Sheet {
        size: (300.0, 100.0),
        unit: 1.0,
        trim: page,
        bleed: page,
        view: craft_geom::Affine::IDENTITY,
        window: None,
        place: craft_geom::Affine::IDENTITY,
        copies: &copies,
        area: Rect::new(0.0, 0.0, 100.0, 100.0),
        clip: false,
        marks: None,
        negative: false,
        links: false,
    };
    w.page(&mut ex, &sheet).unwrap();
    assert_eq!(ex.tile_work.left(), 20, "the next page has as much");
    w.absorb(ex);
    let (bytes, ..) = w.finish(&mut std::collections::HashSet::new(), false).unwrap();
    let p = pages(&bytes);
    // `doc` puts each rectangle below the one before, so the first is drawn last, as one color.
    let flat = |x: f64| p[0].1.iter().filter(|(r, _)| near(*r, Rect::new(x, 0.0, x + 40.0, 40.0))).count();
    let tile = |x: f64| p[0].1.iter().filter(|(r, _)| near(*r, Rect::new(x, 0.0, x + 90.0, 20.0))).count();
    assert_eq!([flat(0.0), flat(200.0)], [1, 1], "{:?}", p[0].1);
    assert_eq!([tile(0.0), tile(200.0)], [1, 1], "{:?}", p[0].1);
}

#[test]
fn tiles_cover_the_artboard_with_overlap() {
    // 1000 × 700 on Letter tiles (612 × 792), 36 pt overlap: 2 × 1.
    let d = doc(1000.0, 700.0, &[(Rect::new(560.0, 100.0, 600.0, 140.0), rgb(0.0, 0.6, 0.0))]);
    let set = json!({"scaling": "tileFull", "overlap": 36, "autoRotate": false});
    let pv = preview(&d, &settings(set.clone())).unwrap();
    assert_eq!((pv.pages, pv.tiles[0].columns, pv.tiles[0].rows), (2, 2, 1));
    assert_eq!(pv.tiles[0].tiles[1][0], 576.0, "the second tile starts a tile less the overlap along");
    let p = pages(&job(&d, set).bytes);
    assert_eq!(p.len(), 2);
    // The square lies in the overlap: on both pages, where each tile shows it.
    assert!(near(p[0].1[0].0, Rect::new(560.0, 100.0, 600.0, 140.0)), "{:?}", p[0].1);
    assert!(near(p[1].1[0].0, Rect::new(-16.0, 100.0, 24.0, 140.0)), "{:?}", p[1].1);
    // 1100 × 1400: 2 × 2, and a tile range.
    let d = doc(1100.0, 1400.0, &[]);
    let pv = preview(&d, &settings(json!({"scaling": "tileFull", "overlap": 36, "autoRotate": false}))).unwrap();
    assert_eq!((pv.pages, pv.tiles[0].columns, pv.tiles[0].rows), (4, 2, 2));
    let pv = preview(&d, &settings(json!({"scaling": "tileFull", "tileRange": "2-3", "autoRotate": false}))).unwrap();
    assert_eq!((pv.pages, pv.tiles[0].printed.clone()), (2, vec![2, 3]));
    assert_eq!(pv.sheets.iter().map(|s| s.tile).collect::<Vec<_>>(), [Some(2), Some(3)]);
    assert!(preview(&d, &settings(json!({"scaling": "tileFull", "tileRange": "9"}))).is_err());
    // Imageable-area tiles are smaller (inside the margin).
    let pv = preview(&d, &settings(json!({"scaling": "tileImageable", "margin": 72, "autoRotate": false}))).unwrap();
    assert_eq!((pv.tiles[0].columns, pv.tiles[0].rows), (3, 3));
    assert!(preview(&d, &settings(json!({"scaling": "tileFull", "overlap": 400}))).is_err(), "overlap of half a tile");
}

#[test]
fn a_job_of_too_many_artboards_is_refused_while_laying_out() {
    let mut d = doc(100.0, 100.0, &[]);
    d.artboards.extend((2..=MAX_PAGES as u32 + 2).map(|i| artboard(i, 0.0)));
    let e = preview(&d, &settings(json!({}))).unwrap_err().to_string();
    assert!(e.contains("more than 2000 pages"), "{e}");
}

#[test]
fn artboard_range_skip_blank_and_ignore() {
    let mut d =
        doc(100.0, 100.0, &[(Rect::new(10.0, 10.0, 20.0, 20.0), rgb(1.0, 0.0, 0.0)), (Rect::new(410.0, 10.0, 420.0, 20.0), rgb(0.0, 0.0, 1.0))]);
    d.artboards.extend([artboard(2, 200.0), artboard(3, 400.0)]);
    assert_eq!(job(&d, json!({})).pages, 3);
    let p = pages(&job(&d, json!({"artboards": "range", "range": "3, 1"})).bytes);
    assert_eq!(p.len(), 2);
    assert_eq!(rgb8(&p[0].1[0].1), [0, 0, 255], "in the range's order");
    assert_eq!(rgb8(&p[1].1[0].1), [255, 0, 0]);
    assert!(preview(&d, &settings(json!({"artboards": "range", "range": "4"}))).is_err());
    let pv = preview(&d, &settings(json!({"skipBlank": true}))).unwrap();
    assert_eq!(pv.sheets.iter().map(|s| s.artboard).collect::<Vec<_>>(), [Some(0), Some(2)], "the middle artboard is blank");
    // Ignoring artboards: all the art on one page.
    let pv = preview(&d, &settings(json!({"artboards": "ignore"}))).unwrap();
    assert_eq!((pv.pages, pv.sheets[0].artboard), (1, None));
    assert!(preview(&doc(100.0, 100.0, &[]), &settings(json!({"artboards": "ignore"}))).is_err(), "no art");
}

#[test]
fn print_includes_glyph_ink_that_reaches_past_an_area_text_frame() {
    use vectorcraft_doc::{CharStyle, TextKind, TextObject};

    let blank = settings(json!({"skipBlank": true}));
    let ignore = settings(json!({"artboards": "ignore"}));
    for (ink_left, prints) in [(96.0, true), (102.0, false)] {
        let mut d = doc(100.0, 100.0, &[]);
        let frame = Rect::new(102.0, 10.0, 150.0, 70.0);
        let mut text = TextObject::point(craft_geom::Point::ZERO, "j", CharStyle::default());
        text.kind = TextKind::Area { frame: shapes::rectangle(frame) };
        // Use measured ink that is independent of which fonts the test machine has installed.
        text.cached_bounds = Some(Rect::new(ink_left, 30.0, 110.0, 50.0));
        let id = d.alloc_id();
        d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();

        assert_eq!(crate::print::print_regions(&d, &blank).is_ok(), prints);
        let all = crate::print::print_regions(&d, &ignore).unwrap();
        assert_eq!(all, [(None, Rect::new(ink_left, frame.y0, frame.x1, frame.y1))]);
    }
}

#[test]
fn skip_blank_leaves_out_art_that_a_plain_opacity_mask_hides_on_the_artboard() {
    use vectorcraft_doc::{CharStyle, Effect, NodeId, OpacityMask, TextKind, TextObject};

    let blur = || Effect { id: "blur.gaussian".into(), params: json!({"radius": 5}), visible: true };
    let white = || rgb(1.0, 1.0, 1.0);
    // Each object draws from x 96 to 110, across the right edge of the artboard at x 100.
    let mut text = TextObject::point(craft_geom::Point::ZERO, "j", CharStyle::default());
    text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(102.0, 10.0, 150.0, 70.0)) };
    text.cached_bounds = Some(Rect::new(96.0, 30.0, 110.0, 50.0));
    let text = Node::new(NodeId(100), NodeKind::Text(Box::new(text)));
    let square =
        Node::path(NodeId(101), shapes::rectangle(Rect::new(96.0, 30.0, 110.0, 50.0)), Appearance::basic(rgb(1.0, 0.0, 0.0), Paint::None, 0.0));
    let group = Node::group(NodeId(102), vec![Arc::new(square.clone())]);

    // The mask's white path from one x to another, a change to the mask, and whether the art prints.
    type Change = fn(&mut OpacityMask);
    let masks: &[(&str, (f64, f64), Change, bool)] = &[
        ("beside the artboard", (102.0, 150.0), |_| {}, false),
        ("hidden, beside the artboard", (102.0, 150.0), |m| Arc::make_mut(&mut m.art).visible = false, false),
        ("on the artboard, away from the art", (50.0, 60.0), |_| {}, false),
        ("over the art on the artboard", (90.0, 150.0), |_| {}, true),
        ("disabled", (102.0, 150.0), |m| m.disabled = true, true),
        ("inverted", (102.0, 150.0), |m| m.invert = true, true),
        ("without Clip", (102.0, 150.0), |m| m.clip = false, true),
        ("in a group", (102.0, 150.0), |m| m.art = Arc::new(Node::group(NodeId(201), vec![m.art.clone()])), true),
    ];
    let prints = |art: &Node, mask: OpacityMask| {
        let mut d = doc(100.0, 100.0, &[]);
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![Arc::new(art.clone().with_mask(Some(Box::new(mask))))];
        crate::print::print_regions(&d, &settings(json!({"skipBlank": true}))).is_ok()
    };
    let mask = |(x0, x1): (f64, f64)| {
        let path = shapes::rectangle(Rect::new(x0, 0.0, x1, 100.0));
        OpacityMask::new(Node::path(NodeId(200), path, Appearance::basic(white(), Paint::None, 0.0)), true)
    };
    for (kind, art) in [("text", &text), ("path", &square), ("group", &group)] {
        for (case, span, change, expected) in masks {
            let mut mask = mask(*span);
            change(&mut mask);
            assert_eq!(prints(art, mask), *expected, "{kind}, mask {case}");
        }
        // A stroke and a blur of the mask's path reach past its shape, and a blur of the object past it.
        let mut stroked = mask((102.0, 150.0));
        Arc::make_mut(&mut stroked.art).appearance = Appearance::basic(white(), white(), 10.0).into();
        assert!(prints(art, stroked), "{kind}, stroked mask");
        let mut blurred = mask((102.0, 150.0));
        Arc::make_mut(&mut blurred.art).appearance.effects.push(blur());
        assert!(prints(art, blurred), "{kind}, blurred mask");
        let mut soft = art.clone();
        soft.appearance.effects.push(blur());
        assert!(prints(&soft, mask((102.0, 150.0))), "{kind} with a blur");
    }
}

#[test]
fn skip_blank_leaves_out_art_that_draws_nothing() {
    let red = || rgb(1.0, 0.0, 0.0);
    // The opacity of the square and of the layer it is on, its paint, and whether it prints.
    for (square, layer, paint, prints) in
        [(0.0, 1.0, red(), false), (1.0, 0.0, red(), false), (1.0, 1.0, Paint::None, false), (0.01, 1.0, red(), true), (1.0, 1.0, red(), true)]
    {
        let mut d = doc(100.0, 100.0, &[(Rect::new(10.0, 10.0, 20.0, 20.0), paint.clone())]);
        let top = Arc::make_mut(&mut d.layers[0]);
        top.opacity = layer;
        Arc::make_mut(&mut top.children_mut().unwrap()[0]).opacity = square;
        let set = settings(json!({"skipBlank": true}));
        assert_eq!(preview(&d, &set).is_ok(), prints, "{square} {layer} {paint:?}");
        // The fill of the layer paints the shape of the square, whatever its paint.
        Arc::make_mut(&mut d.layers[0]).appearance = Appearance::basic(red(), Paint::None, 0.0).into();
        assert_eq!(preview(&d, &set).is_ok(), layer > 0.0, "{square} {layer} {paint:?} with a layer fill");
    }
}

#[test]
fn skip_blank_looks_at_the_members_of_groups_and_clipping_layers_on_the_artboard() {
    let set = settings(json!({"skipBlank": true}));
    let (on, off) = (Rect::new(10.0, 10.0, 20.0, 20.0), Rect::new(210.0, 10.0, 220.0, 20.0));
    let square =
        |id: u32, r: Rect, paint| Node::path(vectorcraft_doc::NodeId(id.into()), shapes::rectangle(r), Appearance::basic(paint, Paint::None, 0.0));
    // A clear square on the artboard and a red one, in a group with an effect that draws nothing
    // on its own.
    for (red, prints) in [(off, false), (on, true)] {
        let mut clear = square(101, on, rgb(0.0, 0.0, 1.0));
        clear.opacity = 0.0;
        let mut group = Node::group(vectorcraft_doc::NodeId(100), vec![Arc::new(clear), Arc::new(square(102, red, rgb(1.0, 0.0, 0.0)))]);
        group.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: json!({"radius": 1}), visible: true });
        let mut d = doc(100.0, 100.0, &[]);
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![Arc::new(group)];
        assert_eq!(preview(&d, &set).is_ok(), prints, "a group, red at {red:?}");
    }
    // A group's gradient fill paints its unpainted square only if a stop has opacity.
    for (opacity, prints) in [(0.0, false), (1.0, true)] {
        let mut d = doc(100.0, 100.0, &[]);
        let mut group = Node::group(vectorcraft_doc::NodeId(100), vec![Arc::new(square(101, on, Paint::None))]);
        let stops = vec![
            GradientStop { opacity: 0.0, ..GradientStop::new(0.0, Color::BLACK) },
            GradientStop { opacity, ..GradientStop::new(1.0, Color::BLACK) },
        ];
        let fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        group.appearance = Appearance::basic(fill, Paint::None, 0.0).into();
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![Arc::new(group)];
        assert_eq!(preview(&d, &set).is_ok(), prints, "a group gradient with stop opacity {opacity}");
    }
    // A red square over the artboard in a clipping layer whose unpainted clipping path is there or
    // beside it.
    for (clip, prints) in [(off, false), (on, true)] {
        let mut d = doc(100.0, 100.0, &[]);
        let NodeKind::Layer { children, clip: clips, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind else { panic!("a layer") };
        *clips = true;
        *children = vec![Arc::new(square(101, clip, Paint::None)), Arc::new(square(102, on.union(off), rgb(1.0, 0.0, 0.0)))];
        assert_eq!(preview(&d, &set).is_ok(), prints, "clipped to {clip:?}");
    }
    // A blur brings a square from beside the artboard onto it, on the square itself and on a group
    // or clipping group of it.
    let red = || square(102, Rect::new(101.0, 10.0, 120.0, 20.0), rgb(1.0, 0.0, 0.0));
    let mut clipped =
        Node::group(vectorcraft_doc::NodeId(100), vec![Arc::new(square(101, Rect::new(80.0, 10.0, 120.0, 20.0), Paint::None)), Arc::new(red())]);
    let NodeKind::Group { clip, .. } = &mut clipped.kind else { panic!("a group") };
    *clip = true;
    for (case, art) in [("square", red()), ("group", Node::group(vectorcraft_doc::NodeId(100), vec![Arc::new(red())])), ("clipping group", clipped)] {
        for blurred in [false, true] {
            let mut art = art.clone();
            if blurred {
                art.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: json!({"radius": 5}), visible: true });
            }
            let mut d = doc(100.0, 100.0, &[]);
            *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![Arc::new(art)];
            assert_eq!(preview(&d, &set).is_ok(), blurred, "a {case}, blurred: {blurred}");
        }
    }
    // A Transform effect on the fill of a group moves that fill from beside the artboard onto it.
    for (x, prints) in [(0, false), (-100, true)] {
        let mut group = Node::group(vectorcraft_doc::NodeId(100), vec![Arc::new(square(101, Rect::new(110.0, 10.0, 120.0, 20.0), Paint::None))]);
        let mut appearance = Appearance::basic(rgb(1.0, 0.0, 0.0), Paint::None, 0.0);
        let transform = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": x}), visible: true };
        appearance.items[0].effects_mut().push(transform);
        group.appearance = appearance.into();
        let mut d = doc(100.0, 100.0, &[]);
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![Arc::new(group)];
        assert_eq!(preview(&d, &set).is_ok(), prints, "a group fill moved by {x} pt");
    }
    // The clipping shapes share no region, and the filled shape does not paint as a clip.
    let mut d = doc(100.0, 100.0, &[]);
    let shapes = vec![Arc::new(square(101, on, rgb(0.0, 0.0, 1.0))), Arc::new(square(102, off, Paint::None))];
    let mut clip = Node::group(vectorcraft_doc::NodeId(100), shapes);
    clip.extras_mut().clip_intersect = true;
    let NodeKind::Layer { children, clip: clips, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind else { panic!("a layer") };
    *clips = true;
    *children = vec![Arc::new(clip), Arc::new(square(103, on, rgb(1.0, 0.0, 0.0)))];
    assert!(preview(&d, &set).is_err(), "the disjoint clipping shapes leave the artboard blank");

    // The stroke of a layer around an unpainted square beside the artboard, onto it or short of it.
    let beside = Rect::new(110.0, 10.0, 120.0, 20.0);
    for (weight, prints) in [(10.0, false), (40.0, true)] {
        let mut d = doc(100.0, 100.0, &[(beside, Paint::None)]);
        Arc::make_mut(&mut d.layers[0]).appearance = Appearance::basic(Paint::None, rgb(1.0, 0.0, 0.0), weight).into();
        assert_eq!(preview(&d, &set).is_ok(), prints, "a {weight} pt stroke");
    }
    let mut d = doc(100.0, 100.0, &[(beside, Paint::None)]);
    let mut appearance = Appearance::basic(rgb(1.0, 0.0, 0.0), rgb(1.0, 0.0, 0.0), 40.0);
    appearance.stroke_mut().unwrap().opacity = 0.0;
    Arc::make_mut(&mut d.layers[0]).appearance = appearance.into();
    assert!(preview(&d, &set).is_err(), "the fill beside the artboard and the clear stroke leave it blank");

    // The same 40 pt layer stroke leaves the artboard blank when the square is a symbol instance.
    let mut d = doc(100.0, 100.0, &[]);
    let art = square(101, Rect::new(0.0, 0.0, 10.0, 10.0), rgb(1.0, 0.0, 0.0));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
    let (layer, id) = (d.default_layer().unwrap(), d.alloc_id());
    let xf = craft_geom::Affine::translate((beside.x0, beside.y0));
    d.insert(Some(layer), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Square".into(), xf })).unwrap();
    Arc::make_mut(&mut d.layers[0]).appearance = Appearance::basic(Paint::None, rgb(1.0, 0.0, 0.0), 40.0).into();
    assert!(preview(&d, &set).is_err(), "the layer stroke does not paint the symbol instance");
}

#[test]
fn a_symbol_instance_prints_by_its_art() {
    // The symbol's red rectangle, (100, 100) to (140, 140), drawn from (-50, -50): on the artboard,
    // while the 20 × 20 square around the origin, moved to (-60, -60) to (-40, -40), is off it.
    let mut d = doc(100.0, 100.0, &[]);
    let red = Appearance::basic(rgb(1.0, 0.0, 0.0), Paint::None, 0.0);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 140.0, 140.0)), red);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Far".into(), art: Arc::new(art) });
    let (layer, id) = (d.default_layer().unwrap(), d.alloc_id());
    let xf = craft_geom::Affine::translate((-50.0, -50.0));
    d.insert(Some(layer), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Far".into(), xf })).unwrap();
    // Skip Blank Artboards keeps the artboard.
    assert_eq!(preview(&d, &settings(json!({"skipBlank": true}))).unwrap().sheets.len(), 1);
    // Ignoring artboards, the page holds the art.
    let p = pages(&job(&d, json!({"artboards": "ignore"})).bytes);
    assert_eq!(p.len(), 1);
    let printed: Vec<_> = p[0].1.iter().map(|(r, paint)| (r.width().round(), r.height().round(), rgb8(paint))).collect();
    assert_eq!(printed, [(40.0, 40.0, [255, 0, 0])], "{p:?}");
}

#[test]
fn a_symbol_instances_brush_art_keeps_its_artboard_printed() {
    // The symbol's art: a line from (0, 40) to (0, 60) with a 1 pt red stroke painted by a 20 pt
    // round nib. Drawn from (-5, 0), the line lies left of the artboard, and the nib paints 10 pt
    // either side of it, onto the artboard.
    let mut d = doc(100.0, 100.0, &[]);
    let mut lib = vectorcraft_brush::library(&d);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    c.size = 20.0;
    vectorcraft_brush::store(&mut d, &lib);
    let mut stroke = Appearance::basic(Paint::None, rgb(1.0, 0.0, 0.0), 1.0);
    stroke.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let art = Node::path(d.alloc_id(), shapes::line((0.0, 40.0).into(), (0.0, 60.0).into()), stroke);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(art) });
    let (layer, id) = (d.default_layer().unwrap(), d.alloc_id());
    let xf = craft_geom::Affine::translate((-5.0, 0.0));
    d.insert(Some(layer), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Nib".into(), xf })).unwrap();
    // Skip Blank Artboards keeps the artboard, and its page holds the nib's art.
    let p = pages(&job(&d, json!({"skipBlank": true})).bytes);
    assert_eq!(p.len(), 1);
    assert!(p[0].1.iter().any(|(_, paint)| rgb8(paint) == [255, 0, 0]), "{p:?}");
}

#[test]
fn a_brushed_paths_brush_art_keeps_its_artboard_printed_and_framed() {
    // A line from (-5, 40) to (-5, 60) with a 1 pt red stroke painted by a 20 pt round nib, alone,
    // in a group or as the art of a symbol instance: the line lies left of the artboard, and the nib
    // paints 10 pt either side of it, onto the artboard.
    let line = || {
        let mut stroke = Appearance::basic(Paint::None, rgb(1.0, 0.0, 0.0), 1.0);
        stroke.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        Node::path(vectorcraft_doc::NodeId(0), shapes::line((-5.0, 40.0).into(), (-5.0, 60.0).into()), stroke)
    };
    for what in ["path", "group", "symbol instance"] {
        let mut d = doc(100.0, 100.0, &[]);
        let mut lib = vectorcraft_brush::library(&d);
        let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
            panic!("the 3 pt. Round brush")
        };
        c.size = 20.0;
        vectorcraft_brush::store(&mut d, &lib);
        let mut n = match what {
            "path" => line(),
            "group" => Node::group(vectorcraft_doc::NodeId(0), vec![Arc::new(line())]),
            _ => {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(line()) });
                Node::new(vectorcraft_doc::NodeId(0), NodeKind::SymbolInstance { symbol: "Nib".into(), xf: craft_geom::Affine::IDENTITY })
            }
        };
        n.id = d.alloc_id();
        let layer = d.default_layer().unwrap();
        d.insert(Some(layer), 0, n).unwrap();
        // Skip Blank Artboards keeps the artboard, and its page holds the nib's art.
        let p = pages(&job(&d, json!({"skipBlank": true})).bytes);
        assert_eq!(p.len(), 1, "{what}");
        assert!(p[0].1.iter().any(|(_, paint)| rgb8(paint) == [255, 0, 0]), "{what}: {p:?}");
        // Ignoring artboards, the page holds all the nib's art, 20 × 40 pt.
        let pv = preview(&d, &settings(json!({"artboards": "ignore"}))).unwrap();
        let t = pv.sheets[0].trim;
        assert!(t[2] - t[0] >= 20.0 && t[3] - t[1] >= 40.0, "{what}: {t:?}");
    }
    // A compound path is painted with its own appearance: the brushed stroke left on its path
    // paints nothing, and the artboard stays blank.
    let mut d = doc(100.0, 100.0, &[]);
    let kind = NodeKind::Compound { children: vec![Arc::new(line())], rule: craft_geom::FillRule::NonZero };
    let mut compound = Node::new(d.alloc_id(), kind);
    compound.appearance = Appearance::basic(Paint::None, rgb(1.0, 0.0, 0.0), 1.0).into();
    let layer = d.default_layer().unwrap();
    d.insert(Some(layer), 0, compound).unwrap();
    assert!(preview(&d, &settings(json!({"skipBlank": true}))).is_err());
    // A brushed stroke without a paint draws no brush art: the artboard stays blank.
    let mut d = doc(100.0, 100.0, &[]);
    let mut unpainted = line();
    unpainted.id = d.alloc_id();
    unpainted.appearance.stroke_mut().unwrap().paint = Paint::None;
    d.insert(Some(layer), 0, unpainted).unwrap();
    assert!(preview(&d, &settings(json!({"skipBlank": true}))).is_err());
}

/// A star with a 1 pt stroke painted by an Art brush 4 pt tall, whose points turn by 144°: brush art
/// runs to a point about 6 pt past each. The page is the size of that art, not of the room left for
/// art along corners, and an artboard that only the room reaches is blank.
#[test]
fn a_brushed_star_prints_at_the_size_of_its_art() {
    use vectorcraft_brush::{ArtBrush, ArtScale, Brush, BrushKind};

    let points: Vec<_> = (0..10)
        .map(|i| {
            let (sin, cos) = (f64::from(i) * 36.0 - 90.0).to_radians().sin_cos();
            let r = if i % 2 == 0 { 100.0 } else { 38.2 };
            craft_geom::Point::new(230.0 + r * cos, 150.0 + r * sin)
        })
        .collect();
    let mut ap = Appearance::basic(Paint::None, rgb(1.0, 0.0, 0.0), 1.0);
    ap.stroke_mut().unwrap().brush = Some("Bar".into());
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true));
    let star = Node::path(vectorcraft_doc::NodeId(0), path, ap);
    let plain = star.geometric_bounds().unwrap();
    let art = Appearance::basic(rgb(0.0, 0.0, 0.0), Paint::None, 0.0);
    let art = Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 4.0)), art);
    let brush = Brush { name: "Bar".into(), kind: BrushKind::Art(ArtBrush { art, scale: ArtScale::Stretch, ..Default::default() }) };
    for what in ["path", "group", "symbol instance"] {
        let mut d = doc(100.0, 100.0, &[]);
        vectorcraft_brush::store(&mut d, std::slice::from_ref(&brush));
        let mut n = match what {
            "path" => star.clone(),
            "group" => Node::group(vectorcraft_doc::NodeId(0), vec![Arc::new(star.clone())]),
            _ => {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Star".into(), art: Arc::new(star.clone()) });
                Node::new(vectorcraft_doc::NodeId(0), NodeKind::SymbolInstance { symbol: "Star".into(), xf: craft_geom::Affine::IDENTITY })
            }
        };
        n.id = d.alloc_id();
        let layer = d.default_layer().unwrap();
        d.insert(Some(layer), 0, n).unwrap();
        let t = preview(&d, &settings(json!({"artboards": "ignore"}))).unwrap().sheets[0].trim;
        let (w, h) = (t[2] - t[0], t[3] - t[1]);
        assert!(w > plain.width() + 6.0 && h > plain.height() + 4.0, "{what}: the points are on the page: {t:?}");
        assert!(w < plain.width() + 20.0 && h < plain.height() + 20.0, "{what}: the page is close to the art: {t:?}");
        // The star starts 35 pt to the right of the artboard.
        assert!(preview(&d, &settings(json!({"skipBlank": true}))).is_err(), "{what}: the artboard is blank");
    }
}

#[test]
fn symbol_art_effects_print_where_they_draw() {
    // A red square and the symbol's blue square, each moved 100 pt right by a Transform effect,
    // print at the same distance from the page's left edge.
    let moved = |mut n: Node| {
        n.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 100.0}), visible: true });
        n
    };
    let mut d = doc(200.0, 100.0, &[]);
    let (layer, id) = (d.default_layer().unwrap(), d.alloc_id());
    let red = Node::path(id, shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), Appearance::basic(rgb(1.0, 0.0, 0.0), Paint::None, 0.0));
    d.insert(Some(layer), 0, moved(red)).unwrap();
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 40.0, 20.0, 50.0)), Appearance::basic(rgb(0.0, 0.0, 1.0), Paint::None, 0.0));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Moved".into(), art: Arc::new(moved(art)) });
    let id = d.alloc_id();
    d.insert(Some(layer), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Moved".into(), xf: craft_geom::Affine::IDENTITY })).unwrap();
    let p = pages(&job(&d, json!({})).bytes);
    assert_eq!(p.len(), 1);
    let left = |c: [u8; 3]| p[0].1.iter().find(|(_, paint)| rgb8(paint) == c).map(|(r, _)| r.x0);
    let (red, blue) = (left([255, 0, 0]), left([0, 0, 255]));
    assert!(red.zip(blue).is_some_and(|(r, b)| (r - b).abs() < 0.05), "{p:?}");
}

#[test]
fn copies_collate_and_reverse() {
    let mut d =
        doc(100.0, 100.0, &[(Rect::new(10.0, 10.0, 20.0, 20.0), rgb(1.0, 0.0, 0.0)), (Rect::new(210.0, 10.0, 220.0, 20.0), rgb(0.0, 0.0, 1.0))]);
    d.artboards.push(artboard(2, 200.0));
    let order = |v| pages(&job(&d, v).bytes).iter().map(|p| if rgb8(&p.1[0].1) == [255, 0, 0] { 'a' } else { 'b' }).collect::<String>();
    assert_eq!(order(json!({"copies": 2})), "abab");
    assert_eq!(order(json!({"copies": 2, "collate": false})), "aabb");
    assert_eq!(order(json!({"copies": 2, "reverse": true})), "baba");
    assert!(preview(&d, &settings(json!({"copies": 999}))).is_ok_and(|p| p.pages == 1998));
    assert!(preview(&d, &settings(json!({"copies": 999, "output": {"mode": "separations"}}))).is_err(), "too many pages");
}

#[test]
fn print_layers_and_template_layers() {
    let mut d = doc(200.0, 200.0, &[(Rect::new(0.0, 0.0, 10.0, 10.0), rgb(1.0, 0.0, 0.0))]);
    // A hidden layer, a non-printing one and a template, each with a blue square.
    for (i, name) in ["Hidden", "Notes", "Template"].into_iter().enumerate() {
        let mut layer = Node::layer(d.alloc_id(), name, LayerColor::Preset(1));
        let x = 20.0 + 20.0 * i as f64;
        let sq =
            Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::basic(rgb(0.0, 0.0, 1.0), Paint::None, 0.0));
        if let NodeKind::Layer { children, printable, template, .. } = &mut layer.kind {
            *printable = name != "Notes";
            *template = name == "Template";
            children.push(Arc::new(sq));
        }
        layer.visible = name != "Hidden";
        d.layers.push(Arc::new(layer));
    }
    let blues = |v| pages(&job(&d, v).bytes)[0].1.iter().filter(|(_, p)| rgb8(p) == [0, 0, 255]).count();
    assert_eq!(blues(json!({})), 0, "visible & printable: the hidden and non-printing layers are left out");
    assert_eq!(blues(json!({"printLayers": "visible"})), 1, "the non-printing layer");
    assert_eq!(blues(json!({"printLayers": "all"})), 2, "the hidden layer too, never the template");
}

#[test]
fn cmyk_and_a_spot_separate_into_five_plates() {
    let mut d = doc(200.0, 100.0, &[]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)), global: true, spot: true });
    let layer = d.default_layer().unwrap();
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let gold = Paint::Solid { color: Color::cmyk(0.0, 0.1, 0.4, 0.05), swatch: Some("Gold".into()), tint: 0.5 };
    for (r, p) in [(Rect::new(0.0, 0.0, 50.0, 50.0), cyan), (Rect::new(100.0, 0.0, 150.0, 50.0), gold)] {
        let id = d.alloc_id();
        d.insert(Some(layer), 0, Node::path(id, shapes::rectangle(r), Appearance::basic(p, Paint::None, 0.0))).unwrap();
    }
    let set = json!({"output": {"mode": "separations"}, "marks": {"trim": true}});
    let pv = preview(&d, &settings(set.clone())).unwrap();
    assert_eq!(pv.inks.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["Cyan", "Magenta", "Yellow", "Black", "Gold"]);
    assert_eq!(pv.sheets.iter().filter_map(|s| s.ink.clone()).collect::<Vec<_>>(), ["Cyan", "Magenta", "Yellow", "Black", "Gold"]);
    assert_eq!((pv.inks[0].angle, pv.inks[3].angle, pv.inks[0].frequency), (15.0, 45.0, DEFAULT_FREQUENCY));
    let r = job(&d, set);
    assert_eq!(r.pages, 5);
    assert!(!String::from_utf8_lossy(&r.bytes).contains("/Separation"), "plates are grey");
    // The ink of the cyan and the gold square on a plate, in percent (0: none, a knockout).
    let inks = |page: &Page| -> Vec<f32> {
        page.1
            .iter()
            .filter(|(b, _)| (b.width() - 50.0).abs() < 1.0 && (b.height() - 50.0).abs() < 1.0)
            .map(|(_, p)| match p.color() {
                Some(Color::Gray { k }) => (k * 100.0).round(),
                c => panic!("{c:?}"),
            })
            .collect()
    };
    let p = pages(&r.bytes);
    assert_eq!(inks(&p[0]), [100.0, 0.0], "cyan plate");
    assert_eq!(inks(&p[1]), [0.0, 0.0], "magenta plate: both knock out");
    assert_eq!(inks(&p[4]), [0.0, 50.0], "the spot plate at the tint");
    // Trim marks print on every plate, in full ink.
    let back = import(&r.bytes).unwrap();
    let mut strokes = 0;
    back.walk(|n| strokes += usize::from(n.appearance.stroke().is_some_and(|s| matches!(s.paint.color(), Some(Color::Gray { k }) if k > 0.99))));
    assert_eq!(strokes, 8 * 5, "8 trim marks on each plate");
    // Spots as process: four plates, the gold in process inks; an ink can be left out.
    let pv = preview(&d, &settings(json!({"output": {"mode": "separations", "spotsToProcess": true, "inks": [{"name": "Black", "print": false}]}})))
        .unwrap();
    assert_eq!(pv.pages, 3);
    let p = pages(&job(&d, json!({"output": {"mode": "separations", "spotsToProcess": true}})).bytes);
    assert_eq!(p.len(), 4);
    assert_eq!(inks(&p[2]), [0.0, 40.0], "the gold's yellow");
}

/// A CMYK document with spot swatches Gold and Pine, and three 50 pt squares left to right: Gold
/// at 50%, Pine at 100% and Registration.
fn gold_and_pine() -> Document {
    let mut d = doc(200.0, 100.0, &[]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)), global: true, spot: true });
    d.swatches.push(Swatch { name: "Pine".into(), paint: Paint::solid(Color::cmyk(0.8, 0.0, 0.3, 0.0)), global: true, spot: true });
    let layer = d.default_layer().unwrap();
    let linked = |color: Color, swatch: &str, tint: f32| Paint::Solid { color, swatch: Some(swatch.into()), tint };
    let squares = [
        (0.0, linked(Color::cmyk(0.0, 0.1, 0.4, 0.05), "Gold", 0.5)),
        (60.0, linked(Color::cmyk(0.8, 0.0, 0.3, 0.0), "Pine", 1.0)),
        (120.0, linked(Color::cmyk(1.0, 1.0, 1.0, 1.0), vectorcraft_color::swatch::REGISTRATION, 1.0)),
    ];
    for (x, p) in squares {
        let id = d.alloc_id();
        d.insert(Some(layer), 0, Node::path(id, shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 50.0)), Appearance::basic(p, Paint::None, 0.0)))
            .unwrap();
    }
    d
}

/// The ink of each 50 pt square on a plate, left to right, in percent.
fn square_inks(page: &Page) -> Vec<f32> {
    page.1
        .iter()
        .filter(|(b, _)| (b.width() - 50.0).abs() < 1.0 && (b.height() - 50.0).abs() < 1.0)
        .map(|(_, p)| match p.color() {
            Some(Color::Gray { k }) => (k * 100.0).round(),
            c => panic!("{c:?}"),
        })
        .collect()
}

#[test]
fn one_spot_ink_converts_to_process_and_the_others_keep_their_plates() {
    let d = gold_and_pine();
    // Gold prints as process even with its plate turned off: converting is not leaving it out.
    let set = json!({"output": {"mode": "separations", "inks": [{"name": "Gold", "convertToProcess": true, "print": false, "frequency": 100}]}});
    let pv = preview(&d, &settings(set.clone())).unwrap();
    assert_eq!(pv.inks.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["Cyan", "Magenta", "Yellow", "Black", "Pine"]);
    let all: Vec<(&str, bool)> = pv.document_inks.iter().map(|i| (i.name.as_str(), i.convert_to_process)).collect();
    assert_eq!(all, [("Cyan", false), ("Magenta", false), ("Yellow", false), ("Black", false), ("Gold", true), ("Pine", false)]);
    let gold = &pv.document_inks[4];
    assert_eq!((gold.print, gold.frequency), (false, 100.0), "its plate options are kept");
    assert!(pv.setting_notes.iter().all(|n| !n.contains("no ink named") && !n.contains("only spot inks")), "{:?}", pv.setting_notes);
    let p = pages(&job(&d, set).bytes);
    assert_eq!(p.len(), 5);
    // (Gold, Pine, Registration) on Cyan, Magenta, Yellow, Black and Pine.
    assert_eq!(
        p.iter().map(square_inks).collect::<Vec<_>>(),
        [[0.0, 0.0, 100.0], [10.0, 0.0, 100.0], [40.0, 0.0, 100.0], [5.0, 0.0, 100.0], [0.0, 100.0, 100.0]]
    );
}

#[test]
fn converting_every_spot_ink_overrides_and_keeps_each_inks_own_choice() {
    let d = gold_and_pine();
    let inks = json!([{"name": "Gold", "convertToProcess": false, "angle": 30}, {"name": "Pine", "convertToProcess": true}]);
    let pv = preview(&d, &settings(json!({"output": {"mode": "separations", "spotsToProcess": true, "inks": inks}}))).unwrap();
    assert_eq!(pv.inks.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["Cyan", "Magenta", "Yellow", "Black"]);
    let spots: Vec<(&str, bool, f64)> = pv.document_inks[4..].iter().map(|i| (i.name.as_str(), i.convert_to_process, i.angle)).collect();
    assert_eq!(spots, [("Gold", true, 30.0), ("Pine", true, 45.0)]);
    // The options of the converted inks still name inks of the document.
    assert!(pv.setting_notes.iter().all(|n| !n.contains("no ink named")), "{:?}", pv.setting_notes);
    // Without the option, each ink's own choice applies again.
    let pv = preview(&d, &settings(json!({"output": {"mode": "separations", "inks": inks}}))).unwrap();
    assert_eq!(pv.inks.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["Cyan", "Magenta", "Yellow", "Black", "Gold"]);
    // A process ink doesn't convert: it keeps its plate, and a note says so.
    let pv = preview(&d, &settings(json!({"output": {"mode": "separations", "inks": [{"name": "Cyan", "convertToProcess": true}]}}))).unwrap();
    assert_eq!(pv.inks.len(), 6);
    assert!(pv.document_inks.iter().all(|i| !i.convert_to_process));
    assert_eq!(pv.setting_notes, ["`Cyan` print as process inks already: only spot inks convert to process"]);
}

#[test]
fn an_ink_option_without_convert_to_process_keeps_its_spot_plate() {
    let set = settings(json!({"output": {"inks": [{"name": "Gold", "angle": 30}]}}));
    assert!(!set.output.inks[0].convert_to_process);
    let back = serde_json::to_value(&set.output.inks[0]).unwrap();
    assert_eq!(back, json!({"name": "Gold", "print": true, "angle": 30.0}), "off is not written");
    let on = InkSettings { convert_to_process: true, ..set.output.inks[0].clone() };
    assert_eq!(serde_json::to_value(&on).unwrap()["convertToProcess"], json!(true));
}

/// A 200 × 100 pt CMYK document filled with cyan, with spot swatch `Ink` (100% K) and the objects
/// `art` over the cyan.
fn over_cyan(art: Vec<Node>) -> Document {
    let mut d = doc(200.0, 100.0, &[(Rect::new(0.0, 0.0, 200.0, 100.0), Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)))]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), global: true, spot: true });
    let layer = d.default_layer().unwrap();
    for mut n in art {
        n.id = d.alloc_id();
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    d
}

/// A square of `fill` from `x` to `x + 20`, blending with `mode`.
fn blending_square(id: u64, x: f64, fill: Paint, mode: BlendMode) -> Node {
    let square = shapes::rectangle(Rect::new(x, 15.0, x + 20.0, 35.0));
    let mut n = Node::path(vectorcraft_doc::NodeId(id), square, Appearance::basic(fill, Paint::None, 0.0));
    n.blend = mode;
    n
}

/// Whether the plate of `ink` has ink at `x`, 25 pt down, where it has either all of it or none.
fn has_ink(d: &Document, ink: &str, x: u32) -> bool {
    let set = settings(json!({"output": {"mode": "separations"}}));
    let plate = crate::print::plate_document(d, &set, ink);
    let gray = render_region(&plate, Rect::new(0.0, 0.0, 200.0, 100.0), 1.0).over_white(x, 25)[0];
    assert!(!(10..=245).contains(&gray), "{ink} at {x}: {gray}");
    gray < 10
}

/// #15089: the art has none of the spot ink, and white over white in these modes is solid ink.
#[test]
fn an_unused_spot_plate_is_empty_under_difference_and_exclusion() {
    let yellow = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
    let object = blending_square(900, 10.0, yellow.clone(), BlendMode::Difference);
    let mut fill = blending_square(901, 40.0, yellow.clone(), BlendMode::Normal);
    fill.appearance.fill_mut().unwrap().blend = BlendMode::Exclusion;
    let member = blending_square(903, 70.0, yellow.clone(), BlendMode::Normal);
    let mut group = Node::group(vectorcraft_doc::NodeId(902), vec![Arc::new(member)]);
    group.blend = BlendMode::Exclusion;
    let instance = NodeKind::SymbolInstance { symbol: "Square".into(), xf: craft_geom::Affine::IDENTITY };
    let mut d = over_cyan(vec![object, fill, group, Node::new(vectorcraft_doc::NodeId(904), instance)]);
    let art = Arc::new(blending_square(905, 100.0, yellow, BlendMode::Difference));
    d.symbols.push(vectorcraft_doc::Symbol { name: "Square".into(), art: art.clone(), dynamic: false });
    d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![art]));
    for (x, what) in [(20, "an object"), (50, "a fill"), (80, "a group"), (110, "a symbol")] {
        assert!(!has_ink(&d, "Ink", x), "{what}");
    }
    let set = settings(json!({"output": {"mode": "separations"}}));
    let modes = |ink: &str| {
        let plate = crate::print::plate_document(&d, &set, ink);
        let symbol = plate.symbols.iter().find(|s| s.name == "Square").unwrap();
        (symbol.art.blend, plate.patterns.iter().find(|p| p.name == "Tile").unwrap().art[0].blend)
    };
    assert_eq!(modes("Ink"), (BlendMode::Normal, BlendMode::Normal));
    assert_eq!(modes("Cyan"), (BlendMode::Difference, BlendMode::Difference), "a process plate keeps the modes");
}

/// Each member of a knockout group is composited with what is below the group, so an overprinting yellow
/// hides the black member below it on the black plate too, and the plate shows what is below the group
/// there (#16502).
#[test]
fn an_overprinting_object_hides_the_members_below_it_in_a_knockout_group_on_every_plate() {
    use vectorcraft_doc::{Knockout, NodeId, Symbol};
    let k = |v: f32| Paint::solid(Color::cmyk(0.0, 0.0, 0.0, v));
    let rect = |id: u64, w: f64, fill: Paint| {
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, w, 100.0)), Appearance::basic(fill, Paint::None, 0.0))
    };
    let yellow = |id: u64, w: f64| {
        let mut n = rect(id, w, Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)));
        n.appearance.fill_mut().unwrap().overprint = true;
        n
    };
    // The percent of black over the black member and beside it, on a PDF and on a PostScript plate.
    let black = |d: &Document| {
        [false, true].map(|postscript| {
            let opts = PrintOptions { settings: settings(json!({"output": {"mode": "separations"}})), postscript, ..Default::default() };
            let plan = plan(d, &opts).unwrap();
            let sheet = plan.sheets.iter().find(|s| s.ink.as_ref().is_some_and(|i| i.name == "Black")).unwrap();
            let page = render_region(&plan.plates[sheet.plate.unwrap()], Rect::new(0.0, 0.0, 200.0, 100.0), 1.0);
            [50, 150].map(|x| (f64::from(255 - page.over_white(x, 50)[0]) / 2.55).round())
        })
    };
    let page = |above: Node, change: &dyn Fn(&mut Node)| {
        let mut group = Node::group(NodeId(902), vec![Arc::new(rect(900, 100.0, k(0.8))), Arc::new(above)]);
        group.knockout = Knockout::On;
        change(&mut group);
        let mut d = doc(200.0, 100.0, &[(Rect::new(0.0, 0.0, 200.0, 100.0), k(0.5))]);
        d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        d.symbols.push(Symbol { name: "Yellow".into(), art: Arc::new(yellow(910, 200.0)), dynamic: false });
        let layer = d.default_layer().unwrap();
        d.insert(Some(layer), usize::MAX, group).unwrap();
        d
    };
    let multiplied = |mut n: Node| {
        n.blend = BlendMode::Multiply;
        n
    };
    let instance = || Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: "Yellow".into(), xf: Default::default() });
    let cases = [
        ("in Normal", page(yellow(901, 200.0), &|_| {}), [50.0, 50.0]),
        ("the group in Multiply", page(yellow(901, 200.0), &|g| g.blend = BlendMode::Multiply), [50.0, 50.0]),
        ("the yellow in Multiply", page(multiplied(yellow(901, 200.0)), &|_| {}), [50.0, 50.0]),
        ("the yellow at 30%", page(Node { opacity: 0.3, ..yellow(901, 200.0) }, &|_| {}), [50.0, 50.0]),
        ("a symbol", page(instance(), &|_| {}), [50.0, 50.0]),
        ("a group", page(multiplied(Node::group(NodeId(903), vec![Arc::new(yellow(901, 200.0))])), &|_| {}), [50.0, 50.0]),
        ("beside the yellow", page(yellow(901, 40.0), &|_| {}), [80.0, 50.0]),
        ("without the knockout", page(yellow(901, 200.0), &|g| g.knockout = Knockout::Off), [80.0, 50.0]),
    ];
    for (what, d, expected) in cases {
        assert_eq!(black(&d), [expected; 2], "{what}");
    }
    // The tiles of an overprinting pattern without ink are cut out on a PostScript plate only.
    let mut tiled = rect(901, 200.0, Paint::Pattern { pattern: "Tile".into(), xf: Default::default() });
    tiled.appearance.fill_mut().unwrap().overprint = true;
    let mut d = page(tiled, &|_| {});
    let tile = rect(911, 20.0, Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)));
    d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(tile)]));
    let shapes_on = |d: &Document, ink: &str, postscript: bool| {
        let opts = PrintOptions { settings: settings(json!({"output": {"mode": "separations"}})), postscript, ..Default::default() };
        let plan = plan(d, &opts).unwrap();
        let sheet = plan.sheets.iter().find(|s| s.ink.as_ref().is_some_and(|i| i.name == ink)).unwrap();
        let mut found = 0;
        for layer in &plan.plates[sheet.plate.unwrap()].layers {
            layer.walk(&mut |n| found += usize::from(vectorcraft_doc::overprint::only_knocks_out(n)));
        }
        found
    };
    assert_eq!([shapes_on(&d, "Black", true), shapes_on(&d, "Yellow", true), shapes_on(&d, "Black", false)], [1, 0, 0]);
    // The symbol drawn inside the isolated subgroup keeps its paint only on the PDF plate.
    let mut isolated = Node::group(NodeId(903), vec![Arc::new(instance())]);
    isolated.isolate = true;
    let mut element = Node::group(NodeId(904), vec![Arc::new(isolated)]);
    element.knockout = Knockout::Off;
    let d = page(element, &|_| {});
    assert_eq!([false, true].map(|postscript| shapes_on(&d, "Black", postscript)), [0, 1]);
    // On a page that is a knockout group, only the paper is below: an element there hides the page's black too.
    let on_page = |blend: BlendMode| {
        let mut d = page(yellow(901, 200.0), &|g| (g.knockout, g.blend) = (Knockout::Neutral, blend));
        d.page_knockout = true;
        black(&d)
    };
    assert_eq!(on_page(BlendMode::Normal), [[0.0, 0.0]; 2], "the members are elements of the page");
    assert_eq!(on_page(BlendMode::Multiply), [[0.0, 0.0]; 2], "the group is one element, and its members knock out in it");
    let mut d = page(yellow(901, 200.0), &|g| g.knockout = Knockout::Off);
    d.page_knockout = true;
    let layer = d.default_layer().unwrap();
    d.node_mut(layer).unwrap().blend = BlendMode::Multiply;
    assert_eq!(black(&d), [[80.0, 0.0]; 2], "a layer is one element, and the group in it keeps its black member");
}

/// On a page that is a knockout group, a layer is one element that hides what is below it. A layer that does not print
/// does so too in a job that prints it.
#[test]
fn a_layer_that_a_job_prints_against_its_setting_hides_the_page_members_below_it() {
    use vectorcraft_doc::{Knockout, NodeId};
    let mut d = doc(200.0, 100.0, &[(Rect::new(0.0, 0.0, 200.0, 100.0), Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.5)))]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    d.page_knockout = true;
    let fill = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
    let left = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    let mut yellow = Node::path(NodeId(901), left, Appearance::basic(fill, Paint::None, 0.0));
    yellow.appearance.fill_mut().unwrap().overprint = true;
    let mut layer = Node::layer(NodeId(902), "Notes", vectorcraft_doc::LayerColor::Preset(1));
    (layer.knockout, layer.blend) = (Knockout::Off, BlendMode::Multiply);
    layer.children_mut().unwrap().push(Arc::new(yellow));
    if let NodeKind::Layer { printable, .. } = &mut layer.kind {
        *printable = false;
    }
    d.layers.push(Arc::new(layer));
    for (layers, over) in [("visiblePrintable", 50.0), ("visible", 0.0), ("all", 0.0)] {
        for postscript in [false, true] {
            let set = settings(json!({"output": {"mode": "separations"}, "printLayers": layers}));
            let plan = plan(&d, &PrintOptions { settings: set, postscript, ..Default::default() }).unwrap();
            let sheet = plan.sheets.iter().find(|s| s.ink.as_ref().is_some_and(|i| i.name == "Black")).unwrap();
            let page = render_region(&plan.plates[sheet.plate.unwrap()], Rect::new(0.0, 0.0, 200.0, 100.0), 1.0);
            let black = [50, 150].map(|x| (f64::from(255 - page.over_white(x, 50)[0]) / 2.55).round());
            assert_eq!(black, [over, 50.0], "{layers}, PostScript {postscript}");
        }
    }
}

/// A clip group's members get knockout shapes for lost paint, while its clipping path is kept as a path.
#[test]
fn an_overprinting_clipping_path_gets_no_knockout_shape() {
    use vectorcraft_doc::{Knockout, NodeId};
    let yellow = |id| {
        let fill = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
        let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(fill, Paint::None, 0.0));
        n.appearance.fill_mut().unwrap().overprint = true;
        Arc::new(n)
    };
    let mut d = doc(100.0, 100.0, &[]);
    let mut group = Node::group(NodeId(900), vec![yellow(901), yellow(902)]);
    group.set_clips(true);
    group.knockout = Knockout::On;
    d.insert(d.default_layer(), 0, group).unwrap();
    let set = settings(json!({"output": {"mode": "separations"}}));
    let plate = crate::print::separate_prepared_art(&d, &set, "Black");
    let group = plate.node(NodeId(900)).unwrap();
    let clip = group.clipping_path().unwrap();
    assert!(matches!(clip.kind, NodeKind::Path { .. }));
    assert!(clip.appearance.fill().is_none_or(|fill| fill.paint.is_none()));
    let member = &group.children().unwrap()[1];
    assert!(vectorcraft_doc::overprint::only_knocks_out(&member.children().unwrap()[0]));
}

/// The last inline graphic drawn can lose paint on the plate.
#[test]
fn a_plate_stops_looking_for_lost_paint_in_deep_inline_symbols() {
    use vectorcraft_doc::{CharStyle, InlineArt, Knockout, MAX_INLINE_DEPTH, NodeId, Symbol, TextObject};

    let inline = |id, symbol| {
        let mut text = TextObject::point(craft_geom::Point::ZERO, "\u{FFFC}", CharStyle::default());
        text.runs[0].inline = Some(InlineArt::new(symbol));
        Node::new(NodeId(id), NodeKind::Text(Box::new(text)))
    };
    let mut d = doc(100.0, 100.0, &[]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let instance = Node::new(NodeId(902), NodeKind::SymbolInstance { symbol: "S0".into(), xf: Default::default() });
    let mut group = Node::group(NodeId(900), vec![Arc::new(inline(901, "S0".to_owned())), Arc::new(instance)]);
    group.knockout = Knockout::On;
    d.insert(d.default_layer(), 0, group).unwrap();
    for i in 0..MAX_INLINE_DEPTH {
        let art = inline(1000 + u64::from(i), format!("S{}", i + 1));
        d.symbols.push(Symbol { name: format!("S{i}"), art: Arc::new(art), dynamic: false });
    }
    let mut art = blending_square(1010, 0.0, Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)), BlendMode::Normal);
    art.appearance.fill_mut().unwrap().overprint = true;
    d.symbols.push(Symbol { name: format!("S{MAX_INLINE_DEPTH}"), art: Arc::new(art), dynamic: false });
    // Both elements reach S0 at the same definition depth. Only the instance has room for all its inline graphics.
    assert_eq!(knockout_shapes_on_black(&d), [false, true]);
}

/// The plate stops looking for lost paint past its definition depth limit.
#[test]
fn a_plate_stops_looking_for_lost_paint_in_deep_symbol_instances() {
    use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
    use vectorcraft_doc::{Knockout, NodeId, Symbol};

    let instance = |id, symbol| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol, xf: Default::default() });
    let mut d = doc(100.0, 100.0, &[]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let mut group = Node::group(NodeId(900), vec![Arc::new(instance(901, "S0".into())), Arc::new(instance(902, "Shared".into()))]);
    group.knockout = Knockout::On;
    d.insert(d.default_layer(), 0, group).unwrap();
    for i in 0_u64..200 {
        let art = if i == 199 {
            let mut art = blending_square(1000 + i, 0.0, Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)), BlendMode::Normal);
            art.appearance.fill_mut().unwrap().overprint = true;
            art
        } else if i as usize == MAX_DRAWN_DEPTH - 2 {
            let deep = Arc::new(instance(6000, format!("S{}", i + 1)));
            let shared = Arc::new(instance(6001, "Shared".into()));
            Node::group(NodeId(1000 + i), vec![deep, shared])
        } else {
            instance(1000 + i, format!("S{}", i + 1))
        };
        d.symbols.push(Symbol { name: format!("S{i}"), art: Arc::new(art), dynamic: false });
    }
    // The first element reaches Shared too deep to see the yellow. The second can still see it.
    d.symbols.push(Symbol { name: "Shared".into(), art: Arc::new(instance(6002, "S199".into())), dynamic: false });
    assert_eq!(knockout_shapes_on_black(&d), [false, true]);
}

/// Whether each member of the test's two-element group gets a shape on the black plate.
fn knockout_shapes_on_black(d: &Document) -> [bool; 2] {
    let set = settings(json!({"output":{"mode":"separations"}}));
    let black = crate::print::separate_prepared_art(d, &set, "Black");
    let members = black.node(vectorcraft_doc::NodeId(900)).unwrap().children().unwrap();
    [0_usize, 1].map(|i| members[i].children().is_some_and(|children| vectorcraft_doc::overprint::only_knocks_out(&children[0])))
}

/// A hidden symbol root contributes to the plate's knockout shape. A hidden child does not.
#[test]
fn a_plate_counts_paint_lost_from_a_hidden_symbol_root() {
    use vectorcraft_doc::{Knockout, NodeId, Symbol};

    let mut d = doc(100.0, 100.0, &[]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let instance = Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Default::default() });
    let mut group = Node::group(NodeId(900), vec![Arc::new(instance)]);
    group.knockout = Knockout::On;
    d.insert(d.default_layer(), 0, group).unwrap();
    let mut art = Node::path(
        NodeId(910),
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
        Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)), Paint::None, 0.0),
    );
    art.visible = false;
    art.appearance.fill_mut().unwrap().overprint = true;
    let art = Arc::new(art);
    let set = settings(json!({"output":{"mode":"separations"}}));
    let mut shapes = |root: Arc<Node>| {
        d.symbols.clear();
        d.symbols.push(Symbol { name: "Art".into(), art: root, dynamic: false });
        let black = crate::print::separate_prepared_art(&d, &set, "Black");
        let mut count = 0;
        black.layers[0].walk(&mut |n| count += usize::from(vectorcraft_doc::overprint::only_knocks_out(n)));
        count
    };
    let hidden_child = Arc::new(Node { visible: false, ..Node::group(NodeId(911), vec![art.clone()]) });
    assert_eq!([shapes(art), shapes(hidden_child)], [1, 0]);
}

/// A symbol gets a knockout shape for the paint its art loses only when that art draws it: the tiles of a hidden row, also
/// one that an instance gives another pattern, draw nothing.
#[test]
fn a_plate_leaves_out_paint_lost_in_the_tiles_of_a_hidden_row() {
    use vectorcraft_doc::symbol_overrides::SymbolOverride;
    use vectorcraft_doc::{AppearanceItem, FillLayer, Knockout, NodeId, Symbol};

    let square = |id: u64, fill: FillLayer| {
        let look = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Appearance::default() };
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), look)
    };
    let process = |yellow: f32, black: f32| FillLayer::new(Paint::solid(Color::cmyk(0.0, 0.0, yellow, black)));
    let tiles = |name: &str| Paint::Pattern { pattern: name.into(), xf: Default::default() };
    let shapes = |shown: bool, row: &str, given: Option<&str>| {
        let mut d = doc(100.0, 100.0, &[]);
        d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        let lost = FillLayer { overprint: true, ..process(1.0, 0.0) };
        d.patterns.push(vectorcraft_doc::PatternDef::new("Yellow", vec![Arc::new(square(920, lost))]));
        d.patterns.push(vectorcraft_doc::PatternDef::new("Black", vec![Arc::new(square(921, process(0.0, 1.0)))]));
        let mut art = square(910, FillLayer { opacity: 0.5, ..process(0.0, 1.0) });
        art.appearance.items.push(AppearanceItem::Fill(FillLayer { visible: shown, ..FillLayer::new(tiles(row)) }));
        d.symbols.push(Symbol { name: "Art".into(), art: Arc::new(art), dynamic: true });
        let mut instance = Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Default::default() });
        if let Some(name) = given {
            instance.extras_mut().symbol_overrides.push(SymbolOverride { fill: Some(tiles(name)), ..Default::default() });
        }
        let mut group = Node::group(NodeId(900), vec![Arc::new(instance)]);
        group.knockout = Knockout::On;
        d.insert(d.default_layer(), 0, group).unwrap();
        let black = crate::print::separate_prepared_art(&d, &settings(json!({"output":{"mode":"separations"}})), "Black");
        let mut count = 0;
        black.layers[0].walk(&mut |n| count += usize::from(vectorcraft_doc::overprint::only_knocks_out(n)));
        count
    };
    assert_eq!([true, false].map(|shown| shapes(shown, "Yellow", None)), [1, 0]);
    assert_eq!([true, false].map(|shown| shapes(shown, "Black", Some("Yellow"))), [1, 0]);
}

/// On a spot plate Difference is Normal: art without the ink knocks out the ink below it, unless it
/// overprints. Multiply leaves the ink.
#[test]
fn art_in_difference_knocks_out_or_overprints_the_spot_ink_below_it() {
    let yellow = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
    let spot = Paint::Solid { color: Color::cmyk(0.0, 0.0, 0.0, 1.0), swatch: Some("Ink".into()), tint: 1.0 };
    let bar =
        Node::path(vectorcraft_doc::NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 50.0)), Appearance::basic(spot, Paint::None, 0.0));
    let knocks_out = blending_square(901, 10.0, yellow.clone(), BlendMode::Difference);
    let mut overprints = blending_square(902, 40.0, yellow.clone(), BlendMode::Normal);
    let fill = overprints.appearance.fill_mut().unwrap();
    fill.blend = BlendMode::Difference;
    fill.overprint = true;
    let multiplies = blending_square(903, 70.0, yellow, BlendMode::Multiply);
    let d = over_cyan(vec![bar, knocks_out, overprints, multiplies]);
    assert_eq!([20, 50, 80].map(|x| has_ink(&d, "Ink", x)), [false, true, true]);
}

/// A composite job writes DeviceCMYK colors with an output intent only for paint that overprints. An
/// overprinting fill in Multiply does not, so the job is the same as without its overprint. Flattening
/// asks for the process numbers before anything is drawn, and gets the answer of the job.
#[test]
fn a_composite_job_whose_only_overprint_blends_keeps_the_document_profile() {
    let set = json!({"advanced": {"overprints": "preserve"}});
    let printed = |object: BlendMode, blend: BlendMode, overprint: bool| {
        let mut n = blending_square(901, 10.0, Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)), object);
        let fill = n.appearance.fill_mut().unwrap();
        (fill.blend, fill.overprint) = (blend, overprint);
        let d = over_cyan(vec![n]);
        (job(&d, set.clone()).bytes, prints_process_numbers(&d, &settings(set.clone()), Some(DocumentColors::Profile)))
    };
    let has_intent = |pdf: &[u8]| String::from_utf8_lossy(pdf).contains("/OutputIntent");
    for object in [BlendMode::Normal, BlendMode::Multiply] {
        let (pdf, numbers) = printed(object, BlendMode::Normal, true);
        assert_eq!((has_intent(&pdf), numbers), (true, true), "a Normal fill overprints in an object in {object:?}");
    }
    let (multiplied, numbers) = printed(BlendMode::Normal, BlendMode::Multiply, true);
    assert_eq!((has_intent(&multiplied), numbers), (false, false), "a Multiply fill does not");
    assert!(multiplied == printed(BlendMode::Normal, BlendMode::Multiply, false).0, "the overprint changes nothing");
}

/// The copies of symbols and patterns that isolating objects draw blend as Normal on a spot plate
/// too, so an overprinting pattern in Difference leaves the spot ink below it in its group.
#[test]
fn isolating_objects_draw_symbols_and_patterns_in_difference_as_normal_on_a_spot_plate() {
    let spot = Paint::Solid { color: Color::cmyk(0.0, 0.0, 0.0, 1.0), swatch: Some("Ink".into()), tint: 1.0 };
    let bar =
        Node::path(vectorcraft_doc::NodeId(903), shapes::rectangle(Rect::new(0.0, 20.0, 20.0, 80.0)), Appearance::basic(spot, Paint::None, 0.0));
    let mut tiled = tiled_square(0.0);
    tiled.appearance.fill_mut().unwrap().blend = BlendMode::Difference;
    let mut group = Node::group(vectorcraft_doc::NodeId(902), vec![Arc::new(bar), Arc::new(tiled)]);
    group.isolate = true;
    let mut instance = Node::new(vectorcraft_doc::NodeId(904), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Default::default() });
    instance.isolate = true;
    let mut d = over_cyan(vec![group, instance]);
    let mut yellow = overprinting_yellow(0.0);
    yellow.appearance.fill_mut().unwrap().blend = BlendMode::Exclusion;
    d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(yellow)]));
    let square = blending_square(905, 100.0, Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)), BlendMode::Difference);
    d.symbols.push(vectorcraft_doc::Symbol { name: "Square".into(), art: Arc::new(square), dynamic: false });
    assert!(has_ink(&d, "Ink", 10), "the pattern overprints the ink of its group");
    let plate = plate_document(&d, &settings(json!({"output": {"mode": "separations"}})), "Ink");
    let modes: Vec<_> = plate.symbols.iter().map(|s| s.art.blend).collect();
    assert_eq!(modes, [BlendMode::Normal; 2], "the symbol and its copy");
}

#[test]
fn overprint_black_keeps_the_inks_under_solid_black_on_separations() {
    let k = |v: f32| Paint::solid(Color::cmyk(0.0, 0.0, 0.0, v));
    let spot = Paint::Solid { color: Color::cmyk(0.0, 0.0, 0.0, 1.0), swatch: Some("Ink".into()), tint: 1.0 };
    let stops = vec![GradientStop::new(0.0, Color::cmyk(0.0, 0.0, 0.0, 1.0)), GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 0.0))];
    let fade = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let square = |x: f64, fill: Paint, stroke: Paint| {
        Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(x, 15.0, x + 20.0, 35.0)), Appearance::basic(fill, stroke, 4.0))
    };
    // (left edge, fill, whether the cyan below prints under it with the option on).
    let cases = [
        (10.0, k(1.0), true),
        (40.0, Paint::solid(Color::gray(1.0)), true),
        (70.0, Paint::solid(Color::cmyk(0.6, 0.4, 0.4, 1.0)), false),
        (100.0, k(0.99), false),
        (130.0, spot, false),
        (160.0, fade, false),
    ];
    let mut art: Vec<Node> = cases.iter().map(|(x, p, _)| square(*x, p.clone(), Paint::None)).collect();
    // A black stroke with no fill: its left side runs down x = 184.
    art.push(square(184.0, Paint::None, k(1.0)));
    let d = over_cyan(art);
    let plates = |v: serde_json::Value| -> Vec<vectorcraft_testkit::raster::Image> {
        let opts = PrintOptions { settings: settings(v), ..Default::default() };
        plan(&d, &opts).unwrap().plates.iter().map(|p| render_region(p, Rect::new(0.0, 0.0, 200.0, 100.0), 1.0)).collect()
    };
    // Full ink at x on the plate (a rich black's 60% cyan is not).
    let inked = |img: &vectorcraft_testkit::raster::Image, x: f64| img.over_white(x as u32, 25)[0] < 40;
    let off = plates(json!({"output": {"mode": "separations"}}));
    let on = plates(json!({"output": {"mode": "separations", "overprintBlack": true}}));
    for (x, _, overprints) in &cases {
        assert!(!inked(&off[0], x + 10.0), "off: the art at {x} knocks the cyan out");
        assert_eq!(inked(&on[0], x + 10.0), *overprints, "on: the cyan under the art at {x}");
    }
    assert!(!inked(&off[0], 184.0) && inked(&on[0], 184.0), "a black stroke overprints too");
    assert!(inked(&on[0], 194.0), "inside the unfilled square: cyan");
    assert!(inked(&on[3], 20.0) && inked(&off[3], 20.0), "the black prints on the Black plate either way");
    assert!(!inked(&on[3], 2.0), "no black is added where there is none");
    // The K and gray squares put no cyan down, so the cyan plate draws them as nothing: a writer
    // without blending modes (PostScript) keeps the cyan under them too.
    let opts = PrintOptions {
        settings: settings(json!({"output": {"mode": "separations", "overprintBlack": true}})),
        postscript: true,
        ..Default::default()
    };
    let p = plan(&d, &opts).unwrap();
    let fills = |doc: &Document| {
        let mut count = 0;
        doc.walk(|n| count += usize::from(n.appearance.fill().is_some_and(|f| !f.paint.is_none())));
        count
    };
    assert_eq!((fills(&d), fills(&p.plates[0]), fills(&p.plates[3])), (7, 5, 7), "the cyan plate, the Black plate");
    // The document keeps its own settings; composite output ignores the option.
    assert!(!d.layers.iter().any(|l| l.has_overprint()));
    let marked = |v| printed_document(&d, &settings(v)).layers.iter().any(|l| l.has_overprint());
    assert!(marked(json!({"output": {"mode": "separations", "overprintBlack": true}})));
    assert!(!marked(json!({"output": {"overprintBlack": true}})), "composite");
    assert!(!marked(json!({"output": {"mode": "separations"}})), "off by default");
}

#[test]
fn overprint_black_keeps_the_cyan_under_near_and_freeform_blacks_on_postscript_plates() {
    // 0.4% cyan beside 100% K counts as black, as do a freeform gradient of black points and a
    // linear gradient of black stops, and the cyan plate draws them all as nothing.
    let near = Paint::solid(Color::cmyk(0.004, 0.0, 0.0, 1.0));
    let k = Color::cmyk(0.0, 0.0, 0.0, 1.0);
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Freeform, vec![GradientStop::new(0.0, k), GradientStop::new(1.0, k)]));
    let points = vec![FreeformPoint::new(kurbo::Point::new(45.0, 20.0), k), FreeformPoint::new(kurbo::Point::new(55.0, 30.0), Color::gray(1.0))];
    g.freeform = Some(Freeform { points, ..Default::default() });
    // A linear gradient draws its black stops, not the cyan point it still holds.
    let mut linear = g.clone();
    linear.gradient.kind = GradientKind::Linear;
    if let Some(f) = &mut linear.freeform {
        f.points[1].color = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    }
    let square = |x: f64, fill: Paint| {
        Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(x, 15.0, x + 20.0, 35.0)), Appearance::basic(fill, Paint::None, 0.0))
    };
    let d = over_cyan(vec![square(10.0, near), square(40.0, Paint::Gradient(Box::new(g))), square(70.0, Paint::Gradient(Box::new(linear)))]);
    let opts = PrintOptions {
        settings: settings(json!({"output": {"mode": "separations", "overprintBlack": true}})),
        postscript: true,
        ..Default::default()
    };
    let p = plan(&d, &opts).unwrap();
    let fills = |doc: &Document| {
        let mut count = 0;
        doc.walk(|n| count += usize::from(n.appearance.fill().is_some_and(|f| !f.paint.is_none())));
        count
    };
    assert_eq!((fills(&p.plates[0]), fills(&p.plates[3])), (1, 4), "the cyan plate, the Black plate");
}

/// In-RIP Separations plan one sheet an artboard, in the CMYK amounts the plates of Separations hold and
/// the spot inks that print as spot inks.
#[test]
fn in_rip_separations_plan_one_page_in_the_inks_of_the_plates() {
    let at = |x: f64| Rect::new(x, 10.0, x + 20.0, 30.0);
    let spot = |name: &str| Paint::Solid { color: Color::cmyk(0.0, 0.1, 0.4, 0.0), swatch: Some(name.into()), tint: 0.5 };
    let mut d = doc(
        200.0,
        100.0,
        &[
            (at(10.0), rgb(1.0, 0.0, 0.0)),
            (at(40.0), Paint::solid(Color::Gray { k: 0.25 })),
            (at(70.0), spot("Ink A")),
            (at(100.0), spot("Ink B")),
            (at(130.0), Paint::solid(Color::cmyk(0.004, 0.0, 0.0, 1.0))),
        ],
    );
    for name in ["Ink A", "Ink B"] {
        d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.0)), global: true, spot: true });
    }
    let mut look = Appearance::basic(Paint::None, rgb(0.0, 0.5, 1.0), 2.0);
    look.stroke_mut().unwrap().brush = Some("Nib".into());
    let brushed = d.alloc_id();
    d.insert(d.default_layer(), 0, Node::path(brushed, shapes::line((160.0, 50.0).into(), (190.0, 50.0).into()), look)).unwrap();
    let planned = |mode: &str| {
        let inks = json!([{"name": "Ink B", "convertToProcess": true}, {"name": "Magenta", "print": false}]);
        let opts = PrintOptions { settings: settings(json!({"output": {"mode": mode, "inks": inks}})), postscript: true, ..Default::default() };
        plan(&d, &opts).unwrap()
    };
    let fill = |doc: &Document, x: f64| {
        let mut found = None;
        doc.walk(|n| {
            if n.path_data().and_then(|p| p.bounds()).is_some_and(|b| b.x0 == x) {
                found = n.appearance.fill().map(|f| f.paint.clone());
            }
        });
        found.unwrap()
    };
    let p = planned("inRipSeparations");
    assert_eq!((p.sheets.len(), p.plates.len(), p.sheets[0].plate, p.order.clone()), (1, 0, None, vec![0]));
    let inks: Vec<(&str, bool)> = p.device_inks.iter().map(|i| (i.name.as_str(), i.print)).collect();
    assert_eq!(inks, [("Cyan", true), ("Magenta", false), ("Yellow", true), ("Black", true), ("Ink A", true)]);
    // A spot ink keeps its link; the ink set to convert is process art.
    assert_eq!(fill(&p.doc, 70.0), spot("Ink A"));
    assert!(p.doc.swatch("Ink A").unwrap().spot && !p.doc.swatch("Ink B").unwrap().spot);
    // A brushed stroke keeps its own paint for the writer to make the brush art from.
    let stroke = p.doc.node(brushed).unwrap().appearance.stroke().unwrap();
    assert!(matches!(stroke.paint, Paint::Solid { color: Color::Cmyk { .. }, .. }), "{:?}", stroke.paint);
    assert_eq!(stroke.plate_source.as_deref(), Some(&rgb(0.0, 0.5, 1.0)));
    // The process colors hold what the plates of Separations do.
    let plates = planned("separations");
    assert!(plates.device_inks.is_empty());
    let amount = |plate: &Document, x: f64| match fill(plate, x) {
        Paint::Solid { color: Color::Gray { k }, .. } => k,
        other => panic!("a plate is gray: {other:?}"),
    };
    let ink = |name: &str| {
        let i = plates.sheets.iter().find(|s| s.ink.as_ref().is_some_and(|i| i.name == name)).and_then(|s| s.plate).unwrap();
        &plates.plates[i]
    };
    for x in [10.0, 40.0, 100.0] {
        let Paint::Solid { color: Color::Cmyk { c, y, k, .. }, swatch: None, .. } = fill(&p.doc, x) else { panic!("x={x}: {:?}", fill(&p.doc, x)) };
        assert_eq!((c, y, k), (amount(ink("Cyan"), x), amount(ink("Yellow"), x), amount(ink("Black"), x)), "x={x}");
    }
    assert_eq!(fill(&p.doc, 40.0), Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.25)));
    // A black's trace of another ink is left out.
    assert_eq!(fill(&p.doc, 130.0), Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)));
}

#[test]
fn in_rip_separations_keep_the_colors_of_a_symbol_that_an_opacity_mask_uses() {
    let square = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
    let mut d = doc(200.0, 100.0, &[]);
    let art = Node::path(d.alloc_id(), square.clone(), Appearance::basic(rgb(0.0, 1.0, 0.0), Paint::None, 0.0));
    d.symbols.push(vectorcraft_doc::Symbol { name: "Mark".into(), art: Arc::new(art), dynamic: false });
    let instance = |id| Node::new(id, NodeKind::SymbolInstance { symbol: "Mark".into(), xf: craft_geom::Affine::IDENTITY });
    let (mask, drawn) = (instance(d.alloc_id()), instance(d.alloc_id()));
    let masked = Node::path(d.alloc_id(), square, Appearance::basic(rgb(1.0, 0.0, 0.0), Paint::None, 0.0))
        .with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true))));
    let masked_id = masked.id;
    d.insert(d.default_layer(), 0, masked).unwrap();
    d.insert(d.default_layer(), 1, drawn).unwrap();
    let opts = PrintOptions { settings: settings(json!({"output": {"mode": "inRipSeparations"}})), ..Default::default() };
    let p = plan(&d, &opts).unwrap();
    let paint = |name: &str| p.doc.symbols.iter().find(|s| s.name == name).unwrap().art.appearance.fill_paint();
    let mask = &p.doc.node(masked_id).unwrap().extras().mask.as_deref().unwrap().art;
    let NodeKind::SymbolInstance { symbol, .. } = &mask.kind else { panic!("the mask is a symbol instance") };
    assert_eq!(paint(symbol), rgb(0.0, 1.0, 0.0), "the mask's own copy");
    assert!(matches!(paint("Mark"), Paint::Solid { color: Color::Cmyk { .. }, .. }), "drawn art is in CMYK");
}

#[test]
fn an_in_rip_pdf_page_converts_brush_art_with_the_other_art() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization};

    let green = Paint::solid(Color::cmyk(0.6, 0.0, 0.8, 0.1));
    let mut d = doc(200.0, 100.0, &[(Rect::new(10.0, 10.0, 190.0, 30.0), green.clone())]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let tip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 8.0)), Appearance::basic(green.clone(), Paint::None, 0.0));
    let ribbon = BrushKind::Art(ArtBrush { art: tip, colorization: Colorization::None, ..Default::default() });
    let brushes = [Brush { name: "Ribbon".into(), kind: ribbon }, vectorcraft_brush::find(&d, "3 pt. Round").unwrap()];
    vectorcraft_brush::store(&mut d, &brushes);
    for (brush, y) in brushes.iter().zip([50.0, 80.0]) {
        let mut look = Appearance::basic(Paint::None, green.clone(), 1.0);
        look.stroke_mut().unwrap().brush = Some(brush.name.clone());
        let line = Node::path(d.alloc_id(), shapes::line((20.0, y).into(), (180.0, y).into()), look);
        d.insert(d.default_layer(), 0, line).unwrap();
    }
    // Colors of the fill, the brush's own art and the brush that paints with the stroke's color.
    let painted = |preserve: bool| {
        let color = json!({"profile": vectorcraft_color::cms::FOGRA51_CMYK, "preserveNumbers": preserve});
        // On paper the size of the artboard, the art stands where the document has it.
        let paper = json!({
            "media": "custom", "width": 200, "height": 100, "autoRotate": false,
            "color": color, "output": {"mode": "inRipSeparations"}
        });
        let report = job(&d, paper);
        let page = pages(&report.bytes).remove(0).1;
        [20.0, 50.0, 80.0].map(|y| {
            let (_, paint) = page.iter().find(|(r, _)| r.y0 <= y && y <= r.y1).unwrap_or_else(|| panic!("no art at {y}: {page:?}"));
            paint.color().unwrap()
        })
    };
    let [fill, art, nib] = painted(true);
    assert_eq!((art, nib), (fill, fill), "every number is kept");
    let [converted, art, nib] = painted(false);
    assert_ne!(converted, fill, "the profile converts the fill");
    assert_eq!((art, nib), (converted, converted), "brush art converts as the fill does");
}

/// On an In-RIP page, too, the effects in a symbol that a brush stamps apply to its source colors: the stamps
/// print the inks that the same pieces print as objects.
#[test]
fn an_in_rip_page_applies_the_effects_in_a_stamped_symbol_before_its_inks() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_doc::{Effect, NodeId, Symbol};

    let printed = |hue: Option<f64>| {
        let mut brushed = doc(200.0, 100.0, &[]);
        let red = Appearance::basic(Paint::solid(Color::rgb(0.9, 0.2, 0.1)), Paint::None, 0.0);
        let mut art = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), red);
        art.appearance.effects =
            hue.map(|hue| Effect { id: "adjust.hueSaturation".into(), params: json!({"hue": hue}), visible: true }).into_iter().collect();
        brushed.symbols.push(Symbol { name: "Stamp".into(), art: Arc::new(art), dynamic: false });
        let art = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: craft_geom::Affine::IDENTITY });
        let brush = Brush { name: "Stamps".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) };
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some(brush.name.clone());
        let line = Node::path(brushed.alloc_id(), shapes::line((20.0, 50.0).into(), (180.0, 50.0).into()), look);
        let path = line.path_data().unwrap().to_bezpath();
        let mut objects = brushed.clone();
        for mut piece in vectorcraft_brush::stroke_pieces(&brushed, &brush, &path, line.appearance.stroke().unwrap()) {
            piece.id = objects.alloc_id();
            objects.insert(objects.default_layer(), usize::MAX, piece).unwrap();
        }
        brushed.insert(brushed.default_layer(), 0, line).unwrap();
        vectorcraft_brush::store(&mut brushed, &[brush]);
        [brushed, objects].map(|d| {
            let report = job(&d, json!({"output": {"mode": "inRipSeparations"}}));
            pages(&report.bytes).remove(0).1.into_iter().map(|(_, paint)| paint.color().unwrap()).collect::<Vec<_>>()
        })
    };
    let [brushed, objects] = printed(Some(120.0));
    assert!(!brushed.is_empty());
    assert_eq!(brushed, objects);
    assert_ne!(brushed, printed(None)[0], "the stamps print other inks without the effect");
}

#[test]
fn in_rip_separations_need_an_ink_and_only_postscript_asks_for_them() {
    let d = doc(200.0, 100.0, &[(Rect::new(10.0, 10.0, 30.0, 30.0), Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)))]);
    let report = job(&d, json!({"output": {"mode": "inRipSeparations"}}));
    assert_eq!(pages(&report.bytes).len(), 1);
    let noted = |postscript| {
        let opts = PrintOptions { settings: settings(json!({"output": {"mode": "inRipSeparations"}})), postscript, ..Default::default() };
        plan(&d, &opts).unwrap().setting_notes.iter().any(|n| n.contains("only PostScript output asks"))
    };
    assert_eq!((noted(false), noted(true)), (true, false));
    let off: Vec<_> = ["Cyan", "Magenta", "Yellow", "Black"].iter().map(|n| json!({"name": n, "print": false})).collect();
    let opts =
        PrintOptions { settings: settings(json!({"output": {"mode": "inRipSeparations", "inks": off}})), postscript: true, ..Default::default() };
    assert!(matches!(plan(&d, &opts), Err(PdfError::BadSetting(why)) if why.contains("no ink is set to print")));
}

#[test]
fn overprint_black_keeps_the_cyan_under_a_near_black_linked_to_a_missing_swatch_on_postscript_plates() {
    // 0.4% cyan beside 100% K, linked to a swatch the document lacks: it separates from its own
    // values and the option marks it to overprint, so it counts as black like an unlinked color.
    let near = Paint::Solid { color: Color::cmyk(0.004, 0.0, 0.0, 1.0), swatch: Some("Missing".into()), tint: 1.0 };
    let square =
        Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(10.0, 15.0, 30.0, 35.0)), Appearance::basic(near, Paint::None, 0.0));
    let d = over_cyan(vec![square]);
    assert!(d.swatch("Missing").is_none());
    let opts = PrintOptions {
        settings: settings(json!({"output": {"mode": "separations", "overprintBlack": true}})),
        postscript: true,
        ..Default::default()
    };
    let p = plan(&d, &opts).unwrap();
    let fills = |doc: &Document| {
        let mut count = 0;
        doc.walk(|n| count += usize::from(n.appearance.fill().is_some_and(|f| !f.paint.is_none())));
        count
    };
    assert_eq!((fills(&p.plates[0]), fills(&p.plates[3])), (1, 2), "the cyan plate, the Black plate");
}

#[test]
fn overprinting_near_blacks_linked_to_a_missing_swatch_keep_the_cyan_on_postscript_plates() {
    // 0.4% cyan beside 100% K, linked to a swatch the document lacks and set to overprint, on a
    // fill, a stroke, a character fill and a linear gradient's stops: a PostScript cyan plate draws
    // it as nothing, as it does an unlinked black, and a PDF cyan plate draws it. A faint cyan that
    // is not black, linked to the same name, stays on both.
    let missing = |color: Color| Paint::Solid { color, swatch: Some("Missing".into()), tint: 1.0 };
    let near = Color::cmyk(0.004, 0.0, 0.0, 1.0);
    let faint = Color::cmyk(0.004, 0.5, 0.0, 0.0);
    let square = |x: f64, fill: Paint, stroke: Paint| {
        let mut n =
            Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(x, 15.0, x + 20.0, 35.0)), Appearance::basic(fill, stroke, 2.0));
        if let Some(f) = n.appearance.fill_mut() {
            f.overprint = true;
        }
        if let Some(s) = n.appearance.stroke_mut() {
            s.overprint = true;
        }
        n
    };
    let stop = |offset: f32| GradientStop { swatch: Some("Missing".into()), ..GradientStop::new(offset, near) };
    let linear = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![stop(0.0), stop(1.0)]));
    let style = vectorcraft_doc::CharStyle { fill: missing(near), overprint_fill: true, ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 60.0), "Hi", style);
    let d = over_cyan(vec![
        square(10.0, missing(near), Paint::None),
        square(40.0, Paint::None, missing(near)),
        square(70.0, Paint::Gradient(Box::new(linear)), Paint::None),
        square(100.0, missing(faint), Paint::None),
        Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(text))),
    ]);
    assert!(d.swatch("Missing").is_none());
    // The fills, strokes and character fills plate `plate` draws.
    let drawn = |postscript: bool, plate: usize| {
        let opts = PrintOptions { settings: settings(json!({"output": {"mode": "separations"}})), postscript, ..Default::default() };
        let p = plan(&d, &opts).unwrap();
        let (mut fills, mut strokes, mut chars) = (0, 0, 0);
        p.plates[plate].walk(|n| {
            fills += usize::from(n.appearance.fill().is_some_and(|f| !f.paint.is_none()));
            strokes += usize::from(n.appearance.stroke().is_some_and(|s| !s.paint.is_none()));
            if let NodeKind::Text(t) = &n.kind {
                chars += t.runs.iter().filter(|r| !r.style.fill.is_none()).count();
            }
        });
        (fills, strokes, chars)
    };
    assert_eq!(drawn(true, 0), (2, 0, 0), "PostScript cyan plate: the cyan and the faint fill");
    assert_eq!(drawn(false, 0), (4, 1, 1), "PDF cyan plate: the cyan, the fill, the gradient, the faint fill, the stroke and the type");
    assert_eq!(drawn(true, 3), (3, 1, 1), "PostScript Black plate: every black, not the faint fill");
}

#[test]
fn a_white_spot_ink_keeps_overprinting_on_plates_and_in_simulated_composites() {
    // With Discard White Overprint on (the default), a paper white square over cyan knocks the
    // cyan out; one in a white spot ink overprints: it puts no cyan down, so the cyan plate draws
    // nothing for it, and Simulate composites it with Darken.
    let white = Color::cmyk(0.0, 0.0, 0.0, 0.0);
    let square = |paint: Paint| {
        let mut n =
            Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(10.0, 15.0, 30.0, 35.0)), Appearance::basic(paint, Paint::None, 0.0));
        if let Some(f) = n.appearance.fill_mut() {
            f.overprint = true;
        }
        let mut d = over_cyan(vec![n]);
        d.swatches.push(Swatch { name: "Opaque White".into(), paint: Paint::solid(white), global: true, spot: true });
        d
    };
    let (paper, spot) = (square(Paint::solid(white)), square(Paint::Solid { color: white, swatch: Some("Opaque White".into()), tint: 1.0 }));
    assert!(paper.setup.discard_white_overprint);
    let cyan_fills = |d: &Document, output: serde_json::Value| {
        let opts = PrintOptions { settings: settings(json!({"output": output})), ..Default::default() };
        let p = plan(d, &opts).unwrap();
        let mut count = 0;
        p.plates[0].walk(|n| count += usize::from(n.appearance.fill().is_some_and(|f| !f.paint.is_none())));
        count
    };
    let seps = json!({"mode": "separations"});
    assert_eq!((cyan_fills(&paper, seps.clone()), cyan_fills(&spot, seps)), (2, 1), "paper white knocks out; the spot white leaves the cyan");
    // The white ink printed as process inks is paper white.
    let converted = json!({"mode": "separations", "inks": [{"name": "Opaque White", "convertToProcess": true}]});
    assert_eq!(cyan_fills(&spot, converted), 2, "a converted spot white knocks out");
    assert_eq!(cyan_fills(&spot, json!({"mode": "separations", "spotsToProcess": true})), 2, "so does one with every spot converted");
    let blends = |d: &Document| {
        let opts = PrintOptions { settings: settings(json!({"advanced": {"overprints": "simulate"}})), ..Default::default() };
        let p = plan(d, &opts).unwrap();
        let mut out = vec![];
        p.doc.walk(|n| out.extend(n.appearance.fill().filter(|f| f.paint.color() == Some(white)).map(|f| f.blend)));
        out
    };
    assert_eq!((blends(&paper), blends(&spot)), (vec![BlendMode::Normal], vec![BlendMode::Darken]));
}

#[test]
fn an_overprinting_fill_keeps_its_faint_ink_on_pdf_plates() {
    // 0.4% cyan beside 100% K, set to overprint: a PDF plate draws it with Darken, a PostScript
    // plate (it has no blending modes) draws it as nothing, since the color counts as black.
    let mut square = Node::path(
        vectorcraft_doc::NodeId(0),
        shapes::rectangle(Rect::new(10.0, 15.0, 30.0, 35.0)),
        Appearance::basic(Paint::solid(Color::cmyk(0.004, 0.0, 0.0, 1.0)), Paint::None, 0.0),
    );
    if let Some(f) = square.appearance.fill_mut() {
        f.overprint = true;
    }
    let d = over_cyan(vec![square]);
    let fills = |postscript: bool| {
        let opts = PrintOptions { settings: settings(json!({"output": {"mode": "separations"}})), postscript, ..Default::default() };
        let p = plan(&d, &opts).unwrap();
        let mut count = 0;
        p.plates[0].walk(|n| count += usize::from(n.appearance.fill().is_some_and(|f| !f.paint.is_none())));
        count
    };
    assert_eq!((fills(false), fills(true)), (2, 1), "the cyan plate as PDF, as PostScript");
}

#[test]
fn overprinting_paints_keep_their_faint_ink_on_postscript_plates() {
    // 0.4% cyan in a color that is not black, set to overprint, on a fill, a stroke, a character
    // fill, a linear gradient's stop and a freeform gradient's point: the cyan plate draws it on
    // PDF and PostScript plates alike. A magenta with no cyan at all draws as nothing.
    let faint = Color::cmyk(0.004, 0.5, 0.0, 0.0);
    let magenta = Color::cmyk(0.0, 0.5, 0.0, 0.0);
    let square = |x: f64, fill: Paint, stroke: Paint| {
        let mut n =
            Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(x, 15.0, x + 20.0, 35.0)), Appearance::basic(fill, stroke, 2.0));
        if let Some(f) = n.appearance.fill_mut() {
            f.overprint = true;
        }
        if let Some(s) = n.appearance.stroke_mut() {
            s.overprint = true;
        }
        n
    };
    let linear = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, faint), GradientStop::new(1.0, magenta)]));
    let mut freeform =
        GradientPaint::new(Gradient::new(GradientKind::Freeform, vec![GradientStop::new(0.0, magenta), GradientStop::new(1.0, magenta)]));
    let points = vec![FreeformPoint::new(kurbo::Point::new(105.0, 20.0), magenta), FreeformPoint::new(kurbo::Point::new(115.0, 30.0), faint)];
    freeform.freeform = Some(Freeform { points, ..Default::default() });
    let style = vectorcraft_doc::CharStyle { fill: Paint::solid(faint), overprint_fill: true, ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 60.0), "Hi", style);
    let d = over_cyan(vec![
        square(10.0, Paint::solid(faint), Paint::None),
        square(40.0, Paint::None, Paint::solid(faint)),
        square(70.0, Paint::Gradient(Box::new(linear)), Paint::None),
        square(100.0, Paint::Gradient(Box::new(freeform)), Paint::None),
        square(130.0, Paint::solid(magenta), Paint::None),
        Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(text))),
        // A black linked to the spot swatch at a 0.4% tint: 0.4% on the spot plate, none on the cyan.
        square(160.0, Paint::Solid { color: Color::cmyk(0.0, 0.0, 0.0, 1.0), swatch: Some("Ink".into()), tint: 0.004 }, Paint::None),
    ]);
    let opts = PrintOptions { settings: settings(json!({"output": {"mode": "separations"}})), postscript: true, ..Default::default() };
    let p = plan(&d, &opts).unwrap();
    let mut spot = vec![];
    p.plates[4].walk(|n| {
        spot.extend(n.appearance.fill().and_then(|f| f.paint.color()).map(|c| match c {
            Color::Gray { k } => (k * 1000.0).round(),
            c => panic!("{c:?}"),
        }))
    });
    assert!(spot.contains(&4.0), "the PostScript spot plate draws the spot tint: {spot:?}");
    // The fills, strokes and character fills the cyan plate draws, and the gray of the solid fills.
    let drawn = |postscript: bool| {
        let opts = PrintOptions { settings: settings(json!({"output": {"mode": "separations"}})), postscript, ..Default::default() };
        let p = plan(&d, &opts).unwrap();
        let (mut fills, mut strokes, mut chars, mut grays) = (0, 0, 0, vec![]);
        p.plates[0].walk(|n| {
            if let Some(f) = n.appearance.fill().filter(|f| !f.paint.is_none()) {
                fills += 1;
                if let Some(Color::Gray { k }) = f.paint.color() {
                    grays.push((k * 1000.0).round());
                }
            }
            strokes += usize::from(n.appearance.stroke().is_some_and(|s| !s.paint.is_none()));
            if let NodeKind::Text(t) = &n.kind {
                chars += t.runs.iter().filter(|r| !r.style.fill.is_none()).count();
            }
        });
        (fills, strokes, chars, grays)
    };
    for postscript in [false, true] {
        let (fills, strokes, chars, grays) = drawn(postscript);
        let at = if postscript { "PostScript" } else { "PDF" };
        assert_eq!((strokes, chars), (1, 1), "{at}: the stroke and the character fill");
        assert_eq!(fills, 4, "{at}: the cyan, the faint fill and both gradients, not the magenta");
        assert_eq!(grays, [1000.0, 4.0], "{at}: the cyan and the faint fill's 0.4%");
    }
}

#[test]
fn a_near_black_stop_of_an_overprinting_gradient_puts_no_cyan_on_postscript_plates() {
    // 0.4% cyan beside 100% K counts as black on a PostScript plate stop by stop, as a solid fill
    // of it does: the cyan plate draws that stop of an overprinting gradient as paper white. A
    // PDF plate and a gradient that does not overprint keep the 0.4%.
    let stops = vec![GradientStop::new(0.0, Color::cmyk(0.004, 0.0, 0.0, 1.0)), GradientStop::new(1.0, Color::cmyk(0.5, 0.0, 0.0, 0.0))];
    let fade = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let square = |x: f64, overprint: bool| {
        let r = shapes::rectangle(Rect::new(x, 15.0, x + 20.0, 35.0));
        let mut n = Node::path(vectorcraft_doc::NodeId(0), r, Appearance::basic(fade.clone(), Paint::None, 0.0));
        if let Some(f) = n.appearance.fill_mut() {
            f.overprint = overprint;
        }
        n
    };
    let d = over_cyan(vec![square(10.0, true), square(40.0, false)]);
    // The cyan plate's stops of each gradient, in thousandths of the ink.
    let stops = |postscript: bool| {
        let opts = PrintOptions { settings: settings(json!({"output": {"mode": "separations"}})), postscript, ..Default::default() };
        let p = plan(&d, &opts).unwrap();
        let mut all = vec![];
        p.plates[0].walk(|n| {
            if let Some(Paint::Gradient(g)) = n.appearance.fill().map(|f| &f.paint) {
                let gray = |s: &GradientStop| match s.color {
                    Color::Gray { k } if s.swatch.is_none() => (k * 1000.0).round(),
                    c => panic!("{c:?}"),
                };
                all.push(g.gradient.stops.iter().map(gray).collect::<Vec<_>>());
            }
        });
        all
    };
    assert_eq!(stops(true), [[0.0, 500.0], [4.0, 500.0]], "PostScript: the overprinting gradient, the other");
    assert_eq!(stops(false), [[4.0, 500.0], [4.0, 500.0]], "PDF");
}

#[test]
fn overprinting_type_leaves_the_inks_below_on_separations() {
    let style = vectorcraft_doc::CharStyle { fill: Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 60.0), "Hi", style);
    let mut d = over_cyan(vec![Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(text)))]);
    let darkens = |d: &Document, v| String::from_utf8_lossy(&job(d, v).bytes).contains("/Darken");
    let seps = json!({"output": {"mode": "separations"}});
    assert!(!darkens(&d, seps.clone()), "black type knocks out");
    assert!(darkens(&d, json!({"output": {"mode": "separations", "overprintBlack": true}})), "Overprint Black: the type overprints");
    // A character fill set to overprint does so on the plates without the option too.
    let layer = d.default_layer().unwrap();
    let id = d.node(layer).and_then(|l| l.children()).and_then(|c| c.last()).map(|n| n.id).unwrap();
    let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("type") };
    t.runs[0].style.overprint_fill = true;
    assert!(darkens(&d, seps), "an overprinting character fill");
}

#[test]
fn composite_simulation_darkens_overprinting_character_fills_and_strokes() {
    let yellow = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
    for (fill, stroke) in [(true, false), (false, true)] {
        let style = vectorcraft_doc::CharStyle {
            size: 48.0,
            fill: if fill { yellow.clone() } else { Paint::None },
            stroke: if stroke { yellow.clone() } else { Paint::None },
            stroke_width: 4.0,
            overprint_fill: fill,
            overprint_stroke: stroke,
            ..Default::default()
        };
        let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 60.0), "Hi", style);
        let d = over_cyan(vec![Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(text)))]);
        let discard = job(&d, json!({"advanced": {"overprints": "discard"}}));
        assert!(!String::from_utf8_lossy(&discard.bytes).contains("/Darken"));
        let simulate = job(&d, json!({"advanced": {"overprints": "simulate"}}));
        let pdf = String::from_utf8_lossy(&simulate.bytes);
        assert!(pdf.contains("/Darken"), "the composite simulates its overprinting character fill={fill} stroke={stroke}");
        if fill {
            // The PDF exporter embeds filled characters and draws their strokes as paths.
            assert!(pdf.contains("/ToUnicode"), "the simulated character fill still carries live text");
        }
    }
}

/// A composite that simulates overprinting draws overprinting characters that isolate blending in one
/// isolated group more, where their Darken finds nothing below them.
#[test]
fn composite_simulation_keeps_the_overprint_of_isolating_type_in_a_group() {
    let groups = |isolate: bool| {
        let style = vectorcraft_doc::CharStyle { fill: Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)), overprint_fill: true, ..Default::default() };
        let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 60.0), "Hi", style);
        let mut n = Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(text)));
        n.isolate = isolate;
        let out = job(&over_cyan(vec![n]), json!({"advanced": {"overprints": "simulate"}}));
        let pdf = String::from_utf8_lossy(&out.bytes).replace(' ', "");
        assert!(pdf.contains("/Darken"), "isolate {isolate}");
        pdf.matches("/Itrue").count()
    };
    assert_eq!(groups(true), groups(false) + 1);
}

/// Characters that overprint in a half-opaque group leave the ink below the group solid on a plate
/// their color has no ink on. Those that knock out lighten it.
#[test]
fn overprinting_characters_in_a_half_opaque_group_keep_the_ink_below_on_separations() {
    let lightened = |overprint_fill: bool| {
        let fill = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
        let style = vectorcraft_doc::CharStyle { size: 48.0, fill, overprint_fill, ..Default::default() };
        let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 60.0), "Hi", style);
        let text = Node::new(vectorcraft_doc::NodeId(902), NodeKind::Text(Box::new(text)));
        let mut around = Node::group(vectorcraft_doc::NodeId(0), vec![Arc::new(text)]);
        around.opacity = 0.5;
        let opts = PrintOptions { settings: settings(json!({"output": {"mode": "separations"}})), ..Default::default() };
        let d = over_cyan(vec![around]);
        let p = plan(&d, &opts).unwrap();
        let cyan = render_region(&p.plates[0], Rect::new(0.0, 0.0, 200.0, 100.0), 1.0);
        (0..200).filter(|x| cyan.over_white(*x, 50)[0] > 40).count()
    };
    assert_eq!(lightened(true), 0);
    assert!(lightened(false) > 0);
}

/// A brushed stroke that overprints in a path that isolates blending covers the ink below the path
/// on a plate its color has no ink on, where its gray is paper white.
#[test]
fn an_isolating_overprinting_brushed_stroke_covers_the_inks_below_on_separations() {
    let inked = |isolate: bool| {
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)), 10.0);
        let stroke = look.stroke_mut().unwrap();
        (stroke.brush, stroke.overprint) = (Some("3 pt. Round".into()), true);
        let mut n = Node::path(vectorcraft_doc::NodeId(0), shapes::line((20.0, 50.0).into(), (180.0, 50.0).into()), look);
        n.isolate = isolate;
        let d = over_cyan(vec![n]);
        assert!(d.setup.discard_white_overprint);
        let opts = PrintOptions { settings: settings(json!({"output": {"mode": "separations"}})), ..Default::default() };
        assert!(plan(&d, &opts).unwrap().plates[0].brush_plate.is_some());
        plate_groups(&d, "Cyan")
    };
    let plain = inked(false);
    assert!(inked(true) > plain, "the cyan plate gets a group");
}

/// A brushed stroke that overprints in a half-opaque group leaves the ink below the group solid on a
/// plate its color has no ink on. One that knocks out lightens it.
#[test]
fn an_overprinting_brushed_stroke_in_a_half_opaque_group_keeps_the_ink_below_on_separations() {
    let gray = |opacity: f32, overprint: bool| {
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)), 10.0);
        let stroke = look.stroke_mut().unwrap();
        (stroke.brush, stroke.opacity, stroke.overprint) = (Some("3 pt. Round".into()), opacity, overprint);
        let line = Node::path(vectorcraft_doc::NodeId(902), shapes::line((20.0, 50.0).into(), (180.0, 50.0).into()), look);
        let mut around = Node::group(vectorcraft_doc::NodeId(0), vec![Arc::new(line)]);
        around.opacity = 0.5;
        let opts = PrintOptions { settings: settings(json!({"output": {"mode": "separations"}})), ..Default::default() };
        let d = over_cyan(vec![around]);
        let p = plan(&d, &opts).unwrap();
        render_region(&p.plates[0], Rect::new(0.0, 0.0, 200.0, 100.0), 1.0).over_white(100, 50)[0]
    };
    for opacity in [1.0, 0.5] {
        let [over, out] = [true, false].map(|overprint| gray(opacity, overprint));
        assert!(over < 5 && out > 40, "opacity {opacity}: {over} overprinting, {out} knocking out");
    }
}

/// The isolated groups in the PDF of `d` printed as the separation of `ink` alone.
fn plate_groups(d: &Document, ink: &str) -> usize {
    let inks = ["Cyan", "Magenta", "Yellow", "Black", "Ink"].map(|name| json!({"name": name, "print": name == ink}));
    let out = job(d, json!({"output": {"mode": "separations", "inks": inks}}));
    String::from_utf8_lossy(&out.bytes).replace(' ', "").matches("/Itrue").count()
}

/// How many of the pixels `across` at half the height of `d`, a document [`over_cyan`] made, have no
/// ink on the cyan plate.
fn uninked_on_cyan(d: &Document, across: std::ops::Range<u32>) -> usize {
    let opts = PrintOptions { settings: settings(json!({"output": {"mode": "separations"}})), ..Default::default() };
    let p = plan(d, &opts).unwrap();
    let cyan = render_region(&p.plates[0], Rect::new(0.0, 0.0, 200.0, 100.0), 1.0);
    across.filter(|x| cyan.over_white(*x, 50)[0] > 200).count()
}

/// A 40 pt wide square at `x` with an overprinting yellow fill.
fn overprinting_yellow(x: f64) -> Node {
    let mut look = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)), Paint::None, 0.0);
    look.fill_mut().unwrap().overprint = true;
    Node::path(vectorcraft_doc::NodeId(901), shapes::rectangle(Rect::new(x, 20.0, x + 40.0, 80.0)), look)
}

/// Overprinting paint without cyan in an object that isolates blending covers the cyan below the
/// object on the cyan plate. Without the setting it leaves the cyan.
#[test]
fn isolating_overprinting_paint_covers_the_plates_it_has_no_ink_on() {
    let yellow = || Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
    let mut look = Appearance::basic(Paint::None, yellow(), 10.0);
    look.stroke_mut().unwrap().overprint = true;
    let line = Node::path(vectorcraft_doc::NodeId(901), shapes::line((20.0, 50.0).into(), (180.0, 50.0).into()), look);
    let text = |fill: Paint, stroke: Paint| {
        let style = vectorcraft_doc::CharStyle {
            size: 48.0,
            fill,
            stroke,
            stroke_width: 6.0,
            overprint_fill: true,
            overprint_stroke: true,
            ..Default::default()
        };
        let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 60.0), "Hi", style);
        Node::new(vectorcraft_doc::NodeId(901), NodeKind::Text(Box::new(text)))
    };
    let instance = Node::new(vectorcraft_doc::NodeId(901), NodeKind::SymbolInstance { symbol: "Yellow".into(), xf: Default::default() });
    let group = Node::group(vectorcraft_doc::NodeId(902), vec![Arc::new(overprinting_yellow(20.0))]);
    let nested = Node::group(vectorcraft_doc::NodeId(902), vec![Arc::new(instance.clone())]);
    let tiled = Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, Paint::None, 0.0);
    let pattern = Node::path(vectorcraft_doc::NodeId(901), shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 80.0)), tiled);
    let cases = [
        ("a fill", overprinting_yellow(20.0)),
        ("a pattern fill", pattern),
        ("a stroke", line),
        ("a character fill", text(yellow(), Paint::None)),
        ("a character stroke", text(Paint::None, yellow())),
        ("a symbol instance", instance),
        ("a fill in a group", group),
        ("a symbol instance in a group", nested),
    ];
    for (case, n) in cases {
        let isolating = |isolate: bool| {
            let mut n = n.clone();
            n.isolate = isolate;
            let mut d = over_cyan(vec![n]);
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Yellow".into(), art: Arc::new(overprinting_yellow(20.0)) });
            d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(overprinting_yellow(20.0))]));
            d
        };
        let (plain, isolated) = (isolating(false), isolating(true));
        assert_eq!(uninked_on_cyan(&plain, 0..200), 0, "{case}: the cyan stays without the setting");
        assert!(uninked_on_cyan(&isolated, 0..200) > 0, "{case}: the object covers the cyan");
        let without = plate_groups(&plain, "Cyan");
        assert!(plate_groups(&isolated, "Cyan") > without, "{case}: the cyan plate gets a group");
    }
}

/// On the plate its color has no ink on, an overprinting fill leaves the ink of the art below it in
/// the same isolated group. A PostScript plate has no groups and leaves the fill out.
#[test]
fn isolated_overprinting_paint_keeps_the_ink_of_its_group() {
    let cyan = Node::path(
        vectorcraft_doc::NodeId(903),
        shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 80.0)),
        Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    let mut group = Node::group(vectorcraft_doc::NodeId(902), vec![Arc::new(cyan), Arc::new(overprinting_yellow(20.0))]);
    group.isolate = true;
    let d = over_cyan(vec![group]);
    assert_eq!(uninked_on_cyan(&d, 22..38), 0, "over the cyan of the group");
    assert_eq!(uninked_on_cyan(&d, 42..58), 16, "beside it");
    let painted = |postscript: bool| {
        let opts = PrintOptions { settings: settings(json!({"output": {"mode": "separations"}})), postscript, ..Default::default() };
        let mut count = 0;
        plan(&d, &opts).unwrap().plates[0].walk(|n| count += usize::from(n.appearance.fill().is_some_and(|f| !f.paint.is_none())));
        count
    };
    assert_eq!((painted(false), painted(true)), (3, 2), "the cyan plate as PDF, as PostScript");
}

/// Two instances of one symbol: only the isolating one covers the plate below it.
#[test]
fn an_isolating_instance_covers_the_plate_below_and_another_of_its_symbol_does_not() {
    let instance = |x: f64, isolate: bool| {
        let xf = kurbo::Affine::translate((x, 0.0));
        let mut n = Node::new(vectorcraft_doc::NodeId(901), NodeKind::SymbolInstance { symbol: "Yellow".into(), xf });
        n.isolate = isolate;
        n
    };
    let mut d = over_cyan(vec![instance(10.0, true), instance(110.0, false)]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Yellow".into(), art: Arc::new(overprinting_yellow(0.0)) });
    assert_eq!(uninked_on_cyan(&d, 12..48), 36, "the isolating instance");
    assert_eq!(uninked_on_cyan(&d, 112..148), 0, "the other one");
}

/// A see-through group is composited by itself, so white paint in it would lighten the plate below.
/// An instance there leaves the plate, also when an isolating object draws the same symbol.
#[test]
fn an_instance_in_a_see_through_group_leaves_the_plate_when_an_isolating_one_shares_its_symbol() {
    let instance = |x: f64| {
        let xf = kurbo::Affine::translate((x, 0.0));
        Node::new(vectorcraft_doc::NodeId(901), NodeKind::SymbolInstance { symbol: "Yellow".into(), xf })
    };
    let mut isolating = instance(10.0);
    isolating.isolate = true;
    let mut group = Node::group(vectorcraft_doc::NodeId(902), vec![Arc::new(instance(110.0))]);
    group.opacity = 0.9;
    let mut d = over_cyan(vec![isolating, group]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Yellow".into(), art: Arc::new(overprinting_yellow(0.0)) });
    assert_eq!(uninked_on_cyan(&d, 12..48), 36, "the isolating instance");
    assert_eq!(uninked_on_cyan(&d, 112..148), 0, "the one in the group");
}

/// A square from `x` to `x + 40` filled with the pattern "Tile".
fn tiled_square(x: f64) -> Node {
    let look = Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, Paint::None, 0.0);
    Node::path(vectorcraft_doc::NodeId(901), shapes::rectangle(Rect::new(x, 20.0, x + 40.0, 80.0)), look)
}

/// Two paths filled with one pattern: only the isolating one covers the plate below it.
#[test]
fn an_isolating_pattern_fill_covers_the_plate_below_and_another_of_its_pattern_does_not() {
    let mut isolating = tiled_square(0.0);
    isolating.isolate = true;
    let mut d = over_cyan(vec![isolating, tiled_square(120.0)]);
    d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(overprinting_yellow(0.0))]));
    assert!(uninked_on_cyan(&d, 2..38) > 30, "the isolating path");
    assert_eq!(uninked_on_cyan(&d, 122..158), 0, "the other one");
}

/// A pattern whose paint all overprints leaves the ink of the art below it in the same isolated group.
#[test]
fn an_isolated_overprinting_pattern_keeps_the_ink_of_its_group() {
    let cyan = Node::path(
        vectorcraft_doc::NodeId(903),
        shapes::rectangle(Rect::new(0.0, 20.0, 20.0, 80.0)),
        Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    let mut group = Node::group(vectorcraft_doc::NodeId(902), vec![Arc::new(cyan), Arc::new(tiled_square(0.0))]);
    group.isolate = true;
    let mut d = over_cyan(vec![group]);
    d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(overprinting_yellow(0.0))]));
    assert_eq!(uninked_on_cyan(&d, 2..18), 0, "over the cyan of the group");
    assert!(uninked_on_cyan(&d, 22..38) > 10, "beside it");
}

/// On the plates, the fill of an isolating object with a pattern darkens the art below it only when all
/// the paint of the tile overprints that art. A brushed stroke, a fill with an effect and the art of a
/// symbol never do.
#[test]
fn only_a_pattern_that_overprints_throughout_darkens_an_isolating_object() {
    let yellow = || overprinting_yellow(0.0);
    let mut knocks_out = yellow();
    knocks_out.appearance.fill_mut().unwrap().overprint = false;
    let mut isolates = yellow();
    isolates.isolate = true;
    let mut brushed = tiled_square(0.0);
    let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, 4.0);
    stroke.brush = Some("Brush".into());
    brushed.appearance.items = vec![vectorcraft_doc::AppearanceItem::Stroke(stroke)];
    let mut with_effect = tiled_square(0.0);
    // Preparing a document for print applies the effects it knows and leaves this one on the fill.
    let effect = vectorcraft_doc::Effect { id: "test.unknown".into(), params: json!({}), visible: true };
    with_effect.appearance.items[0].effects_mut().push(effect);
    let instance = Node::new(vectorcraft_doc::NodeId(901), NodeKind::SymbolInstance { symbol: "Tiled".into(), xf: Default::default() });
    let cases = [
        ("overprinting", tiled_square(0.0), vec![yellow()], BlendMode::Darken),
        ("some of it knocks out", tiled_square(0.0), vec![yellow(), knocks_out], BlendMode::Normal),
        ("it isolates", tiled_square(0.0), vec![isolates], BlendMode::Normal),
        ("a brushed stroke", brushed, vec![yellow()], BlendMode::Normal),
        ("a fill with an effect", with_effect, vec![yellow()], BlendMode::Normal),
        ("in a symbol", instance, vec![yellow()], BlendMode::Normal),
    ];
    for (case, mut n, tile, blend) in cases {
        n.isolate = true;
        let mut d = over_cyan(vec![n]);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Tiled".into(), art: Arc::new(tiled_square(0.0)) });
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", tile.into_iter().map(Arc::new).collect()));
        let plate = plate_document(&d, &settings(json!({"output": {"mode": "separations"}})), "Cyan");
        let mut blends = vec![];
        let mut see = |n: &Node| {
            for row in &n.appearance.items {
                if matches!(row.paint(), Paint::Pattern { pattern, .. } if pattern != "Tile") {
                    blends.push(row.blend());
                }
            }
        };
        plate.walk(&mut see);
        plate.symbols.iter().for_each(|s| s.art.walk(&mut see));
        assert_eq!(blends, [blend], "{case}");
    }
}

/// Two keys of a live blend filled with one pattern: only the isolating one covers the plate below it.
#[test]
fn an_isolating_key_of_a_blend_covers_the_plate_below_and_a_key_with_its_pattern_does_not() {
    let mut isolating = tiled_square(0.0);
    isolating.isolate = true;
    let children = vec![Arc::new(isolating), Arc::new(tiled_square(120.0))];
    // The one step is from x 60 to 100, between the keys.
    let spec = Box::new(vectorcraft_doc::live::BlendSpec { spacing: vectorcraft_doc::live::BlendSpacing::Steps(1), ..Default::default() });
    let mut d = over_cyan(vec![Node::new(vectorcraft_doc::NodeId(902), NodeKind::Blend { children, spec })]);
    d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(overprinting_yellow(0.0))]));
    assert!(uninked_on_cyan(&d, 2..38) > 30, "the isolating key");
    assert_eq!(uninked_on_cyan(&d, 122..158), 0, "the other key");
}

/// A colorized image that overprints as a whole and has no ink on the plates that print is left out,
/// with the setting of its own too, and is drawn inside another object that isolates blending. The
/// plates of PostScript have no transparency groups, so they leave it out there too.
#[test]
fn an_inkless_image_is_drawn_inside_an_isolating_object() {
    let image = |isolate: bool| {
        let im = vectorcraft_doc::ImageObject {
            key: "gray".into(),
            width: 20,
            height: 20,
            xf: Default::default(),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut n = Node::new(vectorcraft_doc::NodeId(901), NodeKind::Image(Box::new(im)));
        n.extras_mut().colorize = Some(Box::new(Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0))));
        n.extras_mut().colorize_overprint = true;
        n.isolate = isolate;
        n
    };
    let group = |isolate: bool| {
        let mut n = Node::group(vectorcraft_doc::NodeId(902), vec![Arc::new(image(false))]);
        n.isolate = isolate;
        n
    };
    let cases = [
        ("on its own", image(false), true),
        ("isolating itself", image(true), true),
        ("in a group", group(false), true),
        ("in an isolating group", group(true), false),
    ];
    for (case, n, left_out) in cases {
        let d = over_cyan(vec![n]);
        let inks = ["Magenta", "Yellow", "Black", "Ink"].map(|name| json!({"name": name, "print": false}));
        let set = settings(json!({"output": {"mode": "separations", "inks": inks}}));
        for (postscript, left_out) in [(false, left_out), (true, true)] {
            let images = InklessImages::new(&d, &set, postscript);
            let mut omitted = vec![];
            d.walk(|n| {
                if matches!(n.kind, NodeKind::Image(_)) {
                    omitted.push(images.omits(n));
                }
            });
            assert_eq!(omitted, [left_out], "{case}, PostScript: {postscript}");
            let opts = PrintOptions { settings: set.clone(), postscript, ..Default::default() };
            let mut hidden = vec![];
            for plate in &plan(&d, &opts).unwrap().plates {
                plate.walk(|n| {
                    if matches!(n.kind, NodeKind::Image(_)) {
                        hidden.push(!n.visible);
                    }
                });
            }
            assert_eq!(hidden, [left_out], "{case}, PostScript: {postscript}: on the cyan plate");
        }
    }
}

#[test]
fn a_type_objects_own_black_fill_overprints_on_separations() {
    // No character fill: the type object's own fill paints the characters.
    let style = vectorcraft_doc::CharStyle { fill: Paint::None, ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 60.0), "Hi", style);
    let mut n = Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(text)));
    n.appearance = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0).into();
    let d = over_cyan(vec![n]);
    let darkens = |v| String::from_utf8_lossy(&job(&d, v).bytes).contains("/Darken");
    assert!(!darkens(json!({"output": {"mode": "separations"}})), "it knocks out");
    assert!(darkens(json!({"output": {"mode": "separations", "overprintBlack": true}})), "Overprint Black: it overprints");
}

#[test]
fn overprint_black_follows_a_symbol_instances_own_fill_on_separations() {
    use vectorcraft_doc::symbol_overrides::SymbolOverride;
    let (k, magenta) = (Color::cmyk(0.0, 0.0, 0.0, 1.0), Color::cmyk(0.0, 1.0, 0.0, 0.0));
    let square = |x: f64, c: Color| {
        let r = shapes::rectangle(Rect::new(x, 15.0, x + 20.0, 35.0));
        Arc::new(Node::path(vectorcraft_doc::NodeId(0), r, Appearance::basic(Paint::solid(c), Paint::None, 0.0)))
    };
    let instance = |symbol: &str, fill: Color| {
        let mut n = Node::new(vectorcraft_doc::NodeId(0), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Default::default() });
        n.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![], fill: Some(Paint::solid(fill)), ..Default::default() }];
        n
    };
    // An instance of "Outer", whose art is the magenta symbol's instance painted black, moved right.
    let outer =
        Node::new(vectorcraft_doc::NodeId(0), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: kurbo::Affine::translate((140.0, 0.0)) });
    let mut d = over_cyan(vec![instance("Magenta", k), instance("Black", magenta), outer]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Magenta".into(), art: square(10.0, magenta) });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Black".into(), art: square(40.0, k) });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(instance("Magenta", k)) });
    let opts = PrintOptions { settings: settings(json!({"output": {"mode": "separations", "overprintBlack": true}})), ..Default::default() };
    let p = plan(&d, &opts).unwrap();
    let cyan = render_region(&p.plates[0], Rect::new(0.0, 0.0, 200.0, 100.0), 1.0);
    let inked = |x: u32| cyan.over_white(x, 25)[0] < 40;
    assert!(inked(20), "a magenta symbol's instance painted black overprints the cyan");
    assert!(!inked(50), "a black symbol's instance painted magenta knocks the cyan out");
    assert!(inked(160), "the instance painted black inside another symbol's art overprints too");
    assert!(!d.symbols.iter().any(|s| s.art.has_overprint()), "the document keeps its own settings");
}

/// The group a separation prints in place of an instance that repaints its art takes the instance's
/// effects without its Pathfinder effect, which does nothing on an instance.
#[test]
fn a_repainted_instance_prints_without_its_pathfinder_effect() {
    use vectorcraft_doc::symbol_overrides::SymbolOverride;
    let k = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let r = shapes::rectangle(Rect::new(10.0, 15.0, 30.0, 35.0));
    let mut inst = Node::new(vectorcraft_doc::NodeId(0), NodeKind::SymbolInstance { symbol: "Black".into(), xf: Default::default() });
    let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
    inst.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![], fill: Some(magenta), ..Default::default() }];
    for id in ["pathfinder.add", "stylize.dropShadow"] {
        inst.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params: json!({}), visible: true });
    }
    let mut d = over_cyan(vec![inst]);
    let black = Arc::new(Node::path(vectorcraft_doc::NodeId(0), r, Appearance::basic(k, Paint::None, 0.0)));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Black".into(), art: black });
    let printed = printed_document(&d, &settings(json!({"output": {"mode": "separations", "overprintBlack": true}})));
    let placed = printed.layers[0].children().unwrap().last().unwrap();
    assert!(matches!(placed.kind, NodeKind::Group { .. }), "the instance is placed as the art it prints");
    assert_eq!(placed.appearance.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["stylize.dropShadow"]);
}

#[test]
fn overprint_black_follows_instance_paints_in_inline_graphics() {
    use vectorcraft_doc::symbol_overrides::SymbolOverride;
    // Type shows symbol "Holder" inline; its art is an instance of a black symbol painted magenta.
    let k = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let r = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let mut inst = Node::new(vectorcraft_doc::NodeId(0), NodeKind::SymbolInstance { symbol: "Black".into(), xf: Default::default() });
    let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
    inst.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![], fill: Some(magenta), ..Default::default() }];
    let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 60.0), "Hi", Default::default());
    text.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Holder"), Default::default()));
    let mut d = over_cyan(vec![Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(text)))]);
    let black = Arc::new(Node::path(vectorcraft_doc::NodeId(0), r, Appearance::basic(k, Paint::None, 0.0)));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Black".into(), art: black });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Holder".into(), art: Arc::new(inst) });
    let printed = printed_document(&d, &settings(json!({"output": {"mode": "separations", "overprintBlack": true}})));
    let holder = printed.symbols.iter().find(|s| s.name == "Holder").unwrap();
    let mut instances = 0;
    holder.art.walk(&mut |n: &Node| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
    assert_eq!(instances, 0, "the instance is placed as the art it prints");
    assert!(!holder.art.has_overprint(), "its magenta fill knocks out");
    assert!(matches!(d.symbols[1].art.kind, NodeKind::SymbolInstance { .. }), "the document keeps its art");
}

/// An overprinting square in a symbol prints by the color that its instance gives it with a change or a stain:
/// on the plates of a PDF and of PostScript, and with simulated overprints. An instance that gives none prints
/// as the symbol's art does.
#[test]
fn overprints_follow_the_colors_that_instances_give_symbol_art() {
    use vectorcraft_doc::SymbolOverride;
    let paint = |m: f32| Paint::solid(Color::cmyk(0.0, m, 0.0, 0.0));
    let (white, magenta) = (paint(0.0), paint(1.0));
    let simulate = settings(json!({"advanced": {"overprints": "simulate"}}));
    let separate = settings(json!({"output": {"mode": "separations"}}));
    // Whether the square leaves the cyan below it, then whether it puts magenta down.
    for (own, given, leaves_cyan, inks) in
        [(&white, None, false, false), (&magenta, None, true, true), (&white, Some(&magenta), true, true), (&magenta, Some(&white), false, false)]
    {
        for stains in [false, true] {
            let mut square = blending_square(0, 0.0, own.clone(), BlendMode::Normal);
            square.appearance.fill_mut().unwrap().overprint = true;
            let xf = craft_geom::Affine::translate((10.0, 0.0));
            let mut inst = Node::new(vectorcraft_doc::NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf });
            if let Some(given) = given.cloned() {
                if stains {
                    inst.appearance.set_fill(given);
                } else {
                    inst.extras_mut().symbol_overrides = vec![SymbolOverride { fill: Some(given), ..Default::default() }];
                }
            }
            let mut d = over_cyan(vec![inst]);
            assert!(d.setup.discard_white_overprint);
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Mark".into(), art: Arc::new(square) });
            let what = format!("{own:?} given {given:?}, stains {stains}");
            assert_eq!([has_ink(&d, "Cyan", 20), has_ink(&d, "Magenta", 20)], [leaves_cyan, inks], "{what}: PDF plates");
            let red = |d: &Document| render_region(d, Rect::new(0.0, 0.0, 200.0, 100.0), 1.0).over_white(20, 25)[0];
            let postscript = plan(&d, &PrintOptions { settings: separate.clone(), postscript: true, ..Default::default() }).unwrap();
            assert_eq!(red(&postscript.plates[0]) < 128, leaves_cyan, "{what}: PostScript Cyan plate");
            assert_eq!(red(&printed_document(&d, &simulate)) < 128, leaves_cyan, "{what}: simulated");
        }
    }
}

/// A page of cyan below a stroke whose Scatter brush places one copy of its art over the page: an instance of
/// "Mark", a page-sized overprinting rectangle filled with `own`, or, with `held`, of a symbol whose art is that
/// instance. The instance gives the rectangle the fill `given`, as a stain with `stains`.
fn stamped_over_cyan(own: Paint, given: Option<Paint>, (held, stains): (bool, bool)) -> Document {
    use vectorcraft_doc::{NodeId, SymbolOverride};
    let page = |fill| band(0.0, 200.0, fill);
    let instance = |symbol: &str| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Default::default() });
    let mut art = page(own);
    art.appearance.fill_mut().unwrap().overprint = true;
    let mut recolored = instance("Mark");
    match given {
        Some(fill) if stains => recolored.appearance.set_fill(fill),
        fill => recolored.extras_mut().symbol_overrides = vec![SymbolOverride { fill, ..Default::default() }],
    }
    let shown = if held { instance("Holder") } else { recolored.clone() };
    // The unpainted rectangle gives the copy its size.
    let tile = Node::group(NodeId(0), vec![Arc::new(page(Paint::None)), Arc::new(shown)]);
    tile_over_cyan(tile, vec![("Mark", art), ("Holder", Node::group(NodeId(0), vec![Arc::new(recolored)]))])
}

/// A rectangle of `fill` from `from` to `to`, as high as the page of [`over_cyan`].
fn band(from: f64, to: f64, fill: Paint) -> Node {
    Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(from, 0.0, to, 100.0)), Appearance::basic(fill, Paint::None, 0.0))
}

/// A page of cyan below a stroke whose Scatter brush places one copy of `tile`, art as large as the page, over
/// it, with the dynamic symbols `symbols`.
fn tile_over_cyan(tile: Node, symbols: Vec<(&str, Node)>) -> Document {
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};
    use vectorcraft_doc::{NodeId, Symbol};
    let line = shapes::line(craft_geom::Point::new(0.0, 50.0), craft_geom::Point::new(200.0, 50.0));
    let mut line = Node::path(NodeId(0), line, Appearance::basic(Paint::None, Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)), 1.0));
    line.appearance.stroke_mut().unwrap().brush = Some("Stamp".into());
    let mut d = over_cyan(vec![line]);
    for (name, art) in symbols {
        d.symbols.push(Symbol { dynamic: true, name: name.into(), art: Arc::new(art) });
    }
    let scatter =
        Scatter { art: tile, size: (100.0, 100.0), spacing: (100.0, 100.0), scatter: (0.0, 0.0), rotation: (0.0, 0.0), ..Default::default() };
    let kind = BrushKind::Scatter(Scatter { colorization: Colorization::None, ..scatter });
    vectorcraft_brush::store(&mut d, &[Brush { name: "Stamp".into(), kind }]);
    d
}

/// With simulated overprints, an instance in the art of a brush overprints or knocks out by the color that it
/// gives its symbol, as an instance on the page does.
#[test]
fn simulated_overprints_follow_the_colors_of_instances_in_brush_art() {
    let paint = |m: f32| Paint::solid(Color::cmyk(0.0, m, 0.0, 0.0));
    let simulate = settings(json!({"advanced": {"overprints": "simulate"}}));
    for (own, given, leaves_cyan) in [(0.0, 1.0, true), (1.0, 0.0, false)] {
        let d = stamped_over_cyan(paint(own), Some(paint(given)), (false, false));
        let printed = printed_document(&d, &simulate);
        let [red, green, ..] = render_region(&printed, Rect::new(0.0, 0.0, 200.0, 100.0), 1.0).over_white(20, 25);
        assert_eq!(red < 128, leaves_cyan, "magenta {own} given {given}: red {red}");
        // Only the magenta of the brush takes the green away.
        assert_eq!(green < 100, given > 0.0, "magenta {own} given {given}: green {green}");
    }
}

/// On the plates of PDF and PostScript separations, an instance in the art of a brush overprints or knocks out by
/// the color that it gives its symbol with a change or a stain, also inside another symbol. An instance that
/// gives none prints as the symbol's art does. With Discard White Overprint off, white leaves the cyan.
#[test]
fn separations_follow_the_colors_of_instances_in_brush_art() {
    let paint = |m: f32| Paint::solid(Color::cmyk(0.0, m, 0.0, 0.0));
    let (white, magenta) = (paint(0.0), paint(1.0));
    let separate = settings(json!({"output": {"mode": "separations"}}));
    for (own, given, discards, leaves_cyan, inks) in [
        (&white, None, true, false, false),
        (&magenta, None, true, true, true),
        (&white, Some(&magenta), true, true, true),
        (&magenta, Some(&white), true, false, false),
        (&white, Some(&magenta), false, true, true),
        (&magenta, Some(&white), false, true, false),
    ] {
        for how in [(false, false), (false, true), (true, false)] {
            let mut d = stamped_over_cyan(own.clone(), given.cloned(), how);
            d.setup.discard_white_overprint = discards;
            let what = format!("{own:?} given {given:?}, discards {discards}, (in another symbol, stains) {how:?}");
            assert_eq!([has_ink(&d, "Cyan", 20), has_ink(&d, "Magenta", 20)], [leaves_cyan, inks], "{what}: PDF plates");
            let postscript = plan(&d, &PrintOptions { settings: separate.clone(), postscript: true, ..Default::default() }).unwrap();
            let red = render_region(&postscript.plates[0], Rect::new(0.0, 0.0, 200.0, 100.0), 1.0).over_white(20, 25)[0];
            assert_eq!(red < 128, leaves_cyan, "{what}: PostScript Cyan plate");
        }
    }
}

/// How dark the plate of `ink` is at each of `xs`, 25 pt down, from 0 to 255, on a PDF or a PostScript plate.
fn plate_darkness(d: &Document, ink: &str, postscript: bool, xs: [u32; 2]) -> [u8; 2] {
    let opts = PrintOptions { settings: settings(json!({"output": {"mode": "separations"}})), postscript, ..Default::default() };
    let plan = plan(d, &opts).unwrap();
    let sheet = plan.sheets.iter().find(|s| s.ink.as_ref().is_some_and(|i| i.name == ink)).unwrap();
    let page = render_region(&plan.plates[sheet.plate.unwrap()], Rect::new(0.0, 0.0, 200.0, 100.0), 1.0);
    xs.map(|x| 255 - page.over_white(x, 25)[0])
}

/// An overprinting member of a knockout group in a symbol hides the member below it on every plate, in the color
/// that an instance gives it, and the plate shows what is below the group there. An instance in the art of a
/// brush prints as the same instance on the page does.
#[test]
fn recolored_members_of_knockout_groups_hide_those_below_them_in_brush_art() {
    use vectorcraft_doc::{Knockout, NodeId, SymbolOverride};
    let paint = |m: f32, y: f32, k: f32| Paint::solid(Color::cmyk(0.0, m, y, k));
    let (white, magenta, black) = (paint(0.0, 0.0, 0.0), paint(1.0, 0.0, 0.0), paint(0.0, 0.0, 1.0));
    // The ink of the cyan page, and of magenta, over the yellow member.
    for (own, given, [cyan, magenta_ink]) in [
        (&white, Some(&magenta), [true, true]),
        (&magenta, Some(&black), [true, false]),
        (&magenta, Some(&white), [false, false]),
        (&magenta, None, [true, true]),
    ] {
        let mut above = band(0.0, 100.0, own.clone());
        above.appearance.fill_mut().unwrap().overprint = true;
        let mut group = Node::group(NodeId(0), vec![Arc::new(band(0.0, 200.0, paint(0.0, 1.0, 0.0))), Arc::new(above)]);
        group.knockout = Knockout::On;
        let mut inst = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Default::default() });
        inst.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![1], fill: given.cloned(), ..Default::default() }];
        let mut page = over_cyan(vec![inst.clone()]);
        page.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Mark".into(), art: Arc::new(group.clone()) });
        // The unpainted rectangle gives the copy its size.
        let tile = Node::group(NodeId(0), vec![Arc::new(band(0.0, 200.0, Paint::None)), Arc::new(inst)]);
        let brushed = tile_over_cyan(tile, vec![("Mark", group)]);
        for (place, d) in [("page", &page), ("brush", &brushed)] {
            for postscript in [false, true] {
                // Over the yellow member, then beside the member above it.
                let inks = ["Cyan", "Magenta", "Yellow"].map(|ink| plate_darkness(d, ink, postscript, [20, 150]).map(|dark| dark > 127));
                let expected = [[cyan, false], [magenta_ink, false], [false, true]];
                assert_eq!(inks, expected, "{own:?} given {given:?} on the {place}, PostScript {postscript}");
            }
        }
    }
}

/// An instance in a tile that is a knockout group is one element of it: the translucent squares of its symbol
/// show through each other, whether or not they overprint.
#[test]
fn a_recolored_instance_in_a_knockout_tile_of_a_brush_stays_one_element() {
    use vectorcraft_doc::{Knockout, NodeId};
    let paint = |m: f32| Paint::solid(Color::cmyk(0.0, m, 0.0, 0.0));
    for postscript in [false, true] {
        let [plain, overprinting] = [false, true].map(|overprint| {
            let half = |from: f64, to: f64| {
                let mut n = band(from, to, paint(0.0));
                n.opacity = 0.5;
                n.appearance.fill_mut().unwrap().overprint = overprint;
                Arc::new(n)
            };
            let mark = Node::group(NodeId(0), vec![half(0.0, 120.0), half(80.0, 200.0)]);
            let mut inst = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Default::default() });
            inst.appearance.set_fill(paint(1.0));
            let mut tile = Node::group(NodeId(0), vec![Arc::new(band(0.0, 200.0, Paint::None)), Arc::new(inst)]);
            tile.knockout = Knockout::On;
            // At one square, then at both.
            plate_darkness(&tile_over_cyan(tile, vec![("Mark", mark)]), "Magenta", postscript, [20, 100])
        });
        assert!(plain[0] > 64 && plain[1] > plain[0] + 32, "both squares show, PostScript {postscript}: {plain:?}");
        let near = plain.iter().zip(overprinting).all(|(a, b)| a.abs_diff(b) <= 2);
        assert!(near, "PostScript {postscript}: {overprinting:?} with overprints, {plain:?} without");
    }
}

#[test]
fn overprinting_type_in_an_opacity_mask_does_not_darken_on_separations() {
    // Mask art has no inks: an overprinting gray character in an inverted clipping mask keeps its
    // luminance on every plate.
    let style = vectorcraft_doc::CharStyle { fill: Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.5)), overprint_fill: true, ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 60.0), "Hi", style);
    let mut mask = vectorcraft_doc::OpacityMask::new(Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(text))), true);
    mask.invert = true;
    let square = Node::path(
        vectorcraft_doc::NodeId(0),
        shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)),
        Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), Paint::None, 0.0),
    )
    .with_mask(Some(Box::new(mask)));
    let d = over_cyan(vec![square]);
    let bytes = job(&d, json!({"output": {"mode": "separations"}})).bytes;
    assert!(!String::from_utf8_lossy(&bytes).contains("/Darken"), "the mask's character is drawn as it is");
}

/// The missing-pattern warnings of a printed job: that it was left out of plates, and that it
/// was drawn as gray.
fn missing_pattern_warnings(r: &PrintReport) -> (bool, bool) {
    let any = |s: &str| r.warnings.iter().any(|w| w.contains(s));
    (any("missing pattern are left out of plates"), any("missing patterns are exported as mid-grey"))
}

/// A missing pattern is mid-gray on a composite page. On a plate, where gray is the plate's own
/// ink, its fills, strokes and characters are left out.
#[test]
fn a_missing_pattern_puts_no_ink_on_separations() {
    let missing = || Paint::Pattern { pattern: "gone".into(), xf: craft_geom::Affine::IDENTITY };
    let square = |x: f64, fill: Paint, stroke: Paint| {
        Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(x, 10.0, x + 50.0, 60.0)), Appearance::basic(fill, stroke, 4.0))
    };
    let style = vectorcraft_doc::CharStyle { fill: missing(), ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 90.0), "Hi", style);
    let text = Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(text)));
    let d = over_cyan(vec![square(10.0, missing(), Paint::None), square(110.0, Paint::None, missing()), text]);
    // The mid-gray fills, strokes and characters that print.
    let grays = |r: &PrintReport| {
        let mut count = 0;
        let mut look = |p: &Paint| count += usize::from(p.color().is_some_and(|c| (100..156).contains(&c.to_rgba8(1.0)[1])));
        import(&r.bytes).unwrap().walk(|n| {
            n.appearance.items.iter().for_each(|i| look(i.paint()));
            if let NodeKind::Text(t) = &n.kind {
                t.runs.iter().for_each(|run| look(&run.style.fill));
            }
        });
        count
    };
    let composite = job(&d, json!({}));
    assert!(grays(&composite) >= 3, "the fill, the stroke and the type: {}", grays(&composite));
    assert_eq!(missing_pattern_warnings(&composite), (false, true), "{:?}", composite.warnings);
    let plates = job(&d, json!({"output": {"mode": "separations"}}));
    assert_eq!(grays(&plates), 0);
    assert_eq!(missing_pattern_warnings(&plates), (true, false), "{:?}", plates.warnings);
}

/// A missing pattern in the tile of a scaled pattern is left out of plates too, whether the scaled
/// one is written as a tiling pattern or as tile instances.
#[test]
fn a_missing_pattern_in_a_tile_puts_no_ink_on_separations() {
    let missing = Paint::Pattern { pattern: "gone".into(), xf: craft_geom::Affine::IDENTITY };
    let square = |side: f64, fill: Paint| {
        Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), Appearance::basic(fill, Paint::None, 0.0))
    };
    // The second placement is past the PDF number limits, a whole number of tiles away.
    for at in [0.0, 2e9] {
        let xf = craft_geom::Affine::translate((at, 0.0)) * craft_geom::Affine::scale(4.0);
        let mut d = over_cyan(vec![square(80.0, Paint::Pattern { pattern: "Tile".into(), xf })]);
        let mut tile = vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(square(5.0, missing.clone()))]);
        tile.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        d.patterns.push(tile);
        for (settings, expected) in [(json!({}), (false, true)), (json!({"output": {"mode": "separations"}}), (true, false))] {
            let r = job(&d, settings);
            assert_eq!(missing_pattern_warnings(&r), expected, "placed at {at}: {:?}", r.warnings);
        }
    }
}

/// A color glyph paints itself, so it prints on every plate when its characters' fill is a missing
/// pattern.
#[test]
fn a_color_glyph_with_a_missing_pattern_fill_prints_on_separations() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_family, colour_bitmap_font};

    vectorcraft_text::FontDb::global().add_font(colour_bitmap_font(true).unwrap());
    let fill = Paint::Pattern { pattern: "gone".into(), xf: craft_geom::Affine::IDENTITY };
    let style = vectorcraft_doc::CharStyle { font_family: colour_bitmap_family(true).into(), size: 40.0, fill, ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 60.0), &COLOUR_CHAR.to_string(), style);
    let d = over_cyan(vec![Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(text)))]);
    let r = job(&d, json!({"output": {"mode": "separations"}}));
    let mut images = 0;
    import(&r.bytes).unwrap().walk(|n| images += usize::from(matches!(n.kind, NodeKind::Image(_))));
    assert_eq!(images, r.pages, "the glyph's image on each plate");
}

/// Mask art has no inks, so a missing pattern in an opacity mask keeps its gray on every plate.
#[test]
fn a_missing_pattern_in_an_opacity_mask_stays_gray_on_separations() {
    let square = |paint: Paint| {
        Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), Appearance::basic(paint, Paint::None, 0.0))
    };
    let mask = square(Paint::Pattern { pattern: "gone".into(), xf: craft_geom::Affine::IDENTITY });
    let masked = square(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0))).with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true))));
    let r = job(&over_cyan(vec![masked]), json!({"output": {"mode": "separations"}}));
    assert_eq!(missing_pattern_warnings(&r), (false, true), "{:?}", r.warnings);
}

#[test]
fn a_spot_psd_masks_by_composite_luminance_on_a_printed_plate() {
    use vectorcraft_doc::separated::{InkPlate, Separated};

    let mut d = Document::new_with_mode(100.0, 100.0, vectorcraft_doc::ColorMode::Cmyk);
    d.swatches.push(Swatch { name: "Varnish".into(), paint: Paint::solid(Color::WHITE), global: true, spot: true });
    let s = Separated::new(1, 1, vec![InkPlate { name: "Varnish".into(), cmyk: [0.0; 4], data: vec![255] }]).unwrap();
    d.images.insert("spot".into(), vectorcraft_doc::ImageBlob::psd_separated_tiff(&s, None, None, None).unwrap());
    let image = |id, x| {
        Node::new(
            id,
            NodeKind::Image(Box::new(vectorcraft_doc::ImageObject {
                key: "spot".into(),
                width: 1,
                height: 1,
                xf: craft_geom::Affine::translate((x, 10.0)) * craft_geom::Affine::scale(20.0),
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        )
    };
    let l = d.layers[0].id;
    let art = image(d.alloc_id(), 10.0);
    d.insert(Some(l), 0, art).unwrap();
    let mask = vectorcraft_doc::OpacityMask::new(image(d.alloc_id(), 40.0), true);
    let varnish = Paint::Solid { color: Color::WHITE, swatch: Some("Varnish".into()), tint: 1.0 };
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(40.0, 10.0, 60.0, 30.0)), Appearance::basic(varnish, Paint::None, 0.0))
        .with_mask(Some(Box::new(mask)));
    d.insert(Some(l), 1, art).unwrap();
    let inks = ["Cyan", "Magenta", "Yellow", "Black"].map(|name| json!({"name": name, "print": false}));
    let set = json!({
        "placement": {"origin": "topLeft"}, "autoRotate": false,
        "output": {"mode": "separations", "inks": inks}
    });
    let printed = job(&d, set);
    assert_eq!(printed.pages, 1);
    let back = import(&printed.bytes).unwrap();
    let plate = render_region(&back, back.artboards[0].rect, 1.0);
    assert_eq!(plate.over_white(20, 20), [0; 3], "the PSD's varnish plate prints");
    assert_eq!(plate.over_white(50, 20), [0; 3], "the same PSD used as a white mask reveals the art");
    assert_eq!(plate.over_white(75, 20), [255; 3], "the paper is white outside the art");
}

#[test]
fn rgb_mask_art_does_not_count_as_rgb_ink_in_print_separations() {
    let mut d = Document::new_with_mode(100.0, 100.0, vectorcraft_doc::ColorMode::Cmyk);
    let r = Rect::new(10.0, 10.0, 30.0, 30.0);
    let shape = |id, color| Node::path(id, shapes::rectangle(r), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
    let mask = vectorcraft_doc::OpacityMask::new(shape(d.alloc_id(), Color::rgb(0.2, 0.4, 0.8)), true);
    let art = shape(d.alloc_id(), Color::cmyk(0.0, 0.0, 0.0, 1.0)).with_mask(Some(Box::new(mask)));
    d.insert(Some(d.layers[0].id), 0, art).unwrap();
    let printed = job(&d, json!({"output": {"mode": "separations"}}));
    assert!(printed.warnings.iter().all(|w| !w.contains("rich blacks")), "{:?}", printed.warnings);
}

#[test]
fn an_image_in_an_opacity_mask_masks_alike_on_every_plate() {
    check_image_in_opacity_mask(false);
    check_image_in_opacity_mask(true);
}

fn check_image_in_opacity_mask(color_masked: bool) {
    use vectorcraft_doc::color_mask::{ColorMask, MaskBackground, MaskMatch};

    let image = vectorcraft_doc::ImageObject {
        key: "mask".into(),
        width: 2,
        height: 1,
        xf: craft_geom::Affine::translate((0.0, 0.0)) * craft_geom::Affine::scale_non_uniform(50.0, 100.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut mask = Node::new(vectorcraft_doc::NodeId(0), NodeKind::Image(Box::new(image)));
    mask.extras_mut().pixelated = true;
    let left = if color_masked { 128 } else { 0 };
    if color_masked {
        mask.extras_mut().color_mask = Some(Box::new(ColorMask {
            key: "shown".into(),
            from: "mask".into(),
            background: MaskBackground::Colors,
            colors: vec![[left; 3]],
            contiguous: false,
            measure: MaskMatch::Distance,
            tolerance: 0.0,
            softness: 0.0,
        }));
    }
    let square = Node::path(
        vectorcraft_doc::NodeId(0),
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
        Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), Paint::None, 0.0),
    )
    .with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true))));
    let mut d = over_cyan(vec![square]);
    let mut png = Vec::new();
    image::GrayImage::from_raw(2, 1, vec![left, 255]).unwrap().write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    d.images.insert("mask".into(), vectorcraft_doc::ImageBlob::png(png));
    if color_masked {
        let mut png = Vec::new();
        image::GrayAlphaImage::from_raw(2, 1, vec![left, 0, 255, 255])
            .unwrap()
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        d.images.insert("shown".into(), vectorcraft_doc::ImageBlob::png(png));
    }
    let plan = plan(&d, &PrintOptions { settings: settings(json!({"output": {"mode": "separations"}})), ..Default::default() }).unwrap();
    let drawn: Vec<[u8; 2]> = plan
        .plates
        .iter()
        .map(|p| {
            let img = render_region(p, Rect::new(0.0, 0.0, 200.0, 100.0), 1.0);
            [10, 90].map(|x| img.over_white(x, 50)[0])
        })
        .collect();
    let (ink, none) = (0, 255);
    assert_eq!(
        drawn[..4],
        [[ink, none], [none, ink], [none, ink], [none, none]],
        "the square is hidden on the left and knocks out cyan on the right (color mask: {color_masked})"
    );
}

/// A 100 pt CMYK document with spot swatch `Gold` and a square filled with gradient `g`.
fn gold_gradient_doc(g: GradientPaint) -> Document {
    let mut d = doc(100.0, 100.0, &[(Rect::new(0.0, 0.0, 50.0, 50.0), Paint::Gradient(Box::new(g)))]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)), global: true, spot: true });
    d
}

/// The grey of each plate of a separation of `d` (job options `v`), in percent: of the first
/// gradient stop, and of the first freeform point when there is one. No plate keeps a link or
/// process plates.
fn gradient_plates(d: &Document, v: serde_json::Value) -> Vec<(f32, Option<f32>)> {
    let opts = PrintOptions { settings: settings(v), ..Default::default() };
    let gray = |c: &Color| match c {
        Color::Gray { k } => (k * 100.0).round(),
        c => panic!("{c:?}"),
    };
    let plan = plan(d, &opts).unwrap();
    plan.plates
        .iter()
        .map(|p| {
            let mut found = vec![];
            p.walk(|n| {
                if let Some(Paint::Gradient(g)) = n.appearance.fill().map(|f| &f.paint) {
                    let s = &g.gradient.stops[0];
                    assert_eq!((s.swatch.as_deref(), s.tint, s.plates), (None, 1.0, None), "the stop is unlinked");
                    found.push((gray(&s.color), g.freeform.as_ref().and_then(|f| f.points.first()).map(|q| gray(&q.color))));
                }
            });
            assert_eq!(found.len(), 1);
            found[0]
        })
        .collect()
}

#[test]
fn a_spot_gradient_stop_prints_its_process_plates() {
    let mut mixed = GradientStop::new(0.0, Color::cmyk(0.25, 0.1, 0.8, 0.05));
    (mixed.swatch, mixed.tint, mixed.plates) = (Some("Gold".into()), 0.5, Some([0.25, 0.0, 0.4, 0.0]));
    let g = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![mixed, GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 0.0))]));
    let d = gold_gradient_doc(g);
    let first = |v| gradient_plates(&d, v).into_iter().map(|(s, _)| s).collect::<Vec<_>>();
    assert_eq!(first(json!({"output": {"mode": "separations"}})), [25.0, 0.0, 40.0, 0.0, 50.0], "Cyan, Magenta, Yellow, Black, Gold");
    // Spots as process: the plates layered with the gold tint's process inks (0, 10, 40, 5).
    assert_eq!(first(json!({"output": {"mode": "separations", "spotsToProcess": true}})), [25.0, 10.0, 64.0, 5.0]);
    // Gold converted on its own: the same.
    assert_eq!(first(json!({"output": {"mode": "separations", "inks": [{"name": "Gold", "convertToProcess": true}]}})), [25.0, 10.0, 64.0, 5.0]);
}

#[test]
fn a_spot_gradient_stop_whose_tint_is_not_a_number_prints_no_spot_ink() {
    let mut mixed = GradientStop::new(0.0, Color::cmyk(0.25, 0.1, 0.8, 0.05));
    (mixed.swatch, mixed.tint, mixed.plates) = (Some("Gold".into()), f32::NAN, Some([0.25, 0.0, 0.4, 0.0]));
    let g = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![mixed, GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 0.0))]));
    let d = gold_gradient_doc(g);
    let first = |v| gradient_plates(&d, v).into_iter().map(|(s, _)| s).collect::<Vec<_>>();
    assert_eq!(first(json!({"output": {"mode": "separations"}})), [25.0, 0.0, 40.0, 0.0, 0.0], "Cyan, Magenta, Yellow, Black, Gold");
    assert_eq!(first(json!({"output": {"mode": "separations", "spotsToProcess": true}})), [25.0, 0.0, 40.0, 0.0]);
}

#[test]
fn a_freeform_gradients_points_separate_into_plates() {
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Freeform, vec![GradientStop::new(0.0, Color::cmyk(0.0, 0.0, 0.0, 1.0))]));
    let point = FreeformPoint::new(craft_geom::Point::new(25.0, 25.0), Color::cmyk(0.0, 0.6, 0.0, 0.0));
    g.freeform = Some(Freeform { points: vec![point], ..Default::default() });
    let d = gold_gradient_doc(g);
    let set = json!({"output": {"mode": "separations"}});
    let points = gradient_plates(&d, set.clone()).into_iter().map(|(_, p)| p).collect::<Vec<_>>();
    assert_eq!(points, [Some(0.0), Some(60.0), Some(0.0), Some(0.0), Some(0.0)], "the point's magenta, on its plate only");
    // Each plate draws the square in the grey of the point's ink on it.
    let plan = plan(&d, &PrintOptions { settings: settings(set), ..Default::default() }).unwrap();
    let drawn: Vec<u8> = plan.plates.iter().map(|p| render_region(p, Rect::new(0.0, 0.0, 50.0, 50.0), 1.0).over_white(25, 25)[0]).collect();
    for (plate, (v, ink)) in drawn.iter().zip([0.0, 0.6, 0.0, 0.0, 0.0]).enumerate() {
        assert!((f32::from(*v) - 255.0 * (1.0 - ink)).abs() <= 3.0, "plate {plate}: {drawn:?}");
    }
}

#[test]
fn preview_marks_follow_the_listed_sheet_when_printing_in_reverse() {
    let mut d = Document::new(300.0, 100.0);
    let mut second = artboard(2, 400.0);
    second.rect = Rect::new(400.0, 0.0, 500.0, 300.0);
    d.artboards.push(second);
    for reverse in [false, true] {
        let set = settings(json!({"media": "letter", "reverse": reverse, "marks": {"trim": true}}));
        let preview = crate::print::preview(&d, &set).unwrap();
        let [first, second] = &preview.sheets[..] else { panic!("expected two sheets") };
        assert_ne!(first.orientation, second.orientation);
        for (index, sheet) in [first, second].into_iter().enumerate() {
            let marks = crate::print::preview_marks(&d, &set, index).unwrap().expect("trim marks for the listed sheet");
            assert_eq!((marks.paper.width(), marks.paper.height()), (sheet.width, sheet.height), "sheet {index}, reverse={reverse}");
        }
    }
}

#[test]
fn trim_marks_surround_the_artboard_on_the_paper() {
    let d = doc(200.0, 100.0, &[(Rect::new(0.0, 0.0, 200.0, 100.0), rgb(1.0, 0.0, 0.0))]);
    let r = job(&d, json!({"marks": {"trim": true}, "autoRotate": false}));
    let pdf = info(&r.bytes, None).unwrap();
    let trim = pdf.pages[0].boxes.iter().find(|(c, _)| *c == CropTo::Trim).unwrap().1;
    assert_eq!((trim.width().round(), trim.height().round()), (200.0, 100.0), "the TrimBox is the artboard on the paper");
    let back = import(&r.bytes).unwrap();
    let ab = Rect::new(206.0, 346.0, 406.0, 446.0) + back.artboards[0].rect.origin().to_vec2();
    let mut marks = vec![];
    back.walk(|n| {
        if n.appearance.stroke().is_some_and(|s| s.paint.is_registration())
            && let Some(b) = n.path_data().and_then(|p| p.bounds())
        {
            marks.push(b);
        }
    });
    assert_eq!(marks.len(), 8);
    assert!(marks.iter().all(|m| m.intersect(ab.inflate(-0.5, -0.5)).area() <= 0.0 && ab.inflate(40.0, 40.0).contains_rect(*m)), "{marks:?}");
    // The document's bleed by default: the BleedBox is the artboard grown by it.
    let mut bled = d.clone();
    bled.setup.bleed = [9.0; 4];
    let pdf = info(&job(&bled, json!({"autoRotate": false})).bytes, None).unwrap();
    let bleed = pdf.pages[0].boxes.iter().find(|(c, _)| *c == CropTo::Bleed).unwrap().1;
    assert_eq!((bleed.width().round(), bleed.height().round()), (218.0, 118.0));
    let pdf = info(&job(&bled, json!({"autoRotate": false, "bleed": {"useDocument": false}})).bytes, None).unwrap();
    let bleed = pdf.pages[0].boxes.iter().find(|(c, _)| *c == CropTo::Bleed).unwrap().1;
    assert_eq!((bleed.width().round(), bleed.height().round()), (200.0, 100.0));
}

#[test]
fn turns_mirror_and_negative() {
    let d = doc(100.0, 100.0, &[(Rect::new(0.0, 0.0, 50.0, 100.0), rgb(1.0, 0.0, 0.0))]);
    let first = |v| pages(&job(&d, v).bytes).remove(0);
    let with = |k: &str, v| {
        let mut s = json!({"placement": {"origin": "topLeft"}, "autoRotate": false});
        s[k] = v;
        s
    };
    assert!(near(first(with("output", json!({"emulsion": "down"}))).1[0].0, Rect::new(562.0, 0.0, 612.0, 100.0)), "mirrored");
    assert!(near(first(with("orientation", json!("portraitFlipped"))).1[0].0, Rect::new(562.0, 692.0, 612.0, 792.0)), "upside down");
    assert_eq!(first(with("orientation", json!("landscape"))).0, (792.0, 612.0));
    let p = first(with("transverse", json!(true)));
    assert_eq!(p.0, (792.0, 612.0), "a quarter turn");
    assert!(near(p.1[0].0, Rect::new(692.0, 0.0, 792.0, 50.0)), "{:?}", p.1);
    // A negative: black paper, the red square cyan.
    let back = import(&job(&d, with("output", json!({"image": "negative"}))).bytes).unwrap();
    let img = render_region(&back, back.artboards[0].rect, 1.0);
    assert_eq!(img.over_white(300, 300), [0, 0, 0]);
    let c = img.over_white(25, 50);
    assert!(c[0] < 10 && c[1] > 245 && c[2] > 245, "{c:?}");
}

#[test]
fn for_a_printer_landscape_pages_print_upright_turned_anticlockwise() {
    let d = doc(100.0, 100.0, &[(Rect::new(0.0, 0.0, 50.0, 100.0), rgb(1.0, 0.0, 0.0))]);
    let s = json!({"placement": {"origin": "topLeft"}, "autoRotate": false, "orientation": "landscape"});
    let spooled = |v| {
        let opts = PrintOptions { settings: settings(v), created: Some(1_791_200_000), uncompressed: true, for_printer: true, ..Default::default() };
        pages(&print(&d, &opts).unwrap().bytes).remove(0)
    };
    // Saved, the page stays landscape.
    assert_eq!(pages(&job(&d, s.clone()).bytes)[0].0, (792.0, 612.0));
    // For a printer, Letter upright: the art's top at the paper's left edge, its left half at the bottom.
    let p = spooled(s.clone());
    assert_eq!(p.0, (612.0, 792.0));
    assert!(near(p.1[0].0, Rect::new(0.0, 742.0, 100.0, 792.0)), "{:?}", p.1);
    // A portrait page and a transverse one (already upright) don't turn.
    let p = spooled(json!({"placement": {"origin": "topLeft"}, "autoRotate": false}));
    assert_eq!(p.0, (612.0, 792.0));
    assert!(near(p.1[0].0, Rect::new(0.0, 0.0, 50.0, 100.0)), "{:?}", p.1);
    let mut t = s;
    t["transverse"] = json!(true);
    assert_eq!(spooled(t).0, (612.0, 792.0));
    // Transverse in Portrait is wide on purpose: it stays wide.
    assert_eq!(spooled(json!({"autoRotate": false, "transverse": true})).0, (792.0, 612.0));
}

#[test]
fn for_a_printer_paper_wide_in_portrait_stays_as_it_is() {
    // A 4 × 2 in label in Portrait: the queue's media is wide too.
    let d = doc(288.0, 144.0, &[(Rect::new(0.0, 0.0, 144.0, 144.0), rgb(1.0, 0.0, 0.0))]);
    let v =
        json!({"media": "custom", "width": 288, "height": 144, "orientation": "portrait", "autoRotate": false, "placement": {"origin": "topLeft"}});
    let opts = PrintOptions { settings: settings(v), uncompressed: true, for_printer: true, ..Default::default() };
    let p = pages(&print(&d, &opts).unwrap().bytes).remove(0);
    assert_eq!(p.0, (288.0, 144.0));
    assert!(near(p.1[0].0, Rect::new(0.0, 0.0, 144.0, 144.0)), "{:?}", p.1);
}

#[test]
fn for_a_printer_a_tall_artboard_turns_onto_wide_paper() {
    // A 2 × 4 in artboard on a 4 × 2 in label, turned by Auto-Rotate or by Landscape, its top 60 pt red.
    let d = doc(144.0, 288.0, &[(Rect::new(0.0, 0.0, 144.0, 60.0), rgb(1.0, 0.0, 0.0))]);
    for turn in [json!({"autoRotate": true}), json!({"autoRotate": false, "orientation": "landscape"})] {
        let mut v = json!({"media": "custom", "width": 288, "height": 144, "placement": {"origin": "topLeft"}});
        v.as_object_mut().unwrap().extend(turn.as_object().unwrap().clone());
        let opts = PrintOptions { settings: settings(v.clone()), uncompressed: true, for_printer: true, ..Default::default() };
        let p = pages(&print(&d, &opts).unwrap().bytes).remove(0);
        assert_eq!(p.0, (288.0, 144.0), "{turn}");
        // The art's top is at the paper's left edge.
        assert!(near(p.1[0].0, Rect::new(0.0, 0.0, 60.0, 144.0)), "{turn}: {:?}", p.1);
        // Saved to a file, the page stays tall.
        assert_eq!(pages(&job(&d, v).bytes)[0].0, (144.0, 288.0), "{turn}");
    }
}

#[test]
fn for_a_printer_auto_rotated_artboards_all_print_upright() {
    // A wide artboard and a tall one, the paper turned to each.
    let mut d = doc(100.0, 100.0, &[(Rect::new(0.0, 0.0, 10.0, 10.0), rgb(1.0, 0.0, 0.0))]);
    let mut wide = artboard(1, 0.0);
    wide.rect = Rect::new(0.0, 0.0, 300.0, 100.0);
    let mut tall = artboard(2, 400.0);
    tall.rect = Rect::new(400.0, 0.0, 500.0, 300.0);
    d.artboards = vec![wide, tall];
    let set = settings(json!({"autoRotate": true}));
    let saved = print(&d, &PrintOptions { settings: set.clone(), ..Default::default() }).unwrap();
    let sizes = |bytes: &[u8]| pages(bytes).into_iter().map(|p| p.0).collect::<Vec<_>>();
    assert_eq!(sizes(&saved.bytes), [(792.0, 612.0), (612.0, 792.0)]);
    let spooled = print(&d, &PrintOptions { settings: set, for_printer: true, ..Default::default() }).unwrap();
    assert_eq!(sizes(&spooled.bytes), [(612.0, 792.0), (612.0, 792.0)]);
}

#[test]
fn golden_page_one() {
    // 300 × 200: red left half, blue right half, a black frame; on Letter, turned landscape,
    // centred at 100%, with trim marks and registration targets.
    let mut d =
        doc(300.0, 200.0, &[(Rect::new(0.0, 0.0, 150.0, 200.0), rgb(1.0, 0.0, 0.0)), (Rect::new(150.0, 0.0, 300.0, 200.0), rgb(0.0, 0.0, 1.0))]);
    let layer = d.default_layer().unwrap();
    let id = d.alloc_id();
    d.insert(
        Some(layer),
        2,
        Node::path(id, shapes::rectangle(Rect::new(10.0, 10.0, 290.0, 190.0)), Appearance::basic(Paint::None, rgb(0.0, 0.0, 0.0), 4.0)),
    )
    .unwrap();
    let r = job(&d, json!({"marks": {"trim": true, "registration": true, "weight": 2}}));
    let back = import(&r.bytes).unwrap();
    let page = back.artboards[0].rect;
    assert_eq!((page.width(), page.height()), (792.0, 612.0));
    let img = render_region(&back, page, 1.0);
    let (x, y) = (246, 206);
    for (px, py, want) in [
        (x + 75, y + 100, [255, 0, 0]),
        (x + 225, y + 100, [0, 0, 255]),
        (x + 10, y + 100, [0, 0, 0]),
        (x + 150, y + 10, [0, 0, 0]),
        (40, 40, [255, 255, 255]),
        (x - 3, y + 100, [255, 255, 255]),
        // A trim mark along the top edge, left of the corner past the 6 pt offset.
        (x - 12, y, [0, 0, 0]),
    ] {
        let c = img.over_white(px, py);
        // test-lint: allow all-unguarded c and want are [u8; 3]
        assert!(c.iter().zip(want).all(|(a, b)| a.abs_diff(b) < 40), "({px}, {py}): {c:?} vs {want:?}");
    }
}

/// Separations go through the document's colour spaces: the CMYK profile assigned to it, not the
/// working one (a document opened again in a new session keeps its profile, while the working
/// spaces go back to the defaults).
#[test]
fn separations_use_the_cmyk_profile_assigned_to_the_document() {
    let mut d = doc(100.0, 100.0, &[(Rect::new(0.0, 0.0, 50.0, 50.0), rgb(0.5, 0.5, 0.5))]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    // The cyan of the grey square, in percent.
    let cyan = |d: &Document| -> f32 {
        let p = pages(&job(d, json!({"output": {"mode": "separations"}})).bytes);
        match p[0].1.iter().find(|(b, _)| (b.width() - 50.0).abs() < 1.0).and_then(|(_, p)| p.color()) {
            Some(Color::Gray { k }) => (k * 100.0).round(),
            c => panic!("{c:?}"),
        }
    };
    let working = cyan(&d);
    assert!(working > 0.0, "the working CMYK profile separates grey into four inks: cyan {working}");
    d.color_profiles.cmyk = Some(vectorcraft_color::cms::DEVICE_CMYK.into());
    assert_eq!(cyan(&d), 0.0, "Device CMYK puts a neutral grey on the black plate only");
}

#[test]
fn composite_print_converts_with_the_retained_printer_profile() {
    use vectorcraft_color::cms;

    let d = doc(100.0, 100.0, &[(Rect::new(10.0, 10.0, 90.0, 90.0), rgb(1.0, 0.0, 0.0))]);
    let name = "PDF Print Test Printer";
    let register = |builtin| cms::register_icc(&cms::icc_bytes(builtin).unwrap(), Some(name.into())).unwrap();
    let settings = json!({"color": {"profile": name, "preserveNumbers": false}});
    cms::with_active(Arc::new(cms::Cms::default()), || {
        register(cms::DISPLAY_P3);
        let before = pages(&job(&d, settings.clone()).bytes);
        let retained = cms::RetainedProfile::resolve(name).unwrap();

        register(cms::SRGB);
        let replacement = pages(&job(&d, settings.clone()).bytes);
        let deferred = cms::RetainedProfile::with_lookups(vec![retained], || pages(&job(&d, settings).bytes));
        assert!(cms::unregister_icc(name));

        assert_ne!(before, replacement, "the two profiles produce different output colors");
        assert_eq!(deferred, before, "the job converts with the original profile");
    });
}

/// PDF print embeds font subsets (where the font's license allows it) whatever Fonts says: None
/// and Complete get a note in the print
/// and its preview, Subset none. PostScript output, which follows Fonts, gets none.
#[test]
fn non_subset_font_choices_report_pdf_subset_output() {
    let d = doc(200.0, 100.0, &[(Rect::new(10.0, 10.0, 60.0, 60.0), rgb(1.0, 0.0, 0.0))]);
    for (fonts, label) in [("none", Some("None")), ("subset", None), ("complete", Some("Complete"))] {
        let v = json!({"graphics": {"fonts": fonts}});
        let note = |notes: &[String]| notes.iter().filter(|n| n.starts_with("PDF print embeds subsets")).cloned().collect::<Vec<_>>();
        let want: Vec<String> = label
            .map(|l| {
                format!("PDF print embeds subsets of the fonts whose licenses allow it and draws the others as outlines: Fonts: {l} applies to PostScript output")
            })
            .into_iter()
            .collect();
        assert_eq!(note(&job(&d, v.clone()).setting_notes), want, "{fonts}");
        assert_eq!(note(&preview(&d, &settings(v.clone())).unwrap().setting_notes), want, "{fonts}");
        let plan = plan(&d, &PrintOptions { settings: settings(v), postscript: true, ..Default::default() }).unwrap();
        assert!(note(&plan.setting_notes).is_empty(), "{fonts}: {:?}", plan.setting_notes);
    }
}

#[test]
fn ppd_region_fit_matches_square_paper_layout_and_rejects_blocked_area() {
    let doc = Document::new(300.0, 200.0);
    let region = Rect::new(0.0, 0.0, 300.0, 200.0);
    for orientation in [Orientation::Portrait, Orientation::Landscape] {
        for transverse in [false, true] {
            let set = PrintSettings {
                media: Media::Custom,
                width: 600.0,
                height: 600.0,
                auto_rotate: false,
                orientation,
                transverse,
                imageable: Some([10.0, 20.0, 30.0, 40.0]),
                scaling: PrintScaling::Fit,
                ..Default::default()
            };
            let scale = crate::print_region_scale(&doc, &set, region).unwrap();
            let turned = (orientation == Orientation::Landscape) != transverse;
            let width = if turned { 540.0 } else { 560.0 };
            let height = if turned { 560.0 } else { 540.0 };
            // Transverse turns the printable rectangle back into the artwork's coordinates.
            let (w, h) = if transverse { (height, width) } else { (width, height) };
            assert!((scale.0 - (w / 300.0_f64).min(h / 200.0_f64)).abs() < 1e-9);
            let blocked = PrintSettings { imageable: Some([600.0; 4]), ..set };
            assert!(crate::print_region_scale(&doc, &blocked, region).is_none());
        }
    }
}

#[test]
fn ppd_square_layout_rotates_edges_for_orientation_and_transverse() {
    let doc = Document::new(300.0, 200.0);
    for (orientation, transverse, expected) in [
        (Orientation::Portrait, false, [10.0, 20.0, 570.0, 560.0]),
        (Orientation::Landscape, false, [40.0, 10.0, 580.0, 570.0]),
        (Orientation::Portrait, true, [40.0, 10.0, 580.0, 570.0]),
        (Orientation::Landscape, true, [10.0, 20.0, 570.0, 560.0]),
    ] {
        let set = PrintSettings {
            media: Media::Custom,
            width: 600.0,
            height: 600.0,
            auto_rotate: false,
            orientation,
            transverse,
            imageable: Some([10.0, 20.0, 30.0, 40.0]),
            ..Default::default()
        };
        let pv = crate::preview(&doc, &set).unwrap();
        assert_eq!(pv.sheets[0].imageable, expected, "{orientation:?}, {transverse}");
    }
}

#[test]
fn review_sampled_repeater_color_is_judged_before_black_overprint() {
    use vectorcraft_doc::repeater::{BackdropMode, BackdropSample};
    use vectorcraft_doc::{NodeId, RepeatKind, RepeatSpec, Symbol};
    let art = Arc::new(Node::path(
        NodeId(1),
        shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)),
        Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0),
    ));
    let symbol = Arc::new(Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Black".into(), xf: Default::default() }));
    let boundary = Arc::new(Node::path(NodeId(3), shapes::rectangle(Rect::new(10.0, 15.0, 30.0, 35.0)), Appearance::default_art()));
    let mut spec = RepeatSpec::repeater(vec![symbol], boundary);
    let RepeatKind::Repeater(g) = &mut spec.kind else { panic!("grid") };
    g.clipped = false;
    g.fixed_tile_count = true;
    g.backdrop.colorizer = BackdropMode::BackdropContent;
    g.backdrop.sample = Some(Arc::new(BackdropSample::new(1, 1, kurbo::Affine::scale(100.0), vec![[255, 0, 0]]).unwrap()));
    let mut d = over_cyan(vec![Node::new(NodeId(4), NodeKind::Repeat(spec))]);
    d.symbols.push(Symbol { name: "Black".into(), dynamic: false, art });
    for overprint_black in [true, false] {
        let opts =
            PrintOptions { settings: settings(json!({"output":{"mode":"separations","overprintBlack":overprint_black}})), ..Default::default() };
        let p = plan(&d, &opts).unwrap();
        let region = Rect::new(0.0, 0.0, 200.0, 100.0);
        let cyan = render_region(&p.plates[0], region, 1.0);
        let magenta = render_region(&p.plates[1], region, 1.0);
        assert!(cyan.over_white(20, 25)[0] > 200, "generated red knocks out cyan with Overprint Black {overprint_black}");
        assert!(magenta.over_white(20, 25)[0] < 150, "the red copy deposits magenta with Overprint Black {overprint_black}");
    }
}

#[test]
fn sampled_type_path_fill_and_stroke_separate_into_plate_coverage() {
    use vectorcraft_doc::repeater::{BackdropMode, BackdropSample};
    use vectorcraft_doc::{CharStyle, NodeId, RepeatKind, RepeatSpec, TextKind, TextObject};

    let frame = shapes::rectangle(Rect::new(10.0, 15.0, 30.0, 35.0));
    let mut text = TextObject::point(kurbo::Point::ZERO, "", CharStyle::default());
    text.kind = TextKind::Area { frame: frame.clone() };
    text.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 4.0)));
    let boundary = Arc::new(Node::path(NodeId(2), frame, Appearance::default_art()));
    let source = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(text))));
    let mut spec = RepeatSpec::repeater(vec![source], boundary);
    let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("grid") };
    grid.clipped = false;
    grid.fixed_tile_count = true;
    grid.backdrop.colorizer = BackdropMode::BackdropContent;
    grid.backdrop.sample = Some(Arc::new(BackdropSample::new(1, 1, kurbo::Affine::scale(100.0), vec![[255, 0, 0]]).unwrap()));
    let doc = over_cyan(vec![Node::new(NodeId(3), NodeKind::Repeat(spec))]);
    let set = settings(json!({"output":{"mode":"separations"}}));
    let cyan = crate::print::plate_document(&doc, &set, "Cyan");
    let magenta = crate::print::plate_document(&doc, &set, "Magenta");
    let paints = |plate: &Document| {
        let mut paints = vec![];
        plate.walk(|node| {
            if let NodeKind::Text(text) = &node.kind
                && let Some(frame) = text.type_path_appearance()
            {
                paints.extend([frame.fill().unwrap().paint.color().unwrap(), frame.stroke().unwrap().paint.color().unwrap()]);
            }
        });
        paints
    };
    let cyan = paints(&cyan);
    let magenta = paints(&magenta);
    assert!(!cyan.is_empty());
    assert_eq!(cyan.len(), magenta.len());
    assert_ne!(cyan, magenta);
    assert!(cyan.into_iter().chain(magenta).all(|color| matches!(color, Color::Gray { .. })));
}

#[test]
fn review_separation_preserves_enclosing_repeat_layout() {
    use vectorcraft_doc::repeater::{BackdropMode, BackdropSample};
    use vectorcraft_doc::{NodeId, RepeatKind, RepeatSpec, Symbol};

    let rect = |id, r| Arc::new(Node::path(NodeId(id), shapes::rectangle(r), Appearance::default_art()));
    let mut inner = RepeatSpec::repeater(vec![rect(10, Rect::new(-4.0, -4.0, 4.0, 4.0))], rect(11, Rect::new(8.0, -4.0, 16.0, 4.0)));
    let RepeatKind::Repeater(grid) = &mut inner.kind else { panic!("grid") };
    grid.clipped = false;
    grid.fixed_tile_count = true;
    (grid.space_x, grid.space_y) = (0.0, 0.0);
    grid.backdrop.colorizer = BackdropMode::BackdropContent;
    grid.backdrop.sample =
        Some(Arc::new(BackdropSample::new(1, 1, kurbo::Affine::new([100.0, 0.0, 0.0, 100.0, -50.0, -50.0]), vec![[255, 0, 0]]).unwrap()));
    let symbol = Symbol { name: "Sampled".into(), dynamic: false, art: Arc::new(Node::new(NodeId(12), NodeKind::Repeat(inner))) };
    let instance = Arc::new(Node::new(NodeId(13), NodeKind::SymbolInstance { symbol: symbol.name.clone(), xf: Default::default() }));
    let mut outer = RepeatSpec::repeater(vec![instance], rect(14, Rect::new(20.0, 15.0, 60.0, 35.0)));
    let RepeatKind::Repeater(grid) = &mut outer.kind else { panic!("grid") };
    grid.clipped = false;
    grid.fixed_tile_count = true;
    (grid.space_x, grid.space_y) = (0.0, 0.0);
    let live = Node::new(NodeId(15), NodeKind::Repeat(outer));
    let mut d = over_cyan(vec![live.clone()]);
    d.symbols.push(symbol);
    let expanded = vectorcraft_doc::live::expanded_group_hooks(&live, vectorcraft_doc::live::Hooks { symbols: Some(&d), ..Default::default() });
    let mut reference = over_cyan(vec![expanded]);
    reference.symbols.clone_from(&d.symbols);
    for overprint_black in [false, true] {
        let options =
            PrintOptions { settings: settings(json!({"output":{"mode":"separations","overprintBlack":overprint_black}})), ..Default::default() };
        let region = Rect::new(0.0, 0.0, 200.0, 100.0);
        let actual = render_region(&plan(&d, &options).unwrap().plates[0], region, 1.0);
        let expected = render_region(&plan(&reference, &options).unwrap().plates[0], region, 1.0);
        assert!(expected.over_white(42, 25)[0] > 200, "the placed sampled copy knocks out cyan");
        assert!(expected.over_white(30, 25)[0] < 100, "cyan remains outside the placed sampled copy");
        for x in 20..70 {
            assert_eq!(actual.over_white(x, 25), expected.over_white(x, 25), "x={x}, Overprint Black={overprint_black}");
        }
    }
}

#[test]
fn separation_uses_the_paint_of_a_symbol_inside_a_warp() {
    use vectorcraft_doc::live::EnvelopeKind;
    use vectorcraft_doc::{NodeId, Symbol};

    let black = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let red = Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0));
    let shape = Node::path(NodeId(10), shapes::rectangle(Rect::new(10.0, 15.0, 30.0, 35.0)), Appearance::basic(black, Paint::None, 0.0));
    let ink = Symbol { name: "Ink".into(), dynamic: false, art: Arc::new(shape) };
    for stain in [Paint::None, red] {
        let mut stamp = Node::new(NodeId(11), NodeKind::SymbolInstance { symbol: ink.name.clone(), xf: kurbo::Affine::IDENTITY });
        stamp.appearance.set_fill(stain.clone());
        let warp = Node::new(
            NodeId(12),
            NodeKind::Envelope {
                content: vec![Arc::new(stamp)],
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::new(kurbo::Affine::IDENTITY),
                options: Default::default(),
                fidelity: 50.0,
                editing: false,
            },
        );
        let mut d = over_cyan(vec![warp]);
        d.symbols.push(ink.clone());
        let options = PrintOptions { settings: settings(json!({"output":{"mode":"separations","overprintBlack":true}})), ..Default::default() };
        let region = Rect::new(0.0, 0.0, 200.0, 100.0);
        let cyan = render_region(&plan(&d, &options).unwrap().plates[0], region, 1.0);
        assert!(cyan.over_white(5, 25)[0] < 100, "the backdrop keeps its cyan outside the warp");
        assert_eq!(cyan.over_white(20, 25)[0] > 200, !stain.is_none(), "only the red symbol knocks out the cyan");
    }
}
