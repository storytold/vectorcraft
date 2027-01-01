//! `document.exportPdf`, `document.pdfSettings` and the PDF options of every PDF export.

use serde_json::{Value, json};

use vectorcraft_pdf::{APP, default_preset_name};

use super::*;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_pdf.rs");

fn b64(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().expect("dataBase64")).unwrap()
}

fn export(s: &mut Session, p: Value) -> Value {
    s.execute("document.exportPdf", &p).unwrap_or_else(|e| panic!("{p}: {e}"))
}

fn warnings(v: &Value) -> Vec<String> {
    v["warnings"].as_array().expect("warnings").iter().map(|w| w.as_str().unwrap().to_string()).collect()
}

fn pages(bytes: &[u8]) -> usize {
    vectorcraft_pdf::import(bytes).unwrap().artboards.len()
}

/// `p` plus `format: pdf` (the same options through `document.export`).
fn as_export(p: &Value) -> Value {
    let mut o = p.as_object().cloned().unwrap_or_default();
    o.insert("format".into(), json!("pdf"));
    Value::Object(o)
}

#[test]
fn pdf_preparation_reports_lobe_fallbacks_only_on_exported_pages() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Appearance, Document, Effect, Node};
    use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, with_trim_inner_lobes};

    for (x, on_page) in [(30.0, true), (700.0, false)] {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 72.0;
        let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 30.0, x + 12.0, 42.0)), Appearance::default_art());
        // Simulate a fallback from Outline Stroke on art that still needs raster preparation.
        art.extras_mut().baked_stroke_lobes = true;
        art.appearance.effects.push(Effect { id: "blur.radial".into(), params: json!({"amount": 4, "quality": "draft"}), visible: true });
        doc.insert(Some(doc.layers[0].id), 0, art).unwrap();
        for p in [json!({"preserveEditing": false, "thumbnails": false, "range": "all"}), json!({"preserveEditing": false, "thumbnails": false})] {
            let (bytes, notes) = with_trim_inner_lobes(true, || super::pdf::encode("document.exportPdf", &doc, &p)).unwrap();
            assert_eq!(pages(&bytes), 1);
            assert_eq!(notes.iter().any(|n| n.text == STROKE_OUTLINE_LOBES), on_page, "source x={x}, {p}");
        }
    }
}

#[test]
fn export_pdf_writes_the_compatibility_header_and_the_range() {
    let mut s = session(3);
    let v = export(&mut s, json!({}));
    let pdf = b64(&v);
    assert!(pdf.starts_with(b"%PDF-1.7"));
    assert_eq!(pages(&pdf), 3);
    assert_eq!(v["bytes"], pdf.len());
    assert!(warnings(&v).is_empty(), "{v}");
    assert!(b64(&export(&mut s, json!({"compatibility": "1.5"}))).starts_with(b"%PDF-1.5"));
    assert!(b64(&export(&mut s, json!({"compatibility": "2.0"}))).starts_with(b"%PDF-2.0"));
    assert_eq!(pages(&b64(&export(&mut s, json!({"range": "1,3"})))), 2);
    assert_eq!(pages(&b64(&export(&mut s, json!({"artboards": [1]})))), 1);
    // The same options through document.export and document.serialize.
    let v = s.execute("document.export", &as_export(&json!({"compatibility": "1.4", "range": "2"}))).unwrap();
    assert!(b64(&v).starts_with(b"%PDF-1.4") && pages(&b64(&v)) == 1);
    assert!(v["warnings"].is_array());
    let v = s.execute("document.serialize", &as_export(&json!({"compatibility": "1.6"}))).unwrap();
    assert!(b64(&v).starts_with(b"%PDF-1.6"));
}

/// The address and the rectangle of each link annotation in the text of an uncompressed PDF.
fn link_annotations(pdf: &[u8]) -> Vec<(String, Vec<f64>)> {
    let text = String::from_utf8_lossy(pdf);
    let between = |s: &str, key: &str, open: char, close: char| {
        let (_, value) = s.split_once(key)?;
        let (value, _) = value.split_once(open)?.1.split_once(close)?;
        Some(value.to_string())
    };
    text.split("endobj")
        .filter(|object| object.split_whitespace().collect::<String>().contains("/Subtype/Link"))
        .map(|object| {
            let rect = between(object, "/Rect", '[', ']').unwrap();
            (between(object, "/URI", '(', ')').unwrap(), rect.split_whitespace().map(|v| v.parse().unwrap()).collect())
        })
        .collect()
}

/// #2411. A PDF with a link over a square and one over an empty part of the page is opened and moved. Saved
/// without the editing data, opened again and saved with it, and opened from it, the file has both links where
/// they were moved to.
#[test]
fn a_pdf_keeps_its_web_links_through_an_edit() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf_with};

    let link = |rect: &str, name: &str| format!("<< /Subtype /Link /Rect [{rect}] /A << /S /URI /URI (https://example.com/{name}) >> >> ");
    let entries = format!("/Annots [{}{}]", link("20 50 60 80", "square"), link("100 20 160 40", "area"));
    let file = pdf_with(&[PdfPage { entries, ..PdfPage::new(200.0, 100.0, "1 0 0 rg 20 50 40 30 re f") }], &[], None);
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "links.pdf", "dataBase64": vectorcraft_format::base64_encode(&file)})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 30, "dy": 10})).unwrap();
    for preserve in [false, true, false] {
        let pdf = b64(&export(&mut s, json!({"preserveEditing": preserve, "compression": {"compressText": false}})));
        let found = link_annotations(&pdf);
        // 30 pt to the right and 10 pt nearer to the bottom of the page.
        let expected = [("https://example.com/square", [50.0, 40.0, 90.0, 70.0]), ("https://example.com/area", [130.0, 10.0, 190.0, 30.0])];
        assert_eq!(found.len(), expected.len(), "{found:?}");
        for ((address, rect), (expected, sides)) in found.iter().zip(expected) {
            assert_eq!((address.as_str(), rect.len()), (expected, sides.len()), "{found:?}");
            for (side, expected) in rect.iter().zip(sides) {
                assert!((side - expected).abs() < 0.01, "{found:?}");
            }
        }
        s.execute("document.open", &json!({"name": "again.pdf", "dataBase64": vectorcraft_format::base64_encode(&pdf)})).unwrap();
    }
}

/// `useArtboards: false` writes one page, the bounds of the visible art, as `document.export`
/// does, whatever artboards are chosen. Art longer than 200 in keeps its size with
/// `longPagesInPoints`. A document with no visible art and a value that isn't a boolean are
/// refused.
#[test]
fn use_artboards_false_writes_one_page_of_the_arts_bounds() {
    let mut s = session(3);
    let page = |bytes: &[u8]| {
        let d = vectorcraft_pdf::import(bytes).unwrap();
        (d.artboards.len(), d.artboards[0].rect.size())
    };
    let through_export = page(&b64(&s.execute("document.export", &as_export(&json!({"useArtboards": false}))).unwrap()));
    assert!(through_export.0 == 1 && through_export.1.width < 50.0 && through_export.1.height < 40.0, "{through_export:?}");
    for p in [
        json!({"useArtboards": false}),
        json!({"useArtboards": false, "range": "2"}),
        json!({"useArtboards": false, "artboards": [0, 1]}),
        json!({"useArtboards": false, "artboard": 2}),
    ] {
        assert_eq!(page(&b64(&export(&mut s, p.clone()))), through_export, "{p}");
    }
    assert_eq!(pages(&b64(&export(&mut s, json!({"useArtboards": true})))), 3);
    assert_eq!(pages(&b64(&export(&mut s, json!({"useArtboards": null})))), 3);

    // A 10 m drawing on a small artboard: its page is 10 m long, in points.
    s.execute("shape.rectangle", &json!({"x": 0, "y": 200, "width": 28_346.46, "height": 100})).unwrap();
    let v = export(&mut s, json!({"useArtboards": false, "longPagesInPoints": true}));
    let pdf = b64(&v);
    let (n, size) = page(&pdf);
    assert!(n == 1 && size.width > 28_346.0 && size.width < 28_350.0, "{size:?}");
    assert!(!String::from_utf8_lossy(&pdf).contains("/UserUnit"));
    assert!(warnings(&v).iter().any(|w| w.contains("written without a UserUnit, in points")), "{v}");
    // The Summary's export in memory writes the same page.
    let mut long = |p: Value| warnings(&s.execute("document.pdfSettings", &p).unwrap()).iter().any(|w| w.contains("longer than PDF's page limit"));
    assert!(long(json!({"includeDocument": true, "useArtboards": false})));
    assert!(!long(json!({"includeDocument": true})), "the artboards are small");
    let e = s.execute("document.pdfSettings", &json!({"useArtboards": "no"})).unwrap_err();
    assert!(matches!(e, crate::EngineError::BadParams { .. }), "without includeDocument too: {e}");

    s.execute("select.all", &json!({})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    for p in [json!({"useArtboards": false}), json!({"useArtboards": "no"})] {
        let e = s.execute("document.exportPdf", &p).unwrap_err();
        assert!(matches!(e, crate::EngineError::BadParams { .. }), "{p}: {e}");
    }
}

/// A page of the art's bounds is measured on the layers the PDF draws: a non-printing layer that
/// the PDF leaves out doesn't make it larger, unless `includeNonPrinting` or `createLayers` keeps
/// the layer. A `.ai` file of the art's bounds, which keeps layers by default, measures it unless
/// `createLayers` is off. A document whose only visible art doesn't print is refused.
#[test]
fn a_page_of_the_arts_bounds_leaves_out_non_printing_layers() {
    let mut s = session(1);
    let printing = s.doc().unwrap().doc.layers[0].id;
    let notes = s.execute("layer.new", &json!({})).unwrap()["id"].clone();
    s.execute("layer.setProps", &json!({"id": notes, "printable": false})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap();
    let size = |bytes: &[u8]| vectorcraft_pdf::import(bytes).unwrap().artboards[0].rect.size();
    let printed = size(&b64(&export(&mut s, json!({"useArtboards": false}))));
    assert!(printed.width < 50.0 && printed.height < 40.0, "{printed:?}");
    let through_export = s.execute("document.export", &as_export(&json!({"useArtboards": false}))).unwrap();
    assert_eq!(size(&b64(&through_export)), printed);
    let ai = |s: &mut Session, extra: Value| {
        let mut p = json!({"format": "ai", "useArtboards": false});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        size(&b64(&s.execute("document.export", &p).unwrap_or_else(|e| panic!("{p}: {e}"))))
    };
    assert_eq!(ai(&mut s, json!({"createLayers": false})), printed);
    let kept = [
        size(&b64(&export(&mut s, json!({"useArtboards": false, "includeNonPrinting": true})))),
        size(&b64(&export(&mut s, json!({"useArtboards": false, "createLayers": true})))),
        ai(&mut s, json!({})),
    ];
    for all in kept {
        assert!(all.width > 200.0 && all.height > 200.0, "{all:?}");
    }

    // Only the non-printing layer shows: the PDF would draw nothing.
    s.execute("layer.setProps", &json!({"id": printing, "visible": false})).unwrap();
    for p in [json!({"useArtboards": false}), json!({"useArtboards": false, "includeNonPrinting": false})] {
        let e = s.execute("document.exportPdf", &p).unwrap_err().to_string();
        assert!(e.contains("no visible art"), "{p}: {e}");
    }
    let e = s.execute("document.export", &json!({"format": "ai", "useArtboards": false, "createLayers": false})).unwrap_err().to_string();
    assert!(e.contains("no visible art"), "{e}");
    assert!(size(&b64(&export(&mut s, json!({"useArtboards": false, "includeNonPrinting": true})))).width < 25.0);
}

/// A layer's own fill, geometry effect and raster effect draw the same page with and without a
/// sublayer that the PDF leaves out: one that doesn't print, unless `includeNonPrinting` keeps it,
/// and a template always.
#[test]
fn a_layers_appearance_leaves_out_the_sublayers_the_pdf_leaves_out() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Effect, LayerColor, Node, NodeKind};

    // A printing layer dressed by `look`: a green square with, unless `sublayer` is `None`, a blue
    // one on a sublayer that is a template (`true`) or doesn't print (`false`).
    let document = |look: &str, sublayer: Option<bool>| {
        let mut doc = Document::new(100.0, 80.0);
        doc.raster_effects_ppi = 72.0;
        let square = |doc: &mut Document, r: Rect, c: Color| {
            Node::path(doc.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(c), Paint::None, 0.0))
        };
        let green = square(&mut doc, Rect::new(10.0, 10.0, 30.0, 30.0), Color::rgb(0.0, 1.0, 0.0));
        let mut parent = Node::layer(doc.alloc_id(), "Art", LayerColor::Preset(0));
        let mut held = vec![std::sync::Arc::new(green)];
        if let Some(is_template) = sublayer {
            let blue = square(&mut doc, Rect::new(60.0, 40.0, 80.0, 60.0), Color::rgb(0.0, 0.0, 1.0));
            let mut notes = Node::layer(doc.alloc_id(), "Notes", LayerColor::Preset(1));
            if let NodeKind::Layer { children, template, printable, .. } = &mut notes.kind {
                (*template, *printable) = (is_template, is_template);
                children.push(std::sync::Arc::new(blue));
            }
            held.push(std::sync::Arc::new(notes));
        }
        *parent.children_mut().unwrap() = held;
        let params = match look {
            "fill" => {
                parent.appearance.set_fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
                None
            }
            // Scales about the center of all the art it reads.
            "distort.transform" => Some(json!({"scaleH": 50, "scaleV": 50})),
            "rasterize" => Some(json!({"background": "transparent", "useDocumentResolution": true})),
            _ => Some(json!({})),
        };
        if let Some(params) = params {
            parent.appearance.effects.push(Effect { id: look.into(), params, visible: true });
        }
        doc.layers = vec![std::sync::Arc::new(parent)];
        doc
    };
    let page = |doc: &Document, compatibility: &str, include: bool| {
        let p = json!({"compatibility": compatibility, "includeNonPrinting": include, "preserveEditing": false, "thumbnails": false});
        let (bytes, _) = super::pdf::encode("document.exportPdf", doc, &p).unwrap();
        let back = vectorcraft_pdf::import(&bytes).unwrap();
        let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), ..Default::default() };
        vectorcraft_render::Renderer::new().render_region_with(&back, Rect::new(0.0, 0.0, 100.0, 80.0), 1.0, &opts)
    };
    let differ = |a: &vectorcraft_render::Rendered, b: &vectorcraft_render::Rendered| {
        assert_eq!((a.width, a.height), (b.width, b.height));
        a.pixels.as_chunks::<4>().0.iter().zip(b.pixels.as_chunks::<4>().0).filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 5)).count()
    };
    let mut wrong = vec![];
    for look in ["fill", "distort.transform", "stylize.dropShadow", "rasterize"] {
        for compatibility in ["1.7", "1.3"] {
            let plain = page(&document(look, None), compatibility, false);
            for is_template in [false, true] {
                let doc = document(look, Some(is_template));
                for include in [false, true] {
                    let pixels = differ(&plain, &page(&doc, compatibility, include));
                    let as_expected = if include && !is_template { pixels > 50 } else { pixels == 0 };
                    if !as_expected {
                        wrong.push((look, compatibility, is_template, include, pixels));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "(look, PDF, template, includeNonPrinting, pixels unlike the page without the sublayer): {wrong:?}");
}

/// In a PDF without a standard, the warning for a page longer than 14,400 pt written with a
/// `UserUnit` above 1 names "Write pages longer than 200 in at full size in points": at PDF 1.5
/// (written as 1.6) and later, through `document.exportPdf`, `document.export`, a page of the
/// art's bounds and the Summary's export, with one such warning per page. PDF/A files and `.ai`
/// saves keep the warning without the option's name. Pages written in points (the option on, PDF
/// 1.4, PDF/X, a page too narrow for a `UserUnit` above 1) and a page too long and narrow for
/// 14,400 units have other warnings, which don't name it.
#[test]
fn a_page_with_a_user_unit_names_the_option_that_writes_it_in_points() {
    use super::pdf::LONG_PAGES_IN_POINTS;
    const SMALLER: &str = "so apps that ignore UserUnit show it that many times smaller";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 20_000, "height": 1_000})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 19_000, "height": 500})).unwrap();
    let warnings = |v: &Value| -> Vec<String> {
        v["warnings"].as_array().unwrap().iter().filter_map(|w| w.as_str()).filter(|w| w.contains("UserUnit")).map(str::to_string).collect()
    };
    let named = |v: &Value| warnings(v).iter().any(|w| w.contains(LONG_PAGES_IN_POINTS));
    for p in [
        json!({"longPagesInPoints": false}),
        json!({"longPagesInPoints": false, "compatibility": "1.5"}),
        json!({"longPagesInPoints": false, "compatibility": "2.0"}),
        json!({"longPagesInPoints": false, "useArtboards": false}),
    ] {
        let mut q = p.clone();
        q["includeDocument"] = json!(true);
        for v in [export(&mut s, p.clone()), s.execute("document.export", &as_export(&p)).unwrap(), s.execute("document.pdfSettings", &q).unwrap()] {
            let page: Vec<String> = warnings(&v).into_iter().filter(|w| w.starts_with("the page of artboard")).collect();
            assert_eq!(page.len(), 1, "{p}: {v}");
            assert!(page[0].ends_with(&format!("{SMALLER}{LONG_PAGES_IN_POINTS}")), "{p}: {page:?}");
            assert_eq!(warnings(&v).iter().filter(|w| w.contains("apps that ignore UserUnit")).count(), 1, "{p}: {v}");
        }
    }
    for p in [
        json!({"longPagesInPoints": true}),
        json!({"longPagesInPoints": false, "compatibility": "1.4"}),
        json!({"longPagesInPoints": false, "preset": "PDF/X-4:2010"}),
    ] {
        assert!(!named(&export(&mut s, p.clone())), "{p}");
    }
    for p in
        [json!({"longPagesInPoints": false, "standard": "pdfA2b"}), json!({"longPagesInPoints": false, "standard": "pdfA2b", "compatibility": "1.4"})]
    {
        let v = export(&mut s, p.clone());
        assert!(warnings(&v).iter().any(|w| w.ends_with(SMALLER)) && !named(&v), "{p}: {v}");
    }
    let ai = s.execute("document.export", &json!({"format": "ai", "longPagesInPoints": false})).unwrap();
    assert!(warnings(&ai).iter().any(|w| w.ends_with(SMALLER)) && !named(&ai), "{ai}");
    // The art's bounds are within 14,400 pt.
    s.execute("select.all", &json!({})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 500, "height": 500})).unwrap();
    assert!(!named(&export(&mut s, json!({"longPagesInPoints": false, "useArtboards": false}))));
    // A page 3 pt high keeps a UserUnit of 1, so it is written in points either way; a page
    // 85,040 × 17 pt gets a UserUnit above 1 that leaves its long side past 14,400 units.
    for (w, h) in [(20_000, 3), (85_040, 17)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": w, "height": h})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 100, "y": 0, "width": w - 1_000, "height": h})).unwrap();
        let v = export(&mut s, json!({"longPagesInPoints": false}));
        assert!(!named(&v), "{w} × {h}: {v}");
    }
}

/// A PDF of the art's bounds carries no Preserve Editing data, through `document.exportPdf`,
/// `document.export` and the Summary's export in memory, and says so in a warning: reopened, its
/// editing data would replace the document's artboards with the one around the art. A PDF of the
/// artboards keeps the data, and it reopens with every artboard. With Preserve Editing off, there
/// is no warning.
#[test]
fn a_pdf_of_the_arts_bounds_carries_no_editing_data() {
    let mut s = session(3);
    let left_out = |v: &Value| warnings(v).iter().any(|w| w == super::pdf::EDITING_NEEDS_THE_ARTBOARDS);
    let art = json!({"useArtboards": false});
    for v in [export(&mut s, art.clone()), s.execute("document.export", &as_export(&art)).unwrap()] {
        let pdf = b64(&v);
        assert!(vectorcraft_pdf::editing(&pdf).is_none(), "{:?}", warnings(&v));
        assert!(left_out(&v), "{:?}", warnings(&v));
        assert_eq!(pages(&pdf), 1);
    }
    let summary = s.execute("document.pdfSettings", &json!({"includeDocument": true, "useArtboards": false})).unwrap();
    assert!(left_out(&summary), "{summary}");
    let quiet = export(&mut s, json!({"useArtboards": false, "preserveEditing": false}));
    assert!(!left_out(&quiet), "{:?}", warnings(&quiet));

    for v in [export(&mut s, json!({})), export(&mut s, json!({"useArtboards": true}))] {
        let editing = vectorcraft_pdf::editing(&b64(&v)).expect("editing data");
        let reopened = vectorcraft_format::load(&editing.data).unwrap();
        assert_eq!(reopened.artboards.len(), 3);
        assert!(!left_out(&v), "{:?}", warnings(&v));
    }
}

/// While an opacity mask is edited, a PDF of the art's bounds measures the art without the
/// editing layer, as `document.export` does: a mask shape drawn past the masked object doesn't
/// widen the page.
#[test]
fn a_pdf_of_the_art_leaves_out_the_mask_editing_layer() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    let obj = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 200, "height": 200})).unwrap()["id"].clone();
    let mask = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 200})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"color": "#ffffff", "ids": [mask]})).unwrap();
    s.execute("select.set", &json!({"ids": [obj, mask]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    s.execute("transparency.editOpacityMask", &json!({})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 250, "y": 250, "width": 40, "height": 40})).unwrap();
    assert!(s.doc().unwrap().doc.mask_edit.is_some());
    let width = |bytes: &[u8]| vectorcraft_pdf::import(bytes).unwrap().artboards[0].rect.width();
    let through_export = width(&b64(&s.execute("document.export", &as_export(&json!({"useArtboards": false}))).unwrap()));
    assert!(through_export < 250.0, "{through_export}");
    assert_eq!(width(&b64(&export(&mut s, json!({"useArtboards": false})))), through_export);
}

/// While an opacity mask is edited, a PDF of the artboards leaves out the editing layer too, as
/// `document.export` does: from the drawn page and from the Preserve Editing data.
#[test]
fn a_pdf_of_the_artboards_leaves_out_the_mask_editing_layer() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    let obj = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 200, "height": 200})).unwrap()["id"].clone();
    let mask = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 200})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"color": "#ffffff", "ids": [mask]})).unwrap();
    s.execute("select.set", &json!({"ids": [obj, mask]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    s.execute("transparency.editOpacityMask", &json!({})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 250, "y": 250, "width": 40, "height": 40})).unwrap();
    assert!(s.doc().unwrap().doc.mask_edit.is_some());
    let nodes = |bytes: &[u8]| vectorcraft_pdf::import(bytes).unwrap().node_count();
    let plain = json!({"preserveEditing": false});
    let through_export = nodes(&b64(&s.execute("document.export", &as_export(&plain)).unwrap()));
    assert_eq!(nodes(&b64(&export(&mut s, plain))), through_export, "the drawn page");
    let layers = |v: &Value| vectorcraft_format::load(&vectorcraft_pdf::editing(&b64(v)).unwrap().data).unwrap().layers;
    let through_export = layers(&s.execute("document.export", &as_export(&json!({}))).unwrap());
    assert_eq!(layers(&export(&mut s, json!({}))), through_export, "the Preserve Editing data");
}

#[test]
fn bad_options_are_refused() {
    let mut s = session(2);
    for p in [
        json!({"compatibility": "1.2"}),
        json!({"compatibility": "1.3", "standard": "pdfA2b"}),
        json!({"compatibility": "1.3", "flattenerPreset": "Nope"}),
        json!({"compatibility": 1.5}),
        json!({"range": "1-3"}),
        json!({"range": "0"}),
        json!({"artboards": []}),
        json!({"preset": "Nope"}),
        json!({"standard": "pdfX4", "compatibility": "1.7"}),
        json!({"standard": "pdfA2b", "compatibility": "2.0"}),
        json!({"compression": {"color": {"ppi": 0}}}),
        json!({"compression": "zip"}),
        json!({"standard": "pdfA2b", "security": {"openPassword": "x"}}),
        json!({"security": {"openPassword": "x", "permissionsPassword": "x"}}),
    ] {
        let e = s.execute("document.exportPdf", &p).unwrap_err();
        assert!(matches!(e, crate::EngineError::BadParams { .. }), "{p}: {e}");
        assert!(s.execute("document.export", &as_export(&p)).is_err(), "document.export {p}");
    }
}

#[test]
fn options_apply_over_the_preset() {
    let mut s = session(1);
    let a = b64(&export(&mut s, json!({"preset": default_preset_name(APP), "compression": {"compressText": false}})));
    let b = b64(&export(&mut s, json!({"preset": "default"})));
    assert!(a.len() > b.len(), "content streams left uncompressed");
    assert!(String::from_utf8_lossy(&a).contains(" re") || String::from_utf8_lossy(&a).contains(" l"));
    // `null` (the default document.formats lists) keeps the preset's value, at any depth.
    let p = json!({"compatibility": null, "compression": null, "security": {"openPassword": null}, "marks": {"weight": null}});
    let v = s.execute("document.pdfSettings", &p).unwrap();
    assert_eq!(v["changed"], json!([]), "{v}");
    assert!(b64(&export(&mut s, p)).starts_with(b"%PDF-1.7"));
}

#[test]
fn pdf_a_refuses_pdf_2() {
    let mut s = session(1);
    let e = s.execute("document.pdfSettings", &json!({"standard": "pdfA2b", "compatibility": "2.0"})).unwrap_err();
    assert!(matches!(e, crate::EngineError::BadParams { .. }), "{e}");
    let pdf = b64(&export(&mut s, json!({"standard": "pdfA2b", "compatibility": "1.6"})));
    assert!(pdf.starts_with(b"%PDF-1.6") && String::from_utf8_lossy(&pdf).contains("pdfaid"));
}

#[test]
fn options_not_applied_yet_and_document_features_warn() {
    let mut s = session(1);
    // Printer's marks are drawn, thumbnails embedded and the file linearised: nothing to report.
    let v = export(&mut s, json!({"thumbnails": true, "fastWebView": true, "marks": {"trim": true}}));
    assert_eq!(warnings(&v), Vec::<String>::new());
    let text = String::from_utf8_lossy(&b64(&v)).into_owned();
    assert!(text.contains("/Thumb ") && text.contains("/Linearized 1"));
    // A pattern stroke is written as its tiles clipped to the stroke: nothing to report.
    let tile = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [tile]})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "Dots", "width": 20, "height": 20})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    let frame = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 50, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"ids": [frame], "swatch": "Dots"})).unwrap();
    assert_eq!(warnings(&export(&mut s, json!({}))).len(), 0);
    // A knockout group is written as a PDF knockout group: nothing to report.
    s.execute("select.set", &json!({"ids": [frame]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("transparency.set", &json!({"knockout": "on"})).unwrap();
    let knockout = |w: Vec<String>| w.iter().any(|w| w.contains("knockout groups"));
    assert!(!knockout(warnings(&export(&mut s, json!({})))));
    // One whose soft masks would draw a brushed stroke is approximated: its warning comes back
    // from every PDF path.
    let rect =
        |s: &mut Session, x: i32| s.execute("shape.rectangle", &json!({"x": x, "y": 45, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap();
    let (lower, upper) = (rect(&mut s, 20), rect(&mut s, 40));
    s.execute("brush.apply", &json!({"ids": [upper], "name": "3 pt. Round"})).unwrap();
    s.execute("object.setProps", &json!({"ids": [lower, upper], "opacity": 50, "knockoutShape": true})).unwrap();
    s.execute("select.set", &json!({"ids": [lower, upper]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("transparency.set", &json!({"knockout": "on"})).unwrap();
    assert!(knockout(warnings(&export(&mut s, json!({})))));
    assert!(knockout(warnings(&s.execute("document.export", &as_export(&json!({}))).unwrap())));
    // Other formats have none.
    assert!(warnings(&s.execute("document.export", &json!({"format": "png"})).unwrap()).is_empty());
}

/// A placed 16-bit PNG is written at 8 bits a sample in PDF 1.3 and 1.4 files (PDF/X-3 and the
/// pages of a .ai file too), and keeps 16 bits from PDF 1.5.
#[test]
fn a_16_bit_png_is_written_at_8_bits_before_pdf_1_5() {
    let mut s = session(1);
    let deep = image::ImageBuffer::from_fn(8, 8, |x, y| image::Rgb([x as u16 * 8000, y as u16 * 8000, 40000]));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = image::DynamicImage::ImageRgb16(deep);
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
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    s.execute("file.place", &json!({"name": "deep.png", "dataBase64": vectorcraft_format::base64_encode(&png), "at": [50, 40]})).unwrap();
    let readable = json!({"compressText": false});
    for (cmd, p, depth) in [
        ("document.exportPdf", json!({"compatibility": "1.3", "compression": readable}), 8),
        ("document.exportPdf", json!({"compatibility": "1.4", "compression": readable}), 8),
        ("document.exportPdf", json!({"standard": "pdfX3", "compression": readable}), 8),
        ("file.saveCopy", json!({"format": "ai", "compatibility": "1.4", "compress": false}), 8),
        ("document.exportPdf", json!({"compatibility": "1.5", "compression": readable}), 16),
        ("document.exportPdf", json!({"compression": readable}), 16),
    ] {
        let v = s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd} {p}: {e}"));
        let text = String::from_utf8_lossy(&b64(&v)).into_owned();
        let (eight, sixteen) = (text.contains("/BitsPerComponent 8"), text.contains("/BitsPerComponent 16"));
        assert_eq!((eight, sixteen), (depth == 8, depth == 16), "{cmd} {p}");
        assert!(warnings(&v).iter().all(|w| !w.contains("decoded")), "{cmd} {p}: {}", v["warnings"]);
    }
}

/// A placed image whose pixel data can't be decoded is left out of every PDF the engine writes,
/// and the rest of the page is written. Each reply that carries the PDF's warnings has the note
/// raster exports give, once.
#[test]
fn every_pdf_leaves_out_an_image_that_cant_be_decoded() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(1);
    let cut = crate::tests_menucmds::place_undecodable_png(&mut s);
    // Whether each object on the PDF's pages is an image. The pages should hold the rectangle and
    // no image.
    let drawn = |bytes: &[u8]| {
        let mut images = vec![];
        vectorcraft_pdf::import(bytes).unwrap().walk(|n| {
            if !n.is_container() && !matches!(n.kind, vectorcraft_doc::NodeKind::Path { clipping: true, .. }) {
                images.push(matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)));
            }
        });
        images
    };
    for (cmd, p) in [
        ("document.exportPdf", json!({})),
        ("document.exportPdf", json!({"preset": "High Quality Print"})),
        ("document.exportPdf", json!({"standard": "pdfX1a"})),
        ("document.export", json!({"format": "pdf"})),
        ("file.saveCopy", json!({"format": "pdf"})),
        ("file.saveCopy", json!({"format": "ai"})),
        ("file.print", json!({})),
    ] {
        let v = s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd} {p}: {e}"));
        assert_eq!(warnings(&v).iter().filter(|w| *w == NOTE).count(), 1, "{cmd} {p}: {}", v["warnings"]);
        assert_eq!(drawn(&b64(&v)), [false], "{cmd} {p}");
    }
    // The .ai file reopens with the image as it was placed, from the image bytes in its editing data.
    let ai = b64(&s.execute("file.saveCopy", &json!({"format": "ai"})).unwrap());
    let placed = s.doc().unwrap().doc.images.clone();
    s.execute("document.open", &json!({"name": "cut.ai", "dataBase64": vectorcraft_format::base64_encode(&ai)})).unwrap();
    let reopened = &s.doc().unwrap().doc;
    assert!(reopened.node(cut).is_some_and(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Image(_))));
    assert_eq!(reopened.images, placed);
    // Export for Screens, a native file carrying a PDF, and the PDF that Copy offers are written.
    let r = s.execute("document.exportForScreens", &json!({"formats": [{"format": "pdf"}]})).unwrap();
    assert_eq!(drawn(&b64(&r["files"][0])), [false]);
    assert!(s.execute("file.saveCopy", &json!({"format": "vectorcraft", "pdfCompatible": true})).is_ok());
    s.execute("select.set", &json!({"ids": [cut.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    assert!(b64(&s.execute("clipboard.exportPdf", &json!({})).unwrap()).starts_with(b"%PDF"));
    s.execute("prefs.set", &json!({"key": "copyAsPdf", "value": true})).unwrap();
    assert!(s.clipboard_flavours().iter().any(|f| f.mime == crate::cmd::clipboard::PDF));
}

/// A PDF that flattens transparency draws the image under a see-through object into the flattened
/// raster. When that image can't be decoded, the PDF's warnings say so, once.
#[test]
fn flattened_pdf_warns_about_an_image_that_cant_be_decoded() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(1);
    let rect = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
    let cut = crate::tests_menucmds::place_undecodable_png(&mut s);
    // The see-through rectangle above the image: the flattener draws both into one raster.
    s.execute("select.set", &json!({"ids": [rect.0]})).unwrap();
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    s.execute("object.setProps", &json!({"ids": [rect.0], "opacity": 50})).unwrap();
    let placed = s.doc().unwrap().doc.node(cut).and_then(|n| n.geometric_bounds()).unwrap();
    assert!(placed.x0 < 50.0 && placed.y0 < 40.0, "the image lies under the rectangle: {placed:?}");
    for (cmd, p) in [
        ("document.exportPdf", json!({"compatibility": "1.3", "thumbnails": false})),
        ("document.exportPdf", json!({"standard": "pdfX1a", "thumbnails": false})),
        ("document.export", json!({"format": "pdf", "compatibility": "1.3", "thumbnails": false})),
    ] {
        let v = s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd} {p}: {e}"));
        let w = warnings(&v);
        assert!(w.iter().any(|w| w.starts_with("transparency is flattened")), "{cmd} {p}: {w:?}");
        assert_eq!(w.iter().filter(|w| *w == NOTE).count(), 1, "{cmd} {p}: {w:?}");
    }
    // With art on the pasteboard, Preserve Editing writes an editing copy of the art as well: the
    // note still comes once.
    s.execute("shape.rectangle", &json!({"x": 150, "y": 10, "width": 20, "height": 20})).unwrap();
    let v = s.execute("document.exportPdf", &json!({"compatibility": "1.3", "preserveEditing": true, "thumbnails": false})).unwrap();
    assert_eq!(warnings(&v).iter().filter(|w| *w == NOTE).count(), 1, "{}", v["warnings"]);
    s.execute("edit.undo", &json!({})).unwrap();
    // A second image away from the see-through art stays an image on the page, so the flattener
    // and the PDF writer both miss an image: the note still comes once.
    let apart = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    s.execute("object.move", &json!({"ids": [apart.0], "dx": 30, "dy": 30})).unwrap();
    let v = s.execute("document.exportPdf", &json!({"compatibility": "1.3", "thumbnails": false})).unwrap();
    assert!(warnings(&v).iter().any(|w| w.starts_with("transparency is flattened")), "{}", v["warnings"]);
    assert_eq!(warnings(&v).iter().filter(|w| *w == NOTE).count(), 1, "{}", v["warnings"]);
    // Without transparency to flatten, the note still comes once, from the PDF writer.
    s.execute("object.setProps", &json!({"ids": [rect.0], "opacity": 100})).unwrap();
    let v = s.execute("document.exportPdf", &json!({"compatibility": "1.3", "thumbnails": false})).unwrap();
    assert_eq!(warnings(&v).iter().filter(|w| *w == NOTE).count(), 1, "{}", v["warnings"]);
}

/// A flattened image on an artboard the PDF leaves out gives no note about an image that
/// couldn't be decoded; the PDF of that artboard does.
#[test]
fn flattened_pdf_notes_only_images_missing_on_its_pages() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(2);
    let rect = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
    let cut = crate::tests_menucmds::place_undecodable_png(&mut s);
    s.execute("select.set", &json!({"ids": [rect.0]})).unwrap();
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    s.execute("object.setProps", &json!({"ids": [rect.0], "opacity": 50})).unwrap();
    // Both onto the second artboard, clear of the first.
    let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let (dx, dy) = (boards[1].x0 - boards[0].x0, boards[1].y0 - boards[0].y0);
    s.execute("object.move", &json!({"ids": [rect.0, cut.0], "dx": dx, "dy": dy})).unwrap();
    let placed = s.doc().unwrap().doc.node(cut).and_then(|n| n.geometric_bounds()).unwrap();
    assert!(boards[1].contains_rect(placed) && placed.intersect(boards[0]).area() <= 0.0, "{placed:?} {boards:?}");
    let notes = |s: &mut Session, range: &str, flattened: bool, balance: u32| {
        let p = json!({"compatibility": "1.3", "thumbnails": false, "range": range, "flattener": {"balance": balance}});
        let v = s.execute("document.exportPdf", &p).unwrap();
        let found = warnings(&v);
        assert_eq!(found.iter().any(|w| w.starts_with("transparency is flattened")), flattened, "range {range}: {found:?}");
        found.iter().filter(|w| *w == NOTE).count()
    };
    for (range, count) in [("1", 0), ("2", 1), ("1-2", 1)] {
        assert_eq!(notes(&mut s, range, range != "1", 75), count, "range {range}");
    }
    // A see-through rectangle across both artboards over the damaged image and over an image that
    // decodes on the first artboard: the flattener makes an image of each, and one image across both
    // with the balance at 0. Only the PDF of the second artboard misses an image.
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(16, 16, image::Rgba([30, 200, 30, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let r = s.execute("file.place", &json!({"name": "good.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    let good = r["ids"][0].as_u64().unwrap();
    let bounds = |s: &Session, id: u64| s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).and_then(|n| n.geometric_bounds()).unwrap();
    let at = bounds(&s, good);
    s.execute("object.move", &json!({"ids": [good], "dx": boards[0].x0 + 20.0 - at.x0, "dy": boards[0].y0 + 20.0 - at.y0})).unwrap();
    let both = boards[0].union(boards[1]).inflate(-5.0, -5.0);
    let r = s.execute("shape.rectangle", &json!({"x": both.x0, "y": both.y0, "width": both.width(), "height": both.height()})).unwrap();
    let wide = r["id"].as_u64().unwrap();
    s.execute("object.setProps", &json!({"ids": [wide, rect.0], "opacity": 50})).unwrap();
    assert!(boards[0].contains_rect(bounds(&s, good)), "{:?}", bounds(&s, good));
    let span = bounds(&s, wide);
    assert!(span.intersect(boards[0]).area() > 0.0 && span.intersect(boards[1]).area() > 0.0, "{span:?} {boards:?}");
    for (balance, images) in [(75, 2), (0, 1)] {
        let preview = s.execute("flattener.preview", &json!({"balance": balance})).unwrap();
        assert_eq!(preview["counts"]["allRasterized"], images, "balance {balance}: {}", preview["counts"]);
        for (range, count) in [("1", 0), ("2", 1)] {
            assert_eq!(notes(&mut s, range, true, balance), count, "range {range}, balance {balance} with the rectangle across both artboards");
        }
    }
}

/// Puts placed image `id` with its top left corner at `at` (document space), groups it with a small
/// square under it and applies `effect` (the params of `effect.apply` but `ids`) to the group. →
/// the group.
pub(super) fn image_in_effect(s: &mut Session, id: vectorcraft_doc::NodeId, at: (f64, f64), effect: &Value) -> u64 {
    let b = s.doc().unwrap().doc.node(id).and_then(|n| n.geometric_bounds()).unwrap();
    s.execute("object.move", &json!({"ids": [id.0], "dx": at.0 - b.x0, "dy": at.1 - b.y0})).unwrap();
    let square = json!({"x": at.0, "y": at.1 + b.height() + 4.0, "width": 8, "height": 8});
    let square = s.execute("shape.rectangle", &square).unwrap()["id"].clone();
    let group = s.execute("object.group", &json!({"ids": [id.0, square]})).unwrap()["id"].as_u64().unwrap();
    let mut p = effect.clone();
    p["ids"] = json!([group]);
    s.execute("effect.apply", &p).unwrap();
    group
}

/// The raster effects of a PDF become images before the writer sees the art. An image that they
/// draw and that can't be decoded gives the note raster exports give, once, also beside another
/// damaged image, and only where a page shows it.
#[test]
fn pdf_notes_an_image_missing_from_a_raster_effect() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(2);
    let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let blur = json!({"effect": "blur.gaussian", "params": {"radius": 2}});
    let notes = |s: &mut Session, cmd: &str, p: Value| {
        let v = s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd} {p}: {e}"));
        warnings(&v).iter().filter(|w| *w == NOTE).count()
    };
    // An image that decodes, blurred on the first artboard.
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(20, 10, image::Rgba([46, 112, 171, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let r = s.execute("file.place", &json!({"name": "good.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    let good = vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap());
    image_in_effect(&mut s, good, (boards[0].x0 + 60.0, boards[0].y0 + 20.0), &blur);
    assert_eq!(notes(&mut s, "document.exportPdf", json!({})), 0, "the image decodes");
    // A damaged one, blurred on the second.
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 24, 12);
    let group = image_in_effect(&mut s, cut, (boards[1].x0 + 20.0, boards[1].y0 + 20.0), &blur);
    for (cmd, p) in [
        ("document.exportPdf", json!({})),
        ("document.exportPdf", json!({"compatibility": "1.3", "thumbnails": false})),
        ("document.export", json!({"format": "pdf"})),
        ("file.saveCopy", json!({"format": "ai"})),
    ] {
        assert_eq!(notes(&mut s, cmd, p.clone()), 1, "{cmd} {p}");
    }
    for (range, count) in [("1", 0), ("2", 1), ("1-2", 1)] {
        assert_eq!(notes(&mut s, "document.exportPdf", json!({"range": range})), count, "range {range}");
    }
    // The PDF writer misses this one on the page itself.
    let plain = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 40, 10);
    let at = s.doc().unwrap().doc.node(plain).and_then(|n| n.geometric_bounds()).unwrap();
    let (dx, dy) = (boards[1].x0 + 50.0 - at.x0, boards[1].y0 + 60.0 - at.y0);
    s.execute("object.move", &json!({"ids": [plain.0], "dx": dx, "dy": dy})).unwrap();
    assert_eq!(notes(&mut s, "document.exportPdf", json!({})), 1, "with a second damaged image");
    s.execute("select.set", &json!({"ids": [group, plain.0]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    assert_eq!(notes(&mut s, "document.exportPdf", json!({})), 0, "the damaged images are hidden");
}

/// An image that a raster effect draws and whose pixels the document doesn't hold gives a PDF and a
/// PNG the same note, once, also beside another such image on the page, and only where the file
/// shows it.
#[test]
fn exports_note_an_image_without_pixels_in_a_raster_effect() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(2);
    let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let blur = json!({"effect": "blur.gaussian", "params": {"radius": 2}});
    let notes = |s: &mut Session, p: &Value| {
        let v = s.execute("document.export", p).unwrap_or_else(|e| panic!("{p}: {e}"));
        warnings(&v).iter().filter(|w| *w == NOTE).count()
    };
    let missing = crate::tests_menucmds::place_png_sized(&mut s, 24, 12);
    let group = image_in_effect(&mut s, missing, (boards[1].x0 + 20.0, boards[1].y0 + 20.0), &blur);
    let files = [
        (json!({"format": "pdf"}), 1),
        (json!({"format": "pdf", "compatibility": "1.3", "thumbnails": false}), 1),
        (json!({"format": "pdf", "range": "1"}), 0),
        (json!({"format": "pdf", "range": "2"}), 1),
        (json!({"format": "png", "artboard": 0}), 0),
        (json!({"format": "png", "artboard": 1}), 1),
    ];
    for (p, _) in &files {
        assert_eq!(notes(&mut s, p), 0, "{p} with the pixels");
    }
    crate::tests_menucmds::drop_pixels(&mut s, missing);
    for (p, count) in &files {
        assert_eq!(notes(&mut s, p), *count, "{p} without the pixels");
    }
    // The PDF writer misses this one on the page itself.
    let plain = crate::tests_menucmds::place_png_sized(&mut s, 40, 10);
    let at = s.doc().unwrap().doc.node(plain).and_then(|n| n.geometric_bounds()).unwrap();
    let (dx, dy) = (boards[1].x0 + 50.0 - at.x0, boards[1].y0 + 60.0 - at.y0);
    s.execute("object.move", &json!({"ids": [plain.0], "dx": dx, "dy": dy})).unwrap();
    crate::tests_menucmds::drop_pixels(&mut s, plain);
    for (p, count) in &files {
        assert_eq!(notes(&mut s, p), *count, "{p} with a second image without pixels");
    }
    s.execute("select.set", &json!({"ids": [group, plain.0]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    for (p, _) in &files {
        assert_eq!(notes(&mut s, p), 0, "{p} with both images hidden");
    }
}

/// A print job whose flattener preset or Print as Bitmap draws an image that can't be decoded into
/// an image warns once, and only when an artboard it prints shows that image.
#[test]
fn printing_warns_about_a_flattened_image_that_cant_be_decoded() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(2);
    let rect = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
    let cut = crate::tests_menucmds::place_undecodable_png(&mut s);
    s.execute("select.set", &json!({"ids": [rect.0]})).unwrap();
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    s.execute("object.setProps", &json!({"ids": [rect.0], "opacity": 50})).unwrap();
    // Both onto the second artboard, clear of the first.
    let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let (dx, dy) = (boards[1].x0 - boards[0].x0, boards[1].y0 - boards[0].y0);
    s.execute("object.move", &json!({"ids": [rect.0, cut.0], "dx": dx, "dy": dy})).unwrap();
    let placed = s.doc().unwrap().doc.node(cut).and_then(|n| n.geometric_bounds()).unwrap();
    assert!(boards[1].contains_rect(placed) && placed.intersect(boards[0]).area() <= 0.0, "{placed:?} {boards:?}");
    let jobs = [
        json!({"format": "pdf", "settings": {"advanced": {"flattenerPreset": "High Resolution"}}}),
        json!({"format": "postscript"}),
        json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}}}),
    ];
    let notes = |s: &mut Session, job: &Value, range: Option<&str>| {
        let mut p = job.clone();
        if let Some(range) = range {
            p["settings"]["artboards"] = json!("range");
            p["settings"]["range"] = json!(range);
        }
        let v = s.execute("file.print", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
        warnings(&v).iter().filter(|w| *w == NOTE).count()
    };
    for job in &jobs {
        for (range, count) in [(None, 1), (Some("1"), 0), (Some("2"), 1)] {
            assert_eq!(notes(&mut s, job, range), count, "{job} range {range:?}");
        }
    }
    // A second damaged image away from the see-through art stays an image on the page, so the
    // flattener and the print writer both miss an image: the note still comes once.
    let apart = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    let at = s.doc().unwrap().doc.node(apart).and_then(|n| n.geometric_bounds()).unwrap();
    s.execute("object.move", &json!({"ids": [apart.0], "dx": boards[1].x0 + 60.0 - at.x0, "dy": boards[1].y0 + 50.0 - at.y0})).unwrap();
    let at = s.doc().unwrap().doc.node(apart).and_then(|n| n.geometric_bounds()).unwrap();
    let see_through = s.doc().unwrap().doc.node(rect).and_then(|n| n.geometric_bounds()).unwrap();
    assert!(boards[1].contains_rect(at) && at.intersect(see_through).area() <= 0.0, "{at:?} {see_through:?}");
    for job in &jobs {
        assert_eq!(notes(&mut s, job, Some("2")), 1, "{job} with a second damaged image apart");
    }
}

/// A tiled print job warns about a damaged image the flattener or Print as Bitmap draws only when
/// a tile it prints shows that image.
#[test]
fn printing_notes_only_damaged_images_on_the_printed_tiles() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(1);
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    let at = s.doc().unwrap().doc.node(cut).and_then(|n| n.geometric_bounds()).unwrap();
    s.execute("object.move", &json!({"ids": [cut.0], "dx": board.x0 + 75.0 - at.x0, "dy": board.y0 + 60.0 - at.y0})).unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": board.x0 + 70.0, "y": board.y0 + 55.0, "width": 25, "height": 20})).unwrap();
    s.execute("object.setProps", &json!({"ids": [r["id"].as_u64().unwrap()], "opacity": 50})).unwrap();
    // 60 × 50 pt paper tiles the 100 × 80 pt artboard two across and two down: only the last tile
    // shows the image and the see-through rectangle over it.
    let tiled = json!({"media": "custom", "width": 60, "height": 50, "scaling": "tileFull"});
    let jobs = [
        json!({"format": "pdf", "settings": {"advanced": {"flattenerPreset": "High Resolution"}}}),
        json!({"format": "postscript"}),
        json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}}}),
    ];
    for job in &jobs {
        for (tiles, count) in [("1", 0), ("4", 1), ("", 1)] {
            let mut p = job.clone();
            for (k, v) in tiled.as_object().unwrap() {
                p["settings"][k] = v.clone();
            }
            p["settings"]["tileRange"] = json!(tiles);
            let v = s.execute("file.print", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
            assert_eq!(warnings(&v).iter().filter(|w| *w == NOTE).count(), count, "{job} tiles {tiles:?}: {}", v["warnings"]);
        }
    }
}

/// An opacity mask that holds a damaged image is dropped as a whole, so a tile that doesn't show
/// the image still loses the masked art and gets the warning.
#[test]
fn printing_warns_on_every_tile_of_an_opacity_mask_with_a_damaged_image() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(1);
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let art = s.execute("shape.rectangle", &json!({"x": board.x0 + 5.0, "y": board.y0 + 5.0, "width": 90, "height": 70})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"color": "#ffffff", "defaultsOnly": true})).unwrap();
    let white = s.execute("shape.rectangle", &json!({"x": board.x0 + 5.0, "y": board.y0 + 5.0, "width": 90, "height": 70})).unwrap()["id"].clone();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    let at = s.doc().unwrap().doc.node(cut).and_then(|n| n.geometric_bounds()).unwrap();
    s.execute("object.move", &json!({"ids": [cut.0], "dx": board.x0 + 75.0 - at.x0, "dy": board.y0 + 60.0 - at.y0})).unwrap();
    let mask = s.execute("object.group", &json!({"ids": [white, cut.0]})).unwrap()["id"].clone();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [art, mask]})).unwrap();
    // The image is on the last of the four tiles; the masked rectangle reaches all of them.
    let tiled = json!({"media": "custom", "width": 60, "height": 50, "scaling": "tileFull", "tileRange": "1"});
    let jobs = [
        json!({"format": "pdf", "settings": {"advanced": {"flattenerPreset": "High Resolution"}}}),
        json!({"format": "postscript"}),
        json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}}}),
    ];
    for job in &jobs {
        let mut p = job.clone();
        for (k, v) in tiled.as_object().unwrap() {
            p["settings"][k] = v.clone();
        }
        let v = s.execute("file.print", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
        assert_eq!(warnings(&v).iter().filter(|w| *w == NOTE).count(), 1, "{job} tile 1: {}", v["warnings"]);
    }
}

/// A masked rectangle inside a symbol reaches all four tiles, so a tile that does not show
/// the damaged image still gets the warning.
#[test]
fn printing_warns_on_a_tile_of_a_symbol_with_a_damaged_image_in_its_opacity_mask() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(1);
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let art = s.execute("shape.rectangle", &json!({"x": board.x0 + 5.0, "y": board.y0 + 5.0, "width": 90, "height": 70})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"color": "#ffffff", "defaultsOnly": true})).unwrap();
    let white = s.execute("shape.rectangle", &json!({"x": board.x0 + 5.0, "y": board.y0 + 5.0, "width": 90, "height": 70})).unwrap()["id"].clone();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    let at = s.doc().unwrap().doc.node(cut).and_then(|n| n.geometric_bounds()).unwrap();
    s.execute("object.move", &json!({"ids": [cut.0], "dx": board.x0 + 75.0 - at.x0, "dy": board.y0 + 60.0 - at.y0})).unwrap();
    let mask = s.execute("object.group", &json!({"ids": [white, cut.0]})).unwrap()["id"].clone();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [art, mask]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Masked rectangle", "ids": [art], "keepArt": false})).unwrap();
    // The image is on the last tile, and the masked rectangle reaches all four tiles. Print as
    // Bitmap draws the whole artboard into one image, so the rectangle is left out of every tile.
    let p = json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true},
        "media": "custom", "width": 60, "height": 50, "scaling": "tileFull", "tileRange": "1"}});
    let v = s.execute("file.print", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
    assert_eq!(warnings(&v).iter().filter(|w| *w == NOTE).count(), 1, "tile 1: {}", v["warnings"]);
}

/// A valid opacity mask, even one that draws an image, doesn't put the warning on a tile that
/// doesn't show the damaged image.
#[test]
fn printing_ignores_an_unrelated_opacity_mask_off_the_damaged_tile() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(1);
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    let at = s.doc().unwrap().doc.node(cut).and_then(|n| n.geometric_bounds()).unwrap();
    s.execute("object.move", &json!({"ids": [cut.0], "dx": board.x0 + 75.0 - at.x0, "dy": board.y0 + 60.0 - at.y0})).unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": board.x0 + 70.0, "y": board.y0 + 55.0, "width": 25, "height": 20})).unwrap();
    s.execute("object.setProps", &json!({"ids": [r["id"].as_u64().unwrap()], "opacity": 50})).unwrap();
    // The first tile has ordinary art and a symbol instance with decodable images in their opacity masks.
    let png = crate::tests_links::png(8, 8, [128, 128, 128]);
    for (x, name, keep_art) in [(board.x0 + 5.0, "Masked rectangle", true), (board.x0 + 30.0, "Masked instance", false)] {
        let art = s.execute("shape.rectangle", &json!({"x": x, "y": board.y0 + 5.0, "width": 20, "height": 20})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"color": "#ffffff", "defaultsOnly": true})).unwrap();
        let white = s.execute("shape.rectangle", &json!({"x": x, "y": board.y0 + 5.0, "width": 20, "height": 20})).unwrap()["id"].clone();
        let r = s.execute("file.place", &json!({"name": "good.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
        let good = r["ids"][0].as_u64().unwrap();
        let at = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(good)).and_then(|n| n.geometric_bounds()).unwrap();
        s.execute("object.move", &json!({"ids": [good], "dx": x + 5.0 - at.x0, "dy": board.y0 + 10.0 - at.y0})).unwrap();
        let mask = s.execute("object.group", &json!({"ids": [white, good]})).unwrap()["id"].clone();
        s.execute("transparency.makeOpacityMask", &json!({"ids": [art, mask]})).unwrap();
        s.execute("symbol.new", &json!({"name": name, "ids": [art], "keepArt": keep_art})).unwrap();
    }
    let tiled = json!({"media": "custom", "width": 60, "height": 50, "scaling": "tileFull"});
    let jobs = [
        json!({"format": "pdf", "settings": {"advanced": {"flattenerPreset": "High Resolution"}}}),
        json!({"format": "postscript"}),
        json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}}}),
    ];
    for job in &jobs {
        for (tiles, count) in [("1", 0), ("4", 1)] {
            let mut p = job.clone();
            for (k, v) in tiled.as_object().unwrap() {
                p["settings"][k] = v.clone();
            }
            p["settings"]["tileRange"] = json!(tiles);
            let v = s.execute("file.print", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
            assert_eq!(warnings(&v).iter().filter(|w| *w == NOTE).count(), count, "{job} tiles {tiles:?}: {}", v["warnings"]);
        }
    }
}

/// A symbol whose valid opacity mask is on the first tile and whose damaged image, outside any
/// mask, is on the last tile: only a job that prints the last tile gets the warning.
#[test]
fn printing_notes_a_damaged_image_in_a_symbol_only_on_its_tile() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(1);
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let art = s.execute("shape.rectangle", &json!({"x": board.x0 + 5.0, "y": board.y0 + 5.0, "width": 20, "height": 20})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"color": "#ffffff", "defaultsOnly": true})).unwrap();
    let white = s.execute("shape.rectangle", &json!({"x": board.x0 + 5.0, "y": board.y0 + 5.0, "width": 20, "height": 20})).unwrap()["id"].clone();
    let png = crate::tests_links::png(8, 8, [128, 128, 128]);
    let r = s.execute("file.place", &json!({"name": "good.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    let good = r["ids"][0].as_u64().unwrap();
    let at = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(good)).and_then(|n| n.geometric_bounds()).unwrap();
    s.execute("object.move", &json!({"ids": [good], "dx": board.x0 + 10.0 - at.x0, "dy": board.y0 + 10.0 - at.y0})).unwrap();
    let mask = s.execute("object.group", &json!({"ids": [white, good]})).unwrap()["id"].clone();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [art, mask]})).unwrap();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    let at = s.doc().unwrap().doc.node(cut).and_then(|n| n.geometric_bounds()).unwrap();
    s.execute("object.move", &json!({"ids": [cut.0], "dx": board.x0 + 75.0 - at.x0, "dy": board.y0 + 60.0 - at.y0})).unwrap();
    let see_through =
        s.execute("shape.rectangle", &json!({"x": board.x0 + 70.0, "y": board.y0 + 55.0, "width": 25, "height": 20})).unwrap()["id"].clone();
    s.execute("object.setProps", &json!({"ids": [see_through], "opacity": 50})).unwrap();
    s.execute("symbol.new", &json!({"name": "Mixed", "ids": [art, cut.0, see_through], "keepArt": false})).unwrap();
    let tiled = json!({"media": "custom", "width": 60, "height": 50, "scaling": "tileFull"});
    let jobs = [
        json!({"format": "pdf", "settings": {"advanced": {"flattenerPreset": "High Resolution"}}}),
        json!({"format": "postscript"}),
        json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}}}),
    ];
    for job in &jobs {
        for (tiles, count) in [("1", 0), ("4", 1)] {
            let mut p = job.clone();
            for (k, v) in tiled.as_object().unwrap() {
                p["settings"][k] = v.clone();
            }
            p["settings"]["tileRange"] = json!(tiles);
            let v = s.execute("file.print", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
            assert_eq!(warnings(&v).iter().filter(|w| *w == NOTE).count(), count, "{job} tiles {tiles:?}: {}", v["warnings"]);
        }
    }
}

/// Only the tile reached by the masked member of a symbol is missing art.
#[test]
fn printing_notes_a_damaged_symbol_opacity_mask_only_on_its_tile() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(1);
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let first = s.execute("shape.rectangle", &json!({"x": board.x0 + 5.0, "y": board.y0 + 5.0, "width": 20, "height": 20})).unwrap()["id"].clone();
    let art = s.execute("shape.rectangle", &json!({"x": board.x0 + 70.0, "y": board.y0 + 55.0, "width": 25, "height": 20})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"color": "#ffffff", "defaultsOnly": true})).unwrap();
    let white = s.execute("shape.rectangle", &json!({"x": board.x0 + 70.0, "y": board.y0 + 55.0, "width": 25, "height": 20})).unwrap()["id"].clone();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    let at = s.doc().unwrap().doc.node(cut).and_then(|n| n.geometric_bounds()).unwrap();
    s.execute("object.move", &json!({"ids": [cut.0], "dx": board.x0 + 75.0 - at.x0, "dy": board.y0 + 60.0 - at.y0})).unwrap();
    let mask = s.execute("object.group", &json!({"ids": [white, cut.0]})).unwrap()["id"].clone();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [art, mask]})).unwrap();
    let see_through =
        s.execute("shape.rectangle", &json!({"x": board.x0 + 70.0, "y": board.y0 + 55.0, "width": 25, "height": 20})).unwrap()["id"].clone();
    s.execute("object.setProps", &json!({"ids": [see_through], "opacity": 50})).unwrap();
    s.execute("symbol.new", &json!({"name": "Mixed mask", "ids": [first, art, see_through], "keepArt": false})).unwrap();
    let tiled = json!({"media": "custom", "width": 60, "height": 50, "scaling": "tileFull"});
    let jobs = [
        json!({"format": "pdf", "settings": {"advanced": {"flattenerPreset": "High Resolution"}}}),
        json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}}}),
    ];
    for job in &jobs {
        for (tiles, count) in [("1", 0), ("4", 1)] {
            let mut p = job.clone();
            for (k, v) in tiled.as_object().unwrap() {
                p["settings"][k] = v.clone();
            }
            p["settings"]["tileRange"] = json!(tiles);
            let v = s.execute("file.print", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
            assert_eq!(warnings(&v).iter().filter(|w| *w == NOTE).count(), count, "{job} tiles {tiles:?}: {}", v["warnings"]);
        }
    }
}

/// A mirrored copy spans tiles 3 and 4, with its damaged mask image entirely on tile 4.
#[test]
fn printing_notes_a_damaged_repeat_opacity_mask_on_each_tile_its_copy_reaches() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(1);
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let art = s.execute("shape.rectangle", &json!({"x": board.x0 + 5.0, "y": board.y0 + 5.0, "width": 20, "height": 30})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"color": "#ffffff", "defaultsOnly": true})).unwrap();
    let white = s.execute("shape.rectangle", &json!({"x": board.x0 + 5.0, "y": board.y0 + 5.0, "width": 20, "height": 30})).unwrap()["id"].clone();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 8, 8);
    let at = s.doc().unwrap().doc.node(cut).and_then(|n| n.geometric_bounds()).unwrap();
    s.execute("object.move", &json!({"ids": [cut.0], "dx": board.x0 + 8.0 - at.x0, "dy": board.y0 + 8.0 - at.y0})).unwrap();
    let mask = s.execute("object.group", &json!({"ids": [white, cut.0]})).unwrap()["id"].clone();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [art, mask]})).unwrap();
    s.execute("object.repeat.mirror", &json!({"ids": [art], "angle": -45, "offset": 40})).unwrap();
    let tiled = json!({"media": "custom", "width": 60, "height": 50, "scaling": "tileFull"});
    let jobs = [
        json!({"format": "pdf", "settings": {"advanced": {"flattenerPreset": "High Resolution"}}}),
        json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}}}),
    ];
    for job in &jobs {
        for (tiles, count) in [("2", 0), ("3", 1), ("4", 1)] {
            let mut p = job.clone();
            for (k, v) in tiled.as_object().unwrap() {
                p["settings"][k] = v.clone();
            }
            p["settings"]["tileRange"] = json!(tiles);
            let v = s.execute("file.print", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
            assert_eq!(warnings(&v).iter().filter(|w| *w == NOTE).count(), count, "{job} tiles {tiles:?}: {}", v["warnings"]);
        }
    }
}

/// A damaged mask inside a placed document removes art on every tile the masked object reaches.
#[test]
fn printing_notes_a_damaged_placed_document_opacity_mask_on_each_tile_it_reaches() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut source = session(1);
    let board = source.doc().unwrap().doc.artboards[0].rect;
    let rect = json!({"x": board.x0 + 5.0, "y": board.y0 + 5.0, "width": 90, "height": 70});
    let art = source.execute("shape.rectangle", &rect).unwrap()["id"].clone();
    source.execute("paint.setFill", &json!({"color": "#ffffff", "defaultsOnly": true})).unwrap();
    let white = source.execute("shape.rectangle", &rect).unwrap()["id"].clone();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut source, 8, 8);
    let at = source.doc().unwrap().doc.node(cut).and_then(|n| n.geometric_bounds()).unwrap();
    source.execute("object.move", &json!({"ids": [cut.0], "dx": board.x0 + 75.0 - at.x0, "dy": board.y0 + 60.0 - at.y0})).unwrap();
    let mask = source.execute("object.group", &json!({"ids": [white, cut.0]})).unwrap()["id"].clone();
    source.execute("transparency.makeOpacityMask", &json!({"ids": [art, mask]})).unwrap();
    let dir = crate::tests_links::Folder::new("print-placed-damaged-mask");
    let path = dir.file("masked.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&source.doc().unwrap().doc)).unwrap();

    let mut s = session(1);
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let placed = s.execute("file.place", &json!({"path": path, "link": true, "at": [board.center().x, board.center().y]})).unwrap();
    assert_eq!(placed["linked"], true);
    let id = vectorcraft_doc::NodeId(placed["ids"][0].as_u64().unwrap());
    assert!(matches!(s.doc().unwrap().doc.node(id).unwrap().kind, vectorcraft_doc::NodeKind::PlacedDocument(_)));
    let tiled = json!({"media": "custom", "width": 60, "height": 50, "scaling": "tileFull"});
    let jobs = [
        json!({"format": "pdf", "settings": {"advanced": {"flattenerPreset": "High Resolution"}}}),
        json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}}}),
    ];
    for job in &jobs {
        for tiles in ["1", "2", "3", "4"] {
            let mut p = job.clone();
            for (k, v) in tiled.as_object().unwrap() {
                p["settings"][k] = v.clone();
            }
            p["settings"]["tileRange"] = json!(tiles);
            let v = s.execute("file.print", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
            assert_eq!(warnings(&v).iter().filter(|w| *w == NOTE).count(), 1, "{job} tiles {tiles:?}: {}", v["warnings"]);
        }
    }
}

/// A placed document moves its unlinked mask across tile boundaries with the masked art.
#[test]
fn printing_notes_a_damaged_unlinked_placed_document_opacity_mask_on_a_translated_tile() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut source = session(1);
    let board = source.doc().unwrap().doc.artboards[0].rect;
    let rect = json!({"x": board.x0 + 5.0, "y": board.y0 + 5.0, "width": 50, "height": 35});
    let art = source.execute("shape.rectangle", &rect).unwrap()["id"].clone();
    source.execute("paint.setFill", &json!({"color": "#ffffff", "defaultsOnly": true})).unwrap();
    let white = source.execute("shape.rectangle", &rect).unwrap()["id"].clone();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut source, 8, 8);
    let at = source.doc().unwrap().doc.node(cut).and_then(|n| n.geometric_bounds()).unwrap();
    source.execute("object.move", &json!({"ids": [cut.0], "dx": board.x0 + 7.0 - at.x0, "dy": board.y0 + 6.0 - at.y0})).unwrap();
    let mask = source.execute("object.group", &json!({"ids": [white, cut.0]})).unwrap()["id"].clone();
    source.execute("transparency.makeOpacityMask", &json!({"ids": [art, mask]})).unwrap();
    source.execute("transparency.unlinkOpacityMask", &json!({"ids": [art]})).unwrap();
    let dir = crate::tests_links::Folder::new("print-placed-damaged-unlinked-mask");
    let path = dir.file("masked.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&source.doc().unwrap().doc)).unwrap();

    let mut s = session(1);
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let placed = s.execute("file.place", &json!({"path": path, "link": true, "at": [board.center().x + 40.0, board.center().y + 35.0]})).unwrap();
    assert_eq!(placed["linked"], true);
    let id = vectorcraft_doc::NodeId(placed["ids"][0].as_u64().unwrap());
    assert!(matches!(s.doc().unwrap().doc.node(id).unwrap().kind, vectorcraft_doc::NodeKind::PlacedDocument(_)));
    // Tile 4 contains the translated rectangle, while the damaged image lies on tile 1.
    let tiled = json!({"media": "custom", "width": 60, "height": 50, "scaling": "tileFull", "tileRange": "4"});
    let jobs = [
        json!({"format": "pdf", "settings": {"advanced": {"flattenerPreset": "High Resolution"}}}),
        json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}}}),
    ];
    for mut p in jobs {
        for (k, v) in tiled.as_object().unwrap() {
            p["settings"][k] = v.clone();
        }
        let v = s.execute("file.print", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
        assert_eq!(warnings(&v).iter().filter(|w| *w == NOTE).count(), 1, "{p}: {}", v["warnings"]);
    }
}

/// A placed document moves the unlinked masks inside its symbols with the instances that draw them.
#[test]
fn printing_notes_a_damaged_unlinked_symbol_opacity_mask_in_a_placed_document_on_a_translated_tile() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut source = session(1);
    let board = source.doc().unwrap().doc.artboards[0].rect;
    let rect = json!({"x": board.x0 + 5.0, "y": board.y0 + 5.0, "width": 50, "height": 35});
    let art = source.execute("shape.rectangle", &rect).unwrap()["id"].clone();
    source.execute("paint.setFill", &json!({"color": "#ffffff", "defaultsOnly": true})).unwrap();
    let white = source.execute("shape.rectangle", &rect).unwrap()["id"].clone();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut source, 8, 8);
    let at = source.doc().unwrap().doc.node(cut).and_then(|n| n.geometric_bounds()).unwrap();
    source.execute("object.move", &json!({"ids": [cut.0], "dx": board.x0 + 7.0 - at.x0, "dy": board.y0 + 6.0 - at.y0})).unwrap();
    let mask = source.execute("object.group", &json!({"ids": [white, cut.0]})).unwrap()["id"].clone();
    source.execute("transparency.makeOpacityMask", &json!({"ids": [art, mask]})).unwrap();
    source.execute("transparency.unlinkOpacityMask", &json!({"ids": [art]})).unwrap();
    source.execute("symbol.new", &json!({"name": "Unlinked mask", "ids": [art], "keepArt": false})).unwrap();
    let doc = &source.doc().unwrap().doc;
    let def = doc.symbols.iter().find(|d| d.name == "Unlinked mask").unwrap();
    let mut pending = vec![def.art.as_ref()];
    let mut unlinked = false;
    while let Some(n) = pending.pop() {
        unlinked |= n.extras().mask.as_ref().is_some_and(|m| !m.linked);
        pending.extend(n.children().into_iter().flatten().map(|c| c.as_ref()));
    }
    assert!(unlinked, "the symbol keeps the unlinked mask");
    let dir = crate::tests_links::Folder::new("print-placed-damaged-unlinked-symbol-mask");
    let path = dir.file("masked.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(doc)).unwrap();

    let mut s = session(1);
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let placed = s.execute("file.place", &json!({"path": path, "link": true, "at": [board.center().x + 40.0, board.center().y + 35.0]})).unwrap();
    assert_eq!(placed["linked"], true);
    let id = vectorcraft_doc::NodeId(placed["ids"][0].as_u64().unwrap());
    assert!(matches!(s.doc().unwrap().doc.node(id).unwrap().kind, vectorcraft_doc::NodeKind::PlacedDocument(_)));
    // Tile 4 contains the translated instance, while the damaged image lies on tile 1 in the placed file.
    let tiled = json!({"media": "custom", "width": 60, "height": 50, "scaling": "tileFull", "tileRange": "4"});
    let jobs = [
        json!({"format": "pdf", "settings": {"advanced": {"flattenerPreset": "High Resolution"}}}),
        json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}}}),
    ];
    for mut p in jobs {
        for (k, v) in tiled.as_object().unwrap() {
            p["settings"][k] = v.clone();
        }
        let v = s.execute("file.print", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
        assert_eq!(warnings(&v).iter().filter(|w| *w == NOTE).count(), 1, "{p}: {}", v["warnings"]);
    }
}

/// A masked rectangle across all four tiles in a triangular clip group whose outline misses tile 1
/// while its bounding box reaches it, with the damaged mask image on tile 4. Returns the session
/// and the clip group.
fn masked_rectangle_in_a_triangular_clip() -> (Session, u64) {
    let mut s = session(1);
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let art = s.execute("shape.rectangle", &json!({"x": board.x0 + 5.0, "y": board.y0 + 5.0, "width": 90, "height": 70})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"color": "#ffffff", "defaultsOnly": true})).unwrap();
    let white = s.execute("shape.rectangle", &json!({"x": board.x0 + 5.0, "y": board.y0 + 5.0, "width": 90, "height": 70})).unwrap()["id"].clone();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 8, 8);
    let at = s.doc().unwrap().doc.node(cut).and_then(|n| n.geometric_bounds()).unwrap();
    s.execute("object.move", &json!({"ids": [cut.0], "dx": board.x0 + 86.0 - at.x0, "dy": board.y0 + 66.0 - at.y0})).unwrap();
    let mask = s.execute("object.group", &json!({"ids": [white, cut.0]})).unwrap()["id"].clone();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [art, mask]})).unwrap();
    // The tiles meet at (60, 50). The sloped side passes 3 pt below that corner.
    let d = format!("M{} {} L{} {} L{} {} Z", board.x0 + 95.0, board.y0 + 15.0, board.x0 + 95.0, board.y0 + 75.0, board.x0 + 40.0, board.y0 + 75.0);
    let triangle = s.execute("path.create", &json!({"d": d})).unwrap()["id"].clone();
    let group = s.execute("object.clippingMask.make", &json!({"ids": [art, triangle]})).unwrap()["id"].as_u64().unwrap();
    (s, group)
}

/// Print as Bitmap and the flattener warn on the tiles the clipping path shows masked art on, not
/// on a tile that only its bounding box reaches.
#[test]
fn printing_ignores_a_damaged_opacity_mask_on_a_tile_its_clipping_path_misses() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let (mut s, _) = masked_rectangle_in_a_triangular_clip();
    for advanced in [json!({"printAsBitmap": true}), json!({"flattenerPreset": "High Resolution"})] {
        for (tile, count) in [("1", 0), ("2", 1), ("3", 1), ("4", 1)] {
            let p = json!({"format": "pdf", "settings": {"advanced": advanced, "media": "custom", "width": 60, "height": 50,
                "scaling": "tileFull", "tileRange": tile}});
            let v = s.execute("file.print", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
            assert_eq!(warnings(&v).iter().filter(|w| *w == NOTE).count(), count, "{p}: {}", v["warnings"]);
        }
    }
}

/// The shadow of a clip group in a placed document paints outside the clipping path, so a tile that
/// only the shadow reaches keeps the warning.
#[test]
fn printing_notes_a_damaged_opacity_mask_where_the_shadow_of_its_clip_group_falls() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let (mut source, group) = masked_rectangle_in_a_triangular_clip();
    source.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [group], "params": {"x": -20, "y": -20, "blur": 0}})).unwrap();
    let dir = crate::tests_links::Folder::new("print-placed-shadowed-clip");
    let path = dir.file("shadowed.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&source.doc().unwrap().doc)).unwrap();

    let mut s = session(1);
    let board = s.doc().unwrap().doc.artboards[0].rect;
    s.execute("file.place", &json!({"path": path, "link": true, "at": [board.center().x, board.center().y]})).unwrap();
    // At 3000 ppi the shadow is too large to draw whole, so the draw of tile 1 leaves the damaged
    // image out of it.
    let p = json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true, "bitmapResolution": 3000}, "media": "custom",
        "width": 60, "height": 50, "scaling": "tileFull", "tileRange": "1"}});
    let v = s.execute("file.print", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
    assert_eq!(warnings(&v).iter().filter(|w| *w == NOTE).count(), 1, "{}", v["warnings"]);
}

/// A masked rectangle outside a triangular clipping path casts a shadow inside it, in a placed
/// document. The tile that shows the shadow keeps the warning.
#[test]
fn printing_notes_a_damaged_opacity_mask_whose_shadow_falls_inside_the_clipping_path() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut source = session(1);
    let board = source.doc().unwrap().doc.artboards[0].rect;
    // The rectangle reaches tile 2, and the damaged image in its mask is on tile 1.
    let rect = json!({"x": board.x0 + 20.0, "y": board.y0 + 16.0, "width": 50, "height": 8});
    let art = source.execute("shape.rectangle", &rect).unwrap()["id"].clone();
    source.execute("paint.setFill", &json!({"color": "#ffffff", "defaultsOnly": true})).unwrap();
    let white = source.execute("shape.rectangle", &rect).unwrap()["id"].clone();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut source, 6, 6);
    let at = source.doc().unwrap().doc.node(cut).and_then(|n| n.geometric_bounds()).unwrap();
    source.execute("object.move", &json!({"ids": [cut.0], "dx": board.x0 + 21.0 - at.x0, "dy": board.y0 + 17.0 - at.y0})).unwrap();
    let mask = source.execute("object.group", &json!({"ids": [white, cut.0]})).unwrap()["id"].clone();
    source.execute("transparency.makeOpacityMask", &json!({"ids": [art, mask]})).unwrap();
    // The second rectangle makes the group's shadow too large to draw whole at 2400 ppi, so the
    // draw of tile 2 leaves the damaged image out of it.
    let tall =
        source.execute("shape.rectangle", &json!({"x": board.x0 + 5.0, "y": board.y0 + 5.0, "width": 10, "height": 70})).unwrap()["id"].clone();
    let shadowed = source.execute("object.group", &json!({"ids": [tall, art]})).unwrap()["id"].clone();
    source.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [shadowed], "params": {"x": 20, "y": 15, "blur": 0}})).unwrap();
    let d = format!("M{} {} L{} {} L{} {} Z", board.x0 + 95.0, board.y0 + 15.0, board.x0 + 95.0, board.y0 + 75.0, board.x0 + 40.0, board.y0 + 75.0);
    let triangle = source.execute("path.create", &json!({"d": d})).unwrap()["id"].clone();
    source.execute("object.clippingMask.make", &json!({"ids": [shadowed, triangle]})).unwrap();
    let dir = crate::tests_links::Folder::new("print-placed-shadow-in-clip");
    let path = dir.file("shadowed.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&source.doc().unwrap().doc)).unwrap();

    let mut s = session(1);
    let board = s.doc().unwrap().doc.artboards[0].rect;
    s.execute("file.place", &json!({"path": path, "link": true, "at": [board.center().x, board.center().y]})).unwrap();
    let p = json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true, "bitmapResolution": 2400}, "media": "custom",
        "width": 60, "height": 50, "scaling": "tileFull", "tileRange": "2"}});
    let v = s.execute("file.print", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
    assert_eq!(warnings(&v).iter().filter(|w| *w == NOTE).count(), 1, "{}", v["warnings"]);
}

/// The damaged-image warnings of tile 1 for a masked rectangle on tiles 2 and 4 of a placed
/// document, with a shadow at each of the offsets `shadows`.
fn warnings_beside_a_shadowed_mask(shadows: &[(i32, i32)]) -> usize {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut source = session(1);
    let board = source.doc().unwrap().doc.artboards[0].rect;
    let rect = json!({"x": board.x0 + 63.0, "y": board.y0 + 5.0, "width": 34, "height": 70});
    let art = source.execute("shape.rectangle", &rect).unwrap()["id"].clone();
    source.execute("paint.setFill", &json!({"color": "#ffffff", "defaultsOnly": true})).unwrap();
    let white = source.execute("shape.rectangle", &rect).unwrap()["id"].clone();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut source, 6, 6);
    let at = source.doc().unwrap().doc.node(cut).and_then(|n| n.geometric_bounds()).unwrap();
    source.execute("object.move", &json!({"ids": [cut.0], "dx": board.x0 + 90.0 - at.x0, "dy": board.y0 + 68.0 - at.y0})).unwrap();
    let mask = source.execute("object.group", &json!({"ids": [white, cut.0]})).unwrap()["id"].clone();
    source.execute("transparency.makeOpacityMask", &json!({"ids": [art, mask]})).unwrap();
    let shadowed = source.execute("object.group", &json!({"ids": [art]})).unwrap()["id"].clone();
    for (x, y) in shadows {
        source.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [shadowed], "params": {"x": x, "y": y, "blur": 0}})).unwrap();
    }
    let dir = crate::tests_links::Folder::new("print-placed-shadow-alone");
    let path = dir.file("shadowed.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&source.doc().unwrap().doc)).unwrap();

    let mut s = session(1);
    let board = s.doc().unwrap().doc.artboards[0].rect;
    s.execute("file.place", &json!({"path": path, "link": true, "at": [board.center().x, board.center().y]})).unwrap();
    // At 3200 ppi the shadow is too large to draw whole, so the draw of tile 1 leaves the damaged
    // image out of it.
    let p = json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true, "bitmapResolution": 3200}, "media": "custom",
        "width": 60, "height": 50, "scaling": "tileFull", "tileRange": "1"}});
    let v = s.execute("file.print", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
    warnings(&v).iter().filter(|w| *w == NOTE).count()
}

/// Tile 1 gets the warning when it shows only the shadow of the masked art, and none when the
/// shadow falls away from it.
#[test]
fn printing_notes_a_damaged_opacity_mask_on_a_tile_that_shows_only_the_shadow_of_its_art() {
    assert_eq!(warnings_beside_a_shadowed_mask(&[(-20, 0)]), 1);
    assert_eq!(warnings_beside_a_shadowed_mask(&[(20, 0)]), 0);
}

/// The second shadow is cast by the first one too, so the two together paint 4 pt to the left.
/// Tile 1 ends 3 pt to the left of the masked art, where neither shadow of the art alone falls.
#[test]
fn printing_notes_a_damaged_opacity_mask_on_a_tile_that_shows_only_the_shadow_of_its_shadow() {
    assert_eq!(warnings_beside_a_shadowed_mask(&[(-2, 2), (-2, -2)]), 1);
    assert_eq!(warnings_beside_a_shadowed_mask(&[(-1, 2), (-1, -2)]), 0);
}

/// With artboards ignored, the sheets follow the art: a damaged image the flattener or Print as
/// Bitmap draws into an image gets the warning once.
#[test]
fn printing_with_artboards_ignored_warns_about_a_damaged_image() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(1);
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    let at = s.doc().unwrap().doc.node(cut).and_then(|n| n.geometric_bounds()).unwrap();
    s.execute("object.move", &json!({"ids": [cut.0], "dx": board.x0 + 75.0 - at.x0, "dy": board.y0 + 60.0 - at.y0})).unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": board.x0 + 70.0, "y": board.y0 + 55.0, "width": 25, "height": 20})).unwrap();
    s.execute("object.setProps", &json!({"ids": [r["id"].as_u64().unwrap()], "opacity": 50})).unwrap();
    let jobs = [
        json!({"format": "pdf", "settings": {"advanced": {"flattenerPreset": "High Resolution"}, "artboards": "ignore"}}),
        json!({"format": "postscript", "settings": {"artboards": "ignore"}}),
        json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}, "artboards": "ignore"}}),
    ];
    for p in &jobs {
        let v = s.execute("file.print", p).unwrap_or_else(|e| panic!("{p}: {e}"));
        assert_eq!(warnings(&v).iter().filter(|w| *w == NOTE).count(), 1, "{p}: {}", v["warnings"]);
    }
}

/// With artboards ignored, a tile range that only the flattened art reaches is checked on the
/// flattened sheets: a damaged image on another tile gives no warning.
#[test]
fn printing_rechecks_a_damaged_image_when_flattening_makes_the_tile_range_valid() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    let at = s.doc().unwrap().doc.node(cut).and_then(|n| n.geometric_bounds()).unwrap();
    s.execute("object.move", &json!({"ids": [cut.0], "dx": 5.0 - at.x0, "dy": 5.0 - at.y0})).unwrap();
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(16, 16, image::Rgba([30, 200, 30, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let good = s.execute("file.place", &json!({"name": "good.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap()["ids"][0]
        .as_u64()
        .unwrap();
    let at = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(good)).and_then(|n| n.geometric_bounds()).unwrap();
    s.execute("object.move", &json!({"ids": [good], "dx": 60.0 - at.x1, "dy": 5.0 - at.y0})).unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 60, "height": 30})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.setProps", &json!({"ids": [r["id"]], "opacity": 50})).unwrap();
    // The raster border creates a second tile beyond the intact image, away from the damaged image.
    let settings = json!({"media": "custom", "width": 60, "height": 50, "scaling": "tileFull", "tileRange": "2",
        "artboards": "ignore", "advanced": {"flattenerPreset": "High Resolution"}});
    let set: vectorcraft_pdf::PrintSettings = serde_json::from_value(settings.clone()).unwrap();
    let Err(error) = vectorcraft_pdf::preview(&s.doc().unwrap().doc, &set) else { panic!("the original art has only one tile") };
    assert!(error.to_string().contains("tileRange"), "{error}");
    let v = s.execute("file.print", &json!({"format": "pdf", "settings": settings})).unwrap();
    assert!(!warnings(&v).iter().any(|w| w == NOTE), "{}", v["warnings"]);
}

#[test]
fn export_pdf_writes_a_path() {
    let mut s = session(2);
    let dir = std::env::temp_dir().join(format!("vc-exportpdf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("out.pdf").to_string_lossy().to_string();
    let v = export(&mut s, json!({"path": path, "range": "2"}));
    assert_eq!(v["path"], path.as_str());
    assert!(v.get("dataBase64").is_none());
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(v["bytes"], bytes.len());
    assert_eq!(pages(&bytes), 1);
    assert_eq!(s.doc().unwrap().path, None, "exporting never retargets the document");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn pdf_settings_summarise_changes_and_warnings() {
    let mut s = Session::new();
    let v = s.execute("document.pdfSettings", &json!({})).unwrap();
    assert_eq!(v["settings"]["compatibility"], "1.7");
    assert_eq!(v["presets"][0], default_preset_name(APP));
    assert_eq!(v["changed"], json!([]));
    assert_eq!(v["warnings"], json!([]));
    let p = json!({"compatibility": "1.5", "compression": {"compressText": false}, "createLayers": true, "security": {"copy": false, "openPassword": ""}});
    let v = s.execute("document.pdfSettings", &p).unwrap();
    let changed: Vec<&str> = v["changed"].as_array().unwrap().iter().map(|c| c["option"].as_str().unwrap()).collect();
    assert_eq!(changed, ["compatibility", "compression.compressText", "createLayers", "security.copy"], "key order");
    assert_eq!(v["changed"][0]["value"], "1.5");
    assert_eq!(v["warnings"].as_array().unwrap().len(), 1, "permissions (PDF layers are written at 1.5): {}", v["warnings"]);
    assert!(!v.to_string().contains("Password"), "passwords never come back");
    assert!(s.execute("document.pdfSettings", &json!({"compatibility": "9"})).is_err());
    // With the document: the in-memory export adds the document's own warnings.
    let mut s = session(1);
    s.execute("select.all", &json!({})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let g = s.doc().unwrap().selection.objects[0].0;
    // Raster effects are written as images: nothing to report.
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [g]})).unwrap();
    assert_eq!(s.execute("document.pdfSettings", &json!({"includeDocument": true})).unwrap()["warnings"], json!([]));
    s.execute("transparency.set", &json!({"knockout": "on"})).unwrap();
    // A knockout group is written as a PDF knockout group: nothing to report.
    assert_eq!(s.execute("document.pdfSettings", &json!({"includeDocument": true})).unwrap()["warnings"], json!([]));
    // One whose soft masks would draw a brushed stroke is approximated.
    let rect =
        |s: &mut Session, x: i32| s.execute("shape.rectangle", &json!({"x": x, "y": 45, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap();
    let (lower, upper) = (rect(&mut s, 20), rect(&mut s, 40));
    s.execute("brush.apply", &json!({"ids": [upper], "name": "3 pt. Round"})).unwrap();
    s.execute("object.setProps", &json!({"ids": [lower, upper], "opacity": 50, "knockoutShape": true})).unwrap();
    s.execute("select.set", &json!({"ids": [lower, upper]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("transparency.set", &json!({"knockout": "on"})).unwrap();
    assert_eq!(s.execute("document.pdfSettings", &json!({})).unwrap()["warnings"], json!([]));
    let full = s.execute("document.pdfSettings", &json!({"includeDocument": true})).unwrap();
    assert!(warnings(&full).iter().any(|w| w.contains("knockout groups")), "{}", full["warnings"]);
}

#[test]
fn document_check_refuses_unknown_pdf_options() {
    let s = Session::new();
    let params = json!({"compatiblity": "1.5"});
    let error = pdf::document_check(&s, "document.pdfSettings", &params).err().expect("the misspelled option is refused");
    assert!(error.to_string().contains("`compatiblity`"), "{error}");
}

fn has_tags(bytes: &[u8]) -> bool {
    String::from_utf8_lossy(bytes).contains("/StructTreeRoot")
}

/// `tagged` reaches the file through each PDF export, one of the art's bounds and one with a saved
/// preset included; without it, or with false, the file has no tags.
#[test]
fn tagged_writes_a_structure_tree_through_every_pdf_export() {
    let mut s = session(1);
    s.execute("pdf.preset.save", &json!({"name": "Mine"})).unwrap();
    for given in [json!({}), json!({"useArtboards": false}), json!({"preset": "Mine"})] {
        for tagged in [None, Some(false), Some(true)] {
            let mut p = given.clone();
            if let Some(tagged) = tagged {
                p["tagged"] = json!(tagged);
            }
            assert_eq!(has_tags(&b64(&export(&mut s, p.clone()))), tagged == Some(true), "{p}");
            let other = s.execute("document.export", &as_export(&p)).unwrap();
            assert_eq!(has_tags(&b64(&other)), tagged == Some(true), "document.export {p}");
        }
    }
}

#[test]
fn tagged_takes_only_true_or_false_and_a_file_that_can_have_tags() {
    let mut s = session(1);
    for id in ["document.exportPdf", "document.pdfSettings"] {
        for given in [json!("true"), json!(1), json!(null)] {
            let e = s.execute(id, &json!({"tagged": given})).unwrap_err().to_string();
            assert!(e.contains("`tagged` must be true or false"), "{id} {given}: {e}");
        }
        for old in [json!({"compatibility": "1.3"}), json!({"standard": "pdfX1a"}), json!({"standard": "pdfX3"})] {
            let mut p = old.clone();
            p["tagged"] = json!(true);
            let e = s.execute(id, &p).unwrap_err().to_string();
            assert!(e.contains("PDF 1.4 or later"), "{id} {old}: {e}");
        }
        s.execute(id, &json!({"tagged": true, "standard": "pdfA2b"})).unwrap();
    }
}

#[test]
fn document_check_validates_tagged_without_a_document() {
    let s = Session::new();
    for (params, message) in
        [(json!({"tagged": null}), "`tagged` must be true or false"), (json!({"tagged": true, "compatibility": "1.3"}), "PDF 1.4 or later")]
    {
        let error = pdf::document_check(&s, "document.pdfSettings", &params).err().expect("invalid tagging options");
        assert!(error.to_string().contains(message), "{error}");
    }
    assert!(pdf::document_check(&s, "document.pdfSettings", &json!({"tagged": true})).is_ok());
}

#[test]
fn pdf_settings_reports_tagged_when_true() {
    let mut s = Session::new();
    for params in [json!({}), json!({"tagged": false})] {
        let result = s.execute("document.pdfSettings", &params).unwrap();
        assert!(result.get("tagged").is_none());
        assert_eq!(result["changed"], json!([]));
    }
    let result = s.execute("document.pdfSettings", &json!({"tagged": true})).unwrap();
    assert_eq!(result["tagged"], true);
    assert_eq!(result["changed"], json!([{"option": "tagged", "value": true}]));
}

#[test]
fn saving_tagged_pdf13_without_artboards_writes_nothing() {
    let mut s = session(1);
    let params = json!({"path": "/x/y.pdf", "useArtboards": false, "tagged": true, "compatibility": "1.3"});
    let plan = save_plan(&s, SaveMode::SaveAs, &params).unwrap();
    let error = save_with(&mut s, plan, |_, _| panic!("nothing should be written")).unwrap_err();
    assert!(error.to_string().contains("PDF 1.4 or later"), "{error}");
}

#[test]
fn a_pdf_preset_refuses_tagged() {
    let mut s = session(1);
    for tagged in [true, false] {
        let e = s.execute("pdf.preset.save", &json!({"name": "Mine", "tagged": tagged})).unwrap_err().to_string();
        assert!(e.contains("doesn't keep `tagged`"), "{tagged}: {e}");
    }
    assert!(s.prefs.pdf_presets.is_empty(), "nothing is saved");
}

#[test]
fn an_imported_pdf_preset_drops_tagged_and_a_tagged_export_can_use_it() {
    let mut s = session(1);
    let file = json!({"format": "vcpdfpresets", "presets": [{"name": "Mine", "settings": {"tagged": true, "createLayers": true}}]});
    s.execute("pdf.preset.import", &json!({"data": file.to_string()})).unwrap();
    assert!(!s.prefs.pdf_presets[0].settings.tagged);

    for tagged in [json!(true), json!(null), json!("yes")] {
        let saved = json!({"pdfPresets": [{"name": "Mine", "settings": {"tagged": tagged, "createLayers": true}}]});
        let prefs: vectorcraft_engine::Prefs = serde_json::from_value(saved).unwrap();
        assert!(!prefs.pdf_presets[0].settings.tagged && prefs.pdf_presets[0].settings.create_layers, "{tagged}");
    }

    // The settings a query gives can be saved as a preset, which refuses `tagged`.
    let listed = s.execute("pdf.preset.list", &json!({})).unwrap()["presets"].as_array().unwrap().last().unwrap()["settings"].clone();
    let queried = s.execute("document.pdfSettings", &json!({"preset": "Mine", "tagged": true})).unwrap()["settings"].clone();
    for (name, mut settings) in [("Listed", listed), ("Queried", queried)] {
        assert_eq!(settings["createLayers"], true, "{name}");
        settings["name"] = json!(name);
        let saved = s.execute("pdf.preset.save", &settings).unwrap();
        assert_eq!(saved["settings"].get("tagged"), None, "{name}");
    }

    for tagged in [true, false] {
        let params = json!({"preset": "Mine", "tagged": tagged});
        let expanded = pdf::expand_preset(&s, "document.exportPdf", &params).unwrap();
        assert_eq!((&expanded["tagged"], &expanded["createLayers"]), (&json!(tagged), &json!(true)));
    }
}

/// The settings that a presets file holds can be given to `pdf.preset.save`, which refuses `tagged`. The
/// preferences leave it out too.
#[test]
fn written_pdf_presets_leave_out_tagged() {
    let mut s = session(1);
    s.execute("pdf.preset.save", &json!({"name": "Mine", "description": "For the web", "createLayers": true})).unwrap();
    let data = s.execute("pdf.preset.export", &json!({})).unwrap()["data"].as_str().unwrap().to_string();
    let exported: Value = serde_json::from_str(&data).unwrap();
    for preset in [&exported["presets"][0], &s.prefs.to_json()["pdfPresets"][0]] {
        assert_eq!((&preset["name"], &preset["description"]), (&json!("Mine"), &json!("For the web")));
        assert_eq!((preset["settings"].get("tagged"), &preset["settings"]["createLayers"]), (None, &json!(true)));
    }

    let mut settings = exported["presets"][0]["settings"].clone();
    settings["name"] = json!("Again");
    s.execute("pdf.preset.save", &settings).unwrap();
    assert_eq!(s.prefs.pdf_presets[1].settings, s.prefs.pdf_presets[0].settings);

    let mut other = session(1);
    other.execute("pdf.preset.import", &json!({"data": data})).unwrap();
    assert_eq!(other.prefs.pdf_presets, s.prefs.pdf_presets[..1]);
}

#[test]
fn a_pdf_presets_file_with_an_option_given_twice_is_refused() {
    let mut s = session(1);
    let file =
        |settings: &str| json!({"data": format!(r#"{{"format": "vcpdfpresets", "presets": [{{"name": "Mine", "settings": {{{settings}}}}}]}}"#)});
    for (settings, why) in [
        (r#""createLayers": "invalid", "createLayers": true"#, "invalid type: string"),
        (r#""createLayers": true, "tagged": false, "createLayers": true"#, "duplicate field `createLayers`"),
        (r#""marks": {"trim": false, "trim": true}"#, "duplicate field `trim`"),
        (r#""tagged": false, "tagged": true"#, "duplicate field `tagged`"),
    ] {
        let e = s.execute("pdf.preset.import", &file(settings)).unwrap_err().to_string();
        assert!(e.contains(why), "{settings}: {e}");
    }
    assert!(s.prefs.pdf_presets.is_empty(), "nothing is imported");

    s.execute("pdf.preset.import", &file(r#""tagged": "yes", "createLayers": true"#)).unwrap();
    assert!(s.prefs.pdf_presets[0].settings.create_layers);
}

#[test]
fn formats_list_the_pdf_options() {
    let mut s = Session::new();
    let v = s.execute("document.formats", &json!({})).unwrap();
    let pdf = v["formats"].as_array().unwrap().iter().find(|f| f["id"] == "pdf").unwrap();
    for k in ["artboard", "range", "preset", "standard", "compatibility", "compression", "security"] {
        assert!(pdf["options"].get(k).is_some(), "{k}");
    }
    assert_eq!(pdf["options"]["compatibility"]["default"], "1.7");
    assert_eq!(pdf["options"]["preset"]["default"], default_preset_name(APP));
}
