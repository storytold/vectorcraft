//! Illustrator EPS, `.ai` and PDF files open from the editing data they carry: layers, groups,
//! names, hidden objects, artboards, colours and images as they were; what the reader doesn't read
//! yet opens as before, with a warning saying why.

use std::io::Write as _;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
use vectorcraft_testkit::ai;
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with, pdf_with_catalog};

use super::*;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_aiimport.rs");

/// Part of #868. A printer can hide either layer and a designer can still change the label
/// inside its nested groups after editing and saving a PDF-compatible `.ai`.
#[test]
fn packaging_ai_keeps_ordered_layers_and_editable_groups_and_text() {
    let fixture = include_bytes!("../../../../engine/tests/fixtures/ai/packaging.ai");
    let dir = vectorcraft_testkit::TempDir::new("packaging-ai");
    let path = dir.join("revised.ai");
    let mut s = Session::new();
    let opened = open(&mut s, "packaging.ai", fixture, json!({})).unwrap();
    assert_eq!(opened["restored"], json!(false), "{opened}");
    let (_, _, text, _) = packaging_art(&s.doc().unwrap().doc, "Mint tea");

    let revised_label = "Mint tea tin";
    s.execute("text.setText", &json!({"id": text.0, "text": revised_label})).unwrap();
    s.execute("document.save", &json!({"path": path, "format": "ai"})).unwrap();

    let mut reopened = Session::new();
    reopened.execute("document.open", &json!({"path": path})).unwrap();
    packaging_art(&reopened.doc().unwrap().doc, revised_label);

    // The native attachment alone could mask a failure to write the editing copy for other apps.
    let saved = std::fs::read(&path).unwrap();
    let loaded = load_with("revised.ai", &saved, &LoadOptions { native: false, ..Default::default() }).unwrap();
    assert!(loaded.editing_data && !loaded.restored, "{:?}", loaded.warnings);
    let (artwork, dieline, text, cut) = packaging_art(&loaded.doc, revised_label);
    let mut handoff = Session::new();
    handoff.add_document(loaded.doc, None);
    for (layer, hidden, shown) in [(dieline, cut, text), (artwork, text, cut)] {
        handoff.execute("layer.setProps", &json!({"id": layer.0, "visible": false})).unwrap();
        let doc = &handoff.doc().unwrap().doc;
        assert!(!doc.is_visible(hidden) && doc.is_visible(shown));
        handoff.execute("layer.setProps", &json!({"id": layer.0, "visible": true})).unwrap();
    }
}

/// The dieline sits above the printed artwork. The editable label sits inside two groups,
/// alongside a path in the inner group and a separate graphic in the outer group.
fn packaging_art(doc: &Document, label_text: &str) -> (NodeId, NodeId, NodeId, NodeId) {
    let [artwork, dieline] = doc.layers.as_slice() else { panic!("expected two top-level layers") };
    assert_eq!(names(&doc.layers), ["Artwork", "Dieline"]);
    let [background, panel] = artwork.children().unwrap().as_slice() else { panic!("expected a background and a panel") };
    let [label, rule] = panel.children().unwrap().as_slice() else { panic!("expected a nested label and a rule") };
    assert_eq!(panel.name.as_deref(), Some("Front panel"));
    assert_eq!(label.name.as_deref(), Some("Label"));
    assert!(matches!(panel.kind, NodeKind::Group { .. }) && matches!(label.kind, NodeKind::Group { .. }));
    let [mark, text] = label.children().unwrap().as_slice() else { panic!("expected a mark and a live text object") };
    let [cut] = dieline.children().unwrap().as_slice() else { panic!("expected a separate cut path") };
    assert!(matches!(background.kind, NodeKind::Path { .. }) && matches!(rule.kind, NodeKind::Path { .. }));
    assert!(matches!(mark.kind, NodeKind::Path { .. }) && matches!(cut.kind, NodeKind::Path { .. }));
    let NodeKind::Text(label) = &text.kind else { panic!("expected the label to remain live text") };
    assert_eq!(label.plain_text(), label_text);
    assert!(doc.is_visible(text.id) && doc.is_visible(cut.id));
    (artwork.id, dieline.id, text.id, cut.id)
}

/// The texts in the first layer.
fn texts(s: &Session) -> Vec<String> {
    let art = s.doc().unwrap().doc.layers[0].children().unwrap();
    art.iter().filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some(t.plain_text()) } else { None }).collect()
}

/// The sample's structure, as [`ai::sample_data`] builds it.
fn check_sample(s: &Session) {
    let doc = &s.doc().unwrap().doc;
    assert_eq!(names(&doc.layers), ["Art", "Hidden"]);
    assert_eq!(doc.artboards.len(), 1);
    assert_eq!(doc.artboards[0].rect, craft_geom::Rect::new(0.0, 0.0, 200.0, 100.0));
    let art = doc.layers[0].children().unwrap();
    assert_eq!(names(art), ["Pair", "Ring", "Window"]);
    let pair = art[0].children().unwrap();
    assert_eq!(names(pair), ["Red", ""]);
    assert!(pair[0].visible && !pair[1].visible, "the hidden member stays hidden");
    assert!(matches!(art[1].kind, NodeKind::Compound { .. }));
    // The clipping path on top, as opening puts it.
    assert!(
        matches!(&art[2].kind, NodeKind::Group { clip: true, children } if matches!(children.last().map(|c| &c.kind), Some(NodeKind::Path { clipping: true, .. })))
    );
    let hidden = &doc.layers[1];
    assert!(!hidden.visible);
    let kids = hidden.children().unwrap();
    assert_eq!(names(kids), ["Shaded", "", "Sub", ""]);
    assert!(matches!(kids[0].appearance.fill().map(|f| &f.paint), Some(vectorcraft_color::Paint::Gradient(_))));
    assert_eq!((kids[1].opacity, kids[1].blend), (0.5, vectorcraft_color::BlendMode::Screen));
    assert!(kids[2].locked && matches!(kids[2].kind, NodeKind::Layer { .. }));
    let NodeKind::Image(im) = &kids[3].kind else { panic!("an image") };
    assert_eq!((im.width, im.height), (2, 1));
}

#[test]
fn an_illustrator_eps_opens_with_its_layers() {
    let mut s = Session::new();
    let r = open(&mut s, "art.eps", &ai::eps(&ai::sample_data(), ai::page_ps()), json!({})).unwrap();
    assert_eq!((&r["format"], &r["warnings"]), (&json!("eps"), &json!([])), "{r}");
    check_sample(&s);
    // Saved as EPS and opened again, it comes back the same.
    let eps = s.execute("document.exportEps", &json!({})).unwrap();
    let bytes = vectorcraft_format::base64_decode(eps["dataBase64"].as_str().unwrap()).unwrap();
    let r = open(&mut s, "again.eps", &bytes, json!({})).unwrap();
    assert_eq!(r["restored"], json!(true), "{r}");
    check_sample(&s);
}

#[test]
fn an_illustrator_ai_file_opens_from_its_editing_data() {
    let mut s = Session::new();
    let file = ai::ai(&compressed(&ai::sample_data()), ai::page_pdf());
    let r = open(&mut s, "art.ai", &file, json!({})).unwrap();
    assert_eq!(r["format"], json!("ai"), "{r}");
    assert!(r["warnings"].as_array().unwrap().iter().all(|w| !w.as_str().unwrap().contains("weren't read")), "{r}");
    check_sample(&s);
    // Pages picked: the PDF's.
    open(&mut s, "art.ai", &file, json!({"pages": "1"})).unwrap();
    assert_ne!(names(&s.doc().unwrap().doc.layers), ["Art", "Hidden"]);
}

/// A `.ai` of point type objects, each as its text, size, Horizontal Scale, Vertical Scale and leading,
/// one under another.
fn sized_type_ai(s: &mut Session, objects: &[(&str, f64, f64, f64, Value)]) -> Vec<u8> {
    s.execute("file.new", &json!({"width": 600, "height": 900})).unwrap();
    for (i, (text, size, h_scale, v_scale, leading)) in objects.iter().enumerate() {
        // Side by side, so that no two of them read as lines of one object.
        let made = s.execute("text.create", &json!({"text": text, "x": 30 + i % 2 * 250, "y": 70 + i * 85, "size": size})).unwrap();
        s.execute("text.setFormat", &json!({"ids": [made["id"]], "hScale": h_scale, "vScale": v_scale})).unwrap();
        s.execute("text.setStyle", &json!({"ids": [made["id"]], "leading": leading})).unwrap();
    }
    let saved = s.execute("document.save", &json!({"format": "ai"})).unwrap();
    vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap()
}

/// The size, Horizontal Scale and Vertical Scale of the type objects of `doc` by their text, as the
/// Character panel shows them, rounded to hundredths.
fn shown_sizes(doc: &Document) -> Vec<(String, [f64; 3])> {
    let mut out = vec![];
    doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            let style = t.effective_char_style(&t.first_style()).unwrap();
            out.push((t.plain_text(), [style.size, style.h_scale, style.v_scale].map(|v| (v * 100.0).round() / 100.0)));
        }
    });
    out.sort_by(|a, b| a.partial_cmp(b).unwrap());
    out
}

/// A page picked from a `.ai` comes in as its PDF art, where 40 pt type at 125% Vertical Scale and 50 pt
/// type are as high. Each keeps its own size and scales, opened and placed, also where two labels have
/// the same text. Two sizes that draw the same can't be told apart.
#[test]
fn a_picked_ai_page_keeps_the_font_size_and_the_character_scales() {
    let auto = || json!("auto");
    let mut s = Session::new();
    let objects = [
        ("Actual", 50.0, 100.0, 100.0, auto()),
        ("Both", 40.0, 125.0, 125.0, auto()),
        ("Repeated", 40.0, 100.0, 125.0, auto()),
        ("Repeated", 50.0, 100.0, 100.0, auto()),
        ("Same", 40.0, 125.0, 125.0, auto()),
        ("Same", 50.0, 100.0, 100.0, auto()),
        ("Smaller", 40.0, 90.0, 80.0, auto()),
        ("Wide", 40.0, 125.0, 100.0, auto()),
    ];
    let bytes = sized_type_ai(&mut s, &objects);
    let sizes = |text: &str, sizes: [f64; 3]| (text.to_string(), sizes);
    let expected = [
        sizes("Actual", [50.0, 100.0, 100.0]),
        sizes("Both", [40.0, 125.0, 125.0]),
        sizes("Repeated", [40.0, 100.0, 125.0]),
        sizes("Repeated", [50.0, 100.0, 100.0]),
        sizes("Same", [50.0, 100.0, 100.0]),
        sizes("Same", [50.0, 100.0, 100.0]),
        sizes("Smaller", [40.0, 90.0, 80.0]),
        sizes("Wide", [40.0, 125.0, 100.0]),
    ];
    let r = open(&mut s, "type.ai", &bytes, json!({"pages": "1"})).unwrap();
    assert_eq!(r["restored"], json!(false), "{r}");
    assert_eq!(shown_sizes(&s.doc().unwrap().doc), expected);

    s.execute("file.new", &json!({"width": 600, "height": 900})).unwrap();
    s.execute("file.place", &json!({"name": "type.ai", "dataBase64": vectorcraft_format::base64_encode(&bytes), "link": false})).unwrap();
    assert_eq!(shown_sizes(&s.doc().unwrap().doc), expected);

    // Recovery requires both layers and editing data.
    for options in [json!({"pages": "1", "editingData": false}), json!({"pages": "1", "layers": false})] {
        open(&mut s, "type.ai", &bytes, options).unwrap();
        assert!(shown_sizes(&s.doc().unwrap().doc).contains(&sizes("Both", [50.0, 100.0, 100.0])));
    }
}

/// A PDF page with live type and a square, and a separate text document for the type.
fn ai_page_with_type_sizes() -> (Vec<u8>, Vec<u8>) {
    let document = "\
/0 << /1 << /0 [ << /0 << /0 << /0 (Helvetica) >> >> >> ] >> \
/8 << /0 [ << /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 0 0 ] >> >> >> ] >> >>
/1 << /1 [ << /0 << /0 (Tall) /6 << /0 [ << /0 << /0 << /0 () /5 0 /6 << /0 0 /1 40.0 /7 1.25 >> >> >> /1 4 >> ] >> >> \
/1 << /0 [ << /0 0 >> ] >> >> ] /2 << /1 12.0 >> >>";
    let lines = ascii85(document.as_bytes()).as_bytes().chunks(60).map(|line| format!("%{}", String::from_utf8_lossy(line))).collect::<Vec<_>>();
    let block = format!("%AI11_BeginTextDocument\n/AI11TextDocument : /ASCII85Decode ,\n{}\n%AI11_EndTextDocument", lines.join("\n"));
    let private = compressed(ai::editing_data(200.0, 100.0, &block).as_bytes());
    let page = "0 g 10 10 40 40 re f BT /F1 50 Tf 80 Tz 100 30 Td (Tall) Tj ET";
    let broken = ai::ai(b"%AI12_CompressedData not zlib", page);
    (ai::ai(&private, page), broken)
}

#[test]
fn a_picked_ai_page_opens_with_page_sizes_if_the_editing_copy_cannot_be_decoded() {
    let (_, broken) = ai_page_with_type_sizes();
    let pdf = vectorcraft_pdf::open_pdf(&broken, None).unwrap();
    assert!(vectorcraft_eps::AiLayers::read_data(&pdf).is_some_and(|data| data.is_err()));
    let mut s = Session::new();
    let r = open(&mut s, "broken.ai", &broken, json!({"pages": "1"})).unwrap();
    assert_eq!(r["restored"], json!(false), "{r}");
    assert_eq!(shown_sizes(&s.doc().unwrap().doc), [("Tall".to_string(), [50.0, 80.0, 100.0])]);
}

#[test]
fn clipboard_pdf_fallback_recovers_type_sizes_only_with_editing_data() {
    let (bytes, _) = ai_page_with_type_sizes();
    let mut s = Session::new();
    for (editing, expected) in [(true, [40.0, 100.0, 125.0]), (false, [50.0, 80.0, 100.0])] {
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let p = json!({"dataBase64": vectorcraft_format::base64_encode(&bytes), "page": 1, "editingData": editing});
        let r = s.execute("clipboard.importPdf", &p).unwrap();
        assert_eq!(r["count"], json!(2), "{r}");
        s.execute("edit.paste", &json!({})).unwrap();
        assert_eq!(shown_sizes(&s.doc().unwrap().doc), [("Tall".to_string(), expected)], "editingData: {editing}");
    }
}

#[test]
fn embedding_a_linked_ai_page_recovers_the_sizes_of_an_embedded_placement() {
    let dir = vectorcraft_testkit::TempDir::new("embed-ai-type-size");
    let path = dir.join("type.ai");
    let mut s = Session::new();
    let bytes = sized_type_ai(&mut s, &[("Tall", 40.0, 100.0, 125.0, json!("auto"))]);
    std::fs::write(&path, &bytes).unwrap();

    s.execute("file.new", &json!({"width": 600, "height": 900})).unwrap();
    s.execute("file.place", &json!({"path": path, "page": 1, "link": false})).unwrap();
    let expected = shown_sizes(&s.doc().unwrap().doc);
    assert_eq!(expected, [("Tall".to_string(), [40.0, 100.0, 125.0])]);

    s.execute("file.new", &json!({"width": 600, "height": 900})).unwrap();
    let placed = s.execute("file.place", &json!({"path": path, "page": 1, "link": true})).unwrap();
    assert_eq!(placed["linked"], json!(true), "{placed}");
    let embedded = s.execute("links.embed", &json!({"ids": placed["ids"]})).unwrap();
    assert_eq!(embedded["embedded"], placed["ids"], "{embedded}");
    assert_eq!(shown_sizes(&s.doc().unwrap().doc), expected);
}

#[test]
fn saving_a_linked_ai_page_as_an_editable_group_recovers_its_type_sizes() {
    let dir = vectorcraft_testkit::TempDir::new("older-ai-type-size");
    let source = dir.join("type.ai");
    let older = dir.join("older.vectorcraft");
    let mut s = Session::new();
    let bytes = sized_type_ai(&mut s, &[("Tall", 40.0, 100.0, 125.0, json!("auto"))]);
    std::fs::write(&source, &bytes).unwrap();
    s.execute("file.new", &json!({"width": 600, "height": 900})).unwrap();
    let placed = s.execute("file.place", &json!({"path": source, "page": 1, "link": true})).unwrap();
    assert_eq!(placed["linked"], json!(true), "{placed}");
    s.execute("file.saveCopy", &json!({"path": older, "version": vectorcraft_format::PLACED_SINCE - 1})).unwrap();
    s.execute("document.open", &json!({"path": older})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let id = NodeId(placed["ids"][0].as_u64().unwrap());
    assert!(!doc.has_placed());
    assert!(matches!(doc.node(id).unwrap().kind, NodeKind::Group { .. }));
    assert_eq!(shown_sizes(doc), [("Tall".to_string(), [40.0, 100.0, 125.0])]);
}

/// The lines of type at 125% Vertical Scale are where the whole file has them when one page of it is
/// opened, with Auto leading and with a fixed one that is the Auto leading of the drawn size.
#[test]
fn a_picked_ai_page_keeps_its_lines_apart_as_the_whole_file_has_them() {
    let baselines = |doc: &Document| {
        let mut out: Vec<f64> = vec![];
        doc.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
                out.extend(laid.lines.iter().map(|l| (t.xf * kurbo::Point::new(l.x0, l.baseline)).y));
            }
        });
        out.sort_by(f64::total_cmp);
        out
    };
    for leading in [json!("auto"), json!(60)] {
        let mut s = Session::new();
        let bytes = sized_type_ai(&mut s, &[("One\nTwo\nThree", 40.0, 100.0, 125.0, leading.clone())]);
        open(&mut s, "lines.ai", &bytes, json!({"pages": "1"})).unwrap();
        let page = Document::clone(&s.doc().unwrap().doc);
        let whole = load_with("lines.ai", &bytes, &LoadOptions { native: false, ..Default::default() }).unwrap().doc;
        for doc in [&page, &whole] {
            let sizes = shown_sizes(doc);
            assert!(!sizes.is_empty());
            assert!(sizes.iter().all(|(_, sizes)| *sizes == [40.0, 100.0, 125.0]), "{leading}: {sizes:?}");
        }
        let (page, whole) = (baselines(&page), baselines(&whole));
        assert_eq!((page.len(), whole.len()), (3, 3), "{leading}");
        assert!(page.iter().zip(&whole).all(|(a, b)| (a - b).abs() < 0.05), "{leading}: {page:?}, not {whole:?}");
    }
}

#[test]
fn an_ai_file_opened_from_its_layers_keeps_the_cmyk_profile_of_its_pdf_part() {
    // Opening it registers a profile, which changes the generation other tests read.
    if !crate::tests::in_own_process("cmd::fileio::tests_aiimport::an_ai_file_opened_from_its_layers_keeps_the_cmyk_profile_of_its_pdf_part") {
        return;
    }
    // GUARDS: the CMYK profile the PDF part's `ICCBased` colours carry tags the document read from
    // the editing data too.
    let icc = vectorcraft_testkit::pdf::made_up_cmyk_profile("Layered CMY");
    let profile = vectorcraft_testkit::pdf::cmyk_profile_object(&icc);
    // The sample's page, its red rectangle painted in the profile's CMYK.
    let page = ai::page_pdf().replacen("1 0 0 rg", "/CS0 cs 0 1 1 0 scn", 1);
    let file = ai::ai_with_color_spaces(&compressed(&ai::sample_data()), &page, "/CS0 [/ICCBased 7 0 R]", &[&profile]);
    let mut s = Session::new();
    open(&mut s, "art.ai", &file, json!({})).unwrap();
    check_sample(&s);
    let name = s.doc().unwrap().doc.color_profiles.cmyk.clone().expect("tagged with the PDF part's CMYK profile");
    assert_eq!(vectorcraft_color::cms::icc_bytes(&name).unwrap().as_ref(), icc.as_slice());
}

#[test]
fn an_ai_file_read_from_its_layers_alone_keeps_the_cmyk_profile_of_its_pdf_part() {
    // Opening it registers a profile, which changes the generation other tests read.
    if !crate::tests::in_own_process("cmd::fileio::tests_aiimport::an_ai_file_read_from_its_layers_alone_keeps_the_cmyk_profile_of_its_pdf_part") {
        return;
    }
    // GUARDS: a `.ai` whose layers are read without importing its PDF part is tagged with the CMYK
    // profile the PDF part's `ICCBased` colours carry.
    let icc = vectorcraft_testkit::pdf::made_up_cmyk_profile("Alone CMY");
    let line = half_outlined_line(65.0, "rst draft", 0);
    let space = |p: PdfPage| PdfPage { resources: format!("{} /ColorSpace << /CS0 [/ICCBased {} 0 R] >>", p.resources, first_extra(1) + 2), ..p };
    let content = format!("{line} /CS0 cs 0 1 1 0 scn 120 20 40 40 re f");
    let file = half_outlined_ai_with(Some("first draft"), 0, &content, "", space, &[&vectorcraft_testkit::pdf::cmyk_profile_object(&icc)]);
    let before = vectorcraft_pdf::imports_of(&file);
    let loaded = load_with("alone.ai", &file, &LoadOptions::default()).unwrap();
    assert_eq!(vectorcraft_pdf::imports_of(&file), before, "read from the layers alone: {:?}", loaded.warnings);
    assert!(loaded.editing_data, "{:?}", loaded.warnings);
    let name = loaded.doc.color_profiles.cmyk.clone().expect("tagged with the PDF part's CMYK profile");
    assert_eq!(vectorcraft_color::cms::icc_bytes(&name).unwrap().as_ref(), icc.as_slice());
}

/// The sample's editing data in `mode`, its document data holding the profile `icc` as a save writes
/// it.
fn tagged_sample(mode: vectorcraft_doc::ColorMode, icc: &[u8]) -> Vec<u8> {
    tagged_data(ai::sample_data(), mode, icc)
}

/// The editing data `data` in `mode`, its document data holding the profile `icc` as a save writes
/// it.
fn tagged_data(mut data: Vec<u8>, mode: vectorcraft_doc::ColorMode, icc: &[u8]) -> Vec<u8> {
    let mut doc = Document::new(200.0, 100.0);
    doc.color_mode = mode;
    vectorcraft_pdf::tag_icc(&mut doc, icc, mode).unwrap();
    let options = vectorcraft_eps::AiEditingOptions { embed_profiles: true, ..Default::default() };
    let saved = String::from_utf8(vectorcraft_eps::export_ai_editing(&doc, &options).unwrap().program).unwrap();
    let (_, profile) = saved.split_once("%_/Dictionary : /NotRecorded ,\r\n").unwrap();
    let (profile, _) = profile.split_once("%_; /NotRecorded ,\r\n").unwrap();
    assert!(profile.contains("(AI12 Document Profile Data)"));
    let record =
        format!("%%EndSetup\n%AI9_BeginDocumentData\n%_/Document :\n%_/Dictionary :\n{profile}%_; /NotRecorded ,\n%_;\n%AI9_EndDocumentData\n");
    let model = if mode == vectorcraft_doc::ColorMode::Cmyk { 2 } else { 1 };
    for (line, with) in [("%%EndComments\n", format!("%AI9_ColorModel: {model}\n%%EndComments\n")), ("%%EndSetup\n", record)] {
        let at = data.windows(line.len()).position(|w| w == line.as_bytes()).unwrap();
        data.splice(at..at + line.len(), with.into_bytes());
    }
    data
}

/// The file of the built-in Display P3 profile with another creation date, which no profile available
/// here is.
fn made_up_rgb_profile() -> Vec<u8> {
    use vectorcraft_color::cms;
    let mut icc = cms::icc_bytes(cms::DISPLAY_P3).unwrap().to_vec();
    icc[30] ^= 1;
    icc
}

#[test]
fn an_ai_files_own_rgb_profile_stays_beside_the_cmyk_profile_of_its_pdf_part() {
    // Opening it registers profiles, which changes the generation other tests read.
    if !crate::tests::in_own_process("cmd::fileio::tests_aiimport::an_ai_files_own_rgb_profile_stays_beside_the_cmyk_profile_of_its_pdf_part") {
        return;
    }
    // GUARDS: a document read from the editing data keeps the bytes of the RGB profile it holds when
    // it takes the CMYK profile of the PDF part too.
    use vectorcraft_color::cms;
    let (rgb, cmyk) = (made_up_rgb_profile(), vectorcraft_testkit::pdf::made_up_cmyk_profile("Beside RGB"));
    let page = ai::page_pdf().replacen("1 0 0 rg", "/CS0 cs 0 1 1 0 scn", 1);
    let private = compressed(&tagged_sample(vectorcraft_doc::ColorMode::Rgb, &rgb));
    let profile = vectorcraft_testkit::pdf::cmyk_profile_object(&cmyk);
    let file = ai::ai_with_color_spaces(&private, &page, "/CS0 [/ICCBased 7 0 R]", &[&profile]);
    let mut s = Session::new();
    open(&mut s, "art.ai", &file, json!({})).unwrap();
    check_sample(&s);
    let tags = s.doc().unwrap().doc.color_profiles.clone();
    assert!(cms::icc_bytes(&tags.rgb.expect("the editing data's profile")).is_ok_and(|icc| *icc == *rgb));
    assert!(cms::icc_bytes(&tags.cmyk.expect("the PDF part's profile")).is_ok_and(|icc| *icc == *cmyk));
}

#[test]
fn an_ai_files_own_cmyk_profile_stands_for_the_mixed_ones_of_its_pdf_part() {
    // Opening it registers profiles, which changes the generation other tests read.
    if !crate::tests::in_own_process("cmd::fileio::tests_aiimport::an_ai_files_own_cmyk_profile_stands_for_the_mixed_ones_of_its_pdf_part") {
        return;
    }
    // GUARDS: a document tagged with the CMYK profile its editing data holds opens without the note
    // that its colours show through the working CMYK space.
    use vectorcraft_color::cms;
    let own = vectorcraft_testkit::pdf::made_up_cmyk_profile("Own CMYK");
    let pages = ["Page CMYK A", "Page CMYK B"].map(|label| {
        let icc = vectorcraft_testkit::pdf::made_up_cmyk_profile(label);
        vectorcraft_testkit::pdf::cmyk_profile_object(&icc)
    });
    let page = ai::page_pdf().replacen("1 0 0 rg", "/CS0 cs 0 1 1 0 scn", 1).replacen("f 100 50", "f /CS1 cs 0 1 1 0 scn 100 50", 1);
    let spaces = "/CS0 [/ICCBased 7 0 R] /CS1 [/ICCBased 8 0 R]";
    let mut s = Session::new();
    for (data, tagged) in [(ai::sample_data(), false), (tagged_sample(vectorcraft_doc::ColorMode::Cmyk, &own), true)] {
        let file = ai::ai_with_color_spaces(&compressed(&data), &page, spaces, &[&pages[0], &pages[1]]);
        let r = open(&mut s, "art.ai", &file, json!({})).unwrap();
        check_sample(&s);
        let noted = r["warnings"].as_array().unwrap().iter().any(|w| vectorcraft_pdf::is_cmyk_profile_note(w.as_str().unwrap()));
        assert_eq!(noted, !tagged, "{r}");
        let name = s.doc().unwrap().doc.color_profiles.cmyk.clone();
        assert_eq!(name.is_some(), tagged);
        assert!(name.is_none_or(|name| cms::icc_bytes(&name).is_ok_and(|icc| *icc == *own)));
    }
}

#[test]
fn the_open_policies_apply_to_the_profile_of_an_ai_files_editing_data() {
    // The color settings are the whole process's.
    if !crate::tests::in_own_process("cmd::fileio::tests_aiimport::the_open_policies_apply_to_the_profile_of_an_ai_files_editing_data") {
        return;
    }
    // GUARDS: Edit › Color Settings' RGB policy keeps the profile the editing data of a `.ai` holds,
    // or takes it off with a note, as for a file of any other format.
    let file = ai::ai(&compressed(&tagged_sample(vectorcraft_doc::ColorMode::Rgb, &made_up_rgb_profile())), ai::page_pdf());
    let mut s = Session::new();
    for (policy, kept) in [("preserveEmbedded", true), ("off", false)] {
        s.execute("edit.colorSettings", &json!({"rgbPolicy": policy})).unwrap();
        let r = open(&mut s, "art.ai", &file, json!({})).unwrap();
        check_sample(&s);
        assert_eq!(s.doc().unwrap().doc.color_profiles.rgb.is_some(), kept, "{policy}: {r}");
        let noted = r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("was not used: Color Settings' RGB policy"));
        assert_eq!(noted, !kept, "{policy}: {r}");
    }
}

/// A `.ai` whose layers waited on its PDF part only for the picture of a missing linked file opens
/// from them when the PDF part can't be imported, with the bleed and the CMYK profile it says.
#[test]
fn an_ai_file_with_a_missing_link_keeps_its_bleed_and_profile_when_its_pdf_part_cant_be_read() {
    // Opening it registers a profile, which changes the generation other tests read.
    if !crate::tests::in_own_process(
        "cmd::fileio::tests_aiimport::an_ai_file_with_a_missing_link_keeps_its_bleed_and_profile_when_its_pdf_part_cant_be_read",
    ) {
        return;
    }
    let icc = vectorcraft_testkit::pdf::made_up_cmyk_profile("Unread CMY");
    let place = "%AI5_BeginPlace\n%%FileType: 1\n[0.1 0 0 -0.1 -789.15 904.15] 8091.5 8241.5 8691.5 8541.5 4 4 0\n(/no/such/folder/photo.png)`\n\
         %AI26_BeginPlacedObjectPreview\n2 1 8 32 17 \x7f\x10\x10\x60\x7f\x10\x10\x60\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n";
    let head = format!("%AI3_TemplateBox: 100 50 100 50\n{}", ai::layer("Photo", place));
    let extra = first_extra(1) + 2;
    let page = |p: PdfPage| PdfPage {
        media: [0.0, 0.0, 220.0, 120.0],
        bleed: Some([0.0, 0.0, 220.0, 120.0]),
        trim: Some([10.0, 10.0, 210.0, 110.0]),
        resources: format!("{} /ColorSpace << /CS0 [/ICCBased {extra} 0 R] >> /XObject << /Fm0 {} 0 R >>", p.resources, extra + 1),
        ..p
    };
    // The import refuses a page that draws a form whose content is damaged; the file still opens.
    let profile = vectorcraft_testkit::pdf::cmyk_profile_object(&icc);
    for (content, unread) in [("20>", false), ("ZZ>", true)] {
        let form = format!("<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Filter /ASCIIHexDecode /Length 3 >>\nstream\n{content}\nendstream");
        let file = half_outlined_ai_with(Some("first draft"), 0, "/CS0 cs 0 1 1 0 scn 120 20 40 40 re f /Fm0 Do", &head, page, &[&profile, &form]);
        assert!(vectorcraft_pdf::open_pdf(&file, None).is_ok());
        let loaded = load_with("photo.ai", &file, &LoadOptions::default()).unwrap();
        let warnings = &loaded.warnings;
        assert_eq!(warnings.iter().any(|w| w.starts_with("the PDF part couldn't be read (")), unread, "{warnings:?}");
        assert!(loaded.editing_data && warnings.iter().any(|w| w == vectorcraft_eps::LINKED_PREVIEWS), "{warnings:?}");
        assert_eq!(names(&loaded.doc.layers), ["Photo", "Art"], "{warnings:?}");
        assert_eq!(loaded.doc.setup.bleed, [10.0; 4], "{warnings:?}");
        let name = loaded.doc.color_profiles.cmyk.clone().expect("tagged with the PDF part's CMYK profile");
        assert_eq!(vectorcraft_color::cms::icc_bytes(&name).unwrap().as_ref(), icc.as_slice());
    }
}

/// The same when its PDF part has only type, or nothing: the missing linked file is off the artboard,
/// and the layers, which have type of their own, open with the bleed and the size in points the page has.
#[test]
fn an_ai_file_with_a_missing_link_off_a_page_of_type_keeps_its_bleed_and_size() {
    let place = "%AI5_BeginPlace\n%%FileType: 1\n[0.1 0 0 -0.1 -409.15 904.15] 8091.5 8241.5 8691.5 8541.5 4 4 0\n(/no/such/folder/photo.png)`\n\
         %AI26_BeginPlacedObjectPreview\n2 1 8 32 17 \x7f\x10\x10\x60\x7f\x10\x10\x60\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n";
    let head = format!("%AI3_TemplateBox: 100 50 100 50\n{}", ai::layer("Photo", place));
    for content in [TEXT_ART, ""] {
        let page = |p: PdfPage| PdfPage {
            media: [0.0, 0.0, 220.0, 120.0],
            bleed: Some([0.0, 0.0, 220.0, 120.0]),
            trim: Some([10.0, 10.0, 210.0, 110.0]),
            content: content.into(),
            entries: format!("{} /UserUnit 2", p.entries),
            ..p
        };
        let loaded = load_with("photo.ai", &half_outlined_ai_on(Some("first draft"), 0, "", &head, page), &LoadOptions::default()).unwrap();
        let warnings = &loaded.warnings;
        assert!(loaded.editing_data && warnings.iter().any(|w| w == vectorcraft_eps::LINKED_PREVIEWS), "{content}: {warnings:?}");
        assert_eq!(names(&loaded.doc.layers), ["Photo", "Art"], "{content}: {warnings:?}");
        assert_eq!(loaded.doc.setup.bleed, [20.0; 4], "{content}: {warnings:?}");
        assert_eq!(loaded.doc.artboards[0].rect.size(), craft_geom::Size::new(400.0, 200.0), "{content}: {warnings:?}");
    }
}

/// The sample `.ai` with its private data `private` cut into streams of `size` bytes, each
/// deflated on its own, and `content` more in its page's content stream dictionary.
fn deflated_streams(private: &[u8], size: usize, content: &str) -> Vec<u8> {
    let parts: Vec<Vec<u8>> = private
        .chunks(size)
        .map(|part| {
            let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            e.write_all(part).unwrap();
            e.finish().unwrap()
        })
        .collect();
    let parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    ai::ai_with_parts(&parts, ai::page_pdf(), content, "/Filter /FlateDecode ")
}

/// A `.ai` whose private data streams are cut inside the compression's marker and inside the
/// compressed data opens with its layers.
#[test]
fn ai_private_data_cut_anywhere_opens_with_its_layers() {
    let private = compressed(&ai::sample_data());
    for size in [7, 1000] {
        let mut s = Session::new();
        let r = open(&mut s, "art.ai", &deflated_streams(&private, size, ""), json!({})).unwrap();
        assert!(r["warnings"].as_array().unwrap().iter().all(|w| !w.as_str().unwrap().contains("weren't read")), "{r}");
        check_sample(&s);
    }
}

/// Only bytes stored directly in the PDF can justify growth. The same Zstandard
/// program inside PDF FlateDecode streams must stay under the ordinary limit.
#[test]
fn deflated_private_streams_cannot_extend_the_editing_data_limit() {
    let data = ai::sample_data();
    let packed = ruzstd::encoding::compress_to_vec(data.as_slice(), ruzstd::encoding::CompressionLevel::Fastest);
    let private = [&b"%AI24_ZStandard_Data"[..], &packed].concat();
    let raw = ai::ai(&private, ai::page_pdf());
    let filtered = deflated_streams(&private, 37, "");
    let size = data.len() as u64;
    let read = |bytes: &[u8]| vectorcraft_eps::AiLayers::read_data(&vectorcraft_pdf::open_pdf(bytes, None).unwrap()).unwrap();
    vectorcraft_eps::with_ai_decode_limits(size / 2, size, || {
        assert_eq!(read(&raw).unwrap(), data);
        assert!(read(&filtered).unwrap_err().contains("decompresses to more than"));
    });
    assert_eq!(read(&filtered).unwrap(), data);
}

/// A `.ai` whose private data streams hold more than 256 MiB, once their own compression is undone,
/// opens with its layers when the editing data they hold is within the limit on it, also when its
/// PDF part can't be read (#4366): the streams are read one after the other as the data is
/// decoded, without a limit of their own.
#[cfg(target_pointer_width = "64")]
#[test]
fn ai_private_data_past_256_mib_opens_with_its_layers() {
    let data = ai::sample_data();
    let at = data.windows(13).position(|w| w == b"%%PageTrailer").unwrap();
    // A comment line the reader skips, so the data stays valid while it grows past 256 MiB.
    let mut program = Vec::with_capacity(data.len() + (257 << 20));
    program.extend_from_slice(&data[..at]);
    program.push(b'%');
    program.resize(at + (257 << 20), b'x');
    program.push(b'\n');
    program.extend_from_slice(&data[at..]);
    for content in ["", REFUSED_CONTENT] {
        let file = deflated_streams(&program, 64 << 20, content);
        assert!(file.len() < 4 << 20, "the filler deflates");
        let mut s = Session::new();
        let r = open(&mut s, "art.ai", &file, json!({})).unwrap();
        assert!(r["warnings"].as_array().unwrap().iter().all(|w| !w.as_str().unwrap().contains("weren't read")), "{content}: {r}");
        check_sample(&s);
    }
}

/// Opening a `.ai` or a PDF whose PDF part reads, or a `.ai` saved without PDF compatibility,
/// reads and checks the file once, on any thread, for the document it may carry, its pages, its
/// editing data and its File Info, with pages picked or not.
#[test]
fn an_ai_or_pdf_file_is_read_once_when_it_opens() {
    let ai_file = ai::ai(&compressed(&ai::sample_data()), ai::page_pdf());
    let pdf_file = pdf_with(&[PdfPage::new(100.0, 100.0, "0 0 1 rg 10 10 50 50 re f")], &[], None);
    let placeholder = ai::ai(&compressed(&ai::sample_data()), PLACEHOLDER);
    for (name, file) in [("art.ai", &ai_file), ("art.pdf", &pdf_file), ("placeholder.ai", &placeholder)] {
        for opts in [LoadOptions::default(), LoadOptions { pages: Some("1".into()), ..Default::default() }] {
            let before = vectorcraft_pdf::reads_of(file);
            let loaded = load_with(name, file, &opts).unwrap();
            assert_eq!(vectorcraft_pdf::reads_of(file) - before, 1, "{name}, pages {:?}", opts.pages);
            let editing_data = name == "placeholder.ai" || (name == "art.ai" && opts.pages.is_none());
            assert_eq!(loaded.editing_data, editing_data, "{name}, pages {:?}", opts.pages);
        }
    }
}

#[test]
fn an_ai_file_opens_with_its_artboard_options_raster_settings_and_author() {
    let document = "%_/Document :\n%_/Dictionary :\n%_/Dictionary :\n%_150 /Int (dpi.) ,\n%_1 /Bool (mask) ,\n%_; (AI Auto Rasterize) ,\n\
                    %_/Array :\n%_/Dictionary :\n%_3 /Int (DisplayMark) ,\n%_1.33 /Real (PAR) ,\n%_0 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n\
                    %_200 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_(Board) /UnicodeString (Name) ,\n%_; ,\n%_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n";
    // The sample (it holds binary samples) with `insert` before the first `at`.
    let before = |data: Vec<u8>, at: &[u8], insert: &str| {
        let i = data.windows(at.len()).position(|w| w == at).unwrap();
        [&data[..i], insert.as_bytes(), &data[i..]].concat()
    };
    let data = before(before(ai::sample_data(), b"%%EndComments", "%%For: (Ann Lee) (Studio)\n"), b"%AI5_BeginLayer", document);
    let mut s = Session::new();
    let r = open(&mut s, "art.ai", &ai::ai(&data, ai::page_pdf()), json!({})).unwrap();
    check_sample(&s);
    let d = &s.doc().unwrap().doc;
    assert!(r["warnings"].as_array().unwrap().iter().all(|w| !w.as_str().unwrap().contains("weren't read")), "{r}");
    let b = &d.artboards[0];
    assert_eq!((b.name.as_str(), b.show_center_mark, b.show_cross_hairs, b.show_video_safe_areas), ("Board", true, true, false));
    assert_eq!(b.video_ruler_pixel_aspect_ratio, 1.33);
    assert_eq!((d.raster_effects_ppi, d.raster_effects.clipping_mask), (150.0, true));
    assert_eq!(d.metadata.author, "Ann Lee");
}

#[test]
fn an_ai_file_opens_with_its_active_artboard() {
    let board = |x: i32, name: &str| {
        format!(
            "%_/Dictionary :\n%_{x} 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_{} 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_({name}) /UnicodeString (Name) ,\n%_; ,\n",
            x + 200
        )
    };
    let document = format!(
        "%_/Document :\n%_/Dictionary :\n%_/Array :\n{}{}%_; (ArtboardArray) ,\n%_1 /Int (CropAreaActive) ,\n%_; /NotRecorded ,\n%_;\n",
        board(0, "One"),
        board(300, "Two")
    );
    let data = ai::sample_data();
    let at = data.windows(15).position(|w| w == b"%AI5_BeginLayer").unwrap();
    let data = [&data[..at], document.as_bytes(), &data[at..]].concat();
    let mut s = Session::new();
    let r = open(&mut s, "art.ai", &ai::ai(&compressed(&data), PLACEHOLDER), json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    let names: Vec<&str> = d.artboards.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["One", "Two"], "{r}");
    assert_eq!(d.opened_artboard, Some(d.artboards[1].id), "{r}");
}

/// A `.ai` or `.ait` file VectorCraft wrote reopens, restored from the document it carries, on the
/// artboard its editing copy names as active; without the copy, on the first artboard.
#[test]
fn a_restored_ai_file_opens_on_the_artboard_active_when_saved() {
    let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
    let first = doc.artboards[0].clone();
    for (i, id) in [(1.0, 7), (2.0, 9)] {
        let x0 = i * 150.0;
        doc.artboards.push(vectorcraft_doc::Artboard { id, rect: craft_geom::Rect::new(x0, 0.0, x0 + 100.0, 100.0), ..first.clone() });
    }
    let mut s = Session::new();
    // The view's artboard, one the document doesn't have, none, and the first.
    for (active, opened, reopened) in
        [(Some(7), None, Some(7)), (Some(99), Some(9), Some(9)), (None, Some(9), Some(9)), (Some(first.id), Some(9), None)]
    {
        for (cmd, format) in [("document.save", "ai"), ("file.saveAsTemplate", "ait")] {
            let mut d = doc.clone();
            d.opened_artboard = opened;
            s.add_document(d, None);
            s.doc_mut().unwrap().active_artboard = active;
            let saved = s.execute(cmd, &json!({"format": format})).unwrap();
            let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
            let r = open(&mut s, &format!("again.{format}"), &bytes, json!({})).unwrap();
            assert_eq!(r["restored"], json!(true), "{r}");
            let d = &s.doc().unwrap().doc;
            assert_eq!(d.artboards.iter().map(|a| a.id).collect::<Vec<_>>(), [first.id, 7, 9]);
            assert_eq!(d.opened_artboard, reopened, "{format} {active:?} {opened:?}");
        }
    }
    // A file saved without its PDF part still has the editing copy.
    s.add_document(doc.clone(), None);
    s.doc_mut().unwrap().active_artboard = Some(7);
    let saved = s.execute("document.save", &json!({"format": "ai", "options": {"pdfCompatible": false}})).unwrap();
    let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    let r = open(&mut s, "again.ai", &bytes, json!({})).unwrap();
    assert_eq!(r["restored"], json!(true), "{r}");
    assert_eq!(s.doc().unwrap().doc.opened_artboard, Some(7), "{r}");
    // The embedded document's description says the artboard: the editing copy isn't unpacked.
    let decodes = |bytes: &[u8]| {
        let before = vectorcraft_eps::ai_decodes();
        let loaded = load_with("again.ai", bytes, &LoadOptions::default()).unwrap();
        assert!(loaded.restored);
        (vectorcraft_eps::ai_decodes() - before, loaded.doc.opened_artboard)
    };
    assert_eq!(decodes(&bytes), (0, Some(7)));
    // A file from before it did is restored on the artboard its editing copy names.
    let said = b"; active artboard 1";
    let at = bytes.windows(said.len()).position(|w| w == said).unwrap();
    let mut bytes = bytes;
    bytes[at..at + said.len()].fill(b' ');
    assert_eq!(decodes(&bytes), (1, Some(7)));
    // That one is unpacked only for its active artboard. A copy that fits the layer allowance alone
    // must not get that allowance for this lookup.
    let pdf = vectorcraft_pdf::open_pdf(&bytes, None).unwrap();
    let size = vectorcraft_eps::AiLayers::read_data(&pdf).unwrap().unwrap().len() as u64;
    vectorcraft_eps::with_ai_decode_limits(size - 1, size, || {
        assert!(vectorcraft_eps::AiLayers::read_data(&pdf).unwrap().is_ok());
        // The command switches native restoration off with editingData. Exercise
        // the loader directly so the two options can vary independently.
        for editing_data in [true, false] {
            let opts = LoadOptions { native: true, editing_data, ..Default::default() };
            let loaded = load_with("again.ai", &bytes, &opts).unwrap();
            assert!(loaded.restored);
            assert_eq!(loaded.doc.opened_artboard, None);
        }
    });
    // Without the editing copy, the file reopens on the first artboard.
    s.add_document(doc.clone(), None);
    s.doc_mut().unwrap().active_artboard = Some(7);
    let saved = s.execute("document.save", &json!({"format": "ai", "options": {"editingData": false}})).unwrap();
    let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    let r = open(&mut s, "again.ai", &bytes, json!({})).unwrap();
    assert_eq!(r["restored"], json!(true), "{r}");
    assert_eq!(s.doc().unwrap().doc.opened_artboard, None, "{r}");
}

/// A PDF that carries both its VectorCraft document and an editing copy for other apps (its art
/// reaches past the page) is opened, inspected and placed without unpacking the copy, and opens on
/// the artboard that was active. An older file, whose description doesn't say which one was, opens on
/// it too, and has the copy unpacked only where there are artboards to choose from.
#[test]
fn a_pdf_with_its_document_is_read_without_its_editing_copy() {
    for (artboards, active) in [(1, 0), (3, 0), (3, 2)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 60, "height": 40, "artboards": artboards})).unwrap();
        s.execute("shape.rectangle", &json!({"x": -500, "y": 10, "width": 600, "height": 20})).unwrap();
        let mut doc = (*s.doc().unwrap().doc).clone();
        doc.opened_artboard = (active > 0).then(|| doc.artboards[active].id);
        let opened = doc.opened_artboard;
        s.add_document(doc, None);
        let v = s.execute("document.exportPdf", &json!({})).unwrap();
        let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
        assert!(vectorcraft_pdf::illustrator_data(&bytes, None).is_some(), "the file has an editing copy");
        assert_eq!(vectorcraft_pdf::editing(&bytes).unwrap().active_artboard, Some(active));
        let before = vectorcraft_eps::ai_decodes();
        let r = open(&mut s, "art.pdf", &bytes, json!({})).unwrap();
        assert_eq!(r["restored"], json!(true), "{r}");
        assert_eq!(s.doc().unwrap().doc.opened_artboard, opened, "{artboards} artboards, {active} active");
        let data = vectorcraft_format::base64_encode(&bytes);
        s.execute("document.pdfInfo", &json!({"name": "art.pdf", "dataBase64": data, "thumbnail": 1})).unwrap();
        s.execute("file.place", &json!({"name": "art.pdf", "dataBase64": data, "link": false})).unwrap();
        assert_eq!(vectorcraft_eps::ai_decodes() - before, 0, "{artboards} artboards, {active} active");

        let said = format!("; active artboard {active}");
        let at = bytes.windows(said.len()).position(|w| w == said.as_bytes()).unwrap();
        let mut older = bytes.clone();
        older[at..at + said.len()].fill(b' ');
        assert_eq!(vectorcraft_pdf::editing(&older).unwrap().active_artboard, None);
        let before = vectorcraft_eps::ai_decodes();
        let loaded = load_with("older.pdf", &older, &LoadOptions::default()).unwrap();
        assert!(loaded.restored);
        assert_eq!(loaded.doc.opened_artboard, opened, "{artboards} artboards, {active} active, no note");
        assert_eq!(vectorcraft_eps::ai_decodes() - before, usize::from(artboards > 1), "{artboards} artboards, no note");
    }
}

#[test]
fn an_ai_unread_group_keeps_its_layers_and_live_neighbor() {
    let live = format!("0 0 1 0 k\n{}f", ai::rect(10.0, 10.0, 14.0, 14.0));
    let unread = format!("u\n0 0 1 0 k\n{}f\nZZ\nU\n{}", ai::rect(50.0, 10.0, 54.0, 14.0), ai::named("Unread"));
    let data = ai::editing_data(200.0, 100.0, &(ai::layer("Live", &live) + &ai::layer("Mixed", &unread)));
    let page = "0 0 1 0 k 10 10 4 4 re f 1 0 0 0 k 50 10 4 4 re f";
    let mut session = Session::new();
    let result = open(&mut session, "unread.ai", &ai::ai(&compressed(data.as_bytes()), page), json!({})).unwrap();
    let doc = &session.doc().unwrap().doc;
    assert_eq!(names(&doc.layers), ["Live", "Mixed"], "{result}");
    assert!(matches!(doc.layers[0].children().unwrap()[0].kind, NodeKind::Path { .. }), "{result}");
    assert!(matches!(doc.layers[1].children().unwrap()[0].kind, NodeKind::Group { .. }), "{result}");
    assert_eq!(doc.layers[1].children().unwrap()[0].name.as_deref(), Some("Unread"), "{result}");
    let replacement = &doc.layers[1].children().unwrap()[0].children().unwrap()[0];
    assert!(
        matches!(replacement.appearance.items.first(), Some(vectorcraft_doc::AppearanceItem::Fill(fill))
        if fill.paint == vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(1.0, 0.0, 0.0, 0.0))),
        "{result}"
    );
    assert!(result["warnings"].to_string().contains("`ZZ` (1)"), "{result}");
}

/// The page art that stands for an object the editing data of a PDF can't give comes in as numbers
/// in the document's RGB profile, as the art read from the editing data is: the page's colors in
/// that profile keep their numbers, beside one in DeviceRGB that comes in as the same sRGB numbers too.
#[test]
fn a_pdfs_page_art_comes_in_the_rgb_profile_of_its_editing_data() {
    use vectorcraft_color::{Color, Paint, cms};
    let live = format!("0 1 1 0 0.8 0.3 0.3 Xa\n{}f", ai::rect(10.0, 10.0, 14.0, 14.0));
    let unread = format!("u\n0 0 1 0 k\n{}f\nZZ\nU\n{}", ai::rect(50.0, 10.0, 54.0, 14.0), ai::named("Unread"));
    let data = ai::editing_data(200.0, 100.0, &(ai::layer("Live", &live) + &ai::layer("Mixed", &unread)));
    let icc = cms::icc_bytes(cms::DISPLAY_P3).unwrap();
    let data = tagged_data(data.into_bytes(), vectorcraft_doc::ColorMode::Rgb, &icc);
    let page = "/CS0 cs 0.8 0.3 0.3 scn 10 10 4 4 re f 50 10 4 4 re f";
    let profile = vectorcraft_testkit::pdf::rgb_profile_object(&icc);
    let file = |page: &str| ai::pdf_with_color_spaces(&compressed(&data), page, "/CS0 [/ICCBased 7 0 R]", &[&profile]);
    let read = vectorcraft_pdf::import_with_report(&file(page), &Default::default()).unwrap().document;
    let mut same = vec![];
    read.layers.iter().for_each(|l| l.walk(&mut |n| same.extend(n.appearance.fill().and_then(|f| f.paint.color()))));
    // Under the first square, which hides it.
    let [r, g, b] = same[0].to_rgb();
    let beside = format!("{r} {g} {b} rg 10 10 4 4 re f {page}");
    for page in [page, &beside] {
        let mut session = Session::new();
        let result = open(&mut session, "tagged.pdf", &file(page), json!({})).unwrap();
        let doc = &session.doc().unwrap().doc;
        assert_eq!(names(&doc.layers), ["Live", "Mixed"], "{result}");
        assert_eq!(doc.color_profiles.rgb.as_deref(), Some(cms::DISPLAY_P3), "{result}");
        let stand_in = &doc.layers[1].children().unwrap()[0].children().unwrap()[0];
        for (what, node) in [("read", &doc.layers[0].children().unwrap()[0]), ("from the page", stand_in)] {
            let Some(Paint::Solid { color: Color::Rgb { r, g, b }, .. }) = node.appearance.fill().map(|f| &f.paint) else {
                panic!("{what}: {:?}, {result}", node.appearance)
            };
            let near = [(*r, 0.8), (*g, 0.3), (*b, 0.3)].iter().all(|(got, want): &(f32, f32)| (got - want).abs() < 0.015);
            assert!(near, "{page}, {what}: {r} {g} {b}, {result}");
        }
    }
}

/// The page is compared with the layers through the profile that both have their numbers in: a vector
/// square on the page and an image in its place in the layers, of the same numbers in a profile far
/// from sRGB, look the same.
#[test]
fn a_page_is_compared_with_the_layers_in_the_profile_of_the_editing_data() {
    // Opening it registers profiles, which changes the generation other tests read.
    if !crate::tests::in_own_process("cmd::fileio::tests_aiimport::a_page_is_compared_with_the_layers_in_the_profile_of_the_editing_data") {
        return;
    }
    // Its curves are straight, so a middle color shows much lighter than the same numbers in sRGB.
    let mut icc = made_up_rgb_profile();
    for tag in [b"rTRC", b"gTRC", b"bTRC"] {
        let at = icc.windows(4).position(|w| w == tag).unwrap() + 4;
        let curve = icc[at..at + 4].iter().fold(0, |n, b| n << 8 | usize::from(*b));
        icc[curve..curve + 12].copy_from_slice(b"curv\0\0\0\0\0\0\0\0");
    }
    // One pixel, (115, 110, 115), as hex samples.
    let raster = "%AI5_File:\n%AI5_BeginRaster\n() 1 XG\n/DeviceRGB XN\n[ 120 0 0 60 10 90 ] 1 1 0 Xh\n\
         [ 120 0 0 60 10 90 ] 0 0 1 1 1 1 8 3 0 1 0 0 4 4 0 0\n%%BeginData: 8\rXI\n736e73\n%%EndData\r\nXH\r\n%AI5_EndRaster\r\nN\r\n";
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Photo", raster));
    let data = tagged_data(data.into_bytes(), vectorcraft_doc::ColorMode::Rgb, &icc);
    let profile = vectorcraft_testkit::pdf::rgb_profile_object(&icc);
    let page = "/CS0 cs 0.451 0.431 0.451 scn 10 30 120 60 re f";
    let file = ai::pdf_with_color_spaces(&compressed(&data), page, "/CS0 [/ICCBased 7 0 R]", &[&profile]);
    let mut session = Session::new();
    let result = open(&mut session, "photo.pdf", &file, json!({})).unwrap();
    let doc = &session.doc().unwrap().doc;
    assert_eq!(names(&doc.layers), ["Photo"], "{result}");
    let art = doc.layers[0].children().unwrap();
    assert!(art.len() == 1 && matches!(art[0].kind, NodeKind::Image(_)), "{art:#?} {result}");
    assert_eq!(result["warnings"], json!([]), "{result}");
}

#[test]
fn a_differing_object_keeps_the_layers_with_a_note() {
    let square = |cmyk: &str, x: f64| format!("{cmyk} k\n{}f\n", ai::rect(x, 40.0, x + 16.0, 56.0));
    let front = square("0 0 0 1", 90.0) + &square("0 0 1 0", 160.0);
    let data = ai::editing_data(200.0, 100.0, &(ai::layer("Back", &square("0 0 1 0", 20.0)) + &ai::layer("Front", &front)));
    let page = "0 0 1 0 k 20 40 16 16 re f 1 0 0 0 k 90 40 16 16 re f 0 0 1 0 k 160 40 16 16 re f";
    let mut session = Session::new();
    let result = open(&mut session, "differs.ai", &ai::ai(&compressed(data.as_bytes()), page), json!({})).unwrap();
    let doc = &session.doc().unwrap().doc;
    assert_eq!(names(&doc.layers), ["Back", "Front"], "{result}");
    let front = doc.layers[1].children().unwrap();
    assert!(matches!(front[0].kind, NodeKind::Group { .. }) && matches!(front[1].kind, NodeKind::Path { .. }), "{result}");
    let replacement = &front[0].children().unwrap()[0];
    assert!(
        matches!(replacement.appearance.items.first(), Some(vectorcraft_doc::AppearanceItem::Fill(fill))
        if fill.paint == vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(1.0, 0.0, 0.0, 0.0))),
        "{result}"
    );
    assert!(
        result["warnings"].to_string().contains("objects that drew differently from the file's own page came in as its art: Front (1)"),
        "{result}"
    );
    // An export to the file's own path is refused unless it is given `acknowledgeLoss`.
    let d = std::env::temp_dir().join(format!("vc-aidiffers-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("differs.ai");
    let file = ai::ai(&compressed(data.as_bytes()), page);
    std::fs::write(&path, &file).unwrap();
    let path = path.to_string_lossy().to_string();
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": path})).unwrap();
    let e = s.execute("document.export", &json!({"path": path})).unwrap_err().to_string();
    assert!(e.contains("left things out") && e.contains("objects that drew differently"), "{e}");
    assert_eq!(std::fs::read(&path).unwrap(), file);
    s.execute("document.export", &json!({"path": path, "acknowledgeLoss": true})).unwrap();
    assert_ne!(std::fs::read(&path).unwrap(), file);
    std::fs::remove_dir_all(d).ok();
}

/// A palette of three swatches and a color group `Inks` holding a fourth.
const INKS_PALETTE: &str = "%AI5_BeginPalette\n0 0 Pb\n0 0 0 0 1 1 1 Xa\n(White)\nPc\n0.04 0.3 0 0 81.96 21 -8 (Pink ink) 0 2 Xx\n(Pink ink)\nPc\n\
                            0.06 0.98 1 0 (Red ink) 0 x\n(Red ink)\nPc\n1 (Inks) 1 Pg\n0.02 0.1 1 0 (Yellow ink) 0 x\n(Yellow ink)\nPc\nPB\n%AI5_EndPalette\n";

/// A `.ai` file opens with the swatches its palette holds, spot colours the art doesn't use and colour
/// groups included, in place of the default swatches; art painted with Registration (`XZ`) still
/// opens from the editing data.
#[test]
fn an_ai_file_opens_with_the_swatches_of_its_palette() {
    // The square the page draws, in the red ink, after a stroke colour of Registration.
    let art = format!("0 0 0 0 0 0 0 ([Registration]) 0 1 XZ\n0.06 0.98 1 0 (Red ink) 0 x\n{}f\n", ai::rect(10.0, 50.0, 40.0, 90.0));
    let data = ai::editing_data(200.0, 100.0, &format!("{INKS_PALETTE}{}", ai::layer("Art", &art)));
    let mut s = Session::new();
    let r = open(&mut s, "inks.ai", &ai::ai(&compressed(data.as_bytes()), "1 0 0 rg 10 50 30 40 re f"), json!({})).unwrap();
    assert_eq!(r["format"], json!("ai"), "{r}");
    let doc = &s.doc().unwrap().doc;
    assert_eq!(names(&doc.layers), ["Art"], "opened from the editing data: {r}");
    let swatches: Vec<&str> = doc.swatches.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(swatches, ["[None]", "White", "Pink ink", "Red ink"]);
    let pink = doc.swatch("Pink ink").unwrap();
    assert!(pink.spot && pink.global);
    assert_eq!(pink.paint.color(), Some(vectorcraft_color::Color::lab(81.96, 21.0, -8.0)), "a Lab ink keeps its Lab values");
    let groups: Vec<&str> = doc.swatch_groups.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(groups, ["Inks"]);
    assert!(doc.swatch("Yellow ink").is_some_and(|s| s.spot), "an ink the art doesn't use");
    let red = &doc.layers[0].children().unwrap()[0];
    assert!(
        matches!(red.appearance.fill().map(|f| &f.paint), Some(vectorcraft_color::Paint::Solid { swatch: Some(n), .. }) if n == "Red ink"),
        "{:?}",
        red.appearance.fill()
    );
}

/// A `.ai` opens with the graphic styles of its style list, in the list's order, and an object read
/// as itself with a listed style is linked to it.
#[test]
fn an_ai_file_opens_with_the_graphic_styles_of_its_style_list() {
    let style = |name: &str, xa: &str| {
        format!(
            "/KnownStyle :\n({name}) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
             /CompoundFilter :\n(Stack Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
             /BasicFilter :\n(Fill Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n/FillStyle : 0 O\n{xa}0 1 Xd\n/Def ;\n (FillStyle) ,\n; /Dict ;\n /Part ,\n\
             /BasicFilter :\n(Conduit Filter) 0 0 /Filter ,\n1 /Visible ,\n;\n /Part ,\n;\n /Part ,\n;\n"
        )
    };
    let styles = format!(
        "%AI9_BeginArtStyles\n{}{}%AI9_EndArtStyles\n%AI9_BeginArtStyleList\n(Red)\n(Blue)\n%AI9_EndArtStyleList\n",
        style("Blue", "0 0 0 0 0 0 1 Xa\n"),
        style("Red", "0 0 0 0 1 0 0 Xa\n")
    );
    let hidden = ai::rect(10.0, 50.0, 40.0, 90.0).replace('\n', "\n%_");
    let art = format!("0 Ae\nu\n0 0 0 0 1 0 0 Xa\n{}f\nU\n%_{hidden}f\n1 (Red) XW\n", ai::rect(10.0, 50.0, 40.0, 90.0));
    let data = ai::editing_data(200.0, 100.0, &format!("{styles}{}", ai::layer("Art", &art)));
    let mut s = Session::new();
    let r = open(&mut s, "styles.ai", &ai::ai(&compressed(data.as_bytes()), "1 0 0 rg 10 50 30 40 re f"), json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(names(&doc.layers), ["Art"], "opened from the editing data: {r}");
    let styles: Vec<(&str, u32)> = doc.graphic_styles.iter().map(|g| (g.name.as_str(), g.id)).collect();
    assert_eq!(styles, [("Red", 1), ("Blue", 2)]);
    let square = &doc.layers[0].children().unwrap()[0];
    assert_eq!(square.extras().graphic_style, Some(1), "{square:#?}");
}

/// A `.ai` whose editing data has a palette and no layers, as a swatch library is saved, opens as its
/// PDF part with the swatches and color groups of its palette in place of the default swatches.
#[test]
fn an_ai_file_without_layers_opens_with_the_swatches_of_its_palette() {
    let data = ai::editing_data(200.0, 100.0, INKS_PALETTE);
    let mut s = Session::new();
    let r = open(&mut s, "inks.ai", &ai::ai(&compressed(data.as_bytes()), "1 0 0 rg 10 50 30 40 re f"), json!({})).unwrap();
    assert_eq!(r["format"], json!("ai"), "{r}");
    let doc = &s.doc().unwrap().doc;
    let swatches: Vec<&str> = doc.swatches.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(swatches, ["[None]", "White", "Pink ink", "Red ink"], "{r}");
    let groups: Vec<&str> = doc.swatch_groups.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(groups, ["Inks"]);
    assert!(doc.swatch("Yellow ink").is_some_and(|s| s.spot));
}

/// Other Library… on a `.ai` swatch library (a palette and no layers) gives the library the swatches
/// of its palette, a gradient swatch among them, not the default swatches.
#[test]
fn a_swatch_library_in_a_ai_file_without_layers_loads_its_palette() {
    let gradient =
        "%AI5_BeginGradient: (Sky)\n(Sky) 0 2 Bd\n[\n%_0 0 0 0 1 1 1 2 1 6 50 0 Bs\n%_0 0 0 1 0 0 0 2 0.5 6 50 100 Bs\nBD\n%AI5_EndGradient\n";
    let palette = INKS_PALETTE.replace("0 0 Pb\n", "0 0 Pb\nBb\n2 (Sky) 0 0 0 1 1 0 0 1 0 0 1 Bg\n0 BB\n(Sky)\nPc\n");
    let data = ai::editing_data(200.0, 100.0, &format!("{gradient}{palette}"));
    let file = ai::ai(&compressed(data.as_bytes()), "1 0 0 rg 10 50 30 40 re f");
    let mut s = Session::new();
    let p = json!({"dataBase64": vectorcraft_format::base64_encode(&file), "name": "inks.ai"});
    let r = s.execute("swatch.library.load", &p).unwrap();
    assert_eq!(r["count"], json!(5), "{r}");
    let lib = s.execute("swatch.library.get", &json!({"library": r["library"]})).unwrap();
    let swatches: Vec<&str> = lib["swatches"].as_array().unwrap().iter().map(|w| w["name"].as_str().unwrap()).collect();
    assert_eq!(swatches, ["Sky", "White", "Pink ink", "Red ink", "Yellow ink"], "{lib}");
    assert_eq!(lib["groups"][0]["name"], json!("Inks"), "{lib}");
    let doc = s.execute("document.open", &json!({"name": "inks.ai", "dataBase64": p["dataBase64"]}));
    assert!(doc.is_ok(), "{doc:?}");
    let sky = s.doc().unwrap().doc.swatch("Sky").map(|w| w.paint.clone());
    assert!(matches!(sky, Some(vectorcraft_color::Paint::Gradient(_))), "{sky:?}");
}

/// A `.ai` swatch library (a palette and no layers) holding White, the gradient Sky and, in the
/// color group Textures, the swatch Tiles of the 4 pt pattern Dots, whose square is painted with
/// `square` (a color operator), a color the palette doesn't list.
fn textures_library(square: &str) -> Vec<u8> {
    let dots = format!("%AI3_BeginPattern: (Dots)\n(Dots) 0 0 4 4\n%_{square}\n%_1 1 m\n%_3 1 L\n%_3 3 L\n%_1 3 L\n%_f\nE\n%AI3_EndPattern\n");
    let gradient =
        "%AI5_BeginGradient: (Sky)\n(Sky) 0 2 Bd\n[\n%_0 0 0 0 1 1 1 2 1 6 50 0 Bs\n%_0 0 0 1 0 0 0 2 0.5 6 50 100 Bs\nBD\n%AI5_EndGradient\n";
    let palette = "%AI5_BeginPalette\n0 0 Pb\n0 0 0 0 1 1 1 Xa\n(White)\nPc\nBb\n2 (Sky) 0 0 0 1 1 0 0 1 0 0 1 Bg\n0 BB\n(Sky)\nPc\n\
                   1 (Textures) 1 Pg\n(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n(Tiles)\nPc\nPB\n%AI5_EndPalette\n";
    let data = ai::editing_data(200.0, 100.0, &format!("{dots}{gradient}{palette}"));
    ai::ai(&compressed(data.as_bytes()), "1 0 0 rg 10 50 30 40 re f")
}

/// `swatch.library.load` of `file` named `name` → its library id.
fn load_library(s: &mut Session, name: &str, file: &[u8]) -> Value {
    let p = json!({"dataBase64": vectorcraft_format::base64_encode(file), "name": name});
    s.execute("swatch.library.load", &p).unwrap()["library"].clone()
}

/// Other Library… on a `.ai` swatch library lists its colors, gradients and pattern swatches in its
/// order and color groups, and adding the pattern swatch makes a pattern swatch with the pattern's
/// tile and art in the document, in the library's color group, not the pattern's colors.
#[test]
fn a_swatch_library_in_a_ai_file_lists_and_adds_its_pattern_swatches() {
    let mut s = Session::new();
    let id = load_library(&mut s, "textures.ai", &textures_library("0 0 0 1 k"));
    let lib = s.execute("swatch.library.get", &json!({"library": id})).unwrap();
    let kinds: Vec<(&str, &str, Option<&str>)> =
        lib["swatches"].as_array().unwrap().iter().map(|w| (w["name"].as_str().unwrap(), w["kind"].as_str().unwrap(), w["group"].as_str())).collect();
    assert_eq!(kinds, [("White", "color", None), ("Sky", "gradient", None), ("Tiles", "pattern", Some("Textures"))], "{lib}");
    assert_eq!(lib["swatches"][2]["pattern"], json!("Dots"), "{lib}");
    // The library panel draws the pattern from the file it came from; a copy of the swatch isn't its own.
    let (_, library) = crate::cmd::swatchlib::library(&s, id.as_str().unwrap()).unwrap();
    let tiles = library.iter().find(|w| w.name == "Tiles").unwrap();
    assert!(crate::cmd::swatchlib::pattern_source(&s, tiles).is_some_and(|d| d.pattern("Dots").is_some()));
    assert!(crate::cmd::swatchlib::pattern_source(&s, &tiles.clone()).is_none());

    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let r = s.execute("swatch.library.add", &json!({"library": id, "names": ["Textures"]})).unwrap();
    assert_eq!(r["added"], json!(["Tiles"]), "{r}");
    let doc = &s.doc().unwrap().doc;
    let dots = doc.pattern("Dots").expect("the pattern comes with its swatch");
    assert_eq!((dots.tile.width(), dots.tile.height()), (4.0, 4.0));
    assert_eq!(dots.art.len(), 1, "{:?}", dots.art);
    let textures = doc.swatch_groups.iter().find(|g| g.name == "Textures").expect("the color group comes too");
    let tiles: Vec<_> = textures.swatches.iter().map(|w| (w.name.as_str(), &w.paint)).collect();
    assert!(matches!(tiles[..], [("Tiles", vectorcraft_color::Paint::Pattern { pattern, .. })] if pattern == "Dots"), "{tiles:?}");
    // Added again, the swatch the document has is used.
    let again = s.execute("swatch.library.add", &json!({"library": id, "names": ["Tiles"]})).unwrap();
    assert_eq!((again["added"].clone(), again["existing"].clone()), (json!([]), json!(["Tiles"])), "{again}");
}

/// A pattern swatch of a `.ai` library whose pattern paints with a color the library doesn't list
/// still comes in with that color in its art.
#[test]
fn a_pattern_from_a_ai_library_keeps_a_color_the_library_lacks() {
    let mut s = Session::new();
    let id = load_library(&mut s, "textures.ai", &textures_library("0 0.5 1 0 k"));
    let lib = s.execute("swatch.library.get", &json!({"library": id})).unwrap();
    let names: Vec<&str> = lib["swatches"].as_array().unwrap().iter().map(|w| w["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["White", "Sky", "Tiles"], "the pattern's color isn't listed: {lib}");
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("swatch.library.add", &json!({"library": id, "names": ["Tiles"]})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let art = &doc.pattern("Dots").unwrap().art;
    let fill = art.first().and_then(|n| n.appearance.fill()).map(|f| f.paint.color());
    assert_eq!(fill, Some(Some(vectorcraft_color::Color::cmyk(0.0, 0.5, 1.0, 0.0))), "{art:?}");
    // Copy to User Defined would write a .vcswatches file, which can't hold the pattern swatch: it is
    // refused, writes nothing and leaves the library loaded.
    let dir = std::env::temp_dir().join(format!("vc-pattern-copy-{}", std::process::id()));
    s.swatch_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
    let e = s.execute("swatch.library.copyToUser", &json!({"library": id})).unwrap_err().to_string();
    assert!(e.contains("`textures` has pattern swatches"), "{e}");
    assert!(!dir.exists() || std::fs::read_dir(&dir).unwrap().next().is_none(), "nothing written");
    assert!(s.execute("swatch.library.get", &json!({"library": id})).is_ok());
    std::fs::remove_dir_all(&dir).ok();
}

/// A `.ai` file without a palette of its own, and a document with no swatches, are refused as
/// swatch libraries with a message, not listed as the default swatches or as an empty library. A
/// damaged `.ai` is refused with the reader's error, and none of them is listed. A library file
/// with no swatches loads as an empty library.
#[test]
fn swatch_library_documents_without_swatches_or_damaged_are_refused() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.edit("Clear", |d, _| {
        d.swatches.clear();
        d.swatch_groups.clear();
        Ok(())
    })
    .unwrap();
    let b64 = s.execute("document.serialize", &json!({})).unwrap()["dataBase64"].as_str().unwrap().to_string();
    let e = s.execute("swatch.library.load", &json!({"dataBase64": b64, "name": "Bare.vectorcraft"})).unwrap_err().to_string();
    assert!(e.contains("`Bare.vectorcraft` has no swatches of its own"), "{e}");
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &format!("0 0 0 1 k\n{}f\n", ai::rect(10.0, 50.0, 40.0, 90.0))));
    let p = json!({"dataBase64": vectorcraft_format::base64_encode(&ai::ai(&compressed(data.as_bytes()), "1 0 0 rg 10 50 30 40 re f")), "name": "art.ai"});
    let e = s.execute("swatch.library.load", &p).unwrap_err().to_string();
    assert!(e.contains("`art.ai` has no swatches of its own"), "{e}");
    let damaged = json!({"data": "%PDF-1.4\n%damaged\n", "name": "damaged.ai"});
    assert!(s.execute("swatch.library.load", &damaged).is_err());
    let list = s.execute("swatch.library.list", &json!({})).unwrap();
    assert!(list["libraries"].as_array().unwrap().iter().all(|l| l["category"] != "loaded"), "{list}");
    // A library file without swatches still loads, as an empty library.
    let r = s.execute("swatch.library.load", &json!({"data": "GIMP Palette\nName: Empty\n#\n", "name": "Empty.gpl"})).unwrap();
    assert_eq!(r["count"], json!(0), "{r}");
}

/// Other Library… on a `.ai` graphic style library (art styles, their list and no layers) gives the
/// library the styles of its list, in the list's order, not the default styles; the file opens with
/// them too.
#[test]
fn a_graphic_style_library_in_a_ai_file_without_layers_loads_its_styles() {
    let style = |name: &str, xa: &str| {
        format!(
            "/KnownStyle :\n({name}) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
             /BasicFilter :\n(Fill Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n/FillStyle : 0 O\n{xa}0 1 Xd\n/Def ;\n (FillStyle) ,\n; /Dict ;\n /Part ,\n;\n"
        )
    };
    // Styles of one paint (`/SimpleStyle`): a red 2 pt stroke and no fill, and a fill with a gradient
    // the file doesn't define, which is left out rather than listed with no paint.
    let one_paint = |name: &str, paint: &str| format!("/KnownStyle :\n({name}) /Name ,\n/SimpleStyle :\n{paint}/Paint ;\n/Def ;\n");
    let styles = format!(
        "%AI9_BeginArtStyles\n{}{}{}{}{}%AI9_EndArtStyles\n\
         %AI9_BeginArtStyleList\n(Red)\n(Green)\n(Blue)\n(Red outline)\n(Sky fill)\n%AI9_EndArtStyleList\n",
        style("Blue", "0 0 0 0 0 0 1 Xa\n"),
        style("Green", "0 0 0 0 0 1 0 Xa\n"),
        style("Red", "0 0 0 0 1 0 0 Xa\n"),
        one_paint("Red outline", "0 R\n0 1 1 0 K\n0 J 0 j 2 w 10 M []0 d\n1 0 Xd\n"),
        one_paint("Sky fill", "0 O\n0 Bb\n2 (Sky) 0 0 0 100 1 0 0 1 0 0 Bg\n0 BB\n0 1 Xd\n")
    );
    let data = ai::editing_data(200.0, 100.0, &styles);
    let file = ai::ai(&compressed(data.as_bytes()), "1 0 0 rg 10 50 30 40 re f");
    let mut s = Session::new();
    let p = json!({"dataBase64": vectorcraft_format::base64_encode(&file), "name": "fills.ai"});
    let r = s.execute("graphicStyle.loadLibrary", &p).unwrap();
    assert_eq!((&r["name"], &r["count"]), (&json!("fills"), &json!(4)), "{r}");
    let library = r["library"].clone();
    let lib = s.execute("graphicStyle.library", &json!({"library": library})).unwrap();
    let names: Vec<&str> = lib["styles"].as_array().unwrap().iter().map(|g| g["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Red", "Green", "Blue", "Red outline"], "{lib}");
    // The outline style strokes a rectangle red, 2 pt wide, and leaves it unfilled.
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let id = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let r = s.execute("graphicStyle.addFromLibrary", &json!({"library": library, "names": ["Red outline"], "apply": true, "ids": [id.0]})).unwrap();
    assert_eq!(r["added"], json!(["Red outline"]), "{r}");
    let doc = &s.doc().unwrap().doc;
    let look = &doc.node(id).unwrap().appearance;
    assert!(look.fill().is_none(), "{look:?}");
    let strokes: Vec<_> = look.items.iter().filter(|i| matches!(i, vectorcraft_doc::AppearanceItem::Stroke(_))).collect();
    assert_eq!(strokes.len(), 1, "{look:?}");
    let stroke = look.stroke().unwrap();
    assert_eq!((stroke.paint.color(), stroke.width), (Some(vectorcraft_color::Color::cmyk(0.0, 1.0, 1.0, 0.0)), 2.0), "{look:?}");
    assert_eq!(doc.graphic_style("Red outline").map(|g| &g.appearance), Some(&**look));
    let r = open(&mut s, "fills.ai", &file, json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let styles: Vec<(&str, u32)> = doc.graphic_styles.iter().map(|g| (g.name.as_str(), g.id)).collect();
    assert_eq!(styles, [("Red", 1), ("Green", 2), ("Blue", 3), ("Red outline", 4)], "{r}");
}

/// Other Library… on a `.ai` whose style list names styles none of which can be read (its art style
/// section has an unbalanced `(`) is refused with the reader's note, and nothing is listed; the file
/// still opens, with the default graphic styles and the note.
#[test]
fn a_ai_style_library_whose_styles_cant_be_read_is_refused() {
    let style = "/KnownStyle :\n(Red( /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
         /BasicFilter :\n(Fill Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n/FillStyle : 0 O\n0 0 0 0 1 0 0 Xa\n0 1 Xd\n/Def ;\n (FillStyle) ,\n; /Dict ;\n /Part ,\n;\n";
    let styles = format!("%AI9_BeginArtStyles\n{style}%AI9_EndArtStyles\n%AI9_BeginArtStyleList\n(Red)\n%AI9_EndArtStyleList\n");
    let file = ai::ai(&compressed(ai::editing_data(200.0, 100.0, &styles).as_bytes()), "1 0 0 rg 10 50 30 40 re f");
    let mut s = Session::new();
    let p = json!({"dataBase64": vectorcraft_format::base64_encode(&file), "name": "broken.ai"});
    let e = s.execute("graphicStyle.loadLibrary", &p).unwrap_err().to_string();
    assert!(e.contains("`broken.ai`") && e.contains(vectorcraft_eps::STYLES_UNREAD), "{e}");
    let list = s.execute("graphicStyle.libraries", &json!({})).unwrap();
    assert!(list["libraries"].as_array().unwrap().iter().all(|l| l["category"] != "loaded"), "{list}");
    let r = open(&mut s, "broken.ai", &file, json!({})).unwrap();
    let defaults: Vec<String> = vectorcraft_doc::Document::new(1.0, 1.0).graphic_styles.iter().map(|g| g.name.clone()).collect();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.graphic_styles.iter().map(|g| g.name.clone()).collect::<Vec<_>>(), defaults, "{r}");
    assert!(r.to_string().contains(vectorcraft_eps::STYLES_UNREAD), "{r}");
}

#[test]
fn a_mixed_ai_graphic_style_library_reports_unsupported_tile_art_before_loading() {
    let pattern = |name: &str, paint: &str| {
        format!("%AI3_BeginPattern: ({name})\n({name}) 0 0 4 4\n%_{paint}\n%_1 1 m\n%_3 1 L\n%_3 3 L\n%_1 3 L\n%_f\nE\n%AI3_EndPattern\n")
    };
    let paint = |name: &str| format!("({name}) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p");
    let style =
        |name: &str, pattern: &str| format!("/KnownStyle :\n({name}) /Name ,\n/SimpleStyle :\n0 O\n{}\n0 1 Xd\n/Paint ;\n/Def ;\n", paint(pattern));
    let source = |color: &str, extra_tiles: &str, extra_styles: &str, listed: &str| {
        let dots = pattern("Dots", color);
        let vector = style("Vector Tile", "Dots");
        let setup = format!(
            "{dots}{extra_tiles}%AI9_BeginArtStyles\n{vector}{extra_styles}%AI9_EndArtStyles\n\
             %AI9_BeginArtStyleList\n(Vector Tile)\n{listed}%AI9_EndArtStyleList\n"
        );
        let data = ai::editing_data(200.0, 100.0, &setup);
        ai::ai(&compressed(data.as_bytes()), "1 0 0 rg 10 50 30 40 re f")
    };
    let placed = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 40 40\n%%EndComments\n0 0 40 40 rectfill\n%%EOF\n";
    let placed_tile = format!(
        "%AI3_BeginPattern: (Placed Artwork)\n(Placed Artwork) 0 0 40 40\n%AI5_BeginPlace\n%%FileType: 0\n\
         [1 0 0 -1 30 70] 0 0 40 40 4 4 0\n(/files/shape.eps)`\n%%BeginDocument: /files/shape.eps\n{placed}\n%%EndDocument\n\
         %AI26_BeginPlacedObjectPreview\n2 2 8 32 17 {}\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\nE\n%AI3_EndPattern\n",
        "\x7f\0\0\0".repeat(4)
    );

    let mut s = Session::new();
    let simple = source("0 0 0 1 k", "", "", "(Undefined Style)\n");
    let simple = json!({"dataBase64": vectorcraft_format::base64_encode(&simple), "name": "Simple.ai"});
    let loaded = s.execute("graphicStyle.loadLibrary", &simple).unwrap();
    assert_eq!(loaded["count"], 1);
    let before = s.execute("graphicStyle.libraries", &json!({})).unwrap();

    let file = source("0 0 0 1 k", &placed_tile, &style("Placed Tile", "Placed Artwork"), "(Placed Tile)\n");
    let mixed = json!({"dataBase64": vectorcraft_format::base64_encode(&file), "name": "Mixed.ai"});
    let error = s.execute("graphicStyle.loadLibrary", &mixed).unwrap_err().to_string();
    assert!(error.contains("graphic style `Placed Tile` uses pattern tile `Placed Artwork`") && error.contains("Open the source file"), "{error}");
    assert_eq!(s.execute("graphicStyle.libraries", &json!({})).unwrap(), before);

    let missing_file = source("0 0 0 1 k", "", &style("Missing Tile", "Missing Artwork"), "(Missing Tile)\n");
    let missing = json!({"dataBase64": vectorcraft_format::base64_encode(&missing_file), "name": "Unread.ai"});
    let unread = s.execute("graphicStyle.loadLibrary", &missing).unwrap_err().to_string();
    assert!(unread.contains("`Missing Tile`") && unread.contains("`Missing Artwork`"), "{unread}");
    let opened = load("Unread.ai", &missing_file).unwrap();
    let warning = opened.warnings.iter().find(|warning| vectorcraft_eps::is_graphic_style_tile_loss(warning)).unwrap();
    assert!(vectorcraft_eps::is_loss(warning));
    assert_eq!(s.execute("graphicStyle.libraries", &json!({})).unwrap(), before);

    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let rect = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    let add = |id: Value| json!({"library": id, "name": "Vector Tile", "apply": true, "ids": [rect]});
    s.execute("graphicStyle.addFromLibrary", &add(loaded["library"].clone())).unwrap();
    let alternate = json!({"dataBase64": vectorcraft_format::base64_encode(&source("0 1 0 0 k", "", "", "")), "name": "Alternate.ai"});
    let alternate = s.execute("graphicStyle.loadLibrary", &alternate).unwrap();
    let applied = s.execute("graphicStyle.addFromLibrary", &add(alternate["library"].clone())).unwrap();
    assert_eq!(applied["added"], json!(["Vector Tile 2"]));
    assert_eq!(applied["applied"], json!("Vector Tile 2"));
    let d = &s.doc().unwrap().doc;
    let alternate_art = &d.pattern("Dots 2").expect("different tile artwork gets its own pattern").art;
    assert_eq!(alternate_art[0].appearance.fill_paint().color(), Some(vectorcraft_color::Color::cmyk(0.0, 1.0, 0.0, 0.0)));

    open(&mut s, "Mixed.ai", &file, json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.graphic_style("Vector Tile").is_some() && d.graphic_style("Placed Tile").is_some());
    let tile = d.pattern("Placed Artwork").expect("opening the document keeps its tile artwork");
    // The file lies partly outside the tile: it is in a group clipped to it, under the clipping path.
    let [group] = tile.art.as_slice() else { panic!("expected one clipping group in the tile") };
    assert_eq!(group.clipping_path_index(), Some(1));
    let Some([node, _]) = group.children().map(Vec::as_slice) else { panic!("expected the placed EPS in the tile") };
    let vectorcraft_doc::NodeKind::PlacedDocument(p) = &node.kind else { panic!("expected the placed EPS in the tile") };
    assert_eq!(&*d.images[&p.key].bytes, placed.as_bytes());

    let error = s
        .execute("graphicStyle.saveLibrary", &json!({"names": ["Placed Tile"]}))
        .expect_err("a plain library cannot keep the newly imported tile artwork")
        .to_string();
    assert!(error.contains("Placed Tile") && error.contains("Placed Artwork") && error.contains("Save the drawing"), "{error}");
}

#[test]
fn a_library_reports_a_scribbled_pattern_style_that_cannot_recreate_its_look() {
    let tile = "%AI3_BeginPattern: (Dots)\n(Dots) 0 0 4 4\n%_0 0 0 1 k\n%_1 1 m\n%_3 1 L\n%_3 3 L\n%_1 3 L\n%_f\nE\n%AI3_EndPattern\n";
    let paint = "(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n0 1 Xd\n";
    let plain = format!("/KnownStyle :\n(Plain Tile) /Name ,\n/SimpleStyle :\n0 O\n{paint}/Paint ;\n/Def ;\n");
    let scribbled = format!(
        "/KnownStyle :\n(Scribbled Tile) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
         /BasicFilter :\n(Fill Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n/FillStyle : 0 O\n{paint}\
         /Def ;\n (FillStyle) ,\n; /Dict ;\n /Part ,\n\
         /BasicFilter :\n(Adobe Scribble Fill) 1 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n\
         0.8 /Real (SpacingVariation) ,\n0.23 /Real (ScribbleVariation) ,\n4 /Real (EdgeOverlapVariation) ,\n67 /Real (Angle) ,\n\
         2.3 /Real (StrokeWidth) ,\n-7 /Real (EdgeOverlap) ,\n0.17 /Real (Scribbliness) ,\n13 /Real (Spacing) ,\n; /Dict ;\n /Part ,\n;\n"
    );
    let another = scribbled.replace("Scribbled Tile", "Another Scribbled Tile");
    let setup = format!(
        "{tile}%AI9_BeginArtStyles\n{plain}{scribbled}{another}%AI9_EndArtStyles\n%AI9_BeginArtStyleList\n(Plain Tile)\n(Scribbled Tile)\n(Another Scribbled Tile)\n%AI9_EndArtStyleList\n"
    );
    let file = ai::ai(&compressed(ai::editing_data(200.0, 100.0, &setup).as_bytes()), "0 g 20 20 30 40 re f");
    let mut s = Session::new();
    let args = json!({"dataBase64": vectorcraft_format::base64_encode(&file), "name": "Styled.ai"});
    let error = s.execute("graphicStyle.loadLibrary", &args).expect_err("the scribbled pattern needs a loss warning").to_string();
    assert!(error.contains("`Scribbled Tile`") && error.contains("`Another Scribbled Tile`") && error.contains("Scribble on its pattern"), "{error}");

    let opened = open(&mut s, "Styled.ai", &file, json!({})).unwrap();
    assert!(opened["warnings"].as_array().unwrap().iter().any(|w| w.as_str().is_some_and(|w| w.contains("Scribbled Tile"))), "{opened}");
    let d = &s.doc().unwrap().doc;
    assert!(d.graphic_style("Plain Tile").is_some());
    assert!(d.graphic_style("Scribbled Tile").is_none() && d.graphic_style("Another Scribbled Tile").is_none());
    assert!(d.art_bounds().is_some());
}

#[test]
fn a_fallback_ai_pattern_keeps_its_position_on_an_offset_bleed_box() {
    let setup = "%AI3_BeginPattern: (Dots)\n(Dots) 0 0 4 4\n%_0 0 0 1 k\n%_1 1 m\n%_3 1 L\n%_3 3 L\n%_1 3 L\n%_f\nE\n%AI3_EndPattern\n\
                 %AI9_BeginArtStyles\n/KnownStyle :\n(Tile Fill) /Name ,\n/SimpleStyle :\n0 O\n\
                 (Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n0 1 Xd\n/Paint ;\n/Def ;\n%AI9_EndArtStyles\n\
                 %AI9_BeginArtStyleList\n(Tile Fill)\n%AI9_EndArtStyleList\n";
    let board = "%_/Document :\n%_/Dictionary :\n%_/Array :\n\
                 %_/Dictionary :\n%_0 80 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n\
                 %_180 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
                 %_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n";
    let private = compressed(ai::editing_data(180.0, 80.0, &format!("{board}{setup}")).as_bytes());
    let boxes = "/TrimBox [10 10 190 90] /BleedBox [4 2 196 98]";
    let page = "0 g 20 20 30 40 re f";
    let file = ai::ai_with(&private, page, boxes);
    let position = |file: &[u8], crop: &str| {
        let mut s = Session::new();
        open(&mut s, "Offset.ai", file, json!({"cropTo": crop})).unwrap();
        let d = &s.doc().unwrap().doc;
        let style = d.graphic_style("Tile Fill").expect("the fallback keeps the style");
        let vectorcraft_color::Paint::Pattern { xf, .. } = style.appearance.fill_paint() else { panic!("expected the named fill") };
        (d.artboards[0].rect.size(), xf)
    };
    let (trim, trim_tile) = position(&file, "trim");
    let (bleed, bleed_tile) = position(&file, "bleed");
    assert_eq!((trim.width, trim.height), (180.0, 80.0));
    assert_eq!((bleed.width, bleed.height), (192.0, 96.0));
    assert_eq!(bleed_tile, craft_geom::Affine::translate((6.0, 8.0)) * trim_tile);

    let scaled = ai::ai_with(&private, page, &format!("{boxes} /UserUnit 10"));
    let (trim, scaled_trim) = position(&scaled, "trim");
    let (bleed, scaled_bleed) = position(&scaled, "bleed");
    assert_eq!((trim.width, trim.height), (1800.0, 800.0));
    assert_eq!((bleed.width, bleed.height), (1920.0, 960.0));
    assert_eq!(scaled_trim, craft_geom::Affine::scale(10.0) * trim_tile);
    assert_eq!(scaled_bleed, craft_geom::Affine::translate((60.0, 80.0)) * scaled_trim);

    // A quarter turn must rotate the tile with the PDF art. The rotated bleed box starts
    // eight points to the left and six points above the rotated trim box.
    let rotated = ai::ai_with(&private, page, &format!("{boxes} /Rotate 90"));
    let (trim, turned_trim) = position(&rotated, "trim");
    let (bleed, turned_bleed) = position(&rotated, "bleed");
    assert_eq!((trim.width, trim.height), (80.0, 180.0));
    assert_eq!((bleed.width, bleed.height), (96.0, 192.0));
    let quarter_turn = craft_geom::Affine::new([0.0, 1.0, -1.0, 0.0, 80.0, 0.0]);
    assert_eq!(turned_trim, quarter_turn * trim_tile);
    assert_eq!(turned_bleed, craft_geom::Affine::translate((8.0, 6.0)) * turned_trim);

    let turned_and_scaled = ai::ai_with(&private, page, &format!("{boxes} /Rotate 90 /UserUnit 10"));
    let (turned_trim_size, turned_scaled_trim) = position(&turned_and_scaled, "trim");
    let (turned_bleed_size, turned_scaled_bleed) = position(&turned_and_scaled, "bleed");
    assert_eq!((turned_trim_size.width, turned_trim_size.height), (800.0, 1800.0));
    assert_eq!((turned_bleed_size.width, turned_bleed_size.height), (960.0, 1920.0));
    assert_eq!(turned_scaled_trim, craft_geom::Affine::scale(10.0) * turned_trim);
    assert_eq!(turned_scaled_bleed, craft_geom::Affine::scale(10.0) * turned_bleed);

    let small_board = board.replace("0 80 /RealPoint", "0 8 /RealPoint").replace("180 0 /RealPoint", "18 0 /RealPoint");
    let large_canvas = ai::editing_data(18.0, 8.0, &format!("%AI24_LargeCanvasScale: 10\n{small_board}{setup}"));
    let large_file = ai::ai_with(&compressed(large_canvas.as_bytes()), page, boxes);
    let (_, large_trim) = position(&large_file, "trim");
    let (_, large_bleed) = position(&large_file, "bleed");
    assert_eq!(large_trim.as_coeffs()[0], 10.0);
    assert_eq!(large_bleed, craft_geom::Affine::translate((6.0, 8.0)) * large_trim);

    let red_tile = setup.replace("%_0 0 0 1 k", "%_0 1 1 0 k");
    let red_tile = compressed(ai::editing_data(180.0, 80.0, &format!("{board}{red_tile}")).as_bytes());
    let second = ai::ai_with(&red_tile, page, boxes);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 180, "height": 80})).unwrap();
    let import = |s: &mut Session, name: &str, data: &[u8]| {
        let load = s.execute("graphicStyle.loadLibrary", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(data)})).unwrap();
        load["library"].clone()
    };
    let first = import(&mut s, "First.ai", &file);
    let second = import(&mut s, "Second.ai", &second);
    assert_eq!(s.execute("graphicStyle.addFromLibrary", &json!({"library": first})).unwrap()["added"], json!(["Tile Fill"]));
    assert_eq!(s.execute("graphicStyle.addFromLibrary", &json!({"library": second})).unwrap()["added"], json!(["Tile Fill 2"]));
    let undo = s.doc().unwrap().history.undo.len();
    let repeated = s.execute("graphicStyle.addFromLibrary", &json!({"library": second})).unwrap();
    assert_eq!(repeated["existing"], json!(["Tile Fill 2"]));
    assert_eq!(repeated["added"], json!([]));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

#[test]
fn a_fallback_ai_drawing_warns_when_its_pattern_style_has_no_common_page_orientation() {
    let setup = "%AI3_BeginPattern: (Marks)\n(Marks) 0 0 8 4\n%_0 0 0 1 k\n%_1 1 m\n%_3 1 L\n%_3 2 L\n%_1 2 L\n%_f\nE\n%AI3_EndPattern\n\
                 %AI9_BeginArtStyles\n/KnownStyle :\n(Tile Fill) /Name ,\n/SimpleStyle :\n0 O\n\
                 (Marks) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n0 1 Xd\n/Paint ;\n/Def ;\n\
                 /KnownStyle :\n(Solid Fill) /Name ,\n/SimpleStyle :\n0 O\n0 1 1 0 k\n0 1 Xd\n/Paint ;\n/Def ;\n\
                 %AI9_EndArtStyles\n%AI9_BeginArtStyleList\n(Tile Fill)\n(Solid Fill)\n%AI9_EndArtStyleList\n";
    let data = ai::editing_data(180.0, 80.0, setup);
    let stream = format!("<< /Length {} >>\nstream\n{data}\nendstream", data.len());
    let first = PdfPage {
        trim: Some([10.0, 10.0, 190.0, 90.0]),
        bleed: Some([4.0, 2.0, 196.0, 98.0]),
        entries: format!("/PieceInfo << /Illustrator << /Private << /AIPrivateData1 {} 0 R /NumBlock 1 >> >> >>", first_extra(2)),
        ..PdfPage::new(200.0, 100.0, "1 0 0 rg 20 20 30 40 re f")
    };
    let second = PdfPage {
        trim: Some([12.0, 8.0, 192.0, 88.0]),
        bleed: Some([2.0, 4.0, 194.0, 100.0]),
        ..PdfPage::new(200.0, 100.0, "0 0 1 rg 20 20 30 40 re f")
    };
    let same = pdf_with(&[first.clone(), second.clone()], &[&stream], None);
    let mixed = pdf_with(&[first.clone(), PdfPage { rotate: 90, ..second.clone() }], &[&stream], None);
    let scaled = pdf_with(&[first, PdfPage { entries: "/UserUnit 2".into(), ..second }], &[&stream], None);
    let mut s = Session::new();
    open(&mut s, "Same.ai", &same, json!({"cropTo": "trim"})).unwrap();
    assert!(s.doc().unwrap().doc.graphic_style("Tile Fill").is_some());

    let opened = open(&mut s, "Mixed.ai", &mixed, json!({"cropTo": "trim"})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.artboards.len(), 2);
    assert_eq!(doc.artboards[1].rect.size(), craft_geom::Size::new(80.0, 180.0));
    assert!(doc.layers.iter().all(|layer| layer.children().is_some_and(|art| !art.is_empty())));
    assert!(doc.graphic_style("Solid Fill").is_some());
    assert!(doc.graphic_style("Tile Fill").is_none(), "a style cannot use the first page's orientation for both artboards");
    assert!(
        opened["warnings"].as_array().unwrap().iter().any(|w| w.as_str().is_some_and(|w| {
            vectorcraft_eps::is_graphic_style_tile_loss(w) && w.contains("Tile Fill") && w.contains("different orientations or scales")
        })),
        "{opened}"
    );

    let before = s.execute("graphicStyle.libraries", &json!({})).unwrap();
    let result = s.execute("graphicStyle.loadLibrary", &json!({"dataBase64": vectorcraft_format::base64_encode(&mixed), "name": "Mixed.ai"}));
    assert!(matches!(result, Err(e) if e.to_string().contains("Tile Fill")));
    assert_eq!(s.execute("graphicStyle.libraries", &json!({})).unwrap(), before);

    let opened = open(&mut s, "Scaled.ai", &scaled, json!({"cropTo": "trim"})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.artboards[1].rect.size(), craft_geom::Size::new(360.0, 160.0));
    assert!(doc.graphic_style("Tile Fill").is_none());
    assert!(opened["warnings"].to_string().contains("different orientations or scales"), "{opened}");
}

/// A `.ai` graphic style library's styles that paint with one of the file's gradients by name (a
/// fill style's, and the fill or stroke of a style of one paint) load with that gradient at the
/// style's angle, fitted to the bounds of each object the style is applied to; one naming a gradient
/// the file doesn't define is left out.
#[test]
fn graphic_styles_in_a_ai_library_that_paint_with_a_named_gradient_load_with_it() {
    let gradient =
        "%AI5_BeginGradient: (Sky)\n(Sky) 0 2 Bd\n[\n%_0 0 0 0 0 1 0 2 1 6 50 0 Bs\n%_0 0 0 0 1 1 1 2 1 6 50 100 Bs\nBD\n%AI5_EndGradient\n";
    let band = "/KnownStyle :\n(Sky band) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
         /BasicFilter :\n(Fill Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n/FillStyle : 0 O\n\
         0 Bb\n2 (Sky) 0 0 45 100 1 0 0 1 0 0 Bg\n0 BB\n0 1 Xd\n/Def ;\n (FillStyle) ,\n; /Dict ;\n /Part ,\n;\n";
    let one_paint = |name: &str, paint: &str| format!("/KnownStyle :\n({name}) /Name ,\n/SimpleStyle :\n{paint}/Paint ;\n/Def ;\n");
    let styles = format!(
        "%AI9_BeginArtStyles\n{band}{}{}{}%AI9_EndArtStyles\n\
         %AI9_BeginArtStyleList\n(Sky band)\n(Sky fill)\n(Sky outline)\n(Dusk fill)\n%AI9_EndArtStyleList\n",
        one_paint("Sky fill", "0 O\n0 Bb\n2 (Sky) 0 0 0 100 1 0 0 1 0 0 Bg\n0 BB\n0 1 Xd\n"),
        one_paint("Sky outline", "0 R\n0 J 0 j 2 w 10 M []0 d\n1 Bb\n2 (Sky) 0 0 90 100 1 0 0 1 0 0 1 Bg\n0 BB\n1 0 Xd\n"),
        one_paint("Dusk fill", "0 O\n0 Bb\n2 (Dusk) 0 0 0 100 1 0 0 1 0 0 Bg\n0 BB\n0 1 Xd\n")
    );
    // A palette with the gradient's swatch, so the document opened from the file shows its gradient.
    let palette = INKS_PALETTE.replace("0 0 Pb\n", "0 0 Pb\nBb\n2 (Sky) 0 0 0 1 1 0 0 1 0 0 1 Bg\n0 BB\n(Sky)\nPc\n");
    let data = ai::editing_data(200.0, 100.0, &format!("{gradient}{palette}{styles}"));
    let file = ai::ai(&compressed(data.as_bytes()), "1 0 0 rg 10 50 30 40 re f");
    let mut s = Session::new();
    let p = json!({"dataBase64": vectorcraft_format::base64_encode(&file), "name": "skies.ai"});
    let r = s.execute("graphicStyle.loadLibrary", &p).unwrap();
    let library = r["library"].clone();
    let lib = s.execute("graphicStyle.library", &json!({"library": library})).unwrap();
    let names: Vec<&str> = lib["styles"].as_array().unwrap().iter().map(|g| g["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Sky band", "Sky fill", "Sky outline"], "{lib}");
    // The file's gradient, as the document opened from it has its swatch.
    open(&mut s, "skies.ai", &file, json!({})).unwrap();
    let sky = match s.doc().unwrap().doc.swatch("Sky").map(|w| w.paint.clone()) {
        Some(vectorcraft_color::Paint::Gradient(g)) => g.gradient,
        other => panic!("{other:?}"),
    };
    // Applied to a small and a large rectangle, each gradient is fitted to the rectangle it paints.
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    for (style, (x, size)) in [("Sky band", (10, 20)), ("Sky fill", (40, 200)), ("Sky outline", (10, 120))] {
        let rect = json!({"x": x, "y": x, "width": size, "height": size / 2});
        let id = NodeId(s.execute("shape.rectangle", &rect).unwrap()["id"].as_u64().unwrap());
        let r = s.execute("graphicStyle.addFromLibrary", &json!({"library": library, "names": [style], "apply": true, "ids": [id.0]})).unwrap();
        assert_eq!(r["added"], json!([style]), "{r}");
        let look = &s.doc().unwrap().doc.node(id).unwrap().appearance;
        let (paint, angle, stroked) = match style {
            "Sky outline" => (look.stroke().map(|st| &st.paint), 90.0, true),
            "Sky band" => (look.fill().map(|f| &f.paint), 45.0, false),
            _ => (look.fill().map(|f| &f.paint), 0.0, false),
        };
        let Some(vectorcraft_color::Paint::Gradient(g)) = paint else { panic!("{style}: {look:?}") };
        assert_eq!((&g.gradient, g.geom, g.angle), (&sky, None, angle), "{style}");
        assert_eq!(look.stroke().is_some(), stroked, "{style}: {look:?}");
        if stroked {
            assert!(look.fill().is_none() && look.stroke().is_some_and(|st| st.width == 2.0), "{look:?}");
        }
    }
}

/// A `.ai` symbol library (symbols and their list, no layers) opens with its symbols, and Other
/// Library… in the Symbols panel lists them in the list's order.
#[test]
fn a_symbol_library_in_a_ai_file_without_layers_loads_its_symbols() {
    let symbol = |name: &str, x: f64| {
        format!(
            "%AI14_BeginSymbol\n({name})\n0 A\n0 Xw\n0 Ae\nu\n0 1 1 0 1 0 0 Xa\n{x} 0 m\n{x} 4 L\n{} 4 L\n{} 0 L\nf\nU\n\
             %_/ArtDictionary :\n%_5 /Int (AI13PatternRegistrationType) ,\n%_;\n%_\n9 () XW\n%AI10_EndSymbol\n",
            x + 4.0,
            x + 4.0
        )
    };
    let symbols = format!(
        "%AI5_Begin_NonPrinting\n{}{}{}%AI5_End_NonPrinting--\n%AI24_BeginSymbolList\n(Star)\n(Leaf)\n(Arrow)\n%AI24_EndSymbolList\n",
        symbol("Arrow", 0.0),
        symbol("Leaf", 10.0),
        symbol("Star", 20.0)
    );
    let data = ai::editing_data(200.0, 100.0, &symbols);
    let file = ai::ai(&compressed(data.as_bytes()), "1 0 0 rg 10 50 30 40 re f");
    let mut s = Session::new();
    let p = json!({"dataBase64": vectorcraft_format::base64_encode(&file), "name": "shapes.ai"});
    let r = s.execute("symbol.loadLibrary", &p).unwrap();
    assert_eq!((&r["name"], &r["count"]), (&json!("shapes"), &json!(3)), "{r}");
    let lib = s.execute("symbol.library", &json!({"library": r["library"]})).unwrap();
    let names: Vec<&str> = lib["symbols"].as_array().unwrap().iter().map(|g| g["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Star", "Leaf", "Arrow"], "{lib}");
    let r = open(&mut s, "shapes.ai", &file, json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let names: Vec<&str> = doc.symbols.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(names, ["Star", "Leaf", "Arrow"], "{r}");
}

/// An Image Trace object in the editing data is one the Image Trace commands take: Release gives
/// its source image back, Expand its paths, and its saved settings trace it again.
#[test]
fn an_image_trace_object_in_a_ai_file_is_released_expanded_and_traced_again() {
    let art = format!(
        "%_0 Ae\n%_u\n%_%AI5_File:\n%_%AI5_BeginRaster\n%_() 1 XG\n%_/DeviceRGB XN\n%_[ 10 0 0 10 20 60 ] 2 2 0 Xh\n\
         %_[ 10 0 0 10 20 60 ] 0 0 2 2 2 2 8 3 0 0 0 0 4 4 0 0\n%_%%BeginData: 24\nXI\n%FF00000000FFFF00000000FF\n%_%%EndData\n%_XH\n%_%AI5_EndRaster\n%_N\n%_U\n\
         %_/ArtDictionary :\n%_/Dictionary :\n%_0 /Int (adobe/vectorize/visualize) ,\n%_0 /Int (adobe/vectorize/mode) ,\n\
         %_1 /Int (adobe/vectorize/ip/typecolor) ,\n%_2 /Int (adobe/vectorize/ip/Limitedcolors) ,\n%_0 /Int (adobe/vectorize/ip/NoiseFidelity) ,\n\
         %_; (adobe/vectorize/options) ,\n%_;\n%_9 () XW\n\
         0 Ae\nu\nu\n0 0 0 0 1 0 0 Xa\n{}f\n0 0 0 0 0 0 1 Xa\n{}f\nU\n6 () XW\nU\n9 () XW\n(Adobe Vectorized Object) 1 0 0 XP\n9 () XW\n",
        ai::rect(20.0, 40.0, 30.0, 60.0),
        ai::rect(30.0, 40.0, 40.0, 60.0)
    );
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &art));
    let file = ai::ai(&compressed(data.as_bytes()), "1 0 0 rg 20 40 10 20 re f 0 0 1 rg 30 40 10 20 re f");
    let opened = || {
        let mut s = Session::new();
        let r = open(&mut s, "trace.ai", &file, json!({})).unwrap();
        let art = s.doc().unwrap().doc.layers[0].children().unwrap().clone();
        let [trace] = art.as_slice() else { panic!("one object: {r} {art:#?}") };
        assert_eq!(names(&art), ["Image Trace"], "{r}");
        let params = trace.extras().trace.as_deref().unwrap()["params"].clone();
        (s, trace.id.0, params)
    };
    let art = |s: &Session| s.doc().unwrap().doc.layers[0].children().unwrap().clone();

    let (mut s, id, _) = opened();
    s.execute("imageTrace.release", &json!({"ids": [id]})).unwrap();
    let released = art(&s);
    assert!(matches!(released.as_slice(), [n] if matches!(n.kind, NodeKind::Image(_)) && n.visible), "{released:#?}");

    let (mut s, id, _) = opened();
    s.execute("imageTrace.expand", &json!({"ids": [id]})).unwrap();
    let expanded = art(&s);
    let paths = expanded[0].children().unwrap();
    assert!(expanded.len() == 1 && paths.len() == 2 && paths.iter().all(|n| matches!(n.kind, NodeKind::Path { .. })), "{expanded:#?}");

    let (mut s, id, params) = opened();
    s.execute("imageTrace.make", &json!({"ids": [id], "params": params})).unwrap();
    let again = art(&s);
    assert_eq!(names(&again), ["Image Trace"], "{again:#?}");
    let record = again[0].extras().trace.as_deref().unwrap();
    assert_eq!((&record["preset"], &record["params"]), (&json!("Custom"), &params));
    assert!(matches!(again[0].children().unwrap()[0].kind, NodeKind::Image(_)), "{again:#?}");
}

/// A Live Paint group in the editing data is one the Live Paint commands take: a face without
/// paint is filled, and Release gives the original paths back.
#[test]
fn a_live_paint_group_in_a_ai_file_is_painted_and_released() {
    let hidden = |path: String| path.lines().map(|l| format!("%_{l}\n")).collect::<String>() + "%_s\n";
    let overlap = ai::rect(40.0, 40.0, 60.0, 60.0);
    let art = format!(
        "%_0 Ae\n%_u\n%_0 0 0 1 0 0 0 XA\n%_0.5 w\n{}{}%_U\n%_/ArtDictionary :\n%_/Array :\n%_; (Adobe Planar Map Input 2) ,\n%_;\n%_9 () XW\n\
         0 Ae\nu\nu\n0 0 0 0 0 0 1 Xa\n{overlap}f\nU\n0 0 Xd\n6 () XW\nU\n9 () XW\n0 Ae\n(Adobe Planar Group) 1 0 0 XP\n9 () XW\n",
        hidden(ai::rect(20.0, 20.0, 60.0, 60.0)),
        hidden(ai::rect(40.0, 40.0, 80.0, 80.0))
    );
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &art));
    let file = ai::ai(&compressed(data.as_bytes()), "0 0 1 rg 40 40 20 20 re f");
    let mut s = Session::new();
    let r = open(&mut s, "paint.ai", &file, json!({})).unwrap();
    let art = |s: &Session| s.doc().unwrap().doc.layers[0].children().unwrap().clone();
    let opened = art(&s);
    assert_eq!(names(&opened), ["Live Paint Group"], "{r}");
    let id = opened[0].id.0;

    let info = s.execute("livePaint.info", &json!({"group": id})).unwrap();
    assert_eq!((info["faces"].as_array().map(Vec::len), &info["sources"]), (Some(3), &json!(2)), "{info}");
    // In the first square, outside the second; the page is 100 pt high.
    s.execute("livePaint.fill", &json!({"group": id, "point": [30, 70], "color": "#00ff00"})).unwrap();
    let info = s.execute("livePaint.info", &json!({"group": id})).unwrap();
    let painted = info["faces"].as_array().unwrap().iter().filter(|f| f["appearance"][0]["drawn"] == json!(true)).count();
    assert_eq!(painted, 2, "{info}");

    s.execute("livePaint.release", &json!({"ids": [id]})).unwrap();
    let released = art(&s);
    let bounds: Vec<_> = released.iter().filter_map(|n| n.geometric_bounds()).map(|b| (b.x0.round(), b.y0.round())).collect();
    assert_eq!(bounds, [(20.0, 40.0), (40.0, 20.0)], "{released:#?}");
}

/// A 1-bit RGB image opens from the editing data in the colors its PDF part shows.
#[test]
fn a_one_bit_rgb_image_opens_from_the_editing_data_in_its_colors() {
    // 3 × 1: red, green, blue (100 010 001), as hex samples in both parts.
    let raster = "%AI5_File:\n%AI5_BeginRaster\n() 1 XG\n/DeviceRGB XN\n[ 60 0 0 60 10 90 ] 3 1 0 Xh\n\
         [ 60 0 0 60 10 90 ] 0 0 3 1 3 1 1 3 0 0 0 0 4 4 0 0\n%%BeginData: 6\rXI\n8880\n%%EndData\r\nXH\r\n%AI5_EndRaster\r\nN\r\n";
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", raster));
    let page = "q 180 0 0 60 10 30 cm BI /W 3 /H 1 /CS /RGB /BPC 1 /F /AHx ID 8880> EI Q";
    let file = ai::ai(&compressed(data.as_bytes()), page);
    let mut s = Session::new();
    let r = open(&mut s, "bits.ai", &file, json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(names(&doc.layers), ["Art"], "{r}");
    let mut found = vec![];
    doc.visit_images(|_, im| {
        let img = craft_image_codecs::decode(&doc.images[&im.key].bytes)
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
            .to_rgb8();
        found.push(img.pixels().map(|p| p.0).collect::<Vec<_>>());
    });
    assert_eq!(found, [[[255, 0, 0], [0, 255, 0], [0, 0, 255]]], "{r}");
}

/// A stroke of width 0 (`0 w`) in the editing data is the thinnest line the device draws: the
/// opened `.ai` shows a hairline where the same path without its stroke shows nothing.
#[test]
fn a_zero_width_stroke_in_the_editing_data_draws_a_hairline() {
    let drawn = |art: &str| {
        let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", art));
        let file = ai::ai(&compressed(data.as_bytes()), "");
        let mut s = Session::new();
        let r = open(&mut s, "zero.ai", &file, json!({})).unwrap();
        assert_eq!(names(&s.doc().unwrap().doc.layers), ["Art"], "{r}");
        let v = s.execute("document.export", &json!({"format": "png", "background": "transparent"})).unwrap();
        let png = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
        craft_image_codecs::decode(&png)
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
            .to_rgba8()
            .pixels()
            .filter(|p| p.0[3] > 0)
            .count()
    };
    assert!(drawn("0 1 1 0 1 0 0 XA\n0 w\n20 20 m\n180 80 L\nS\n") > 0, "the hairline draws");
    assert_eq!(drawn("0 1 1 0 1 0 0 XA\n0 w\n20 20 m\n180 80 L\nN\n"), 0, "the unstroked path draws nothing");
}

/// A page of a square and a line of type, as a `.ai`'s PDF part draws them.
const SQUARE_AND_TYPE: &str = "0 g 10 10 40 40 re f BT /F1 12 Tf 100 50 Td (Hi) Tj ET";

/// `file` loaded with `clipboard.importPdf` (`editingData` as given) and pasted → the command's
/// reply and the objects the paste selected, in stacking order.
fn paste(s: &mut Session, file: &[u8], editing_data: bool) -> (Value, Vec<Node>) {
    let p = json!({"dataBase64": vectorcraft_format::base64_encode(file), "editingData": editing_data});
    let r = s.execute("clipboard.importPdf", &p).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    let st = s.doc().unwrap();
    (r, st.selection.in_paint_order(&st.doc).into_iter().filter_map(|id| st.doc.node(id).cloned()).collect())
}

/// Is any of `nodes` (or an object inside one) type?
fn has_type(nodes: &[Node]) -> bool {
    let mut found = false;
    nodes.iter().for_each(|n| n.walk(&mut |c| found |= matches!(c.kind, NodeKind::Text(_))));
    found
}

/// A `.ai` copied in a file manager pastes the objects of its editing data, as `document.open`
/// reads it: both layers' objects in their stacking order, into the active layer, with their names
/// and hidden members, and its type as type. Without `editingData`, as for a PDF, its page pastes:
/// the shown layer's art without names.
#[test]
fn a_copied_ai_file_pastes_from_its_editing_data() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let file = ai::ai(&compressed(&ai::sample_data()), ai::page_pdf());
    let (r, pasted) = paste(&mut s, &file, true);
    assert_eq!(r["count"], 7, "{r}");
    let pasted_names: Vec<String> = pasted.iter().map(|n| n.name.clone().unwrap_or_default()).collect();
    assert_eq!(pasted_names, ["Pair", "Ring", "Window", "Shaded", "", "Sub", ""]);
    let pair = pasted[0].children().unwrap();
    assert!(pair[0].visible && !pair[1].visible, "the hidden member stays hidden");
    assert!(matches!(pasted[5].kind, NodeKind::Layer { .. }) && pasted[5].locked, "the sublayer comes as it is");
    assert_eq!(pasted.iter().map(|n| n.visible).collect::<Vec<_>>(), [true, true, true, false, false, false, false], "the hidden layer's objects");
    let layers = &s.doc().unwrap().doc.layers;
    assert_eq!(layers.len(), 1, "no layer is added");
    assert!(pasted.iter().all(|n| layers[0].children().unwrap().iter().any(|c| c.id == n.id)), "into the active layer");
    // The same editing data in an EPS: the same objects, the hidden layer's objects hidden.
    let eps = ai::eps(&ai::sample_data(), ai::page_ps());
    s.execute("clipboard.importEps", &json!({"dataBase64": vectorcraft_format::base64_encode(&eps)})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    let st = s.doc().unwrap();
    let shown = |nodes: Vec<&Node>| nodes.iter().map(|n| (n.name.clone().unwrap_or_default(), n.visible)).collect::<Vec<_>>();
    assert_eq!(shown(st.selection.in_paint_order(&st.doc).into_iter().filter_map(|id| st.doc.node(id)).collect()), shown(pasted.iter().collect()));
    let (r, page) = paste(&mut s, &file, false);
    assert_eq!(page.len(), 3, "{r}");
    assert!(page.iter().all(|n| n.name.is_none()), "{r}");
    // A page of text only, or only a placeholder (saved without PDF compatibility): the editing
    // data's objects all the same.
    for (page, boxed) in [(TEXT_ART, "/ArtBox [0 0 200 100]"), (PLACEHOLDER, "")] {
        let (r, pasted) = paste(&mut s, &ai::ai_with(&compressed(&ai::sample_data()), page, boxed), true);
        assert_eq!(pasted.first().and_then(|n| n.name.as_deref()), Some("Pair"), "{page}: {r}");
        assert_eq!(r["count"], 7, "{page}: {r}");
    }
    // Type: a text object from the editing data, outlines from the page.
    let data = ai::editing_data(
        200.0,
        100.0,
        &ai::layer("Art", &format!("0 g\n{}f\n/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\n", ai::rect(10.0, 10.0, 50.0, 50.0))),
    );
    let typed = ai::ai(&compressed(data.as_bytes()), SQUARE_AND_TYPE);
    // (The page's type comes in as type too now that PDF import keeps it, so only this side is told apart.)
    let (r, pasted) = paste(&mut s, &typed, true);
    assert!(has_type(&pasted), "{r}: {pasted:?}");
    // A `.ai` VectorCraft wrote: the document it carries, its hidden square too.
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    for x in [10, 100] {
        other.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 40, "height": 40})).unwrap();
    }
    other.execute("object.hide", &json!({})).unwrap();
    let saved = other.execute("document.export", &json!({"format": "ai"})).unwrap();
    let saved = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    let (r, pasted) = paste(&mut s, &saved, true);
    assert_eq!(pasted.iter().map(|n| n.visible).collect::<Vec<_>>(), [true, false], "{r}");
    let (r, page) = paste(&mut s, &saved, false);
    assert_eq!(page.len(), 1, "{r}");
    assert!(page.iter().all(|n| n.visible), "{r}");
}

/// A PDF saved with the editing data opens from it, as a `.ai` does (#868).
#[test]
fn a_pdf_saved_with_the_editing_data_opens_from_it() {
    let mut s = Session::new();
    let file = ai::pdf(&compressed(&ai::sample_data()), ai::page_pdf());
    let r = open(&mut s, "art.pdf", &file, json!({})).unwrap();
    assert_eq!((&r["format"], &r["warnings"]), (&json!("pdf"), &json!([])), "{r}");
    check_sample(&s);
    // Without it: the PDF part.
    let r = open(&mut s, "art.pdf", &file, json!({"editingData": false})).unwrap();
    let layers = &s.doc().unwrap().doc.layers;
    assert_eq!(layers.len(), 1, "{r}");
    assert_ne!(names(layers), ["Art"]);
}

#[test]
fn bounding_box_import_keeps_editable_pasteboard_art() {
    let art = format!("0 g\n{}f\n{}f\n", ai::rect(20.0, 28.0, 60.0, 60.0), ai::rect(220.0, 28.0, 245.0, 60.0));
    let data = ai::editing_data_in([20.0, 28.0, 245.0, 60.0], [0.0, 0.0, 200.0, 100.0], &ai::layer("Art", &art));
    let file = ai::ai(&compressed(data.as_bytes()), "0 g 20 28 40 32 re f");
    let mut s = Session::new();
    let expected_crop = kurbo::Rect::new(20.0, 40.0, 60.0, 72.0);
    let expected_art = kurbo::Rect::new(20.0, 40.0, 245.0, 72.0);

    open(&mut s, "pasteboard.ai", &file, json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.artboards[0].rect, kurbo::Rect::new(0.0, 0.0, 200.0, 100.0));
    assert_eq!(doc.art_bounds().unwrap(), expected_art);

    let r = open(&mut s, "pasteboard.ai", &file, json!({"cropTo": "bounding"})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(names(&doc.layers), ["Art"], "{r}");
    assert_eq!(doc.artboards[0].rect, expected_crop);
    assert_eq!(doc.art_bounds().unwrap(), expected_art);

    open(&mut s, "pasteboard.ai", &file, json!({"cropTo": "bounding", "editingData": false})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.artboards[0].rect, expected_crop);
    assert_eq!(doc.art_bounds().unwrap(), expected_crop);

    let stale = ai::editing_data_in([20.0, 28.0, 245.0, 60.0], [0.0, 0.0, 180.0, 100.0], &ai::layer("Stale", &art));
    let file = ai::ai(&compressed(stale.as_bytes()), "0 g 20 28 40 32 re f");
    let r = open(&mut s, "mismatched.ai", &file, json!({"cropTo": "bounding"})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_ne!(names(&doc.layers), ["Stale"], "{r}");
    assert_eq!(doc.artboards[0].rect, expected_crop);
    assert_eq!(doc.art_bounds().unwrap(), expected_crop);
}

/// Art crossing the page's edge opens whole from a PDF's editing data, without the note that the
/// PDF's art was clipped to the page; without the editing data it is clipped, with the note.
#[test]
fn a_pdfs_art_past_the_page_opens_whole_from_its_editing_data() {
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &format!("0 g\n{}f\n", ai::rect(150.0, 20.0, 250.0, 80.0))));
    let file = ai::pdf(data.as_bytes(), "0 g 150 20 100 60 re f");
    let mut s = Session::new();
    let r = open(&mut s, "past.pdf", &file, json!({})).unwrap();
    assert_eq!(r["warnings"], json!([]), "{r}");
    let doc = &s.doc().unwrap().doc;
    assert_eq!(names(&doc.layers), ["Art"]);
    assert!(doc.art_bounds().is_some_and(|b| b.x1 > 200.5), "{:?}", doc.art_bounds());
    let r = open(&mut s, "past.pdf", &file, json!({"editingData": false})).unwrap();
    assert_eq!(r["warnings"], json!([vectorcraft_pdf::PAST_PAGE_NOTE]), "{r}");
    assert!(s.doc().unwrap().doc.art_bounds().is_some_and(|b| b.x1 < 200.5));
}

/// The warning that overlapping art of layers painted in turns may be stacked in another order is of the
/// PDF part's layers: a `.ai` whose editing data gives its layers opens without it.
#[test]
fn layers_painted_in_turns_warn_only_without_the_editing_data() {
    let rects = [10.0, 30.0, 50.0].map(|x| format!("0 g\n{}f\n", ai::rect(x, 20.0, x + 30.0, 50.0)));
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &rects.concat()));
    let first = first_extra(1);
    let page = PdfPage {
        resources: format!("/Properties << /MC0 {first} 0 R /MC1 {} 0 R >>", first + 1),
        entries: format!("/PieceInfo << /Illustrator << /Private << /AIPrivateData1 {} 0 R /NumBlock 1 >> >> >>", first + 2),
        ..PdfPage::new(
            200.0,
            100.0,
            "/OC /MC0 BDC 0 g 10 20 30 30 re f EMC /OC /MC1 BDC 0 g 30 20 30 30 re f EMC /OC /MC0 BDC 0 g 50 20 30 30 re f EMC",
        )
    };
    let catalog = format!("/OCProperties << /OCGs [{first} 0 R {} 0 R] /D << >> >> ", first + 1);
    let stream = format!("<< /Length {} >>\nstream\n{data}\nendstream", data.len());
    let file = pdf_with_catalog(&[page], &["<< /Type /OCG /Name (Under) >>", "<< /Type /OCG /Name (Over) >>", &stream], &catalog, None);
    let mut s = Session::new();
    for (editing, layers, notes) in [(true, vec!["Art"], 0), (false, vec!["Under", "Over"], 1)] {
        let r = open(&mut s, "turns.ai", &file, json!({"editingData": editing})).unwrap();
        assert_eq!(names(&s.doc().unwrap().doc.layers), layers, "{r}");
        let warnings = r["warnings"].as_array().unwrap();
        let told = warnings.iter().filter(|w| w.as_str().is_some_and(vectorcraft_pdf::is_layer_order_note)).count();
        assert_eq!(told, notes, "{r}");
    }
    // Written over the file, the document would lose the order the page paints in.
    let path = std::env::temp_dir().join(format!("vc-aiturns-{}.ai", std::process::id()));
    std::fs::write(&path, &file).unwrap();
    let path = path.to_string_lossy().to_string();
    s.execute("document.open", &json!({"path": path, "editingData": false})).unwrap();
    let e = s.execute("document.export", &json!({"path": path})).unwrap_err().to_string();
    assert!(e.contains("paints some layers in turns"), "{e}");
    assert_eq!(std::fs::read(&path).unwrap(), file);
    std::fs::remove_file(&path).ok();
}

/// A `.ai` or a PDF whose editing data can't be decompressed opens from its PDF part with a note
/// that its layers weren't read, and an export to its own path is refused unless it is given
/// `acknowledgeLoss`.
#[test]
fn a_file_whose_editing_data_cant_be_decompressed_is_not_written_over_unasked() {
    let d = std::env::temp_dir().join(format!("vc-aiundecoded-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let damaged = b"%AI12_CompressedDataxx";
    for (name, file) in [("art.ai", ai::ai(damaged, ai::page_pdf())), ("art.pdf", ai::pdf(damaged, ai::page_pdf()))] {
        let path = d.join(name);
        std::fs::write(&path, &file).unwrap();
        let path = path.to_string_lossy().to_string();
        let mut s = Session::new();
        let r = s.execute("document.open", &json!({"path": path})).unwrap();
        assert!(r["warnings"].to_string().contains("layers weren't read from its editing data (its zlib compression is damaged)"), "{name}: {r}");
        let e = s.execute("document.export", &json!({"path": path})).unwrap_err().to_string();
        assert!(e.contains("left things out") && e.contains("layers weren't read"), "{name}: {e}");
        assert_eq!(std::fs::read(&path).unwrap(), file, "{name}");
        s.execute("document.export", &json!({"path": path, "acknowledgeLoss": true})).unwrap();
        assert_ne!(std::fs::read(&path).unwrap(), file, "{name}");
    }
    std::fs::remove_dir_all(d).ok();
}

/// Editing data that can't be read leaves the file as its PDF part reads, with that part's notes
/// and then a note saying why its layers weren't read: a `.ai`'s art outside its artboards is
/// missing, and a PDF's art past the page is clipped.
#[test]
fn editing_data_that_cant_be_read_keeps_the_pdf_parts_notes() {
    let damaged = b"%AI12_CompressedData not zlib";
    let unread = "the file's layers weren't read from its editing data (its zlib compression is damaged): they come from its PDF part";
    let mut s = Session::new();
    let r = open(&mut s, "damaged.ai", &ai::ai(damaged, ai::page_pdf()), json!({})).unwrap();
    assert_eq!(r["warnings"], json!([vectorcraft_pdf::OFF_ARTBOARD_NOTE, unread]), "{r}");
    let r = open(&mut s, "damaged.pdf", &ai::pdf(damaged, "0 g 150 20 100 60 re f"), json!({})).unwrap();
    assert_eq!(r["warnings"], json!([vectorcraft_pdf::PAST_PAGE_NOTE, unread]), "{r}");
}

/// Decode parameters the import refuses, for the page's content stream (#4366).
const REFUSED_CONTENT: &str = "/DecodeParms << /Predictor 12 /Columns 0 >>";

/// A `.ai` and a PDF saved with the editing data, carrying `private`, whose page's content stream
/// the import refuses.
fn refused_files(private: &[u8], page: &str) -> [(&'static str, Vec<u8>); 2] {
    [("art.ai", ai::ai_with_content(private, page, REFUSED_CONTENT)), ("art.pdf", ai::pdf_with_content(private, page, REFUSED_CONTENT))]
}

/// The note of a file opened from its editing data because its PDF part fails with `e`.
fn unread_pdf_part(e: &str) -> String {
    format!("the PDF part couldn't be read ({e}): the file opened from its editing data")
}

/// #4366: a `.ai`, or a PDF saved with the editing data, whose PDF part can't be read opens from
/// its editing data, with a first note saying why. Pages picked, layers off or the editing data
/// off keep the error. Editing data that can't be read keeps it too, followed by why.
#[test]
fn a_file_whose_pdf_part_cant_be_read_opens_from_its_editing_data() {
    let mut s = Session::new();
    for (name, file) in refused_files(&compressed(&ai::sample_data()), ai::page_pdf()) {
        let e = open(&mut s, name, &file, json!({"editingData": false})).unwrap_err().to_string();
        assert!(e.contains("a page's content in it (object 4) has decode parameters that can't be applied"), "{name}: {e}");
        let r = open(&mut s, name, &file, json!({})).unwrap();
        assert_eq!(r["format"], json!(&name[4..]), "{name}: {r}");
        assert_eq!(r["warnings"], json!([unread_pdf_part(&e)]), "{name}: {r}");
        check_sample(&s);
        assert!(!s.active().unwrap().opened_from_pdf_content, "{name}: read from its editing data");
        assert!(load(name, &file).unwrap().editing_data, "{name}");
        for p in [json!({"pages": "1"}), json!({"layers": false})] {
            assert_eq!(open(&mut s, name, &file, p.clone()).unwrap_err().to_string(), e, "{name}: {p}");
        }
    }
    for (name, file) in refused_files(b"%AI12_CompressedData not zlib", ai::page_pdf()) {
        let plain = open(&mut s, name, &file, json!({"editingData": false})).unwrap_err().to_string();
        let both = format!("{plain}; its editing data couldn't be read either (its zlib compression is damaged)");
        assert_eq!(open(&mut s, name, &file, json!({})).unwrap_err().to_string(), both, "{name}");
        for p in [json!({"pages": "1"}), json!({"layers": false})] {
            assert_eq!(open(&mut s, name, &file, p.clone()).unwrap_err().to_string(), plain, "{name}: {p}");
        }
    }
}

/// #4366: editing data stored in a form the reader doesn't take, beside a PDF part that can't be
/// read, is named in the error.
#[test]
fn the_error_says_why_the_editing_data_couldnt_be_read() {
    let mut s = Session::new();
    let file = ai::ai_with_private_streams(&compressed(&ai::sample_data()), ai::page_pdf(), REFUSED_CONTENT, "/Filter /Bogus ");
    let plain = open(&mut s, "art.ai", &file, json!({"editingData": false})).unwrap_err().to_string();
    let e = open(&mut s, "art.ai", &file, json!({})).unwrap_err().to_string();
    assert_eq!(e, format!("{plain}; its editing data couldn't be read either (it is stored in a form that isn't read)"));
}

/// A file saved in units of 10 points (`/UserUnit 10`, as in
/// `an_ai_file_with_a_user_unit_opens_at_its_size_in_points`) whose PDF part can't be read opens
/// from its editing data at its size in points.
#[test]
fn a_file_whose_pdf_part_cant_be_read_opens_at_its_size_in_points() {
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &format!("0 1 1 0 1 0 0 Xa\n{}f\n", ai::rect(20.0, 20.0, 60.0, 50.0))));
    let file = ai::ai_with_entries_and_content(&compressed(data.as_bytes()), "1 0 0 rg 20 20 40 30 re f", "/UserUnit 10", REFUSED_CONTENT);
    let near = |r: craft_geom::Rect, want: [f64; 4]| [r.x0, r.y0, r.x1, r.y1].iter().zip(want).all(|(a, b)| (a - b).abs() < 0.01);
    let mut s = Session::new();
    let r = open(&mut s, "large.ai", &file, json!({})).unwrap();
    assert!(r["warnings"][0].as_str().unwrap().starts_with("the PDF part couldn't be read ("), "{r}");
    let doc = &s.doc().unwrap().doc;
    assert!(near(doc.artboards[0].rect, [0.0, 0.0, 2000.0, 1000.0]), "{:?}", doc.artboards[0].rect);
    let art = doc.art_bounds().unwrap();
    assert!(near(art, [200.0, 500.0, 600.0, 800.0]), "{art:?}");
    // On a page turned a quarter, the same.
    let file = ai::ai_with_entries_and_content(&compressed(data.as_bytes()), "", "/UserUnit 10 /Rotate 90", REFUSED_CONTENT);
    open(&mut s, "turned.ai", &file, json!({})).unwrap();
    assert!(near(s.doc().unwrap().doc.artboards[0].rect, [0.0, 0.0, 2000.0, 1000.0]), "{:?}", s.doc().unwrap().doc.artboards[0].rect);
    // A page cropped to the art: its box has the art's size in those units.
    let art = format!("0 1 1 0 1 0 0 Xa\n{}f\n", ai::rect(20.0, 20.0, 60.0, 50.0));
    let cropped = ai::editing_data_in([20.0, 20.0, 60.0, 50.0], [0.0, 0.0, 200.0, 100.0], &ai::layer("Art", &art));
    let file = ai::ai_with_entries_and_content(&compressed(cropped.as_bytes()), "", "/UserUnit 10 /TrimBox [20 20 60 50]", REFUSED_CONTENT);
    open(&mut s, "cropped.ai", &file, json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(near(doc.artboards[0].rect, [0.0, 0.0, 2000.0, 1000.0]), "{:?}", doc.artboards[0].rect);
    assert!(near(doc.art_bounds().unwrap(), [200.0, 500.0, 600.0, 800.0]), "{:?}", doc.art_bounds());
    // Saved in points, it opens as it is.
    let file = ai::ai_with_entries_and_content(&compressed(data.as_bytes()), "", "", REFUSED_CONTENT);
    open(&mut s, "points.ai", &file, json!({})).unwrap();
    assert!(near(s.doc().unwrap().doc.artboards[0].rect, [0.0, 0.0, 200.0, 100.0]));
}

/// Type asked for as outlines in a file whose PDF part can't be read: the editing data's type,
/// outlined, as for a file saved without its PDF part.
#[test]
fn a_file_whose_pdf_part_cant_be_read_outlines_its_type_when_asked() {
    let [(name, file), _] = refused_files(&typed_data(), "");
    let mut s = Session::new();
    let r = open(&mut s, name, &file, json!({})).unwrap();
    assert_eq!(texts_and_paths(&s).0, 1, "by default the editing data's type is type: {r}");
    let r = open(&mut s, "recovered.pdf", &file, json!({"textAsDefault": "outlines"})).unwrap();
    assert_eq!(texts_and_paths(&s).0, 1, "the PDF default does not outline recovered editing data: {r}");
    assert_eq!(s.active().unwrap().opened_text_as, vectorcraft_pdf::TextAs::Text);
    let r = open(&mut s, "recovered.pdf", &file, json!({"textAs": "outlines", "textAsDefault": "text"})).unwrap();
    let (texts, paths) = texts_and_paths(&s);
    assert_eq!(texts, 0, "no type left: {r}");
    assert!(paths > 0, "the outlines are there: {r}");
    assert_eq!(s.active().unwrap().opened_text_as, vectorcraft_pdf::TextAs::Outlines);
}

/// An image whose data is cut short in the editing data of a file whose PDF part can't be read is
/// left out, and both notes say so.
#[test]
fn a_file_whose_pdf_part_cant_be_read_notes_an_image_left_out() {
    let data = String::from_utf8_lossy(&ai::sample_data()).replace("] 0 0 2 1 2 1 8 3", "] 0 0 6000 6000 6000 6000 8 3");
    let [(name, file), _] = refused_files(&compressed(data.as_bytes()), ai::page_pdf());
    let mut s = Session::new();
    let e = open(&mut s, name, &file, json!({"editingData": false})).unwrap_err().to_string();
    let r = open(&mut s, name, &file, json!({})).unwrap();
    assert_eq!(r["warnings"], json!([unread_pdf_part(&e), "an image whose data is cut short was left out"]), "{r}");
}

/// Recovery keeps the layers, reports both warnings, and guards the source file.
#[test]
fn a_file_recovered_with_unread_art_is_not_written_over_unasked() {
    let path_art = format!("0 g\n{}f\n", ai::rect(20.0, 20.0, 60.0, 50.0));
    let layers = ai::layer("Live", &path_art) + &ai::layer("Mixed", &format!("u\n{path_art}ZZ\nU\n"));
    let data = ai::editing_data(200.0, 100.0, &layers);
    let [(name, file), _] = refused_files(&compressed(data.as_bytes()), ai::page_pdf());
    let mut s = Session::new();
    let pdf_error = open(&mut s, name, &file, json!({"editingData": false})).unwrap_err().to_string();
    let path = std::env::temp_dir().join(format!("vc-ai-recovered-art-{}.ai", std::process::id()));
    std::fs::write(&path, &file).unwrap();
    let path = path.to_string_lossy().to_string();
    let r = s.execute("document.open", &json!({"path": path})).unwrap();
    let loss = "art VectorCraft can't read from the file yet is left out (`ZZ`)";
    assert_eq!(r["warnings"], json!([unread_pdf_part(&pdf_error), loss]), "{r}");
    let layers = &s.doc().unwrap().doc.layers;
    assert_eq!(names(layers), ["Live", "Mixed"]);
    let [group] = layers[1].children().unwrap().as_slice() else { panic!("one group in the mixed layer") };
    assert!(matches!(&group.kind, NodeKind::Group { children, clip: false } if children.len() == 1));

    let error = s.execute("document.export", &json!({"path": path})).unwrap_err().to_string();
    assert!(error.contains("left things out") && error.contains(loss), "{error}");
    assert_eq!(std::fs::read(&path).unwrap(), file);
    s.execute("document.export", &json!({"path": path, "acknowledgeLoss": true})).unwrap();
    assert_ne!(std::fs::read(&path).unwrap(), file);
    std::fs::remove_file(&path).unwrap();
}

/// A `.ai` or EPS with a brush that is left out and two that lose a setting is written over only with
/// `acknowledgeLoss`: one refusal names both notes. Another file is written without it, and a file
/// whose brushes are all read is written over without it.
#[test]
fn a_file_with_brushes_that_lose_settings_is_not_written_over_unasked() {
    let object = |tool: &str, name: &str, params: &str| {
        format!("%AI8_BeginPluginObject\n(Adobe {tool} Brush Tool)\n({name})\n({params}) .\n%AI8_EndPluginObject\n")
    };
    let read = object("Calligraphic", "Nib", "1 2 6 40 60 -30 10 1 0 2 0");
    // Variation code 7 isn't known, and the Scatter brush's art isn't in the file.
    let unread = ["Flat", "Oval"].map(|name| object("Calligraphic", name, "1 2 6 40 60 -30 10 7 0 2 0")).concat();
    let no_art = object("Scatter", "Spray", "2 /Missing art/ 5 1 0 0 / 0 1 1 0 1 1 0 0 0 0 0 0 0 0 0");
    let layer = ai::layer("Art", &format!("0 g\n{}f\n", ai::rect(20.0, 20.0, 60.0, 50.0)));
    let data = |brushes: &str| ai::editing_data(200.0, 100.0, &format!("{brushes}{layer}")).into_bytes();
    let ai_file = |brushes: &str| ai::ai(&compressed(&data(brushes)), "0 g 20 20 40 30 re f");
    let eps_file = |brushes: &str| ai::eps(&data(brushes), "0 setgray 20 20 40 30 rectfill\n");
    let some_unread = [read.as_str(), &unread, &no_art].concat();
    let dir = std::env::temp_dir().join(format!("vc-ai-brush-losses-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = |name: &str| dir.join(name).to_string_lossy().to_string();
    let mut s = Session::new();
    for (ext, command, lossy_bytes, whole_bytes) in
        [("ai", "document.export", ai_file(&some_unread), ai_file(&read)), ("eps", "document.save", eps_file(&some_unread), eps_file(&read))]
    {
        let lossy = path(&format!("lossy.{ext}"));
        std::fs::write(&lossy, &lossy_bytes).unwrap();
        let r = s.execute("document.open", &json!({"path": lossy})).unwrap();
        let notes: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.contains("rushes")).collect();
        let [left_out, settings] = notes.as_slice() else { panic!("a note for each kind of loss: {r}") };
        assert!(left_out.ends_with("(1)") && settings.ends_with("(2)"), "{ext}: {notes:?}");
        let error = s.execute(command, &json!({"path": lossy})).unwrap_err().to_string();
        assert!(error.contains("left things out") && error.contains(left_out) && error.contains(settings), "{ext}: {error}");
        assert_eq!(std::fs::read(&lossy).unwrap(), lossy_bytes, "{ext}");
        s.execute("document.export", &json!({"path": path(&format!("copy.{ext}"))})).unwrap();
        s.execute(command, &json!({"path": lossy, "acknowledgeLoss": true})).unwrap();
        assert_ne!(std::fs::read(&lossy).unwrap(), lossy_bytes, "{ext}");

        let whole = path(&format!("whole.{ext}"));
        std::fs::write(&whole, &whole_bytes).unwrap();
        s.execute("document.open", &json!({"path": whole})).unwrap();
        let list = s.execute("brush.list", &json!({})).unwrap();
        assert!(list["brushes"].as_array().unwrap().iter().any(|b| b["name"] == "Nib"), "{ext}: {list}");
        s.execute(command, &json!({"path": whole})).unwrap();
        assert_ne!(std::fs::read(&whole).unwrap(), whole_bytes, "{ext}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A copied file whose PDF part can't be read pastes the objects of its editing data when asked
/// for them, with the note; without `editingData` its page can't be read.
#[test]
fn a_copied_file_whose_pdf_part_cant_be_read_pastes_from_its_editing_data() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    for (name, file) in refused_files(&compressed(&ai::sample_data()), ai::page_pdf()) {
        let (r, pasted) = paste(&mut s, &file, true);
        assert_eq!(r["count"], 7, "{name}: {r}");
        let pasted: Vec<String> = pasted.iter().map(|n| n.name.clone().unwrap_or_default()).collect();
        assert_eq!(pasted, ["Pair", "Ring", "Window", "Shaded", "", "Sub", ""], "{name}");
        assert!(r["warnings"][0].as_str().unwrap().starts_with("the PDF part couldn't be read (cannot read PDF: "), "{name}: {r}");
        let p = json!({"dataBase64": vectorcraft_format::base64_encode(&file)});
        let e = s.execute("clipboard.importPdf", &p).unwrap_err().to_string();
        assert!(e.contains("decode parameters"), "{name}: {e}");
    }
}

/// A file whose PDF part can't be read places its first artboard from its editing data, with the
/// note; any other page keeps the error.
#[test]
fn a_file_whose_pdf_part_cant_be_read_places_from_its_editing_data() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    for (name, file) in refused_files(&compressed(&ai::sample_data()), ai::page_pdf()) {
        let data = vectorcraft_format::base64_encode(&file);
        let r = s.execute("file.place", &json!({"name": name, "dataBase64": data, "link": false})).unwrap();
        assert_eq!((r["width"].as_f64(), r["height"].as_f64()), (Some(200.0), Some(100.0)), "{name}: {r}");
        assert!(r["warnings"][0].as_str().unwrap().starts_with("the PDF part couldn't be read ("), "{name}: {r}");
        let placed = s.doc().unwrap().doc.layers[0].children().unwrap().last().unwrap().clone();
        assert_eq!(names(&placed.children().unwrap()[..3]), ["Pair", "Ring", "Window"], "{name}: under the clipping path");
        assert_eq!(placed.clipping_path_index(), Some(3), "{name}");
        let info = s.execute("file.place.info", &json!({"name": name, "dataBase64": data, "link": false})).unwrap();
        assert_eq!((&info["width"], &info["height"]), (&r["width"], &r["height"]), "{name}: {info}");
        for off in [json!({"editingData": false}), json!({"layers": false})] {
            let mut p = json!({"name": name, "dataBase64": data, "link": false});
            p.as_object_mut().unwrap().extend(off.as_object().unwrap().clone());
            let e = s.execute("file.place", &p).unwrap_err().to_string();
            assert!(e.contains("decode parameters"), "{name}: {off}: {e}");
            if off.get("editingData").is_some() {
                let info = s.execute("file.place.info", &p).unwrap_err().to_string();
                let reason = e.strip_prefix("invalid parameters for `file.place`: ").unwrap();
                assert_eq!(info, format!("invalid parameters for `file.place.info`: {reason}"), "{name}");
            }
        }
    }
    let [(name, file), _] = refused_files(&typed_data(), "");
    let data = vectorcraft_format::base64_encode(&file);
    let r = s.execute("file.place", &json!({"name": name, "dataBase64": data, "link": false, "textAs": "outlines", "crop": "bounding"})).unwrap();
    assert!(r["warnings"][0].as_str().unwrap().starts_with("the PDF part couldn't be read ("), "{r}");
    let placed = s.doc().unwrap().doc.layers[0].children().unwrap().last().unwrap().clone();
    let mut texts = 0;
    placed.walk(&mut |n| texts += usize::from(matches!(n.kind, NodeKind::Text(_))));
    assert_eq!(texts, 0, "placed with its type outlined: {r}");
    // Two artboards: the second can't be placed.
    let boards = "%_/Document :\n%_/Dictionary :\n%_/Array :\n\
        %_/Dictionary :\n%_0 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
        %_/Dictionary :\n%_0 -50 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 -150 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
        %_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n";
    let art = format!("0 g\n{}f\n{}f\n", ai::rect(10.0, 10.0, 50.0, 50.0), ai::rect(10.0, -140.0, 70.0, -100.0));
    let paged = ai::editing_data(100.0, 100.0, &(boards.to_string() + &ai::layer("Art", &art)));
    let [(name, file), _] = refused_files(&compressed(paged.as_bytes()), ai::page_pdf());
    let data = vectorcraft_format::base64_encode(&file);
    let size = |s: &mut Session, page: u64| {
        let r = s.execute("file.place.info", &json!({"name": name, "dataBase64": data, "page": page, "crop": "bounding"}));
        r.map(|r| (r["width"].as_f64(), r["height"].as_f64())).map_err(|e| e.to_string())
    };
    assert_eq!(size(&mut s, 1), Ok((Some(40.0), Some(40.0))));
    let second = size(&mut s, 2);
    assert!(second.as_ref().is_err_and(|e| e.contains("decode parameters")), "{second:?}");
}

/// A copied `.ai` whose editing data can't be read, or isn't there, pastes its page as a PDF
/// does: the same objects as without `editingData`.
#[test]
fn a_copied_ai_file_whose_editing_data_cant_be_read_pastes_its_page() {
    let symbols = ai::editing_data(200.0, 100.0, &ai::layer("Art", "/SymbolInstance :\n(Dot) /SymbolRef ,\n;\n"));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    for (what, private) in
        [("damaged", b"%AI12_CompressedData not zlib".to_vec()), ("unread layers", compressed(symbols.as_bytes())), ("none", vec![])]
    {
        let file = ai::ai(&private, SQUARE_AND_TYPE);
        let (r, pasted) = paste(&mut s, &file, true);
        let (want, page) = paste(&mut s, &file, false);
        assert_eq!((&r["count"], &r["warnings"]), (&want["count"], &want["warnings"]), "{what}");
        let kinds = |nodes: &[Node]| nodes.iter().map(|n| std::mem::discriminant(&n.kind)).collect::<Vec<_>>();
        assert_eq!(kinds(&pasted), kinds(&page), "{what}");
        assert!(!pasted.is_empty(), "{what}: {r}");
    }
    // Editing data that reads and draws as the page does: its objects, not the page's.
    let (r, _) = paste(&mut s, &ai::ai(&compressed(&ai::sample_data()), ai::page_pdf()), true);
    assert_eq!(r["count"], 7, "{r}");
}

#[test]
fn what_the_reader_doesnt_read_opens_as_before_with_a_warning() {
    let symbols = ai::editing_data(200.0, 100.0, &ai::layer("Art", "/SymbolInstance :\n(Dot) /SymbolRef ,\n;\n"));
    let mut s = Session::new();
    let r = open(&mut s, "symbols.eps", &ai::eps(symbols.as_bytes(), ai::page_ps()), json!({})).unwrap();
    assert!(r["warnings"].to_string().contains("layers weren't read") && r["warnings"].to_string().contains("symbols"), "{r}");
    assert_eq!(names(&s.doc().unwrap().doc.layers), ["Layer 1"]);
    let r = open(&mut s, "symbols.ai", &ai::ai(&compressed(symbols.as_bytes()), ai::page_pdf()), json!({})).unwrap();
    assert!(r["warnings"].to_string().contains("symbols") && r["warnings"].to_string().contains("PDF part"), "{r}");
}

/// A `.ai` of 200 × 100 pt whose PDF part's art goes on the layers of its editing data, "Dots" and "Label". The
/// page has the type in the box on the second layer, and nothing of the look of the group on the first layer.
/// `entries`: more of the page's dictionary.
fn dots_and_label(entries: &str) -> Vec<u8> {
    let symbol = format!("%AI14_BeginSymbol\n(Dot) 0 Ae\n0 0 0 1 k\n{}f\n%AI10_EndSymbol\n", ai::rect(0.0, 0.0, 10.0, 10.0));
    let group = "0 Ae\nu\n/SymbolInstance :\n(Dot) /SymbolRef ,\n[1 0 0 1 10 10] /Matrix ,\n;\nU\n0 0.5 0 0 0 Xy\n0 0 Xd\n6 () XW\n";
    let boxed = format!("0 0 0 0.1 k\n{}f\n", ai::rect(100.0, 10.0, 190.0, 60.0));
    let data = ai::editing_data(200.0, 100.0, &(symbol + &ai::layer("Dots", group) + &ai::layer("Label", &boxed)));
    let page = "0 g 10 10 10 10 re f 0.9 g 100 10 90 50 re f 0 g BT /F1 14 Tf 110 30 Td (Hi) Tj ET";
    ai::ai_with(&compressed(data.as_bytes()), page, entries)
}

/// The params that open the type of a `.ai` as type and as the outlines that the default for a `.ai` asks for.
fn type_and_outlines() -> [Value; 2] {
    [json!({}), json!({"textAsDefault": "outlines", "textAsDefaultForAi": true})]
}

/// A link annotation over `rect` to the page `name`.
fn link(rect: &str, name: &str) -> String {
    format!("<< /Subtype /Link /Rect [{rect}] /A << /S /URI /URI (https://example.com/{name}) >> >> ")
}

/// A link annotation over `rect` whose address is too long for an import.
fn link_left_out(rect: &str) -> String {
    link(rect, &"x".repeat(40_000))
}

/// The name of each layer, with the URLs of the objects in it.
fn urls_by_layer(doc: &Document) -> Vec<(String, Vec<String>)> {
    doc.layers
        .iter()
        .map(|layer| {
            let mut urls = vec![];
            layer.walk(&mut |n| urls.extend(n.url().map(String::from)));
            (layer.name.clone().unwrap_or_default(), urls)
        })
        .collect()
}

/// The web links of the PDF part of a `.ai` come in with its art: on the object that one covers, and on a
/// layer above those of the editing data where one covers no object. The warning for one that is left out is
/// given once, also when the PDF part is read again for its type as outlines.
#[test]
fn the_layers_keep_the_web_links_of_the_pdf_part() {
    let links = [link("100 10 190 60", "box"), link("20 70 80 90", "area"), link_left_out("20 30 60 50")].concat();
    let file = dots_and_label(&format!("/Annots [{links}]"));
    for params in type_and_outlines() {
        let mut s = Session::new();
        let r = open(&mut s, "label.ai", &file, params.clone()).unwrap();
        let doc = &s.doc().unwrap().doc;
        let links = urls_by_layer(doc);
        let [(dots, no_links), (label, on_label), (_, above)] = links.as_slice() else { panic!("{params}: {links:?}, {r}") };
        assert_eq!((dots.as_str(), label.as_str(), no_links.len()), ("Dots", "Label", 0), "{params}");
        assert_eq!(on_label, &["https://example.com/box"], "{params}");
        assert_eq!(above, &["https://example.com/area"], "{params}");
        let losses = |r: &Value| r["warnings"].as_array().unwrap().iter().filter(|w| vectorcraft_pdf::is_loss(w.as_str().unwrap())).count();
        let without_links = open(&mut Session::new(), "label.ai", &dots_and_label(""), params.clone()).unwrap();
        assert_eq!(losses(&r), losses(&without_links) + 1, "{params}: {r}");
    }
}

/// A `.ai` that opens from its editing data has the URLs of that data alone. The web links of its PDF part, one on the
/// same square and one over an empty area, stay out.
#[test]
fn a_file_that_opens_from_its_editing_data_has_the_urls_of_that_data() {
    let square = format!("0 g\n{}f\n/AdobeURL (https://example.com/data) XT\n", ai::rect(20.0, 20.0, 60.0, 60.0));
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Editing Art", &square));
    let entries = format!("/Annots [{}{}]", link("20 20 60 60", "page"), link("100 20 140 60", "area"));
    let file = ai::ai_with(&compressed(data.as_bytes()), "0 g 20 20 40 40 re f", &entries);
    let loaded = load_with("linked.ai", &file, &LoadOptions::default()).unwrap();
    assert!(loaded.editing_data, "{:?}", loaded.warnings);
    assert!(!loaded.warnings.iter().any(|w| w.contains("PDF part")), "{:?}", loaded.warnings);
    assert_eq!(urls_by_layer(&loaded.doc), [("Editing Art".to_string(), vec!["https://example.com/data".to_string()])]);
}

/// What the editing data of a `.ai` takes from the page, the type of a text object and the art of an object that can't
/// be read, comes in without the web link that the page has on it. The object has the URL of that data, or none. A link
/// of the page that an import leaves out is a loss only when the page opens alone.
#[test]
fn art_from_the_page_has_no_web_link_of_the_page_in_the_editing_data() {
    let text = "/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\n".to_string();
    let unread = format!("u\n0 0 1 0 k\n{}f\nZZ\nU\n", ai::rect(150.0, 40.0, 166.0, 56.0));
    for (what, object, drawn) in
        [("type", text, "0 g BT /F1 12 Tf 100 50 Td (Hi) Tj ET"), ("an object that can't be read", unread, "0 0 1 0 k 150 40 16 16 re f")]
    {
        let load = |tag: &str, entries: &str, editing_data: bool| {
            let art = format!("0 g\n{}f\n{object}{tag}", ai::rect(10.0, 10.0, 50.0, 50.0));
            let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &art));
            let file = ai::ai_with(&compressed(data.as_bytes()), &format!("0 g 10 10 40 40 re f {drawn}"), entries);
            load_with("linked.ai", &file, &LoadOptions { editing_data, ..LoadOptions::default() }).unwrap()
        };
        // The link is over the second object that the page draws, which has its address when the page opens alone.
        let page = load("", "", false).doc;
        let on_page = page.layers[0].children().unwrap().last().unwrap().visual_bounds().unwrap();
        let over = link(&format!("{} {} {} {}", on_page.x0, 100.0 - on_page.y1, on_page.x1, 100.0 - on_page.y0), "page");
        let entries = format!("/Annots [{over}]");
        let page = load("", &entries, false).doc;
        let urls: Vec<Option<&str>> = page.layers[0].children().unwrap().iter().map(|n| n.url()).collect();
        assert_eq!(urls, [None, Some("https://example.com/page")], "{what}: the page alone");

        for (tag, expected) in [("", vec![]), ("/AdobeURL (https://example.com/data) XT\n", vec!["https://example.com/data".to_string()])] {
            let loaded = load(tag, &entries, true);
            assert!(loaded.editing_data, "{what}: {:?}", loaded.warnings);
            assert_eq!(urls_by_layer(&loaded.doc), [("Art".to_string(), expected)], "{what}");
        }

        let left_out = format!("/Annots [{}]", link_left_out("10 10 50 50"));
        let losses = |warnings: &[String]| warnings.iter().filter(|w| vectorcraft_pdf::is_loss(w)).count();
        for (editing_data, more) in [(false, 1), (true, 0)] {
            let (without_link, loaded) = (load("", "", editing_data), load("", &left_out, editing_data));
            assert_eq!(loaded.editing_data, editing_data, "{what}: {:?}", loaded.warnings);
            assert_eq!(losses(&loaded.warnings), losses(&without_link.warnings) + more, "{what}, {editing_data}: {:?}", loaded.warnings);
        }
    }
}

/// A `.ai` whose PDF part's art goes on the layers of its editing data keeps those layers when its type
/// comes in as the outlines that the default for a `.ai` asks for.
#[test]
fn the_layers_keep_the_pdf_parts_art_when_its_type_opens_as_outlines() {
    let file = dots_and_label("");
    for (params, texts) in type_and_outlines().into_iter().zip([1, 0]) {
        let mut s = Session::new();
        let r = open(&mut s, "label.ai", &file, params.clone()).unwrap();
        assert!(r["warnings"].to_string().contains("they hold the art of its PDF part"), "{params}: {r}");
        let doc = &s.doc().unwrap().doc;
        assert_eq!(names(&doc.layers), ["Dots", "Label"], "{params}: {r}");
        let mut found = 0;
        doc.walk(|n| found += usize::from(matches!(n.kind, NodeKind::Text(_))));
        assert_eq!(found, texts, "{params}: {r}");
        assert!(doc.layers.iter().all(|l| !l.children().unwrap().is_empty()), "{params}: each layer has its art");
    }
}

/// A `.ai` of two artboards, One and Two, whose layers can't be read: editing data with the first artboard
/// `side` wide and high and the second one `second` (left, top, right and bottom), after the lines `setup`, and a
/// PDF part with a page of 100 × 100 and one of 300 × 100 points. The first page has a line of type and a bar
/// that covers more of the second page in the PDF part's row than of its own, and the second a red square.
fn two_boards_ai(setup: &str, side: i32, second: [i32; 4]) -> Vec<u8> {
    let board = |name: &str, [x0, y0, x1, y1]: [i32; 4]| {
        format!(
            "%_/Dictionary :\n%_{x0} {y0} /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_{x1} {y1} /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_({name}) /UnicodeString (Name) ,\n%_; ,\n"
        )
    };
    let boards = format!(
        "{setup}%_/Document :\n%_/Dictionary :\n%_/Array :\n{}{}%_; (ArtboardArray) ,\n%_1 /Int (CropAreaActive) ,\n%_; /NotRecorded ,\n%_;\n",
        board("One", [0, side, side, 0]),
        board("Two", second)
    );
    let size = f64::from(side);
    let data = ai::editing_data(size, size, &(boards + &ai::layer("Art", "/SymbolInstance :\n(Dot) /SymbolRef ,\n;\n")));
    let stream = format!("<< /Length {} >>\nstream\n{data}\nendstream", data.len());
    let page = |width: f64, content: &str| PdfPage {
        resources: "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".into(),
        entries: format!("/PieceInfo << /Illustrator << /Private << /AIPrivateData1 {} 0 R /NumBlock 1 >> >> >>", first_extra(2)),
        ..PdfPage::new(width, 100.0, content)
    };
    let pages = [page(100.0, "0 g 60 10 140 20 re f BT /F1 12 Tf 10 50 Td (Hi) Tj ET"), page(300.0, "1 0 0 rg 150 10 20 20 re f")];
    pdf_with(&pages, &[&stream], None)
}

/// A `.ai` whose layers can't be read and whose artboards, at the scale of its large canvas, would lie past
/// the largest coordinate opens with the pages of its PDF part in a row, where it can be edited. One warning
/// says so, also when the file is read a second time to open its type as outlines.
#[test]
fn a_large_canvas_ai_with_an_artboard_past_the_canvas_opens_where_it_can_be_edited() {
    let file = two_boards_ai("%AI24_LargeCanvasScale: 10\n", 10, [500_000, 10, 500_030, 0]);
    for params in [json!({}), json!({"textAsDefault": "outlines", "textAsDefaultForAi": true})] {
        let mut s = Session::new();
        let r = open(&mut s, "far.ai", &file, params.clone()).unwrap();
        let warnings = r["warnings"].to_string();
        assert!(warnings.contains("they come from its PDF part"), "{params}: {r}");
        assert_eq!(warnings.matches("the artboards come in side by side").count(), 1, "{params}: {r}");
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.artboards.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["One", "Two"], "{params}: {r}");
        let (one, two) = (d.artboards[0].rect, d.artboards[1].rect);
        assert!(two.x0 > one.x1 && two.x0 < 2.0 * one.x1 && two.y0 == one.y0, "{params}: side by side: {one:?}, {two:?}");
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap_or_else(|e| panic!("{params}: {e}"));
    }
}

/// #951: a `.ai` of two artboards whose layers can't be read opens from its PDF part on the artboards of
/// its editing data, as type and as outlines. A bar of the first page that covers more of the second page in
/// the PDF part's row than of its own stays with the first artboard.
#[test]
fn the_pdf_parts_pages_go_on_their_artboards_when_its_type_opens_as_outlines() {
    let file = two_boards_ai("", 100, [0, -50, 300, -150]);
    let near = |a: craft_geom::Rect, b: craft_geom::Rect| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 0.01);
    for (params, texts) in [(json!({}), 1), (json!({"textAsDefault": "outlines", "textAsDefaultForAi": true}), 0)] {
        let mut s = Session::new();
        let r = open(&mut s, "boards.ai", &file, params.clone()).unwrap();
        assert!(r["warnings"].to_string().contains("they come from its PDF part"), "{params}: {r}");
        let d = &s.doc().unwrap().doc;
        let [one, two] = d.artboards.as_slice() else { panic!("{params}: two artboards") };
        assert_eq!((one.name.as_str(), two.name.as_str()), ("One", "Two"), "{params}: {r}");
        assert!(near(one.rect, craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)), "{params}: {:?}", one.rect);
        assert!(near(two.rect, craft_geom::Rect::new(0.0, 150.0, 300.0, 250.0)), "{params}: {:?}", two.rect);
        assert_eq!(d.opened_artboard, Some(two.id), "{params}: {r}");
        let (mut found, mut boxes) = (0, vec![]);
        d.walk(|n| {
            found += usize::from(matches!(n.kind, NodeKind::Text(_)));
            boxes.extend(n.visual_bounds().filter(|_| matches!(n.kind, NodeKind::Path { .. })));
        });
        assert_eq!(found, texts, "{params}: {r}");
        assert_eq!(boxes.iter().any(|r| r.x1 < 40.0), texts == 0, "{params}: the outlines of the type in {boxes:?}");
        for art in [craft_geom::Rect::new(60.0, 70.0, 200.0, 90.0), craft_geom::Rect::new(150.0, 220.0, 170.0, 240.0)] {
            assert!(boxes.iter().any(|r| near(*r, art)), "{params}: {art:?} in {boxes:?}");
        }
    }
}

/// A `.ai` that opens from its PDF part has the swatches, color groups, variables and data sets of its editing
/// data, also when its type comes in as the outlines that the default for a `.ai` asks for.
#[test]
fn the_pdf_part_keeps_the_files_swatches_and_variables_when_its_type_opens_as_outlines() {
    let palette = "%AI5_BeginPalette\n0 0 Pb\n0 0 0 0 1 1 1 Xa\n(White)\nPc\n1 (Inks) 1 Pg\n0.06 0.98 1 0 (Red ink) 0 x\n(Red ink)\nPc\nPB\n\
                   %AI5_EndPalette\n";
    let library = ai::variable_library(&["Name"], &["Set"]);
    let body = format!("{palette}{library}{}", ai::layer("Art", "/SymbolInstance :\n(Dot) /SymbolRef ,\n;\n"));
    let file = ai::ai(&compressed(ai::editing_data(200.0, 100.0, &body).as_bytes()), SQUARE_AND_TYPE);
    for (params, texts) in [(json!({}), 1), (json!({"textAsDefault": "outlines", "textAsDefaultForAi": true}), 0)] {
        let mut s = Session::new();
        let r = open(&mut s, "library.ai", &file, params.clone()).unwrap();
        let doc = &s.doc().unwrap().doc;
        let mut found = 0;
        doc.walk(|n| found += usize::from(matches!(n.kind, NodeKind::Text(_))));
        assert_eq!(found, texts, "{params}: {r}");
        assert_eq!(doc.swatch_groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Inks"], "{params}: {r}");
        assert!(doc.swatch("Red ink").is_some_and(|ink| ink.spot), "{params}: {r}");
        assert_eq!(doc.variables.variables.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["Name"], "{params}: {r}");
        assert_eq!(doc.variables.datasets.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["Set"], "{params}: {r}");
    }
}

/// Type with Crop Marks and a Transform that copies it opens from a `.ai` save's editing copy as its
/// copies,and a data set changes the text of each, as it changes what the effect draws.
#[test]
fn a_data_set_changes_every_copy_of_type_in_an_ai_save() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = s.execute("text.create", &json!({"x": 20, "y": 40, "text": "Ann"})).unwrap()["id"].as_u64().unwrap();
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [id]})).unwrap();
    s.execute("dataset.new", &json!({"name": "B", "values": {"Name": "Bob"}})).unwrap();
    for (effect, params) in [("cropMarks", json!({})), ("distort.transform", json!({"moveV": 100, "copies": 2}))] {
        s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [id], "item": null})).unwrap();
    }

    let saved = s.execute("file.saveCopy", &json!({"format": "ai"})).unwrap();
    let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    let l = load_with("copies.ai", &bytes, &LoadOptions { native: false, ..Default::default() }).unwrap();
    assert!(l.editing_data && !l.restored, "{:?}", l.warnings);

    let mut t = Session::new();
    t.add_document(l.doc, None);
    let texts = |t: &Session| {
        let mut out = vec![];
        t.doc().unwrap().doc.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                out.push(t.plain_text());
            }
        });
        out
    };
    assert_eq!(texts(&t), ["Ann"; 3]);
    let applied = t.execute("dataset.select", &json!({"name": "B"})).unwrap();
    assert_eq!((&applied["applied"], &applied["skipped"]), (&json!(3), &json!(0)), "{applied}");
    assert_eq!(texts(&t), ["Bob"; 3]);
}

/// An Objects on Path group in a `.ai` file opens as one: its record names the group's children by
/// their ids in the opened document.
#[test]
fn an_ai_file_opens_its_objects_on_path_group_live() {
    let ids = ["9b1c0e7a-0000-4000-8000-000000000001", "9b1c0e7a-0000-4000-8000-000000000002", "9b1c0e7a-0000-4000-8000-000000000003"];
    let options = ai::on_path_options(2, 4, std::f64::consts::FRAC_PI_2, "");
    let record = ai::on_path_record("Adobe Align On Path", &ids, &options); // brand-ok: the record's name in the files
    let group = format!(
        "0 Ae\nu\n/ConstraintGroup :\n128 /GroupType ,\n;\n0 0 1 0 0 0 1 XA\n10 50 m\n190 50 L\nS\n{}0 1 1 0 1 0 0 Xa\n{}f\n{}{}f\n{}U\n",
        ai::on_path_member(ids[0], None, 0.0),
        ai::rect(5.0, 45.0, 15.0, 55.0),
        ai::on_path_member(ids[1], Some(0), 0.0),
        ai::rect(185.0, 45.0, 195.0, 55.0),
        ai::on_path_member(ids[2], Some(1), 0.0),
    );
    let data = ai::editing_data(200.0, 100.0, &format!("{record}{}", ai::layer("Art", &group)));
    let mut s = Session::new();
    let r = open(&mut s, "on-path.ai", &ai::ai(&compressed(data.as_bytes()), "1 0 0 rg 5 45 10 10 re f 185 45 10 10 re f"), json!({})).unwrap();
    assert_eq!(r["format"], json!("ai"), "{r}");
    let doc = &s.doc().unwrap().doc;
    let g = &doc.layers[0].children().unwrap()[0];
    let rec = g.extras().objects_on_path.as_deref().expect("an Objects on Path group");
    let kids: Vec<NodeId> = g.children().unwrap().iter().map(|c| c.id).collect();
    assert!(kids.contains(&rec.path) && rec.members.iter().all(|m| kids.contains(&m.id)), "{rec:?} {kids:?}");
    assert_eq!((rec.members.len(), rec.pivot, rec.rotate.round()), (2, 4, 90.0));
}

#[test]
fn an_ai_file_saved_without_its_pdf_part_opens_from_its_editing_data() {
    let mut s = Session::new();
    let file = ai::ai(&compressed(&ai::sample_data()), PLACEHOLDER);
    for options in [json!({}), json!({"cropTo": "crop"})] {
        let r = open(&mut s, "art.ai", &file, options).unwrap();
        assert_eq!(r["format"], json!("ai"), "{r}");
        check_sample(&s);
    }
    // Its editing data damaged: it says so (the placeholder isn't the art).
    let e = open(&mut s, "damaged.ai", &ai::ai(b"%AI12_CompressedData not zlib", PLACEHOLDER), json!({})).unwrap_err().to_string();
    assert!(e.contains("without PDF compatibility") && e.contains("zlib"), "{e}");
    // Without editing data, the placeholder still isn't opened as the art.
    let e = open(&mut s, "plain.ai", &ai::ai(b"", PLACEHOLDER), json!({})).unwrap_err().to_string();
    assert!(e.contains("placeholder"), "{e}");
}

/// A 200 × 100 pt `.ai` with 10 pt of bleed whose page states its art, trim and bleed boxes and draws one form
/// of type in two columns of four, each placed by `turn` (the first four numbers of its matrix). `resources` and
/// `form` are more entries of the page's resources and the form.
fn repeated_form_ai(data: &[u8], turn: &str, resources: &str, form: &str) -> Vec<u8> {
    let draws: String = (0..8).map(|i| format!("q {turn} {} {} cm 0 TL/Fm0 Do Q\n", 50 + 100 * (i / 4), 14 + 24 * (i % 4))).collect();
    drawn_form_ai(data, &draws, resources, form)
}

/// [`repeated_form_ai`] with `draws` as the operators that draw the form, `/Fm0`.
fn drawn_form_ai(data: &[u8], draws: &str, resources: &str, form: &str) -> Vec<u8> {
    let first = first_extra(1);
    let page = PdfPage {
        media: [-10.0, -10.0, 210.0, 110.0],
        bleed: Some([-10.0, -10.0, 210.0, 110.0]),
        trim: Some([0.0, 0.0, 200.0, 100.0]),
        art: Some([10.0, 10.0, 190.0, 90.0]),
        resources: format!("/XObject << /Fm0 {} 0 R >> {resources}", first + 1),
        entries: format!("/PieceInfo << /Illustrator << /Private << /AIPrivateData1 {first} 0 R /NumBlock 1 >> >> >>"),
        content: format!("q 0 0 200 100 re W n\n{draws}Q"),
        ..Default::default()
    };
    // The data can be binary: it takes the place of as many `#` once the file is written.
    let room = "#".repeat(data.len());
    let private = format!("<< /Length {} >>\nstream\n{room}\nendstream", data.len());
    let text = "BT /F1 6 Tf 1 0 0 -1 -12 2 Tm (Notice) Tj ET";
    let form = format!(
        "<< /Type /XObject /Subtype /Form /BBox [-30 8 30 -8] {form} /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 \
         /BaseFont /Helvetica >> >> >> /Length {} >>\nstream\n{text}\nendstream",
        text.len()
    );
    let mut file = pdf_with(&[page], &[&private, &form], None);
    let at = file.windows(room.len()).position(|w| w == room.as_bytes()).unwrap();
    file[at..at + data.len()].copy_from_slice(data);
    file
}

/// The first four numbers of the matrix that places a notice's form ([`repeated_form_ai`]).
const NOTICE_TURN: &str = "1 0 0 -1";

/// The notice of a `.ai` saved without its PDF part can have the boxes of the art it stands in for: one form of
/// type repeated over the page is the notice all the same, and is never opened as the art.
#[test]
fn a_notice_repeated_over_a_page_with_art_boxes_is_not_the_art() {
    let mut s = Session::new();
    let file = repeated_form_ai(&compressed(&ai::sample_data()), NOTICE_TURN, "", "");
    for options in [json!({}), json!({"pages": "1"})] {
        let r = open(&mut s, "art.ai", &file, options).unwrap();
        check_sample(&s);
        assert_eq!(s.doc().unwrap().doc.setup.bleed, [10.0; 4], "{r}");
    }
    let e = open(&mut s, "art.ai", &file, json!({"editingData": false})).unwrap_err().to_string();
    assert!(e.contains("placeholder"), "{e}");
    // Editing data that can't be read is an error that says why.
    let damaged = b"%AI12_CompressedData not zlib";
    let e = open(&mut s, "damaged.ai", &repeated_form_ai(damaged, NOTICE_TURN, "", ""), json!({})).unwrap_err().to_string();
    assert!(e.contains("without PDF compatibility") && e.contains("zlib"), "{e}");
}

/// Checks that the open document holds the eight labels of a page of [`drawn_form_ai`], as type (or its outlines,
/// without the font) at any depth, and that the leftmost starts near `x`, wherever its font's ink does.
fn check_labels(s: &Session, x: f64, what: &str) {
    let (mut count, mut left) = (0, f64::INFINITY);
    s.doc().unwrap().doc.layers[0].walk(&mut |n| {
        if matches!(n.kind, NodeKind::Text(_)) || n.name.as_deref() == Some("<Text Outlines>") {
            count += 1;
            left = left.min(n.geometric_bounds().unwrap().x0);
        }
    });
    assert_eq!(count, 8, "{what}");
    assert!((left - x).abs() < 3.0, "{what}: {left}");
}

/// The matrices of a form's draws add up without `q` and `Q` between them: numbers that would place a notice's
/// form one by one place every second label upright, and the page is art. So is one that turns its whole page
/// over, then places each label, and one with several labels in one place.
#[test]
fn a_form_of_type_drawn_by_matrices_that_add_up_opens_as_the_page() {
    let steps = [(30, 50), (20, 10), (20, 20), (20, 30), (20, 10), (20, 20), (20, 30), (20, 10)];
    let added: String = steps.iter().map(|(x, y)| format!("{NOTICE_TURN} {x} {y} cm 0 TL/Fm0 Do\n")).collect();
    let placed: String = (0..8).map(|i| format!("q 1 0 0 1 {} {} cm 0 TL/Fm0 Do Q\n", 50 + 100 * (i / 4), 14 + 24 * (i % 4))).collect();
    // Four labels in one place and one in each of four others: two columns and four rows, not all of them filled.
    let places = [(50, 14), (50, 14), (50, 14), (50, 14), (50, 38), (50, 62), (50, 86), (150, 14)];
    let piled: String = places.iter().map(|(x, y)| format!("q {NOTICE_TURN} {x} {y} cm 0 TL/Fm0 Do Q\n")).collect();
    for (draws, x) in [(added, 18.0), (format!("{NOTICE_TURN} 0 100 cm\n{placed}"), 38.0), (piled, 38.0)] {
        let mut s = Session::new();
        let r = open(&mut s, "text.ai", &drawn_form_ai(b"%AI12_CompressedData not zlib", &draws, "", ""), json!({})).unwrap();
        check_labels(&s, x, &format!("{draws}: {r}"));
    }
}

/// A page with art boxes whose form of type stands as it is drawn (a sheet of eight labels), is a transparency
/// group, or comes with other resources is art: it opens when the editing data can't be read.
#[test]
fn a_form_of_type_that_is_no_notice_opens_as_the_page() {
    let layers = "/Properties << /MC0 << /Type /OCG /Name (Art) >> >>";
    for (turn, resources, form) in [
        ("1 0 0 1", "", ""),
        (NOTICE_TURN, "", "/Matrix [1 0 0 -1 0 0]"),
        (NOTICE_TURN, layers, ""),
        (NOTICE_TURN, "", "/Group << /S /Transparency >>"),
    ] {
        let file = repeated_form_ai(b"%AI12_CompressedData not zlib", turn, resources, form);
        let mut s = Session::new();
        let r = open(&mut s, "text.ai", &file, json!({})).unwrap();
        check_labels(&s, 38.0, &format!("{turn} {resources} {form}: {r}"));
    }
}

#[test]
fn an_ai_file_saved_without_its_pdf_part_opens_with_pages_naming_every_page() {
    let file = ai::ai(&compressed(&ai::sample_data()), PLACEHOLDER);
    for pages in [json!("1"), json!(1), json!("1-")] {
        let mut s = Session::new();
        open(&mut s, "art.ai", &file, json!({"pages": pages})).unwrap();
        check_sample(&s);
    }
    // Without editing data, the placeholder still isn't opened as the art.
    let e = open(&mut Session::new(), "plain.ai", &ai::ai(b"", PLACEHOLDER), json!({"pages": "1"})).unwrap_err().to_string();
    assert!(e.contains("placeholder"), "{e}");
}

/// [`PLACEHOLDER`]'s `.ai` files as `dataBase64`: the sample's editing data, damaged editing data
/// and none.
fn placeholder_files() -> [String; 3] {
    [compressed(&ai::sample_data()), b"%AI12_CompressedData not zlib".to_vec(), vec![]]
        .map(|private| vectorcraft_format::base64_encode(&ai::ai(&private, PLACEHOLDER)))
}

#[test]
fn an_ai_file_saved_without_its_pdf_part_pastes_from_its_editing_data() {
    let [sample, damaged, plain] = placeholder_files();
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    // clipboard.importPdf (the PDF flavor's command) takes every object of both layers, as
    // document.open reads them.
    let r = s.execute("clipboard.importPdf", &json!({"dataBase64": sample})).unwrap();
    assert_eq!(r["count"], json!(7), "{r}");
    s.execute("edit.paste", &json!({})).unwrap();
    let art = s.doc().unwrap().doc.layers[0].children().unwrap().clone();
    assert_eq!(names(&art), ["Pair", "Ring", "Window", "Shaded", "", "Sub", ""]);
    assert_eq!(art.iter().map(|n| n.visible).collect::<Vec<_>>(), [true, true, true, false, false, false, false], "the hidden layer's objects");
    let e = s.execute("clipboard.importPdf", &json!({"dataBase64": damaged})).unwrap_err().to_string();
    assert!(e.contains("without PDF compatibility") && e.contains("zlib"), "{e}");
    let e = s.execute("clipboard.importPdf", &json!({"dataBase64": plain})).unwrap_err().to_string();
    assert!(e.contains("placeholder"), "{e}");
}

/// `file.place` reads a `.ai` saved without its PDF part in the `legacyNameEncoding` it is given.
#[test]
fn an_ai_file_saved_without_its_pdf_part_places_in_the_encoding_picked() {
    let mut data = ai::sample_data();
    let at = data.windows(4).position(|w| w == b"Pair").unwrap();
    // 빨강 in code page 949.
    data.splice(at..at + 4, br"\273\241\260\255".iter().copied());
    let file = vectorcraft_format::base64_encode(&ai::ai(&compressed(&data), PLACEHOLDER));
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let r = s.execute("file.place", &json!({"name": "art.ai", "dataBase64": file, "link": false, "legacyNameEncoding": "windows-949"})).unwrap();
    let placed = s.doc().unwrap().doc.layers[0].children().unwrap()[0].clone();
    assert_eq!(names(&placed.children().unwrap()[..3]), ["빨강", "Ring", "Window"], "{r}");
    assert_eq!(placed.clipping_path_index(), Some(3), "{r}");
}

#[test]
fn an_ai_file_saved_without_its_pdf_part_places_from_its_editing_data() {
    let [sample, damaged, plain] = placeholder_files();
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    // The place takes the art of the layers that show on the artboard and clips it to the artboard.
    let r = s.execute("file.place", &json!({"name": "art.ai", "dataBase64": sample, "link": false})).unwrap();
    assert_eq!((r["width"].as_f64(), r["height"].as_f64()), (Some(200.0), Some(100.0)), "{r}");
    let placed = s.doc().unwrap().doc.layers[0].children().unwrap()[0].clone();
    let kids = placed.children().unwrap();
    assert_eq!(names(&kids[..3]), ["Pair", "Ring", "Window"], "under the clipping path");
    assert_eq!(placed.clipping_path_index(), Some(3));
    // With `crop: "bounding"` the size is the bounds of the art that shows. They run from the red
    // square's left edge to the window's right one; the pair's hidden square, stroked 2 pt wide,
    // is left out.
    let r = s.execute("file.place.info", &json!({"name": "art.ai", "dataBase64": sample, "crop": "bounding"})).unwrap();
    assert_eq!((r["width"].as_f64(), r["height"].as_f64()), (Some(170.0), Some(40.0)), "{r}");
    // The place takes the art of both layers that show.
    let square = |x: f64| format!("0 g\n{}f\n", ai::rect(x, 10.0, x + 40.0, 50.0));
    let two = ai::editing_data(200.0, 100.0, &[ai::layer("Back", &square(10.0)), ai::layer("Front", &square(110.0))].concat());
    let two = vectorcraft_format::base64_encode(&ai::ai(&compressed(two.as_bytes()), PLACEHOLDER));
    let r = s.execute("file.place.info", &json!({"name": "two.ai", "dataBase64": two, "crop": "bounding"})).unwrap();
    assert_eq!((r["width"].as_f64(), r["height"].as_f64()), (Some(140.0), Some(40.0)), "{r}");
    // The file has two 100-point artboards and one placeholder page. The second artboard lies 50
    // below the first. A square of 40 lies on the first and an oblong of 60 × 40 on the second.
    let boards = "%_/Document :\n%_/Dictionary :\n%_/Array :\n\
        %_/Dictionary :\n%_0 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
        %_/Dictionary :\n%_0 -50 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 -150 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
        %_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n";
    let art = format!("0 g\n{}f\n{}f\n", ai::rect(10.0, 10.0, 50.0, 50.0), ai::rect(10.0, -140.0, 70.0, -100.0));
    let paged = ai::editing_data(100.0, 100.0, &(boards.to_string() + &ai::layer("Art", &art)));
    let paged = vectorcraft_format::base64_encode(&ai::ai(&compressed(paged.as_bytes()), PLACEHOLDER));
    let mut size = |page: u64| {
        let r = s.execute("file.place.info", &json!({"name": "boards.ai", "dataBase64": paged, "page": page, "crop": "bounding"}));
        r.map(|r| (r["width"].as_f64(), r["height"].as_f64())).map_err(|e| e.to_string())
    };
    assert_eq!(size(1), Ok((Some(40.0), Some(40.0))));
    assert_eq!(size(2), Ok((Some(60.0), Some(40.0))));
    let third = size(3);
    assert!(third.as_ref().is_err_and(|e| e.contains("has 2 pages")), "{third:?}");
    let e = s.execute("file.place", &json!({"name": "damaged.ai", "dataBase64": damaged})).unwrap_err().to_string();
    assert!(e.contains("without PDF compatibility") && e.contains("zlib"), "{e}");
    let e = s.execute("file.place", &json!({"name": "plain.ai", "dataBase64": plain})).unwrap_err().to_string();
    assert!(e.contains("placeholder"), "{e}");
}

/// `document.open` with `linkPages` refuses a `.ai` saved without PDF compatibility, whose page is
/// only a placeholder, and opens a PDF-compatible one.
#[test]
fn link_pages_refuses_an_ai_file_saved_without_its_pdf_part() {
    let d = std::env::temp_dir().join(format!("vc-ailinkpages-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let file = |name: &str, page: &str| {
        let path = d.join(name);
        std::fs::write(&path, ai::ai(&compressed(&ai::sample_data()), page)).unwrap();
        path.to_string_lossy().to_string()
    };
    let (plain, compatible) = (file("plain.ai", PLACEHOLDER), file("compatible.ai", "0 g 10 10 40 40 re f"));
    let mut s = Session::new();
    let e = s.execute("document.open", &json!({"path": plain, "linkPages": true})).unwrap_err().to_string();
    assert!(e.contains("isn't a PDF or a PDF-compatible .ai file"), "{e}");
    assert!(s.documents().is_empty(), "nothing opened");
    s.execute("document.open", &json!({"path": compatible, "linkPages": true})).unwrap();
    assert!(s.doc().unwrap().doc.has_placed());
    let _ = std::fs::remove_dir_all(&d);
}

/// Linked pages default to the trim box with the bleed and honor an explicit Crop Box.
#[test]
fn link_pages_open_an_ai_file_on_its_trim_box_with_its_bleed() {
    let d = std::env::temp_dir().join(format!("vc-ailinkpagestrim-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("trimmed.ai");
    let boxes = "/TrimBox [10 10 190 90] /BleedBox [4 2 196 98]";
    std::fs::write(&path, ai::ai_with(&compressed(&ai::sample_data()), "0 g 10 10 40 40 re f", boxes)).unwrap();
    let path = path.to_string_lossy().to_string();
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": path, "linkPages": true})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let board = doc.artboards[0].rect;
    assert_eq!((board.width(), board.height()), (180.0, 80.0), "the trim box");
    assert_eq!(doc.setup.bleed, [8.0, 8.0, 6.0, 6.0], "top, bottom, left, right");
    // The page shows its bleed box, so the art in the bleed is kept.
    let placed = doc.layers[0].children().unwrap()[0].clone();
    let NodeKind::PlacedDocument(p) = &placed.kind else { panic!("{:?}", placed.kind) };
    assert_eq!((p.width, p.height, p.page_box), (192.0, 96.0, vectorcraft_doc::PageBox::Bleed));
    assert_eq!(p.xf.translation(), craft_geom::Vec2::new(-6.0, -8.0), "the trim box on the artboard");

    s.execute("document.open", &json!({"path": path, "linkPages": true, "cropTo": "crop"})).unwrap();
    let cropped = &s.doc().unwrap().doc;
    assert!(cropped.artboards[0].rect.width() > board.width());
    let placed = &cropped.layers[0].children().unwrap()[0];
    let NodeKind::PlacedDocument(p) = &placed.kind else { panic!("{:?}", placed.kind) };
    assert_eq!(p.page_box, vectorcraft_doc::PageBox::Crop);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn link_pages_on_their_trim_boxes_keep_the_bleed_between_the_artboards() {
    // Two 100 pt trim boxes: the first with 60 pt of bleed on each side, the second with 80 pt on
    // its left, more than the largest document bleed (72 pt).
    let entries = format!("/PieceInfo << /Illustrator << /Private << /AIPrivateData1 {} 0 R /NumBlock 1 >> >> >>", first_extra(2));
    let first = PdfPage {
        bleed: Some([0.0, 0.0, 220.0, 220.0]),
        trim: Some([60.0, 60.0, 160.0, 160.0]),
        entries,
        ..PdfPage::new(220.0, 220.0, "0 g 0 0 220 220 re f")
    };
    let second = PdfPage {
        bleed: Some([0.0, 0.0, 240.0, 220.0]),
        trim: Some([80.0, 60.0, 180.0, 160.0]),
        ..PdfPage::new(240.0, 220.0, "0 g 0 0 240 220 re f")
    };
    let d = std::env::temp_dir().join(format!("vc-ailinkpagesgap-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("pages.ai");
    std::fs::write(&path, pdf_with(&[first, second], &["<< /Length 4 >>\nstream\ndata\nendstream"], None)).unwrap();
    let path = path.to_string_lossy().to_string();
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": path, "linkPages": true})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.setup.bleed, [60.0, 60.0, 72.0, 60.0], "top, bottom, left, right");
    // The first page's bleed ends at 160; the second's starts 36 pt later, 80 pt left of its trim box.
    let boards: Vec<(f64, f64)> = doc.artboards.iter().map(|a| (a.rect.x0, a.rect.x1)).collect();
    assert_eq!(boards, [(0.0, 100.0), (276.0, 376.0)]);
    let shown: Vec<f64> = doc
        .layers
        .iter()
        .map(|l| match &l.children().unwrap()[0].kind {
            NodeKind::PlacedDocument(p) => p.xf.translation().x,
            k => panic!("{k:?}"),
        })
        .collect();
    assert_eq!(shown, [-60.0, 196.0], "each page's bleed box round its artboard");
    let _ = std::fs::remove_dir_all(&d);
}

/// A page of text alone, as text-only art has in its PDF part: no path is painted.
const TEXT_ART: &str = "BT /F1 36 Tf 10 40 Td (Text only) Tj ET";

/// The kinds of what the first layer holds: type (or its outlines, without the font) and others.
fn text_and_others(s: &Session) -> (usize, usize) {
    let art = s.doc().unwrap().doc.layers[0].children().unwrap();
    let text = art.iter().filter(|n| matches!(n.kind, NodeKind::Text(_)) || n.name.as_deref() == Some("<Text Outlines>")).count();
    (text, art.len() - text)
}

#[test]
fn an_ai_file_whose_pdf_part_is_only_text_opens_from_it_when_its_editing_data_cant_be_read() {
    // #1387. The page states where its art is (an art, trim or bleed box), which the notice
    // page of a file saved without its PDF part has no art to do.
    let unreadable = b"%AI24_ZStandard_Data\0\0\0\0\0\0\0\0";
    for boxed in ["/ArtBox [0 0 200 100]", "/TrimBox [0 0 200 100]", "/BleedBox [0 0 200 100]"] {
        let mut s = Session::new();
        let before = vectorcraft_eps::ai_decodes();
        let r = open(&mut s, "text.ai", &ai::ai_with(unreadable, TEXT_ART, boxed), json!({})).unwrap();
        assert_eq!(vectorcraft_eps::ai_decodes() - before, 1, "the text-only fallback reuses the layer read");
        // Then a note on the font, where the machine lacks it.
        assert_eq!(r["warnings"][0], json!(vectorcraft_pdf::OFF_ARTBOARD_NOTE), "{boxed}: {r}");
        assert_eq!(text_and_others(&s), (1, 0), "{boxed}");
        // The PDF part alone, as asked.
        open(&mut s, "text.ai", &ai::ai_with(unreadable, TEXT_ART, boxed), json!({"editingData": false})).unwrap();
        assert_eq!(text_and_others(&s), (1, 0), "{boxed}");
    }
    // The same page without a box is the notice: the file still says why it can't open.
    let mut s = Session::new();
    let e = open(&mut s, "text.ai", &ai::ai(unreadable, TEXT_ART), json!({})).unwrap_err().to_string();
    assert!(e.contains("without PDF compatibility") && e.contains("can't be read"), "{e}");
    let e = open(&mut s, "text.ai", &ai::ai(unreadable, TEXT_ART), json!({"editingData": false})).unwrap_err().to_string();
    assert!(e.contains("placeholder"), "{e}");
    // Placed, it is read as its page too.
    let r = s.execute("file.new", &json!({})).and_then(|_| {
        let data = vectorcraft_format::base64_encode(&ai::ai_with(unreadable, TEXT_ART, "/ArtBox [0 0 200 100]"));
        s.execute("file.place", &json!({"name": "text.ai", "dataBase64": data, "link": false}))
    });
    assert!(r.is_ok(), "{r:?}");
}

#[test]
fn an_ai_file_whose_pdf_part_is_only_text_still_opens_from_editing_data_that_reads() {
    let mut s = Session::new();
    open(&mut s, "art.ai", &ai::ai_with(&compressed(&ai::sample_data()), TEXT_ART, "/ArtBox [0 0 200 100]"), json!({})).unwrap();
    check_sample(&s);
}

#[test]
fn an_ai_file_whose_pdf_part_is_cropped_to_its_art_opens_from_its_layers() {
    // A 400 × 200 pt artboard with two red bars across (100, 50)–(300, 150). The PDF part's page
    // is that art's box, 200 × 100 pt (the editing data's bounding box), not the artboard.
    let red = "0 1 1 0 1 0 0 Xa\n";
    let art = ai::layer("Art", &format!("{red}{}f\n{red}{}f\n", ai::rect(100.0, 50.0, 180.0, 150.0), ai::rect(220.0, 50.0, 300.0, 150.0)));
    let data = ai::editing_data_in([100.0, 50.0, 300.0, 150.0], [0.0, 0.0, 400.0, 200.0], &art);
    let page = "1 0 0 rg 0 0 80 100 re f 120 0 80 100 re f";
    let mut s = Session::new();
    let file = ai::ai(&compressed(data.as_bytes()), page);
    let r = open(&mut s, "cropped.ai", &file, json!({})).unwrap();
    assert!(!r["warnings"].to_string().contains("weren't read"), "{r}");
    let doc = &s.doc().unwrap().doc;
    assert_eq!(names(&doc.layers), ["Art"]);
    assert_eq!(doc.artboards.len(), 1);
    assert_eq!(doc.artboards[0].rect, craft_geom::Rect::new(0.0, 0.0, 400.0, 200.0), "the file's artboard, not its page");
    let bars = doc.layers[0].children().unwrap();
    assert_eq!(bars.len(), 2);
    let b = bars[0].geometric_bounds().unwrap();
    assert!((b.x0 - 100.0).abs() < 0.01 && (b.y0 - 50.0).abs() < 0.01, "where the artboard has it: {b:?}");

    open(&mut s, "cropped.ai", &file, json!({"cropTo": "crop"})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.artboards.len(), 1);
    assert_eq!(doc.artboards[0].rect, craft_geom::Rect::new(0.0, 0.0, 200.0, 100.0), "the explicit Crop Box uses the PDF page");
}

#[test]
fn an_explicit_crop_box_keeps_native_layers_when_the_artboard_matches() {
    let mut s = Session::new();
    let file = ai::ai(&compressed(&ai::sample_data()), ai::page_pdf());
    open(&mut s, "art.ai", &file, json!({"cropTo": "crop", "editingData": "always"})).unwrap();
    check_sample(&s);
}

#[test]
fn an_explicit_crop_box_keeps_editable_artboards_with_a_different_page_layout() {
    let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
    doc.artboards[0].name = "Top".into();
    doc.artboards.push(vectorcraft_doc::Artboard {
        id: 7,
        name: "Bottom".into(),
        rect: craft_geom::Rect::new(0.0, 150.0, 100.0, 250.0),
        ..doc.artboards[0].clone()
    });
    let mut s = Session::new();
    s.add_document(doc, None);
    for y in [20, 170] {
        s.execute("shape.rectangle", &json!({"x": 20, "y": y, "width": 60, "height": 60})).unwrap();
    }
    let saved = s.execute("document.save", &json!({"format": "ai"})).unwrap();
    let file = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    let opts = LoadOptions { explicit_crop_box: true, trust_editing_data: true, ..Default::default() };
    let loaded = load_with("stacked.ai", &file, &opts).unwrap();
    assert!(loaded.editing_data, "the matching pages keep their native editing data");
    let boards = &loaded.doc.artboards;
    assert_eq!(boards.iter().map(|board| board.name.as_str()).collect::<Vec<_>>(), ["Top", "Bottom"]);
    assert!(boards[1].rect.y0 >= boards[0].rect.y1 && boards[1].rect.x0 == boards[0].rect.x0);
}

#[test]
fn an_ai_file_whose_pdf_part_draws_nothing_opens_from_its_editing_data() {
    // A PDF-compatible `.ai` whose PDF part is a page with nothing on it (no notice text either),
    // with or without the boxes that say where its art is: its editing data is the art.
    for boxed in ["", "/ArtBox [0 0 200 100] /TrimBox [0 0 200 100]"] {
        let mut s = Session::new();
        let r = open(&mut s, "blank.ai", &ai::ai_with(&compressed(&ai::sample_data()), "", boxed), json!({})).unwrap();
        assert_eq!(r["warnings"], json!([]), "{boxed:?}: {r}");
        check_sample(&s);
        // The PDF part alone, as asked: its empty page.
        open(&mut s, "blank.ai", &ai::ai_with(&compressed(&ai::sample_data()), "", boxed), json!({"editingData": false})).unwrap();
        let layers = &s.doc().unwrap().doc.layers;
        assert_eq!(layers.len(), 1, "{boxed:?}");
        assert!(layers.iter().all(|l| l.children().is_none_or(|c| c.is_empty())), "{boxed:?}");
    }
    // Editing data that can't be read leaves the empty page, as before.
    let mut s = Session::new();
    open(&mut s, "blank.ai", &ai::ai(b"%AI24_ZStandard_Data\0\0\0\0\0\0\0\0", ""), json!({})).unwrap();
    assert_ne!(names(&s.doc().unwrap().doc.layers), ["Art", "Hidden"]);
}

/// Editing data with an operator the reader doesn't know in one group opens with the rest of its art,
/// and a note that names the operator, where the PDF part is a notice or an empty page. A web link on
/// that page is no art, also one that an import leaves out. A PDF part of text is the art instead.
#[test]
fn editing_data_with_art_that_cant_be_read_opens_without_it_where_no_page_has_it() {
    let mut data = ai::sample_data();
    let group = b"0 Ae\nu\n";
    let at = data.windows(group.len()).position(|w| w == group).unwrap() + group.len();
    data.splice(at..at, *b"ZZ\n");
    let linked = format!("/Annots [{}{}]", link("20 20 60 60", "page"), link_left_out("100 20 140 60"));
    for (page, entries) in [(PLACEHOLDER, ""), ("", ""), ("", linked.as_str())] {
        let mut s = Session::new();
        let r = open(&mut s, "art.ai", &ai::ai_with(&compressed(&data), page, entries), json!({})).unwrap();
        check_sample(&s);
        let told = r["warnings"].as_array().unwrap().iter().filter(|w| w.as_str().unwrap().contains("(`ZZ`)")).count();
        assert_eq!(told, 1, "{page:?}, {} bytes of links: {r}", entries.len());
    }
    let mut s = Session::new();
    open(&mut s, "text.ai", &ai::ai_with(&compressed(&data), TEXT_ART, "/ArtBox [0 0 200 100]"), json!({})).unwrap();
    assert_eq!(text_and_others(&s), (1, 0));
}

/// A page that draws nothing only because what it holds couldn't be read (an image that can't be
/// decoded) isn't an empty page: its notes stay, and the editing data isn't taken in its place
/// unchecked.
#[test]
fn a_page_whose_content_was_skipped_is_not_taken_for_an_empty_one() {
    let broken = "q 100 0 0 50 0 0 cm BI /W 2 /H 2 /CS /RGB /BPC 8 /F /DCT ID notajpeg EI Q";
    let mut s = Session::new();
    let r = open(&mut s, "broken.ai", &ai::ai(&compressed(&ai::sample_data()), broken), json!({})).unwrap();
    let warnings = r["warnings"].to_string();
    assert_ne!(r["warnings"], json!([]), "the skipped image is told: {r}");
    assert!(!warnings.contains("saved without PDF compatibility"), "{r}");
}

/// Type a `.ai` reads from its editing data in a font that isn't available is drawn in the font
/// its PDF part carries, as the PDF part's type is: read from the editing data without the PDF part
/// (by default), checked against the PDF part (`cropTo: media`, the layers used all the same), and
/// for a PDF part of type alone; with the PDF part's fonts off, each path uses the fallback.
#[test]
fn ai_type_from_the_editing_data_is_drawn_in_the_font_the_pdf_part_carries() {
    let file = carried_font_ai(&format!("0.5 g 10 10 20 20 re f {CARRIED_FONT_TEXT}"), None);
    let type_alone = carried_font_ai(CARRIED_FONT_TEXT, Some([0.0, 0.0, 100.0, 100.0]));
    let db = vectorcraft_text::FontDb::global();
    let carried = |doc: &Document| {
        let (mut texts, mut glyphs, mut from_file) = (0, 0, 0);
        doc.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                texts += 1;
                for g in vectorcraft_text::layout(db, t).glyphs {
                    glyphs += 1;
                    from_file += usize::from(db.is_file_font(g.font_id));
                }
            }
        });
        (texts, glyphs, from_file)
    };
    let mut s = Session::new();
    for (file, mut params) in
        [(&file, json!({})), (&file, json!({"cropTo": "media", "editingData": "always"})), (&type_alone, json!({"cropTo": "media"}))]
    {
        let r = open(&mut s, "carried.ai", file, params.clone()).unwrap();
        assert_eq!(names(&s.doc().unwrap().doc.layers), ["Art"], "{params}: the editing data's layers: {r}");
        assert_eq!(carried(&s.doc().unwrap().doc), (1, 2, 2), "{params}: both glyphs from the file's font: {r}");
        params["embeddedFonts"] = json!(false);
        let r = open(&mut s, "carried.ai", file, params.clone()).unwrap();
        assert_eq!(names(&s.doc().unwrap().doc.layers), ["Art"], "{params}: the editing data's layers: {r}");
        assert_eq!(carried(&s.doc().unwrap().doc), (1, 2, 0), "{params}: both glyphs from the fallback: {r}");
    }
    // Read the PDF part first and use the editing copy alone for its text-only page.
    for embedded_fonts in [true, false] {
        let opts = LoadOptions { crop: vectorcraft_pdf::CropTo::Media, embedded_fonts, ..Default::default() };
        let loaded = load_with("carried.ai", &type_alone, &opts).unwrap();
        assert!(loaded.editing_data);
        assert_eq!(names(&loaded.doc.layers), ["Art"]);
        assert_eq!(carried(&loaded.doc), (1, 2, if embedded_fonts { 2 } else { 0 }));
    }
}

/// An editing-data area frame keeps its original height when the PDF font fits its text.
#[test]
fn ai_area_type_fits_its_original_frame_in_the_embedded_font() {
    // Place the source line at the top of the 40 by 8 pt frame so it cannot set a positive fixed baseline.
    let corners = [(8191.5, 8191.5), (8191.5, 8199.5), (8231.5, 8199.5), (8231.5, 8191.5), (8191.5, 8191.5)];
    let segments = corners
        .windows(2)
        .map(|w| {
            let [(x0, y0), (x1, y1)] = w else { panic!("a window of two corners") };
            format!("{x0} {y0} {x0} {y0} {x1} {y1} {x1} {y1}")
        })
        .collect::<Vec<_>>()
        .join(" ");
    let frame = format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {segments} ] >> /2 << /0 1 >> >> >>");
    let private = typed_document_in_frame("Zyxwvu-Serif", &frame);
    // The same with a missing linked file off the artboard, whose layers wait on the PDF part.
    let place = "%AI5_BeginPlace\n%%FileType: 1\n[0.1 0 0 -0.1 -514.15 904.15] 8141.5 8241.5 8741.5 8541.5 4 4 0\n(/no/such/folder/photo.png)`\n\
         %AI26_BeginPlacedObjectPreview\n2 1 8 32 17 \x7f\x10\x10\x60\x7f\x10\x10\x60\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n";
    let layers = "%AI5_NumLayers: 1\n";
    let linked = private.replace(layers, &format!("{layers}{}", ai::layer("Photo", place)));
    let file = |private: &str| built_carried_font_ai(CARRIED_FONT_TEXT, Some([0.0, 0.0, 100.0, 100.0]), private, &['H', 'i']);
    let height_in = |file: &[u8], options: LoadOptions| {
        let opened = load_with("short.ai", file, &options).unwrap();
        assert!(opened.editing_data);
        let mut height = None;
        opened.doc.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                let vectorcraft_doc::TextKind::Area { frame } = &t.kind else { panic!("expected area type") };
                let db = vectorcraft_text::FontDb::global();
                let layout = vectorcraft_text::layout(db, t);
                assert_eq!(layout.glyphs.len(), 2);
                assert!(layout.glyphs.iter().all(|g| db.is_file_font(g.font_id) == options.embedded_fonts));
                height = Some(frame.bounds().unwrap().height());
            }
        });
        height.unwrap()
    };
    assert!((height_in(&file(&linked), LoadOptions::default()) - 8.0).abs() < 1e-6, "so it does beside a missing linked file");
    let file = file(&private);
    let height = |options| height_in(&file, options);
    assert!(height(LoadOptions { embedded_fonts: false, ..Default::default() }) > 8.0, "the substitute needs a taller frame");
    assert!((height(LoadOptions::default()) - 8.0).abs() < 1e-6, "the embedded font fits the original frame");
    let media = LoadOptions { crop: vectorcraft_pdf::CropTo::Media, ..Default::default() };
    assert!((height(media) - 8.0).abs() < 1e-6, "the embedded font fits when the editing copy opens after PDF import");
}

/// Editing data with `count` area type objects "Hi", each in a frame that it fits in its own font, where
/// it is 11.2 pt wide ([`narrow_font`]), and not in the substitute, where it is wider.
fn narrow_frames_document(count: u32) -> String {
    let frame = |i: u32| {
        let (x, y) = (8191.5 - f64::from(i % 4) * 16.0, 8191.5 - f64::from(i / 4) * 22.0);
        let corners = [(x, y), (x, y + 20.0), (x + 12.5, y + 20.0), (x + 12.5, y), (x, y)];
        let segments: Vec<String> = corners.windows(2).map(|w| format!("{0} {1} {0} {1} {2} {3} {2} {3}", w[0].0, w[0].1, w[1].0, w[1].1)).collect();
        ((x, y), format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", segments.join(" ")))
    };
    typed_document_in_frames("Zyxwvu-Serif", &(0..count).map(frame).collect::<Vec<_>>())
}

/// The ids of the type in the open document whose text goes past its frame.
fn overset(s: &Session) -> Vec<u64> {
    let mut over = vec![];
    s.doc().unwrap().doc.walk(|n| match &n.kind {
        NodeKind::Text(t) if vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).overflow => over.push(n.id.0),
        _ => {}
    });
    over
}

/// The warnings of the reply `r` that text is hidden.
fn hidden_notes(r: &Value) -> Vec<&str> {
    r["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|w| w.contains("is hidden")).collect()
}

/// Opening type that no longer fits its frame, in a substitute font, says which text object hides text
/// (#6332).
#[test]
fn an_ai_file_whose_type_no_longer_fits_its_frame_opens_with_a_warning() {
    let file = built_carried_font_ai(CARRIED_FONT_TEXT, Some([0.0, 0.0, 100.0, 100.0]), &narrow_frames_document(1), &['H', 'i']);
    for (embedded, hidden) in [(true, false), (false, true)] {
        let mut s = Session::new();
        let r = open(&mut s, "narrow.ai", &file, json!({"embeddedFonts": embedded})).unwrap();
        let over = overset(&s);
        assert_eq!(over.len(), usize::from(hidden), "embedded fonts {embedded}: {r}");
        let notes = hidden_notes(&r);
        assert_eq!(notes.len(), over.len(), "{r}");
        // The id is the one the open document has.
        assert!(notes.iter().zip(&over).all(|(note, id)| note.ends_with(&format!("(id {id})"))), "{over:?}: {r}");
        assert!(s.doc().unwrap().doc.text_shown.is_empty(), "what the file showed isn't kept");
    }
}

#[test]
fn the_warning_on_hidden_text_names_twenty_text_objects_and_counts_the_rest() {
    for (count, more) in [(2, None), (20, None), (23, Some(3))] {
        // With a page that draws nothing, the editing data alone is the art.
        let file = ai::ai(&compressed(narrow_frames_document(count).as_bytes()), "");
        let mut s = Session::new();
        let r = open(&mut s, "many.ai", &file, json!({})).unwrap();
        let (over, notes) = (overset(&s), hidden_notes(&r));
        assert_eq!((over.len(), notes.len()), (count as usize, 1), "{r}");
        let ids = over.iter().take(20).map(u64::to_string).collect::<Vec<_>>().join(", ");
        let list = more.map_or(format!("(ids {ids})"), |more| format!("(ids {ids} and {more} more)"));
        assert!(notes[0].starts_with(&format!("{count} text objects ")) && notes[0].ends_with(&list), "{notes:?}");
    }
}

/// An EPS file whose type no longer fits its frame, placed or pasted: the objects get new ids, and those
/// in a linked file aren't in the document, so the warning names none (#6332).
#[test]
fn placing_or_pasting_type_that_no_longer_fits_warns_without_ids() {
    let page = "0 setgray /Helvetica findfont 14 scalefont setfont 50 50 moveto (Hi) show\n";
    let eps = String::from_utf8(ai::eps(narrow_frames_document(1).as_bytes(), page)).unwrap().replace("0 0 200 100", "0 0 100 100");
    let dir = vectorcraft_testkit::TempDir::new("place-hidden-text");
    let path = dir.join("narrow.eps");
    std::fs::write(&path, &eps).unwrap();
    const NOTE: &str = "1 text object no longer fits its frame: text that the file shows at the end of the frame is hidden";
    // Opened, the warning has the id.
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"path": path})).unwrap();
    assert_eq!(hidden_notes(&r), [format!("{NOTE} (id {})", overset(&s)[0])], "{r}");

    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    for link in [false, true] {
        let r = s.execute("file.place", &json!({"path": path, "link": link})).unwrap();
        assert_eq!(hidden_notes(&r), [NOTE], "link {link}: {r}");
        assert_eq!(overset(&s).len(), 1, "only the copy is type of the document");
    }
    let r = s.execute("clipboard.importEps", &json!({"dataBase64": vectorcraft_format::base64_encode(eps.as_bytes())})).unwrap();
    assert_eq!(hidden_notes(&r), [NOTE], "{r}");
}

/// Type that fits its frame in its own font, which the folder `Fonts` beside the file has: the file
/// opens without a warning that its text is hidden, which it would be in the substitute (#6332).
#[test]
fn type_that_fits_in_a_font_beside_the_ai_file_opens_without_a_warning() {
    if !crate::tests::in_own_process("cmd::fileio::tests_aiimport::type_that_fits_in_a_font_beside_the_ai_file_opens_without_a_warning") {
        return;
    }
    let dir = vectorcraft_testkit::TempDir::new("ai-hidden-text-beside-font");
    std::fs::create_dir(dir.join("Fonts")).unwrap();
    std::fs::write(dir.join("Fonts").join("Narrow.ttf"), narrow_font(&['H', 'i'])).unwrap();
    let path = dir.join("narrow.ai");
    std::fs::write(&path, ai::ai(&compressed(narrow_frames_document(1).as_bytes()), PLACEHOLDER)).unwrap();
    crate::tests::stop_font_search_clock();
    for load in [false, true] {
        let mut s = Session::new();
        s.execute("prefs.set", &json!({"key": "loadDocumentFonts", "value": load})).unwrap();
        let r = s.execute("document.open", &json!({"path": path})).unwrap();
        let fonts = s.execute("text.documentFonts", &json!({})).unwrap();
        assert_eq!(fonts["fonts"].as_array().map_or(0, Vec::len), usize::from(load), "{fonts}");
        assert_eq!((overset(&s).len(), hidden_notes(&r).len()), (usize::from(!load), usize::from(!load)), "fonts beside the file {load}: {r}");
    }
}

/// Type asked for as outlines on a page that draws nothing: the editing data's type, outlined (the
/// page has none to give).
#[test]
fn an_empty_page_with_type_as_outlines_outlines_the_editing_datas_type() {
    let file = ai::ai(&typed_data(), "");
    let mut s = Session::new();
    let r = open(&mut s, "typed.ai", &file, json!({})).unwrap();
    assert_eq!(texts_and_paths(&s).0, 1, "by default the editing data's type is type: {r}");
    let r = open(&mut s, "typed.ai", &file, json!({"textAs": "outlines"})).unwrap();
    let (texts, paths) = texts_and_paths(&s);
    assert_eq!(texts, 0, "no type left: {r}");
    assert!(paths > 0, "the outlines are there: {r}");
    assert_eq!(names(&s.doc().unwrap().doc.layers), ["Art"], "the editing data's layers");
}

/// A story of a `.ai` file's text document with no character or paragraph runs is set in
/// `[Normal Character Style]` and `[Normal Paragraph Style]`; the base attributes give only what
/// those styles leave out.
#[test]
fn an_ai_story_without_runs_takes_the_normal_styles() {
    let story = "<< /0 << /0 (Hi\r) >> \
                 /1 << /0 [ << /0 0 >> ] /2 [ << /99 /PC /6 [ << /99 /F /0 << /0 [ 8191.5 8191.5 ] >> /6 [ << /99 /R /6 [ << /99 /R /6 [ << /99 /L /6 [ \
                 << /99 /S /0 << /0 [ 0.0 0.0 ] >> /15 << /0 3 >> >> ] >> ] >> ] >> ] >> ] >> ] >> >>";
    let char_sheets = "/5 << /0 [ << /0 << /0 ([Normal Character Style]) /6 << /0 0 /1 9.0 \
                       /53 << /99 /SimplePaint /0 << /0 1 /1 [ 1.0 0.0 0.0 1.0 ] >> >> >> >> >> ] >>";
    let para_sheets = "/6 << /0 [ << /0 << /0 ([Normal Paragraph Style]) /5 << /1 6.0 /9 false >> >> >> ] >>";
    let document = format!(
        "/0 << /1 << /0 [ << /0 << /0 << /0 (Helvetica) >> >> >> ] >> {char_sheets} {para_sheets} \
         /8 << /0 [ << /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 0 0 ] >> >> >> ] >> >>\n\
         /1 << /1 [ {story} ] /2 << /1 12.0 /53 << /99 /SimplePaint /0 << /0 0 /1 [ 1.0 1.0 ] >> >> >> /3 << /1 2.0 /9 true >> >>\n"
    );
    let lines: Vec<String> = ascii85(document.as_bytes()).as_bytes().chunks(60).map(|c| format!("%{}", String::from_utf8_lossy(c))).collect();
    let text = "/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n2 /TextAntialiasing ,\n;\n";
    let data = format!(
        "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%HiResBoundingBox: 0 0 100 100\n%AI3_Cropmarks: 0 0 100 100\n%AI3_TemplateBox: 50 50 50 50\n\
         %AI5_NumLayers: 1\n{}%AI11_BeginTextDocument\n/AI11TextDocument : /ASCII85Decode ,\n{}\n%AI11_EndTextDocument\n%%Trailer\n",
        ai::layer("Art", text),
        lines.join("\n")
    );
    let mut s = Session::new();
    let r = open(&mut s, "plain.ai", &ai::ai(&compressed(data.as_bytes()), ""), json!({})).unwrap();
    let mut texts = vec![];
    s.doc().unwrap().doc.walk(|c| {
        if let NodeKind::Text(t) = &c.kind {
            texts.push((**t).clone());
        }
    });
    let [t] = texts.as_slice() else { panic!("one text object: {r}") };
    assert_eq!(t.plain_text(), "Hi");
    let style = &t.runs[0].style;
    assert_eq!(style.size, 9.0, "{r}");
    assert_eq!(style.fill, vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0)));
    assert_eq!((t.para.first_line_indent, t.para.hyphenate), (6.0, false));
}

/// Type asked for as outlines in a `.ai` saved without PDF compatibility (its page only a
/// placeholder): the editing data's type, outlined, as for an empty page.
#[test]
fn a_file_saved_without_its_pdf_part_with_type_as_outlines_outlines_its_type() {
    let file = ai::ai(&typed_data(), PLACEHOLDER);
    let mut s = Session::new();
    let r = open(&mut s, "typed.ai", &file, json!({})).unwrap();
    assert_eq!(texts_and_paths(&s).0, 1, "by default the editing data's type is type: {r}");
    let r = open(&mut s, "typed.ai", &file, json!({"textAs": "outlines"})).unwrap();
    let (texts, paths) = texts_and_paths(&s);
    assert_eq!(texts, 0, "no type left: {r}");
    assert!(paths > 0, "the outlines are there: {r}");
    assert_eq!(names(&s.doc().unwrap().doc.layers), ["Art"], "the editing data's layers");
}

#[test]
fn editing_data_false_opens_only_what_the_page_prints() {
    let mut s = Session::new();
    for (name, file) in [("art.eps", ai::eps(&ai::sample_data(), ai::page_ps())), ("art.ai", ai::ai(&compressed(&ai::sample_data()), ai::page_pdf()))]
    {
        let r = open(&mut s, name, &file, json!({"editingData": false})).unwrap();
        let layers = &s.doc().unwrap().doc.layers;
        assert_eq!(layers.len(), 1, "{name}: {r}");
        assert_ne!(names(layers), ["Art"], "{name}: the page's layer");
    }
    let e = open(&mut s, "art.eps", &ai::eps(&ai::sample_data(), ai::page_ps()), json!({"editingData": "no"})).unwrap_err().to_string();
    assert!(e.contains("editingData must be true, false or \"always\""), "{e}");
    // `always`: the editing data, as by default (whether it draws as the page does is the reader's).
    open(&mut s, "art.ai", &ai::ai(&compressed(&ai::sample_data()), ai::page_pdf()), json!({"editingData": "always"})).unwrap();
    assert_eq!(names(&s.doc().unwrap().doc.layers), ["Art", "Hidden"]);
    // A file that is only its editing data can't open without it.
    let e = open(&mut s, "art.ai", &ai::ai(&compressed(&ai::sample_data()), PLACEHOLDER), json!({"editingData": false})).unwrap_err().to_string();
    assert!(e.contains("placeholder"), "{e}");
}

/// A CMYK image opens with the same ink amounts from a `.ai` file's editing data as from its PDF
/// part.
#[test]
fn a_cmyk_image_keeps_its_inks_from_the_editing_data_as_from_the_pdf_part() {
    // 3 × 1: cyan, 100% black, then a mix, as hex samples in both parts.
    let inks = [255u8, 0, 0, 0, 0, 0, 0, 255, 12, 34, 56, 78];
    let hex: String = inks.iter().map(|b| format!("{b:02x}")).collect();
    let raster = format!(
        "%AI5_File:\n%AI5_BeginRaster\n() 1 XG\n/DeviceCMYK XN\n[ 10 0 0 10 10 60 ] 3 1 0 Xh\n\
         [ 10 0 0 10 10 60 ] 0 0 3 1 3 1 8 4 0 0 0 0 4 4 0 0\n%%BeginData: {}\rXI\n{hex}\n%%EndData\r\nXH\r\n%AI5_EndRaster\r\nN\r\n",
        hex.len() + 2
    );
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &raster));
    let page = format!("q 30 0 0 10 10 50 cm BI /W 3 /H 1 /CS /CMYK /BPC 8 /F /AHx ID {hex}> EI Q");
    let file = ai::ai(&compressed(data.as_bytes()), &page);
    let opened = |s: &Session| {
        let doc = &s.doc().unwrap().doc;
        let mut found = vec![];
        doc.visit_images(|_, im| found.push(doc.images[&im.key].cmyk().map(|i| i.data)));
        found
    };
    let mut s = Session::new();
    let r = open(&mut s, "cmyk.ai", &file, json!({})).unwrap();
    assert_eq!(names(&s.doc().unwrap().doc.layers), ["Art"], "{r}");
    assert_eq!(opened(&s), [Some(inks.to_vec())], "from the editing data");
    let r = open(&mut s, "cmyk.ai", &file, json!({"editingData": false})).unwrap();
    assert_ne!(names(&s.doc().unwrap().doc.layers), ["Art"], "{r}");
    assert_eq!(opened(&s), [Some(inks.to_vec())], "from the PDF part");
}

#[test]
fn fit_to_artwork_bounds_leaves_out_the_hidden_art_and_guides_the_editing_data_has() {
    // A shown square; a hidden one and a long guide far from it, which the page doesn't draw.
    let art =
        format!("0 g\n{}f\n1 Xw\n{}f\n0 Xw\n-500 20 m\n700 20 L\n(N) *\n", ai::rect(10.0, 10.0, 50.0, 50.0), ai::rect(150.0, 60.0, 190.0, 95.0));
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &art));
    let mut s = Session::new();
    let r = open(&mut s, "fit.eps", &ai::eps(data.as_bytes(), "0 setgray 10 10 40 40 rectfill\n"), json!({})).unwrap();
    let layer = &s.doc().unwrap().doc.layers[0];
    let kids = layer.children().unwrap();
    assert_eq!(kids.len(), 3, "{r}");
    assert!(!kids[1].visible && matches!(kids[2].kind, NodeKind::Path { guide: true, .. }));
    s.execute("artboard.fitToArt", &json!({})).unwrap();
    // The square, 50 to 90 down the 100-point page.
    assert_eq!(s.doc().unwrap().doc.artboards[0].rect, craft_geom::Rect::new(10.0, 50.0, 50.0, 90.0));
}

#[test]
fn type_asked_for_as_outlines_opens_a_file_whose_type_shows_from_its_pdf_part() {
    let text = "/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\n";
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &format!("0 g\n{}f\n{text}", ai::rect(10.0, 10.0, 50.0, 50.0))));
    let file = ai::ai(&compressed(data.as_bytes()), "0 g 10 10 40 40 re f BT /F1 12 Tf 100 50 Td (Hi) Tj ET");
    let mut s = Session::new();
    // As type, the page's type goes into the text object of the layers.
    let r = open(&mut s, "type.ai", &file, json!({})).unwrap();
    assert_eq!(names(&s.doc().unwrap().doc.layers), ["Art"], "{r}");
    // As outlines, only the PDF part has them.
    let r = open(&mut s, "type.ai", &file, json!({"textAs": "outlines"})).unwrap();
    assert!(r["warnings"].to_string().contains("outlines"), "{r}");
    assert_ne!(names(&s.doc().unwrap().doc.layers), ["Art"], "{r}");
}

/// A `.ai` with a gradient from the spot ink Harbor to the spot ink Berry, its midpoint at 30 %,
/// which its page draws as a shading in a DeviceN space of the two inks, both inks at half their
/// tint there. Harbor is cyan, and Berry magenta or, when `alike`, cyan too. `more` is the art after
/// the gradient in the layers and on the page; `data` changes the editing data.
fn two_ink_gradient_ai(alike: bool, more: (&str, &str), data: impl FnOnce(String) -> String) -> Vec<u8> {
    let (berry, tint) = if alike { ("1 0 0 0", "{ add 0 0 0 }") } else { ("0 1 0 0", "{ 0 0 }") };
    let gradient = format!(
        "%AI5_BeginGradient: (Dusk)\n(Dusk) 0 2 Bd\n[\n%_1 0 0 0 (Harbor) 0 0 5 1 6 30 0 Bs\n%_{berry} (Berry) 0 0 5 1 6 50 100 Bs\nBD\n%AI5_EndGradient\n"
    );
    let fill = format!("{}Bb\n1 (Dusk) 10 50 0 80 1 0 0 1 0 0 1 Bg\nf\n0 BB\n", ai::rect(10.0, 10.0, 90.0, 90.0));
    let data = data(ai::editing_data(200.0, 100.0, &format!("{gradient}{}", ai::layer("Art", &format!("{fill}{}", more.0)))));
    let n = first_extra(1);
    let half = |a: &str, b: &str| format!("<< /FunctionType 2 /Domain [0 1] /C0 [{a}] /C1 [{b}] /N 1 >>");
    let ramp = format!(
        "<< /FunctionType 3 /Domain [0 1] /Bounds [0.3] /Encode [0 1 0 1] /Functions [{} {}] >>",
        half("1 0", "0.5 0.5"),
        half("0.5 0.5", "0 1")
    );
    let page = PdfPage {
        resources: format!(
            "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> /Shading << /Sh0 << /ShadingType 2 /Coords [10 0 90 0] \
             /Extend [true true] /ColorSpace [/DeviceN [/Harbor /Berry] /DeviceCMYK {} 0 R] /Function {ramp} >> >>",
            n + 1
        ),
        entries: format!("/PieceInfo << /Illustrator << /Private << /AIPrivateData1 {n} 0 R /NumBlock 1 >> >> >>"),
        ..PdfPage::new(200.0, 100.0, &format!("q 10 10 80 80 re W n /Sh0 sh Q {}", more.1))
    };
    let function = format!("<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Length {} >>\nstream\n{tint}\nendstream", tint.len());
    pdf_with(&[page], &[&format!("<< /Length {} >>\nstream\n{data}\nendstream", data.len()), &function], None)
}

/// The notes in `r` on colors that mix several inks.
fn inks_notes(r: &Value) -> Vec<&str> {
    r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| vectorcraft_pdf::is_inks_note(w)).collect()
}

/// The swatches the stops of the first gradient fill in the first layer link to.
fn stop_swatches(s: &Session) -> Vec<Option<String>> {
    let art = s.doc().unwrap().doc.layers[0].children().unwrap().to_vec();
    let gradient = art.iter().find_map(|n| match n.appearance.fill().map(|f| &f.paint) {
        Some(vectorcraft_color::Paint::Gradient(g)) => Some(g),
        _ => None,
    });
    gradient.map(|g| g.gradient.stops.iter().map(|s| s.swatch.clone()).collect()).unwrap_or_default()
}

/// A `.ai` opened from its layers keeps the inks of its gradients, so the notes that its page's
/// mixed inks were imported as RGB, or with the inks of the stops only, aren't given (#13748).
/// Opened from its page, it has them.
#[test]
fn an_ai_opened_from_its_layers_has_no_note_on_its_pages_mixed_inks() {
    for (alike, note) in [(false, vectorcraft_pdf::MIXED_INKS_NOTE), (true, vectorcraft_pdf::STOP_INKS_NOTE)] {
        let file = two_ink_gradient_ai(alike, ("", ""), |data| data);
        let mut s = Session::new();
        let r = open(&mut s, "inks.ai", &file, json!({"editingData": false})).unwrap();
        assert!(inks_notes(&r).contains(&note), "from the page: {r}");
        let r = open(&mut s, "inks.ai", &file, json!({})).unwrap();
        assert_eq!(names(&s.doc().unwrap().doc.layers), ["Art"], "{r}");
        assert_eq!(stop_swatches(&s), [Some("Harbor".to_string()), Some("Berry".to_string())], "{r}");
        assert!(inks_notes(&r).is_empty(), "from the layers: {r}");
    }
}

/// Where art or type of the page comes in with the layers, or the layers can't be read, the note on
/// the page's mixed inks can hold for what opened, and stays.
#[test]
fn an_ai_that_takes_art_from_its_page_keeps_the_note_on_mixed_inks() {
    let square = format!("0 0 1 0 k\n{}f\n", ai::rect(160.0, 40.0, 176.0, 56.0));
    let unread = format!("u\n{square}ZZ\nU\n");
    let differs = square.replace("0 0 1 0 k", "0 0 0 1 k");
    let text = "/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\n";
    let cyan = "1 0 0 0 k 160 40 16 16 re f";
    for (what, more, note) in [
        ("an object the layers can't give", (unread.as_str(), cyan), "`ZZ` (1)"),
        ("an object that draws differently", (differs.as_str(), cyan), "objects that drew differently"),
        ("the page's type", (text, "0 g BT /F1 12 Tf 120 50 Td (Hi) Tj ET"), ""),
    ] {
        let mut s = Session::new();
        let r = open(&mut s, "inks.ai", &two_ink_gradient_ai(false, more, |data| data), json!({})).unwrap();
        assert_eq!(names(&s.doc().unwrap().doc.layers), ["Art"], "{what}: {r}");
        assert_eq!(stop_swatches(&s), [Some("Harbor".to_string()), Some("Berry".to_string())], "{what}: {r}");
        assert!(r["warnings"].to_string().contains(note), "{what}: {r}");
        assert_eq!(inks_notes(&r), [vectorcraft_pdf::MIXED_INKS_NOTE], "{what}: {r}");
        if note.is_empty() {
            assert_eq!(texts(&s), ["Hi"], "{what}: {r}");
        }
    }
    let mut s = Session::new();
    let damaged = two_ink_gradient_ai(false, ("", ""), |data| data.replace("LB\n%AI5_EndLayer--\n", ""));
    let r = open(&mut s, "inks.ai", &damaged, json!({})).unwrap();
    assert_ne!(names(&s.doc().unwrap().doc.layers), ["Art"], "{r}");
    assert_eq!(inks_notes(&r), [vectorcraft_pdf::MIXED_INKS_NOTE], "{r}");
}

/// Page content drawing one glyph and then `rest` in 10 pt on the baseline at `y`, from x = 14, in
/// rendering mode `mode` (0 fills the type, 1 strokes it). The glyph is code 0x41 of the font `F2`,
/// standing for the "fi" of the story, and `F2` isn't installed and its `ToUnicode` map gives that
/// glyph U+FFFD, so that the PDF part keeps it as outlines; `rest` is in Helvetica (`F1`).
fn half_outlined_line(y: f64, rest: &str, mode: u8) -> String {
    format!("{mode} Tr BT /F2 10 Tf 14 {y} Td (A) Tj ET BT /F1 10 Tf 19 {y} Td ({rest}) Tj ET ")
}

/// A `.ai` whose page draws a gray square and `type_content` (see [`half_outlined_line`]), and whose
/// layer `Art` has the square and text objects: the first of story 0, which `story` gives in the
/// text document (a line starting at (14, 65)), then `more` of a story the text document doesn't
/// have. Without `story` the file has no text document.
fn half_outlined_ai(story: Option<&str>, more: usize, type_content: &str) -> Vec<u8> {
    half_outlined_ai_on(story, more, type_content, "", |page| page)
}

/// [`half_outlined_ai`] with the editing data's comments `head` before its art, whose page is
/// `page_of` the 200 × 100 pt page it draws on (other boxes, more entries).
fn half_outlined_ai_on(story: Option<&str>, more: usize, type_content: &str, head: &str, page_of: impl FnOnce(PdfPage) -> PdfPage) -> Vec<u8> {
    half_outlined_ai_with(story, more, type_content, head, page_of, &[])
}

/// [`half_outlined_ai_on`] with `extra` objects after its two (numbered from `first_extra(1) + 2`).
fn half_outlined_ai_with(
    story: Option<&str>,
    more: usize,
    type_content: &str,
    head: &str,
    page_of: impl FnOnce(PdfPage) -> PdfPage,
    extra: &[&str],
) -> Vec<u8> {
    let text = |story: u32| format!("/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n{story} /StoryIndex ,\n;\n");
    let texts: String = std::iter::once(text(0)).chain((0..more).map(|_| text(99))).collect();
    let mut body =
        format!("{head}%AI3_TemplateBox: 100 50 100 50\n{}", ai::layer("Art", &format!("0.5 g\n{}f\n{texts}", ai::rect(120.0, 20.0, 160.0, 60.0))));
    if let Some(story) = story {
        // The story's one line starts at the canvas center (8191.5, the template box's center) moved
        // to (14, 65): its y runs down the page.
        let n = story.chars().count();
        let document = format!(
            "/0 << /1 << /0 [ << /0 << /0 << /0 (Helvetica) >> >> >> ] >> /8 << /0 [ << /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 0 0 ] >> >> >> ] >> >>\n\
             /1 << /1 [ << /0 << /0 ({story}\r) /5 << /0 [ << /0 << /0 << /0 () /5 << /0 0 >> /6 0 >> >> /1 {} >> ] >> \
             /6 << /0 [ << /0 << /0 << /0 () /5 0 /6 << /0 0 /1 10.0 /53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 0.0 0.0 1.0 ] >> >> >> >> >> /1 {} >> ] >> >> \
             /1 << /0 [ << /0 0 >> ] /2 [ << /99 /PC /6 [ << /99 /F /0 << /0 [ 8105.5 8176.5 ] >> /6 [ << /99 /R /6 [ << /99 /R /6 [ << /99 /L /6 [ \
             << /99 /S /0 << /0 [ 0.0 0.0 ] >> /15 << /0 {} >> >> ] >> ] >> ] >> ] >> ] >> ] >> >> ] /2 << /1 12.0 >> >>\n",
            n + 1,
            n + 1,
            n + 1
        );
        let lines: Vec<String> = ascii85(document.as_bytes()).as_bytes().chunks(60).map(|c| format!("%{}", String::from_utf8_lossy(c))).collect();
        body.push_str(&format!("%AI11_BeginTextDocument\n/AI11TextDocument : /ASCII85Decode ,\n{}\n%AI11_EndTextDocument\n", lines.join("\n")));
    }
    let data = ai::editing_data(200.0, 100.0, &body);
    let content = format!("0.5 g 120 20 40 40 re f 0.2 g 0.2 G {type_content}");
    let page = PdfPage {
        resources: format!(
            "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >> \
             /F2 << /Type /Font /Subtype /Type1 /BaseFont /VectorCraftTestUnnamed /ToUnicode {} 0 R >> >>",
            first_extra(1) + 1
        ),
        entries: format!("/PieceInfo << /Illustrator << /Private << /AIPrivateData1 {} 0 R /NumBlock 1 >> >> >>", first_extra(1)),
        ..PdfPage::new(200.0, 100.0, &content)
    };
    let cmap = "begincmap\n1 begincodespacerange\n<00> <FF>\nendcodespacerange\n1 beginbfchar\n<41> <FFFD>\nendbfchar\nendcmap\n";
    let (data, cmap) =
        (format!("<< /Length {} >>\nstream\n{data}\nendstream", data.len()), format!("<< /Length {} >>\nstream\n{cmap}endstream", cmap.len()));
    let objects: Vec<&str> = [data.as_str(), cmap.as_str()].into_iter().chain(extra.iter().copied()).collect();
    pdf_with(&[page_of(page)], &objects, None)
}

fn outlines_notes(r: &Value) -> Vec<String> {
    let notes = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str);
    notes.filter(|w| vectorcraft_pdf::is_outlines_note(w)).map(String::from).collect()
}

/// The notes the PDF part of [`half_outlined_ai`] reads with: its glyph of U+FFFD, kept as outlines.
fn pdf_part_outlines_notes() -> [String; 2] {
    [format!("text in Vector Craft Test Unnamed {}", vectorcraft_pdf::UNNAMED_CHARACTERS_NOTE), vectorcraft_pdf::OUTLINED_TEXT_NOTE.into()]
}

/// The note on text objects that hold the page's type without some of its characters, for `n` of
/// them.
fn without_outlines_note(n: usize) -> Value {
    json!(format!("{n} text objects hold their type as the page draws it, without the characters the page has only as outlines"))
}

/// A `.ai` saved without its PDF part whose layer `Art` holds a story in two area type frames
/// (art x 10 to 90 and 110 to 190, y 10 to 90), then a band across the first frame (y 30 to 70),
/// made a wrap object with no offset when `wrap` is set.
fn wrapped_thread_ai(wrap: bool) -> Vec<u8> {
    ai::ai(&wrapped_thread_data(wrap.then_some(0.0)), PLACEHOLDER)
}

/// The editing data of [`wrapped_thread_ai`], compressed, with the band a wrap object of `offset`
/// when one is given.
fn wrapped_thread_data(offset: Option<f64>) -> Vec<u8> {
    // The template box is centred at (100, 50), the canvas centre 8191.5: y runs down the canvas.
    let canvas = |x: f64, y: f64| (x + 8091.5, 8241.5 - y);
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64| {
        let corners = [canvas(x0, y1), canvas(x0, y0), canvas(x1, y0), canvas(x1, y1), canvas(x0, y1)];
        let segments: Vec<String> =
            corners.windows(2).map(|w| format!("{} {} {} {} {} {} {} {}", w[0].0, w[0].1, w[0].0, w[0].1, w[1].0, w[1].1, w[1].0, w[1].1)).collect();
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", segments.join(" "))
    };
    let story = "Words keep flowing from the first frame into the second one, line after line, until the story ends here. ".repeat(3);
    let n = story.chars().count() + 1;
    let document = format!(
        "/0 << /1 << /0 [ << /0 << /0 << /0 (Helvetica) >> >> >> ] >> /8 << /0 [ {} {} ] >> >>\n\
         /1 << /1 [ << /0 << /0 ({story}\r) /5 << /0 [ << /0 << /0 << /0 () /5 << /0 0 >> /6 0 >> >> /1 {n} >> ] >> \
         /6 << /0 [ << /0 << /0 << /0 () /5 0 /6 << /1 10.0 >> >> >> /1 {n} >> ] >> >> /1 << /0 [ << /0 0 >> << /0 1 >> ] >> >> ] /2 << /1 12.0 >> >>\n",
        rect(10.0, 10.0, 90.0, 90.0),
        rect(110.0, 10.0, 190.0, 90.0)
    );
    let lines: Vec<String> = ascii85(document.as_bytes()).as_bytes().chunks(60).map(|c| format!("%{}", String::from_utf8_lossy(c))).collect();
    let frame = |f: u32| format!("/AI11Text :\n0 /FreeUndo ,\n{f} /FrameIndex ,\n0 /StoryIndex ,\n;\n");
    let dict = offset
        .map(|o| format!("%_/ArtDictionary :\n%_{o} /Real (AI11TextWrapOffset) ,\n%_0 /Bool (AI11TextWrapInvert) ,\n%_;\n%_\n"))
        .unwrap_or_default();
    let art = format!("{}{}0.5 g\n{}f\n{dict}", frame(0), frame(1), ai::rect(10.0, 30.0, 90.0, 70.0));
    let body = format!(
        "%AI3_TemplateBox: 100 50 100 50\n{}%AI11_BeginTextDocument\n/AI11TextDocument : /ASCII85Decode ,\n{}\n%AI11_EndTextDocument\n",
        ai::layer("Art", &art),
        lines.join("\n")
    );
    compressed(ai::editing_data(200.0, 100.0, &body).as_bytes())
}

/// The wrap offset of the first frame of `doc`'s threaded type, as its text resolves it.
fn first_frame_wrap_offset(doc: &vectorcraft_doc::Document) -> f64 {
    match &doc.node(doc.text_threads[0][0]).unwrap().kind {
        NodeKind::Text(t) => t.wrap[0].wrap.offset,
        _ => panic!("area type"),
    }
}

/// A `.ai` in units of 10 points whose threaded area type flows around a wrap object of a 2 unit
/// offset opens with the type flowing round it 20 pt off, its PDF part read or not, and when its
/// PDF part can't be read. The default graphic styles of a file without its own aren't scaled.
#[test]
fn wrapped_type_in_units_of_ten_points_flows_round_the_wrap_at_its_size_in_points() {
    let private = wrapped_thread_data(Some(2.0));
    let page = "0.5 g 10 30 80 40 re f";
    let refused = ai::ai_with_entries_and_content(&private, page, "/UserUnit 10", REFUSED_CONTENT);
    // On the trim boxes the PDF part is imported, and the refused stream stops it.
    let trim = LoadOptions { crop: vectorcraft_pdf::CropTo::Trim, ..Default::default() };
    let files = [(ai::ai_with(&private, page, "/UserUnit 10"), LoadOptions::default()), (refused, trim)];
    for (file, opts) in &files {
        let loaded = load_with("thread.ai", file, opts).unwrap();
        assert!(loaded.editing_data, "{:?}", loaded.warnings);
        assert!((first_frame_wrap_offset(&loaded.doc) - 20.0).abs() < 0.01, "{:?}", loaded.warnings);
    }
    let loaded = load_with("thread.ai", &files[1].0, &files[1].1).unwrap();
    assert!(loaded.warnings.iter().any(|w| w.starts_with("the PDF part couldn't be read")), "{:?}", loaded.warnings);
    // The file has no graphic styles of its own: the default ones aren't scaled either way.
    let read = load_with("thread.ai", &files[0].0, &files[0].1).unwrap();
    assert_eq!(loaded.doc.graphic_styles, read.doc.graphic_styles);
}

/// Threaded area type below a wrap object flows around it when the file opens: the text the wrap
/// object pushes out of the first frame goes on in the second.
#[test]
fn wrap_threaded_area_after_open() {
    let second = |wrap: bool| {
        let mut s = Session::new();
        let r = open(&mut s, "thread.ai", &wrapped_thread_ai(wrap), json!({})).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert_eq!(doc.text_threads.len(), 1, "{r}");
        let text = |id: NodeId| match &doc.node(id).unwrap().kind {
            NodeKind::Text(t) => t.clone(),
            _ => panic!("area type"),
        };
        let (first, second) = (text(doc.text_threads[0][0]), text(doc.text_threads[0][1]));
        assert_eq!(first.wrap.len(), usize::from(wrap), "{r}");
        second.plain_text().chars().count()
    };
    let (plain, wrapped) = (second(false), second(true));
    assert!(wrapped > plain, "the second frame holds more of the story: {plain} → {wrapped}");
}

/// The note that glyphs were kept as outlines is dropped when the type comes from the editing data's
/// text document, and stays with the PDF part alone.
#[test]
fn type_from_the_text_document_opens_without_the_pdf_parts_note_on_outlines() {
    let file = half_outlined_ai(Some("first draft"), 0, &half_outlined_line(65.0, "rst draft", 0));
    let mut s = Session::new();
    let r = open(&mut s, "draft.ai", &file, json!({})).unwrap();
    assert_eq!(names(&s.doc().unwrap().doc.layers), ["Art"], "{r}");
    assert_eq!(texts(&s), ["first draft"], "{r}");
    assert_eq!(outlines_notes(&r), Vec::<String>::new(), "{r}");
    assert!(!r["warnings"].as_array().unwrap().contains(&without_outlines_note(1)), "{r}");
    let r = open(&mut s, "draft.ai", &file, json!({"editingData": false})).unwrap();
    assert_eq!(outlines_notes(&r), pdf_part_outlines_notes(), "{r}");
    // A second text object that takes the page's type, away from the glyph: no note on it.
    let page = half_outlined_line(65.0, "rst draft", 0) + "BT /F1 10 Tf 14 30 Td (notes) Tj ET";
    let r = open(&mut s, "notes.ai", &half_outlined_ai(Some("first draft"), 1, &page), json!({})).unwrap();
    assert_eq!(texts(&s), ["first draft", "notes"], "{r}");
    assert_eq!(outlines_notes(&r), Vec::<String>::new(), "{r}");
    assert!(!r["warnings"].as_array().unwrap().contains(&without_outlines_note(1)), "{r}");
}

/// A `.ai` whose text document makes all of its type, with nothing unread, opens from its layers
/// without its PDF part being imported: a page that draws more than the layers isn't compared with
/// them. On its trim box it takes the pages' bleed, and pages in units of 10 points draw it ten
/// times as large, as when its PDF part is imported. With type the text document can't make,
/// editing data on a large canvas, its type asked for as outlines, another box or pages picked, the
/// PDF part is imported as before.
#[test]
fn type_all_from_the_text_document_opens_without_importing_the_pdf_part() {
    let line = half_outlined_line(65.0, "rst draft", 0);
    // The page draws a red square the layers don't have.
    let differs = half_outlined_ai(Some("first draft"), 0, &format!("{line} 1 0 0 rg 20 20 30 30 re f"));
    let mut s = Session::new();
    let before = vectorcraft_pdf::imports_of(&differs);
    let loaded = load_with("draft.ai", &differs, &LoadOptions::default()).unwrap();
    assert_eq!(vectorcraft_pdf::imports_of(&differs), before, "{:?}", loaded.warnings);
    assert!(loaded.editing_data, "{:?}", loaded.warnings);
    assert!(!loaded.warnings.iter().any(|w| w.contains("differently")), "{:?}", loaded.warnings);
    let r = open(&mut s, "draft.ai", &differs, json!({})).unwrap();
    assert_eq!(names(&s.doc().unwrap().doc.layers), ["Art"], "{r}");
    assert_eq!(texts(&s), ["first draft"], "{r}");
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 2, "the square and the type, without the page's red square: {r}");
    // A 10 pt bleed round the trim box, the art drawn in the trim box.
    let bled = half_outlined_ai_on(Some("first draft"), 0, &line, "", |p| PdfPage {
        media: [0.0, 0.0, 220.0, 120.0],
        bleed: Some([0.0, 0.0, 220.0, 120.0]),
        trim: Some([10.0, 10.0, 210.0, 110.0]),
        content: format!("1 0 0 1 10 10 cm {}", p.content),
        ..p
    });
    let before = vectorcraft_pdf::imports_of(&bled);
    let loaded = load_with("bled.ai", &bled, &LoadOptions::default()).unwrap();
    assert_eq!(vectorcraft_pdf::imports_of(&bled), before);
    assert_eq!(loaded.doc.setup.bleed, [10.0; 4]);
    // Pages of 10 pt units.
    let large = half_outlined_ai_on(Some("first draft"), 0, &line, "", |p| PdfPage { entries: format!("{} /UserUnit 10", p.entries), ..p });
    let before = vectorcraft_pdf::imports_of(&large);
    let loaded = load_with("large.ai", &large, &LoadOptions::default()).unwrap();
    assert_eq!(vectorcraft_pdf::imports_of(&large), before);
    let board = loaded.doc.artboards[0].rect;
    assert!((board.width() - 2000.0).abs() < 0.01 && (board.height() - 1000.0).abs() < 0.01, "{board:?}");
    // Opened on the trim boxes with the PDF part imported and compared, as before, both files have
    // the same artboards and bleed.
    for file in [&bled, &large] {
        let alone = load_with("draft.ai", file, &LoadOptions::default()).unwrap();
        let compared = load_with("draft.ai", file, &LoadOptions { crop: vectorcraft_pdf::CropTo::Trim, ..Default::default() }).unwrap();
        assert!(compared.editing_data, "{:?}", compared.warnings);
        let boards = |d: &vectorcraft_doc::Document| d.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
        assert_eq!(boards(&alone.doc), boards(&compared.doc));
        assert_eq!(alone.doc.setup.bleed, compared.doc.setup.bleed);
        assert_eq!(names(&alone.doc.layers), names(&compared.doc.layers));
        // The file has no graphic styles of its own: the default ones aren't scaled.
        assert_eq!(alone.doc.graphic_styles, compared.doc.graphic_styles);
    }
    // The PDF part is imported, once.
    let unmade = half_outlined_ai(Some("first draft"), 1, &line);
    // Editing data on a large canvas reads at its own scale when the file has no PDF part.
    let canvas = half_outlined_ai_on(Some("first draft"), 0, &line, "%AI24_LargeCanvasScale: 2\n", |p| p);
    let cases = [
        (&unmade, LoadOptions::default()),
        (&canvas, LoadOptions::default()),
        (&differs, LoadOptions { text_as: vectorcraft_pdf::TextAs::Outlines, ..Default::default() }),
        (&differs, LoadOptions { crop: vectorcraft_pdf::CropTo::Trim, ..Default::default() }),
        (&differs, LoadOptions { pages: Some("1".into()), ..Default::default() }),
    ];
    for (file, opts) in cases {
        let before = vectorcraft_pdf::imports_of(file);
        load_with("draft.ai", file, &opts).unwrap();
        assert_eq!(vectorcraft_pdf::imports_of(file) - before, 1, "{opts:?}");
    }
}

/// A text object that takes the page's type lacks the glyphs next to it that the page kept as
/// outlines: a note counts such objects, in place of the PDF part's notes. Stroked glyphs that
/// come in with the stroked type keep the PDF part's notes.
#[test]
fn type_from_the_page_opens_with_a_note_on_the_characters_it_has_only_as_outlines() {
    let mut s = Session::new();
    let r = open(&mut s, "draft.ai", &half_outlined_ai(None, 0, &half_outlined_line(65.0, "rst draft", 0)), json!({})).unwrap();
    assert_eq!(names(&s.doc().unwrap().doc.layers), ["Art"], "{r}");
    assert_eq!(texts(&s), ["rst draft"], "{r}");
    assert!(!vectorcraft_pdf::holds_outlines(&s.doc().unwrap().doc), "{r}");
    assert_eq!(outlines_notes(&r), Vec::<String>::new(), "{r}");
    assert!(r["warnings"].as_array().unwrap().contains(&without_outlines_note(1)), "{r}");
    // Stroked: the glyph comes in with the type.
    let r = open(&mut s, "draft.ai", &half_outlined_ai(None, 0, &half_outlined_line(65.0, "rst draft", 1)), json!({})).unwrap();
    assert_eq!(names(&s.doc().unwrap().doc.layers), ["Art"], "{r}");
    assert!(vectorcraft_pdf::holds_outlines(&s.doc().unwrap().doc), "{r}");
    assert_eq!(outlines_notes(&r), pdf_part_outlines_notes(), "{r}");
    assert!(!r["warnings"].to_string().contains("without the characters"), "{r}");
    // A stroked line whose glyph comes in, and a filled one whose glyph doesn't.
    let page = half_outlined_line(65.0, "rst draft", 1) + &half_outlined_line(30.0, "nd more", 0);
    let r = open(&mut s, "both.ai", &half_outlined_ai(None, 1, &page), json!({})).unwrap();
    assert_eq!(texts(&s), ["rst draft", "nd more"], "{r}");
    assert_eq!(outlines_notes(&r), pdf_part_outlines_notes(), "{r}");
    assert!(r["warnings"].as_array().unwrap().contains(&without_outlines_note(1)), "{r}");
}

/// A `.ai` saved in units of 10 points: its PDF part's page is 200 × 100 with `/UserUnit 10`, and
/// its editing data has the artboard and a red rectangle in the same units. It opens at 2000 × 1000
/// pt, from its editing data and from its PDF part alone, with the rectangle ten times as large,
/// and `document.pdfInfo` gives the page in points (#1482).
#[test]
fn an_ai_file_with_a_user_unit_opens_at_its_size_in_points() {
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &format!("0 1 1 0 1 0 0 Xa\n{}f\n", ai::rect(20.0, 20.0, 60.0, 50.0))));
    let file = ai::ai_with(&compressed(data.as_bytes()), "1 0 0 rg 20 20 40 30 re f", "/UserUnit 10");
    let near = |r: craft_geom::Rect, want: [f64; 4]| [r.x0, r.y0, r.x1, r.y1].iter().zip(want).all(|(a, b)| (a - b).abs() < 0.01);
    let mut s = Session::new();
    for (params, layers) in [(json!({}), ["Art"]), (json!({"editingData": false}), ["Page 1"])] {
        let r = open(&mut s, "large.ai", &file, params.clone()).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert_eq!(names(&doc.layers), layers, "{params}: {r}");
        assert!(near(doc.artboards[0].rect, [0.0, 0.0, 2000.0, 1000.0]), "{params}: {:?}", doc.artboards[0].rect);
        let art = doc.art_bounds().unwrap();
        assert!(near(art, [200.0, 500.0, 600.0, 800.0]), "{params}: {art:?}");
    }
    let v = s.execute("document.pdfInfo", &json!({"dataBase64": vectorcraft_format::base64_encode(&file)})).unwrap();
    let page = &v["pageInfo"][0];
    assert_eq!((page["width"].as_f64(), page["height"].as_f64()), (Some(2000.0), Some(1000.0)), "{v}");
    assert_eq!(page["boxes"]["media"], json!([0.0, 0.0, 2000.0, 1000.0]), "{v}");
}

/// A `.ai` of a 200 × 100 pt artboard with a 10 mm bleed: its PDF part's page is the artboard
/// (its trim box) grown by the bleed, and a red square reaches 20 pt into the bleed, on the page
/// as in the editing data. `key`: `AIPrivateData`, or `AIPDFPrivateData` for a PDF saved with its
/// editing data.
fn bled_ai(bleed: f64, key: &str) -> Vec<u8> {
    let art = format!("0 1 1 0 1 0 0 Xa\n{}f\n", ai::rect(-20.0, -20.0, 60.0, 50.0));
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &art));
    let (w, h) = (200.0 + 2.0 * bleed, 100.0 + 2.0 * bleed);
    let page = PdfPage {
        bleed: Some([0.0, 0.0, w, h]),
        trim: Some([bleed, bleed, 200.0 + bleed, 100.0 + bleed]),
        entries: format!("/PieceInfo << /Illustrator << /Private << /{key}1 {} 0 R /NumBlock 1 >> >> >>", first_extra(1)),
        ..PdfPage::new(w, h, &format!("1 0 0 rg {0} {0} 80 70 re f", bleed - 20.0))
    };
    pdf_with(&[page], &[&format!("<< /Length {} >>\nstream\n{data}\nendstream", data.len())], None)
}

#[test]
fn a_file_with_a_bleed_opens_on_its_artboard_with_the_bleed_round_it() {
    // A `.ai`, and a PDF saved with its editing data (#1345), which has it under other keys.
    for (name, key) in [("bled.ai", "AIPrivateData"), ("bled.pdf", "AIPDFPrivateData")] {
        bled_file_opens_on_its_artboard(name, key);
    }
}

fn bled_file_opens_on_its_artboard(name: &str, key: &str) {
    let bleed = 10.0 * 72.0 / 25.4;
    let file = bled_ai(bleed, key);
    let mut s = Session::new();
    // From the editing data, and from the PDF part alone.
    for params in [json!({}), json!({"editingData": false})] {
        let r = open(&mut s, name, &file, params.clone()).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert_eq!(doc.artboards.len(), 1, "{name} {params}: {r}");
        let ab = doc.artboards[0].rect;
        assert!((ab.width() - 200.0).abs() < 0.01 && (ab.height() - 100.0).abs() < 0.01, "{name} {params}: {ab:?} {r}");
        assert!(doc.setup.bleed.iter().all(|b| (b - bleed).abs() < 0.01), "{name} {params}: {:?}", doc.setup.bleed);
        // The square reaches into the bleed, whole.
        let art = doc.art_bounds().unwrap();
        let want = [ab.x0 - 20.0, ab.y0 + 50.0, ab.x0 + 60.0, ab.y0 + 120.0];
        assert!([art.x0, art.y0, art.x1, art.y1].iter().zip(want).all(|(a, b)| (a - b).abs() < 0.01), "{name} {params}: {art:?}");
        assert!(doc.setup.bleed_rect(ab).inflate(0.01, 0.01).contains_rect(art), "{name} {params}: {art:?}");
    }
    assert_eq!(names(&s.doc().unwrap().doc.layers), ["Page 1"], "{name}: editingData: false reads the PDF part");
    open(&mut s, name, &file, json!({})).unwrap();
    assert_eq!(names(&s.doc().unwrap().doc.layers), ["Art"], "{name}: the editing data's layers are read");
}

/// The rows that open in the Layers panel (layers, sublayers and groups), and which of them are
/// open.
fn open_rows(s: &Session) -> (Vec<String>, Vec<String>) {
    let st = s.doc().unwrap();
    let (mut rows, mut open) = (vec![], vec![]);
    st.doc.walk(|n| {
        if n.children().is_some() {
            rows.push(n.name.clone().unwrap_or_default());
            if st.layers_open.contains(n.id) {
                open.push(n.name.clone().unwrap_or_default());
            }
        }
    });
    (rows, open)
}

/// #1475: a `.ai` another app wrote keeps no open rows VectorCraft reads, so it opens with every
/// row closed, its top-level layers as its groups; a `.ai` VectorCraft wrote, and other formats,
/// open as before (with their top-level layers open unless the file says otherwise).
#[test]
fn an_illustrator_ai_file_opens_with_its_layers_closed() {
    let mut s = Session::new();
    for file in [ai::ai(&compressed(&ai::sample_data()), ai::page_pdf()), ai::eps(&ai::sample_data(), ai::page_ps())] {
        let r = open(&mut s, "art.ai", &file, json!({})).unwrap();
        assert_eq!((&r["format"], &r["restored"]), (&json!("ai"), &json!(false)), "{r}");
        let (rows, open) = open_rows(&s);
        assert!(rows.contains(&"Art".into()) && rows.contains(&"Pair".into()) && rows.contains(&"Sub".into()), "{rows:?}");
        assert_eq!(open, Vec::<String>::new(), "{r}");
    }
    // The same art as an EPS: its top-level layers open.
    open(&mut s, "art.eps", &ai::eps(&ai::sample_data(), ai::page_ps()), json!({})).unwrap();
    assert_eq!(open_rows(&s).1, ["Art", "Hidden"]);
    // Saved as .ai by VectorCraft, it opens with the rows it was saved with.
    let saved = s.execute("document.save", &json!({"format": "ai"})).unwrap();
    let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    let r = open(&mut s, "again.ai", &bytes, json!({})).unwrap();
    assert_eq!(r["restored"], json!(true), "{r}");
    assert_eq!(open_rows(&s).1, ["Art", "Hidden"]);
}

/// A `.ai` whose layer `Art` holds one line of type, `Hamburg`, that its text document sets in the
/// font of PostScript name `name` (a font record without a version), and whose PDF part sets it in
/// a subset of that font that gives each character the width `width` gives it, in thousandths of an
/// em. With `square`, the layer and the page have a gray square too. The editing copy's artboard is
/// 200 × 100 pt, and the page `page_width` × 100.
fn type_in_copy_ai(name: &str, square: bool, page_width: f64, width: impl Fn(char) -> f64) -> Vec<u8> {
    let story = "Hamburg";
    let n = story.chars().count() + 1;
    let document = format!(
        "/0 << /1 << /0 [ << /0 << /0 << /0 ({name}) >> >> >> ] >> /8 << /0 [ << /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 0 0 ] >> >> >> ] >> >>\n\
         /1 << /1 [ << /0 << /0 ({story}\r) /5 << /0 [ << /0 << /0 << /0 () /5 << /0 0 >> /6 0 >> >> /1 {n} >> ] >> \
         /6 << /0 [ << /0 << /0 << /0 () /5 0 /6 << /0 0 /1 10.0 >> >> >> /1 {n} >> ] >> >> \
         /1 << /0 [ << /0 0 >> ] /2 [ << /99 /PC /6 [ << /99 /F /0 << /0 [ 8105.5 8176.5 ] >> /6 [ << /99 /R /6 [ << /99 /R /6 [ << /99 /L /6 [ \
         << /99 /S /0 << /0 [ 0.0 0.0 ] >> /15 << /0 {n} >> >> ] >> ] >> ] >> ] >> ] >> ] >> >> ] /2 << /1 12.0 >> >>\n"
    );
    let lines: Vec<String> = ascii85(document.as_bytes()).as_bytes().chunks(60).map(|c| format!("%{}", String::from_utf8_lossy(c))).collect();
    let text = "/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\n";
    let (art, drawn) =
        if square { (format!("0.5 g\n{}f\n{text}", ai::rect(120.0, 20.0, 160.0, 60.0)), "0.5 g 120 20 40 40 re f ") } else { (text.to_string(), "") };
    let body = format!(
        "%AI3_TemplateBox: 100 50 100 50\n{}%AI11_BeginTextDocument\n/AI11TextDocument : /ASCII85Decode ,\n{}\n%AI11_EndTextDocument\n",
        ai::layer("Art", &art),
        lines.join("\n")
    );
    let data = ai::editing_data(200.0, 100.0, &body);
    let widths: Vec<String> = (32u8..=126).map(char::from).map(|c| if story.contains(c) { width(c).to_string() } else { "0".into() }).collect();
    let page = PdfPage {
        resources: format!(
            "/Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /ABCDEF+{name} /FirstChar 32 /Widths [{}] /Encoding /WinAnsiEncoding >> >>",
            widths.join(" ")
        ),
        entries: format!("/PieceInfo << /Illustrator << /Private << /AIPrivateData1 {} 0 R /NumBlock 1 >> >> >>", first_extra(1)),
        // A page that is only type, with its art box, isn't a placeholder.
        art: Some([0.0, 0.0, page_width, 100.0]),
        ..PdfPage::new(page_width, 100.0, &format!("{drawn}BT /F1 10 Tf 14 65 Td ({story}) Tj ET"))
    };
    pdf_with(&[page], &[&format!("<< /Length {} >>\nstream\n{data}\nendstream", data.len())], None)
}

/// Type from the text document of a `.ai` whose font record keeps no version, where two installed
/// copies of the font share its PostScript name, family and style and differ in their widths, is
/// set in the copy that sets its characters at the widths the file's PDF part gives them: whether
/// its layers open alone, with the PDF part imported, or from the editing copy alone because the PDF
/// part is only type (read after the layers alone, on a page of another size, were not used).
#[test]
fn type_from_the_text_document_takes_the_copy_its_pdf_part_sets_it_in() {
    let (db, width) = (vectorcraft_text::FontDb::global(), install_width_copies("Pagewtest Ink", "PagewtestInk-Regular"));
    let trim = LoadOptions { crop: vectorcraft_pdf::CropTo::Trim, ..Default::default() };
    // (a square beside the type, the page's width, the options, whether the PDF part is imported)
    let cases = [
        (true, 200.0, &LoadOptions::default(), false),
        (true, 200.0, &trim, true),
        (false, 200.0, &LoadOptions::default(), false),
        (false, 200.0, &trim, true),
        (false, 260.0, &LoadOptions::default(), true),
    ];
    for (square, page_width, opts, imported) in cases {
        let file = type_in_copy_ai("PagewtestInk-Regular", square, page_width, &width);
        let before = vectorcraft_pdf::imports_of(&file);
        let loaded = load_with("copies.ai", &file, opts).unwrap();
        let case = format!("square {square}, page {page_width}, {:?}: {:?}", opts.crop, loaded.warnings);
        assert!(loaded.editing_data, "{case}");
        assert_eq!(vectorcraft_pdf::imports_of(&file) > before, imported, "{case}");
        let art = loaded.doc.layers[0].children().unwrap();
        assert_eq!(art.len(), 1 + usize::from(square), "{case}");
        let Some(NodeKind::Text(t)) = art.iter().map(|n| &n.kind).find(|k| matches!(k, NodeKind::Text(_))) else { panic!("type: {case}") };
        assert_eq!(t.plain_text(), "Hamburg");
        assert_eq!(db.style_face(&t.runs[0].style).unwrap().version, "1.1", "{case}");
    }
}

/// The notes of `loaded` on fonts: those not available as named and those that set other widths.
fn font_notes(loaded: &Loaded) -> Vec<&str> {
    let widths = "type in these fonts can be longer or shorter than on the file's page";
    loaded.warnings.iter().map(String::as_str).filter(|w| vectorcraft_text::UnavailableFonts::is_note(w) || w.starts_with(widths)).collect()
}

/// The options a `.ai` made by [`type_in_copy_ai`] opens with and its page's width, for its layers
/// alone, with its PDF part imported, and from the editing copy alone after the PDF part's import.
fn editing_copy_paths() -> [(LoadOptions, f64); 3] {
    let trim = LoadOptions { crop: vectorcraft_pdf::CropTo::Trim, ..Default::default() };
    [(LoadOptions::default(), 200.0), (trim, 200.0), (LoadOptions::default(), 260.0)]
}

/// A `.ai` whose type names a style that its installed family lacks, or a family that isn't
/// installed, opens with one note that names it, whichever way its editing data is read (#12937).
#[test]
fn ai_type_in_a_style_its_family_lacks_is_named_in_a_warning() {
    let db = vectorcraft_text::FontDb::global();
    let font = vectorcraft_text::test_fonts::named_copy(false, ("Stylegap Sans", "Regular", "1.0", "StylegapSans-Regular")).unwrap();
    assert_eq!(db.add_font(font), 1);
    let cases = [
        ("StylegapSans-CondensedBlack", Some((vectorcraft_text::MISSING_STYLES_NOTE, "Stylegap Sans Condensed Black"))),
        ("StylegapNowhere-Bold", Some((vectorcraft_text::MISSING_FONTS_NOTE, "Stylegap Nowhere"))),
        ("StylegapSans-Regular", None),
    ];
    let face = db.resolve("Stylegap Sans", "Regular").unwrap().0;
    let width = |c: char| face.advance(face.glyph_for(c)) * 1000.0 / face.units_per_em();
    for (name, named) in cases {
        for (opts, page_width) in editing_copy_paths() {
            // A page of type alone, where the page is wider than the artboard.
            let loaded = load_with("style.ai", &type_in_copy_ai(name, page_width == 200.0, page_width, width), &opts).unwrap();
            assert!(loaded.editing_data, "{name}, page {page_width}: {:?}", loaded.warnings);
            let want: Vec<String> = named.iter().map(|(note, font)| format!("{note}: {font}")).collect();
            assert_eq!(font_notes(&loaded), want, "{name}, page {page_width}, {:?}", opts.crop);
        }
    }
}

/// A `.ai` whose type is in an installed font without a glyph for one of its characters opens with
/// one note that names the font, whichever way its editing data is read, and with none when the font
/// has them all (#13858).
#[test]
fn ai_type_in_a_font_without_some_of_its_characters_is_named_in_a_warning() {
    let db = vectorcraft_text::FontDb::global();
    for (family, name, characters) in [("Glyphgap Sans", "GlyphgapSans-Regular", "Hambur"), ("Glyphfull Sans", "GlyphfullSans-Regular", "Hamburg")] {
        assert_eq!(db.add_font(vectorcraft_text::test_fonts::limited_font(family, name, characters).unwrap()), 1);
    }
    let face = db.resolve("Glyphfull Sans", "Regular").unwrap().0;
    let width = |c: char| face.advance(face.glyph_for(c)) * 1000.0 / face.units_per_em();
    let note = format!("{}: Glyphgap Sans Regular", vectorcraft_text::LACKING_GLYPHS_NOTE);
    for (name, want) in [("GlyphgapSans-Regular", vec![note.as_str()]), ("GlyphfullSans-Regular", vec![])] {
        for (opts, page_width) in editing_copy_paths() {
            let loaded = load_with("glyphs.ai", &type_in_copy_ai(name, page_width == 200.0, page_width, width), &opts).unwrap();
            assert!(loaded.editing_data, "{name}, page {page_width}: {:?}", loaded.warnings);
            assert_eq!(font_notes(&loaded), want, "{name}, page {page_width}, {:?}", opts.crop);
        }
    }
}

/// A `.ai` whose type names a font by a PostScript name no installed face has, where the family
/// and style read from the name are an installed font of another PostScript name, keeps the name
/// on its type and opens with a note naming it and the font it shows in, whichever way its editing
/// data is read (#12937). A name that differs in punctuation alone is the installed font when the
/// PDF part sets the characters at that font's widths, and the exact name is that font.
#[test]
fn ai_type_in_another_font_of_the_same_family_and_style_is_named_in_a_warning() {
    let db = vectorcraft_text::FontDb::global();
    let font = vectorcraft_text::test_fonts::named_copy(false, ("Facegap Sans", "Bold", "1.0", "FacegapSansBold")).unwrap();
    assert_eq!(db.add_font(font), 1);
    let face = db.resolve("Facegap Sans", "Bold").unwrap().0;
    let own = |c: char| face.advance(face.glyph_for(c)) * 1000.0 / face.units_per_em();
    let note = format!("{}: FacegapSans-Bold (Facegap Sans Bold)", vectorcraft_text::OTHER_FACES_NOTE);
    let cases = [("FacegapSans-Bold", 1.25, Some("FacegapSans-Bold")), ("FacegapSans-Bold", 1.0, None), ("FacegapSansBold", 1.0, None)];
    for (name, scale, kept) in cases {
        let width = |c| own(c) * scale;
        for (opts, page_width) in editing_copy_paths() {
            let case = format!("{name}, kept {kept:?}, page {page_width}, {:?}", opts.crop);
            let loaded = load_with("face.ai", &type_in_copy_ai(name, page_width == 200.0, page_width, width), &opts).unwrap();
            assert!(loaded.editing_data, "{case}: {:?}", loaded.warnings);
            let want: Vec<&str> = kept.map(|_| note.as_str()).into_iter().collect();
            assert_eq!(font_notes(&loaded), want, "{case}");
            let art = loaded.doc.layers[0].children().unwrap();
            let Some(NodeKind::Text(t)) = art.iter().map(|n| &n.kind).find(|k| matches!(k, NodeKind::Text(_))) else { panic!("type: {case}") };
            let style = &t.runs[0].style;
            assert_eq!((style.font_family.as_str(), style.font_style.as_str()), ("Facegap Sans", "Bold"), "{case}");
            assert_eq!(style.font_postscript.as_deref(), kept, "{case}");
        }
    }
}

/// A `.ai` whose type is set in an installed font of the name its PDF part gives, with characters
/// of other widths there, opens with a note that names the font; widths rounded to whole numbers
/// give none.
#[test]
fn ai_type_in_an_installed_font_of_other_widths_is_named_in_a_warning() {
    let db = vectorcraft_text::FontDb::global();
    let font = vectorcraft_text::test_fonts::named_copy(true, ("Widthgap Sans", "Regular", "1.0", "WidthgapSans-Regular")).unwrap();
    assert_eq!(db.add_font(font), 1);
    let face = db.resolve("Widthgap Sans", "Regular").unwrap().0;
    let own = |c: char| face.advance(face.glyph_for(c)) * 1000.0 / face.units_per_em();
    let note = "type in these fonts can be longer or shorter than on the file's page, as the installed fonts set its characters at other widths: \
                Widthgap Sans Regular";
    for (opts, page_width) in editing_copy_paths() {
        let open = |width: &dyn Fn(char) -> f64| {
            let loaded = load_with("widths.ai", &type_in_copy_ai("WidthgapSans-Regular", page_width == 200.0, page_width, width), &opts).unwrap();
            assert!(loaded.editing_data, "page {page_width}: {:?}", loaded.warnings);
            loaded
        };
        assert_eq!(font_notes(&open(&|c| own(c) * 0.8)), [note], "page {page_width}, {:?}", opts.crop);
        assert!(font_notes(&open(&|c| own(c).round())).is_empty(), "page {page_width}, {:?}", opts.crop);
    }
    // A page of type alone that states no art box is the notice of a file saved without its PDF part:
    // its font isn't the art's. With other art on it, it is the art.
    for (square, want) in [(false, vec![]), (true, vec![note])] {
        let mut unboxed = type_in_copy_ai("WidthgapSans-Regular", square, 200.0, |c| own(c) * 0.8);
        let at = unboxed.windows(7).position(|w| w == b"/ArtBox").unwrap();
        unboxed[at..at + 7].copy_from_slice(b"/NoArea");
        for (opts, _) in &editing_copy_paths()[..2] {
            let before = vectorcraft_pdf::imports_of(&unboxed);
            let loaded = load_with("unboxed.ai", &unboxed, opts).unwrap();
            assert!(vectorcraft_pdf::imports_of(&unboxed) - before <= 1, "square {square}, {:?}", opts.crop);
            assert!(loaded.editing_data, "{:?}: {:?}", opts.crop, loaded.warnings);
            assert_eq!(font_notes(&loaded), want, "square {square}, {:?}", opts.crop);
        }
    }
}

/// The width note compares the total difference for each font, weighted by type size.
#[test]
fn page_widths_note_compares_only_type_in_its_own_glyphs() {
    use vectorcraft_doc::{CharStyle, NodeId, TextObject};
    use vectorcraft_eps::page_widths_note;

    let db = vectorcraft_text::FontDb::global();
    let family = "Widthnotetest Sans";
    let name = "WidthnotetestSans-Regular";
    let font = vectorcraft_text::test_fonts::named_copy(true, (family, "Regular", "1.0", name)).unwrap();
    assert_eq!(db.add_font(font), 1);
    let face = db.resolve(family, "Regular").unwrap().0;
    let own = |c| face.advance(face.glyph_for(c)) * 1000.0 / face.units_per_em();
    let style = CharStyle { font_family: family.into(), font_style: "Regular".into(), ..Default::default() };
    let t = TextObject::point(craft_geom::Point::ZERO, "Ha", style);
    let document = |t: TextObject| {
        let mut doc = Document::new(100.0, 100.0);
        doc.layers.push(Arc::new(Node::new(NodeId(100), NodeKind::Text(Box::new(t)))));
        doc
    };
    let widths = |width: &dyn Fn(char) -> f64| vectorcraft_pdf::open_pdf(&type_in_copy_ai(name, true, 200.0, width), None).unwrap().page_widths();
    let under = widths(&|c| own(c) / 1.009);
    let over = widths(&|c| own(c) / 1.011);
    assert!(own('H') - own('H') / 1.009 > 1.0);
    assert!(own('a') - own('a') / 1.009 > 1.0);
    let note = "type in these fonts can be longer or shorter than on the file's page, as the installed fonts set its characters at other widths: \
                Widthnotetest Sans Regular";
    assert_eq!(page_widths_note(&document(t.clone()), &under), None);
    assert_eq!(page_widths_note(&document(t.clone()), &over).as_deref(), Some(note));

    let mut vertical = t.clone();
    vertical.vertical = true;
    assert_eq!(page_widths_note(&document(vertical), &over), None);
    let mut caps = t.clone();
    caps.runs[0].style.all_caps = true;
    assert_eq!(page_widths_note(&document(caps), &over), None);
    let mut small_caps = t.clone();
    small_caps.runs[0].style.small_caps = Some(75.0);
    assert_eq!(page_widths_note(&document(small_caps), &over), None);
    let mut feature = t.clone();
    feature.runs[0].style.features.push("dlig".into());
    assert_eq!(page_widths_note(&document(feature), &over), None);
    let mut axes = t.clone();
    axes.runs[0].style.font_axes.insert("wght".into(), 500.0);
    assert_eq!(page_widths_note(&document(axes), &over), None);

    // Small type at matching widths doesn't hide large type at other widths.
    let mixed = widths(&|c| if c == 'a' { own(c).round() } else { own(c) * 0.8 });
    assert_eq!(page_widths_note(&document(t.clone()), &mixed).as_deref(), Some(note));
    let mut t = t;
    t.runs[0].text = "H".into();
    t.runs[0].style.size = 200.0;
    let mut small = t.runs[0].clone();
    small.text = "a".repeat(200);
    small.style.size = 1.0;
    t.runs.push(small);
    assert_eq!(page_widths_note(&document(t), &mixed).as_deref(), Some(note));
}

/// Installs two copies of family `family` and PostScript name `name`: Inter as version 1.0, loaded
/// first, and Source Sans 3 as 1.1, whose advances (thousandths of an em) the returned function gives.
fn install_width_copies(family: &str, name: &str) -> impl Fn(char) -> f64 + use<> {
    let db = vectorcraft_text::FontDb::global();
    for (inter, version) in [(true, "1.0"), (false, "1.1")] {
        let font = vectorcraft_text::test_fonts::named_copy(inter, (family, "Regular", version, name)).unwrap();
        assert_eq!(db.add_font(font), 1);
    }
    let newer = db.postscript_faces(name).into_iter().find(|f| f.version == "1.1").unwrap();
    move |c: char| newer.advance(newer.glyph_for(c)) * 1000.0 / newer.units_per_em()
}

/// Type the PDF part's widths set in the second copy of its font is saved as `.ai` with that
/// copy's version in its font record, so it opens in the same copy again, from the editing copy
/// alone as from the whole file.
#[test]
fn type_in_the_copy_its_pdf_part_sets_comes_back_in_it_from_a_save() {
    let (db, width) = (vectorcraft_text::FontDb::global(), install_width_copies("Pagewrt Ink", "PagewrtInk-Regular"));
    let mut s = Session::new();
    let r = open(&mut s, "copies.ai", &type_in_copy_ai("PagewrtInk-Regular", true, 200.0, &width), json!({})).unwrap();
    let saved = s.execute("file.saveCopy", &json!({"format": "ai"})).unwrap();
    let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    let versions = |doc: &vectorcraft_doc::Document| -> Vec<String> {
        let art = doc.layers[0].children().unwrap();
        art.iter()
            .filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some(db.style_face(&t.runs[0].style).unwrap().version.clone()) } else { None })
            .collect()
    };
    assert_eq!(versions(&s.doc().unwrap().doc), ["1.1"], "{r}");
    let loaded = load_with("saved.ai", &bytes, &LoadOptions { native: false, ..Default::default() }).unwrap();
    assert!(loaded.editing_data, "{:?}", loaded.warnings);
    assert_eq!(versions(&loaded.doc), ["1.1"], "{:?}", loaded.warnings);
    let private = vectorcraft_pdf::illustrator_data(&bytes, None).unwrap();
    assert_eq!(versions(&vectorcraft_eps::ai_alone(&private).unwrap().0), ["1.1"]);
}

/// A file an export names after an artboard is checked as the destination `path` is: it may not
/// replace the file the document was read from, which reading left things out of, either.
#[test]
fn an_export_to_artboard_files_does_not_replace_a_lossy_source_unacknowledged() {
    let d = std::env::temp_dir().join(format!("vc-lossy-boards-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let source = d.join("shot-Second.svg");
    std::fs::write(&source, b"the original").unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
    s.execute("artboard.new", &json!({"x": 300, "y": 0, "width": 50, "height": 50})).unwrap();
    {
        let st = s.doc_mut().unwrap();
        st.imported_from = Some(source.to_string_lossy().into_owned());
        st.import_losses = vec!["hidden layers".into()];
        let doc = std::sync::Arc::make_mut(&mut st.doc);
        doc.artboards[0].name = "First".into();
        doc.artboards[1].name = "Second".into();
    }
    let path = d.join("shot.svg").to_string_lossy().into_owned();
    let e = s.execute("document.export", &json!({"format": "svg", "path": path, "range": "all"})).unwrap_err().to_string();
    assert!(e.contains("left things out"), "{e}");
    assert_eq!(std::fs::read(&source).unwrap(), b"the original");
    assert!(!d.join("shot-First.svg").exists(), "nothing is written before the check");
    s.execute("document.export", &json!({"format": "svg", "path": path, "range": "all", "acknowledgeLoss": true})).unwrap();
    assert_ne!(std::fs::read(&source).unwrap(), b"the original");
    std::fs::remove_dir_all(d).ok();
}
