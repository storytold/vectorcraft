//! Illustrator EPS, `.ai` and PDF files open from the editing data they carry: layers, groups,
//! names, hidden objects, artboards, colours and images as they were; what the reader doesn't read
//! yet opens as before, with a warning saying why.

use std::io::Write as _;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
use vectorcraft_testkit::ai;
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};

use super::*;

fn open(s: &mut Session, name: &str, bytes: &[u8], params: Value) -> Result<Value> {
    let mut p = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)});
    if let (Some(p), Some(extra)) = (p.as_object_mut(), params.as_object()) {
        p.extend(extra.clone());
    }
    s.execute("document.open", &p)
}

/// The `.ai` private data of `data`, compressed as older `.ai` files compress it.
fn compressed(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    [&b"%AI12_CompressedData"[..], &e.finish().unwrap()].concat()
}

fn names(nodes: &[Arc<Node>]) -> Vec<String> {
    nodes.iter().map(|n| n.name.clone().unwrap_or_default()).collect()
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
    assert!(matches!(&art[2].kind, NodeKind::Group { clip: true, children } if matches!(children[0].kind, NodeKind::Path { clipping: true, .. })));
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
    // A restored file reads the editing copy only for its active artboard. A copy
    // that fits the layer allowance alone must not get that allowance for this lookup.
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

/// A `.ai` save names the view's active artboard in its editing copy, else the one the document
/// opened on, else the first; the file read from that copy opens on it.
#[test]
fn an_ai_save_names_its_active_artboard() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 60, "height": 40, "artboards": 3})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let ids: Vec<u32> = s.doc().unwrap().doc.artboards.iter().map(|a| a.id).collect();
    let opts = LoadOptions { native: false, ..Default::default() };
    let active = |s: &mut Session, format: &str| {
        let cmd = if format == "ait" { "file.saveAsTemplate" } else { "file.saveCopy" };
        let saved = s.execute(cmd, &json!({"format": format})).unwrap();
        let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
        let l = load::load_with(&format!("a.{format}"), &bytes, &opts).unwrap();
        assert!(l.editing_data && !l.restored, "{:?}", l.warnings);
        assert_eq!(l.doc.artboards.len(), 3);
        l.doc.opened_artboard.and_then(|id| l.doc.artboards.iter().position(|a| a.id == id)).unwrap_or(0)
    };
    assert_eq!(active(&mut s, "ai"), 0);
    // The view's.
    s.doc_mut().unwrap().active_artboard = Some(ids[2]);
    assert_eq!((active(&mut s, "ai"), active(&mut s, "ait")), (2, 2));
    // The one the document opened on, when the view names none or an artboard it doesn't have.
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).opened_artboard = Some(ids[1]);
    for view in [None, Some(99)] {
        s.doc_mut().unwrap().active_artboard = view;
        assert_eq!(active(&mut s, "ai"), 1, "{view:?}");
    }
    // The view's first artboard over the one the document opened on.
    s.doc_mut().unwrap().active_artboard = Some(ids[0]);
    assert_eq!(active(&mut s, "ai"), 0);
    assert_eq!(s.doc().unwrap().doc.opened_artboard, Some(ids[1]), "the document is unchanged");
}

/// A `.ai` export (`document.serialize`, `document.export`, with or without `selectedOnly`) names
/// the view's active artboard in its editing copy, as a save does.
#[test]
fn an_ai_export_names_its_active_artboard() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 60, "height": 40, "artboards": 3})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let ids: Vec<u32> = s.doc().unwrap().doc.artboards.iter().map(|a| a.id).collect();
    s.doc_mut().unwrap().active_artboard = Some(ids[2]);
    let opts = LoadOptions { native: false, ..Default::default() };
    for (cmd, selected) in [("document.serialize", false), ("document.serialize", true), ("document.export", false)] {
        let out = s.execute(cmd, &json!({"format": "ai", "selectedOnly": selected})).unwrap();
        let bytes = vectorcraft_format::base64_decode(out["dataBase64"].as_str().unwrap()).unwrap();
        let l = load::load_with("a.ai", &bytes, &opts).unwrap();
        assert!(l.editing_data && !l.restored, "{cmd}: {:?}", l.warnings);
        let active = l.doc.opened_artboard.and_then(|id| l.doc.artboards.iter().position(|a| a.id == id));
        assert_eq!(active, Some(2), "{cmd} {selected}");
    }
    assert_eq!(s.doc().unwrap().doc.opened_artboard, None, "the document is unchanged");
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

#[test]
fn an_interactive_ai_open_can_choose_editable_layers_after_a_visual_mismatch() {
    // Two non-overlapping rectangles authored for this test, one in each part of the file.
    let art = format!("0 0 0 1 k\n{}f\n", ai::rect(8.0, 8.0, 95.0, 92.0));
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Editable artwork", &art));
    let mut bytes = ai::ai(&compressed(data.as_bytes()), "1 0 0 rg 105 8 87 84 re f");
    let params = json!({});
    let read = || super::read_for_open_asking("art.ai", &bytes, None, &params, false, false, true).unwrap();

    let mut pdf = read();
    assert!(pdf.has_editable_alternative());
    pdf.choose_editable_layers(false).unwrap();
    assert!(!names(&pdf.document().layers).iter().any(|name| name == "Editable artwork"));

    let mut editable = read();
    let headless = super::read_for_open("art.ai", &bytes, None, &params, false, false).unwrap();
    assert!(!headless.has_editable_alternative());
    assert!(!names(&headless.document().layers).iter().any(|name| name == "Editable artwork"));

    bytes.fill(0);
    editable.choose_editable_layers(true).unwrap();
    assert!(names(&editable.document().layers).iter().any(|name| name == "Editable artwork"));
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
    // The file lies partly outside the tile: it is in a group clipped to it, after the clipping path.
    let [group] = tile.art.as_slice() else { panic!("expected one clipping group in the tile") };
    let Some([_, node]) = group.children().map(Vec::as_slice) else { panic!("expected the placed EPS in the tile") };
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
        assert_eq!(names(&placed.children().unwrap()[1..]), ["Pair", "Ring", "Window"], "{name}: after the clipping path");
        for off in [json!({"editingData": false}), json!({"layers": false})] {
            let mut p = json!({"name": name, "dataBase64": data, "link": false});
            p.as_object_mut().unwrap().extend(off.as_object().unwrap().clone());
            let e = s.execute("file.place", &p).unwrap_err().to_string();
            assert!(e.contains("decode parameters"), "{name}: {off}: {e}");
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

/// A `.ai` whose document data has a variable library opens with its variables, data sets, active
/// data set and lock, whether its layers are read or it comes in as its PDF part: `variable.list`
/// and `dataset.list` report them. A variable of unknown kind can't be bound. What of the library
/// can't be read is noted. With its layers read, the object a variable is bound to comes in bound,
/// and selecting a data set changes it; the bindings to objects the file doesn't have are noted.
#[test]
fn an_ai_file_opens_its_variable_library() {
    let library = ai::variable_library_data(&ai::sample_variable_sets("variableAndTypes", &[]));
    let square = format!("0 1 1 0 1 0 0 Xa\n{}f\n{}", ai::rect(10.0, 50.0, 40.0, 90.0), ai::named("path_x5F_1"));
    let notes = |r: &Value| {
        r["warnings"].as_array().map_or(vec![], |w| w.iter().filter(|w| w.as_str().unwrap().contains("variable")).cloned().collect::<Vec<_>>())
    };
    let skipped = |n: usize| {
        json!(format!("the file's variable bindings weren't all read (bindings skipped: {n}): those objects aren't bound to their variables"))
    };
    let check = |s: &mut Session, bound: usize| {
        let r = s.execute("variable.list", &json!({})).unwrap();
        assert_eq!(
            r,
            json!({"variables": [
                {"name": "v_text", "kind": "text", "bindings": 0},
                {"name": "v_visible", "kind": "visibility", "bindings": bound},
                {"name": "v_file", "kind": "image", "bindings": 0},
                {"name": "v_graph", "kind": "graph", "bindings": 0},
                {"name": "v_unbound", "kind": "unknown", "bindings": 0},
            ], "locked": true, "sort": {"by": "none", "descending": false}})
        );
        let r = s.execute("dataset.list", &json!({})).unwrap();
        assert_eq!(r["active"], "ds_two", "{r}");
        let names: Vec<&str> = r["datasets"].as_array().unwrap().iter().map(|d| d["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["ds_one", "ds_two", "ds_three"]);
        assert_eq!(
            r["datasets"][1]["values"],
            json!({"v_text": {"text": "line one\nline two & < é"}, "v_visible": {"visible": false}, "v_file": {"image": ai::SAMPLE_MISSING_FILE}})
        );
    };
    let mut s = Session::new();
    let layered = ai::editing_data(200.0, 100.0, &format!("{library}{}", ai::layer("Art", &square)));
    let file = ai::ai(&compressed(layered.as_bytes()), "1 0 0 rg 10 50 30 40 re f");
    let r = open(&mut s, "variables.ai", &file, json!({})).unwrap();
    assert_eq!(names(&s.doc().unwrap().doc.layers), ["Art"], "{r}");
    // The library's text and image variables are bound to objects the file doesn't have.
    assert_eq!(notes(&r), [skipped(2)], "{r}");
    check(&mut s, 1);
    let id = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
    assert_eq!(s.doc().unwrap().doc.variables.objects_of("v_visible"), [id]);
    s.execute("dataset.select", &json!({"name": "ds_two"})).unwrap();
    assert!(!s.doc().unwrap().doc.node(id).unwrap().visible, "ds_two hides the square");
    s.execute("dataset.select", &json!({"name": "ds_one"})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).unwrap().visible, "ds_one shows it");
    let e = s.execute("variable.bind", &json!({"variable": "v_unbound", "ids": [id.0]})).unwrap_err();
    assert!(e.to_string().contains("a variable of unknown kind can't be bound to objects"), "{e}");
    // Its layers can't be read (a symbol): it comes in as its PDF part, with the library and none
    // of its bindings.
    let symbols = ai::editing_data(200.0, 100.0, &format!("{library}{}", ai::layer("Art", "/SymbolInstance :\n(Dot) /SymbolRef ,\n;\n")));
    let r = open(&mut s, "symbols.ai", &ai::ai(&compressed(symbols.as_bytes()), ai::page_pdf()), json!({})).unwrap();
    assert!(r["warnings"].to_string().contains("PDF part"), "{r}");
    assert_eq!(notes(&r), [skipped(3)], "{r}");
    check(&mut s, 0);
    // A graph value that is text isn't read: the note says how many entries were left out.
    let graph = ai::xml_element("v_graph", &[], &[ai::xml_text(ai::XmlValue::Str("a,b"))]);
    let partly = ai::variable_library_data(&ai::sample_variable_sets("none", &[graph]));
    let layered = ai::editing_data(200.0, 100.0, &format!("{partly}{}", ai::layer("Art", &square)));
    let r = open(&mut s, "graph.ai", &ai::ai(&compressed(layered.as_bytes()), "1 0 0 rg 10 50 30 40 re f"), json!({})).unwrap();
    assert_eq!(
        notes(&r),
        [json!("the file's variable library was partly read (entries skipped: 1): the Variables panel lists the rest"), skipped(2)],
        "{r}"
    );
    // Without a library, no note and no variables.
    let plain = ai::editing_data(200.0, 100.0, &ai::layer("Art", &square));
    let r = open(&mut s, "plain.ai", &ai::ai(&compressed(plain.as_bytes()), "1 0 0 rg 10 50 30 40 re f"), json!({})).unwrap();
    assert!(notes(&r).is_empty(), "{r}");
    assert_eq!(s.execute("variable.list", &json!({})).unwrap()["variables"], json!([]));
}

/// The data sets captured from a bound graph come back from a `.ai` save's editing copy with their
/// graph values: each redraws the graph with its data and then shows as holding what the graph does.
/// A variable library saved from the document holds the same graph data.
#[test]
fn an_ai_save_keeps_the_graph_values_of_its_data_sets() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let first = ",Sales,\"Costs, all\"\n\"North \"\"A\"\"\",1,2.5\nSouth,,-3\n";
    let second = ",Sales,\"Costs, all\"\n2024 é,10,20\n\"2025\",30,40\nTotal,40,60\n";
    let r = s.execute("graph.create", &json!({"type": "column", "x": 40, "y": 40, "width": 200, "height": 150, "csv": first})).unwrap();
    let id = r["id"].as_u64().unwrap();
    s.execute("variable.define", &json!({"name": "Chart", "kind": "graph"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Chart", "ids": [id]})).unwrap();
    s.execute("dataset.capture", &json!({"name": "First"})).unwrap();
    s.execute("graph.setData", &json!({"id": id, "csv": second})).unwrap();
    s.execute("dataset.capture", &json!({"name": "Second"})).unwrap();
    let datasets = s.doc().unwrap().doc.variables.datasets.clone();
    let value = |csv: &str| Some(vectorcraft_doc::DataValue::Graph(csv.into()));
    assert_eq!([datasets[0].values.get("Chart").cloned(), datasets[1].values.get("Chart").cloned()], [value(first), value(second)]);

    let saved = s.execute("file.saveCopy", &json!({"format": "ai"})).unwrap();
    let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    let l = load_with("graph.ai", &bytes, &LoadOptions { native: false, ..Default::default() }).unwrap();
    assert!(l.editing_data && !l.restored, "{:?}", l.warnings);
    assert_eq!(l.doc.variables.datasets, datasets);

    let mut t = Session::new();
    t.add_document(l.doc, None);
    let [graph] = t.doc().unwrap().doc.variables.objects_of("Chart")[..] else { panic!("one graph is bound to Chart") };
    let drawn = |t: &Session| t.doc().unwrap().doc.node(graph).unwrap().extras().graph.as_ref().map(|g| g.to_csv());
    for (row, (name, csv)) in [("First", first), ("Second", second)].into_iter().enumerate() {
        t.execute("dataset.select", &json!({"name": name})).unwrap();
        assert_eq!(drawn(&t).as_deref(), Some(csv));
        let listed = t.execute("dataset.list", &json!({})).unwrap();
        assert_eq!((&listed["active"], &listed["datasets"][row]["matches"]), (&json!(name), &json!(true)), "{listed}");
        assert_eq!(listed["datasets"][1 - row]["matches"], json!(false), "{listed}");
    }

    // The library reader leaves the line break at the end out.
    let library = s.execute("variable.saveLibrary", &json!({})).unwrap();
    s.execute("variable.loadLibrary", &json!({"xml": library["xml"]})).unwrap();
    for (set, csv) in s.doc().unwrap().doc.variables.datasets.iter().zip([first, second]) {
        assert_eq!(set.values.get("Chart").cloned(), value(csv.trim_end()), "{}", set.name);
    }
    assert_eq!(s.doc().unwrap().doc.variables.datasets.len(), 2);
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

/// A page showing only a placeholder line, as a `.ai` saved without PDF compatibility has.
const PLACEHOLDER: &str = "BT /F1 12 Tf 10 50 Td (Saved without its PDF part) Tj ET";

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
    assert_eq!(names(&placed.children().unwrap()[1..]), ["빨강", "Ring", "Window"], "{r}");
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
    assert_eq!(names(&kids[1..]), ["Pair", "Ring", "Window"], "after the clipping path");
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

/// Editing data with one layer, "Art", holding one left-aligned story, "Hi", 14 pt Helvetica,
/// anchored at the canvas centre (the template box's centre), as the editing data's text document
/// gives it; compressed.
fn typed_data() -> Vec<u8> {
    compressed(typed_document("Helvetica").as_bytes())
}

/// The editing data of [`typed_data`], not compressed, with the story set in the font of
/// PostScript name `font`.
fn typed_document(font: &str) -> String {
    typed_document_in_frame(font, "<< /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 0 0 ] >> >> >>")
}

/// Editing data for the story in [`typed_document`] with the supplied text frame record.
fn typed_document_in_frame(font: &str, frame: &str) -> String {
    let story = "<< /0 << /0 (Hi\r) /5 << /0 [ << /0 << /0 << /0 () /5 << /0 0 >> /6 0 >> >> /1 3 >> ] >> \
                 /6 << /0 [ << /0 << /0 << /0 () /5 0 /6 << /0 0 /1 14.0 /53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >> >> >> >> /1 3 >> ] >> >> \
                 /1 << /0 [ << /0 0 >> ] /2 [ << /99 /PC /6 [ << /99 /F /0 << /0 [ 8191.5 8191.5 ] >> /6 [ << /99 /R /6 [ << /99 /R /6 [ << /99 /L /6 [ \
                 << /99 /S /0 << /0 [ 0.0 0.0 ] >> /15 << /0 3 >> >> ] >> ] >> ] >> ] >> ] >> ] >> >>";
    let document =
        format!("/0 << /1 << /0 [ << /0 << /0 << /0 ({font}) >> >> >> ] >> /8 << /0 [ {frame} ] >> >>\n/1 << /1 [ {story} ] /2 << /1 12.0 >> >>\n");
    let lines: Vec<String> = ascii85(document.as_bytes()).as_bytes().chunks(60).map(|c| format!("%{}", String::from_utf8_lossy(c))).collect();
    let text = "/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n2 /TextAntialiasing ,\n;\n";
    format!(
        "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%HiResBoundingBox: 0 0 100 100\n%AI3_Cropmarks: 0 0 100 100\n%AI3_TemplateBox: 50 50 50 50\n\
         %AI5_NumLayers: 1\n{}%AI11_BeginTextDocument\n/AI11TextDocument : /ASCII85Decode ,\n{}\n%AI11_EndTextDocument\n%%Trailer\n",
        ai::layer("Art", text),
        lines.join("\n")
    )
}

const CARRIED_FONT_TEXT: &str = "BT /F1 14 Tf 50 50 Td (Hi) Tj ET";

/// A `.ai` with PDF page `content` and art box `art`. The page has an embedded font resource
/// (`Zyxwvu-Serif`, with the bundled Source Serif 4's program) that the editing data sets type in.
fn carried_font_ai(content: &str, art: Option<[f64; 4]>) -> Vec<u8> {
    let data = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/fonts/SourceSerif4-Regular.ttf")).unwrap();
    let face = vectorcraft_text::FontDb::global().face("Source Serif 4", "Regular").unwrap();
    let widths: Vec<String> =
        (32u8..=126).map(|c| format!("{:.0}", face.advance(face.glyph_for(char::from(c))) * 1000.0 / face.units_per_em())).collect();
    carried_font_pdf(content, art, &typed_document("Zyxwvu-Serif"), &data, &widths.join(" "), "Zyxwvu-Serif")
}

/// Wrap the editing copy in a PDF with the supplied embedded font as resource `/F1`.
fn carried_font_pdf(content: &str, art: Option<[f64; 4]>, private: &str, data: &[u8], widths: &str, postscript: &str) -> Vec<u8> {
    let hex: String = data.iter().map(|b| format!("{b:02x}")).collect();
    let n = first_extra(1);
    let page = PdfPage {
        resources: format!("/Font << /F1 {} 0 R >>", n + 1),
        entries: format!("/PieceInfo << /Illustrator << /Private << /AIPrivateData1 {n} 0 R /NumBlock 1 >> >> >>"),
        art,
        ..PdfPage::new(100.0, 100.0, content)
    };
    let font = format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /ABCDEF+{postscript} /FirstChar 32 /LastChar 126 /Widths [{widths}] /Encoding /WinAnsiEncoding /FontDescriptor {} 0 R >>",
        n + 2
    );
    let descriptor = format!(
        "<< /Type /FontDescriptor /FontName /ABCDEF+{postscript} /Flags 34 /FontBBox [-500 -300 1500 1000] /ItalicAngle 0 /Ascent 900 /Descent -300 /CapHeight 660 /StemV 80 /FontFile2 {} 0 R >>",
        n + 3
    );
    let file = format!("<< /Length {} /Filter /ASCIIHexDecode >>\nstream\n{hex}>\nendstream", hex.len() + 1);
    pdf_with(&[page], &[&format!("<< /Length {} >>\nstream\n{private}\nendstream", private.len()), &font, &descriptor, &file], None)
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

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_document_folder_face_does_not_discard_an_imported_subset() {
    use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font};

    let family = "Import Folder Precedence";
    let postscript = "ImportFolderPrecedence-Regular";
    let outline = kurbo::Shape::to_path(&kurbo::Rect::new(20.0, 0.0, 300.0, 650.0), 0.1);
    let build = |postscript: &str, chars: &[char]| {
        let info = FileFontInfo { family: family.into(), style: "Regular".into(), postscript: postscript.into(), ..Default::default() };
        let glyphs: Vec<_> = chars.iter().map(|&ch| FileGlyph { ch, outline: outline.clone(), advance: 400.0 }).collect();
        build_file_font(&info, &glyphs).unwrap()
    };
    // With an art box: a `.ai` page of type alone without one is the notice of a file saved
    // without its PDF part.
    let art = Some([0.0, 0.0, 100.0, 100.0]);
    let file = carried_font_pdf(CARRIED_FONT_TEXT, art, &typed_document(postscript), &build(postscript, &['H', 'i']), &"400 ".repeat(95), postscript);
    let _fonts = crate::adding_fonts();
    let dir = vectorcraft_testkit::temp_dir("import-font-folder-precedence");
    let db = FontDb::global();
    // Open documents count their font users from 1.
    let user = u64::MAX;
    let opts = LoadOptions::default();
    let opened = vectorcraft_pdf::open_pdf(&file, None).unwrap();
    for name in [postscript, "ImportFolderPrecedenceOther-Regular"] {
        let path = dir.join(format!("{name}.ttf"));
        std::fs::write(&path, build(name, &['x'])).unwrap();
        assert!(db.use_document_fonts(user, db.read_unloaded_file(&path, u64::MAX).faces), "{name}");
        let page = super::pdfimport::import(&file, &opened, &opts, true);
        let editing = load_with("carried.ai", &file, &opts);
        db.release_document_fonts(user);

        let page = page.unwrap().document;
        let editing = editing.unwrap();
        assert!(editing.editing_data, "{name}");
        for doc in [&page, &editing.doc] {
            let mut kept = false;
            doc.walk(|node| {
                if let NodeKind::Text(t) = &node.kind {
                    kept |= t.plain_text().trim() == "Hi" && !t.file_fonts_in_use().is_empty();
                }
            });
            assert!(kept, "{name}");
        }
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn an_unused_embedded_font_resource_leaves_the_first_editing_read_as_it_is() {
    let file = carried_font_ai("0.5 g 10 10 20 20 re f", None);
    let opts = LoadOptions::default();
    let first = load_with("unused.ai", &file, &LoadOptions { embedded_fonts: false, ..opts.clone() }).unwrap();
    assert!(first.editing_data);
    let opened = vectorcraft_pdf::open_pdf(&file, None).unwrap();
    assert!(vectorcraft_eps::PageFonts::wanted_by(&first.doc, opened.page_widths().embedded()));
    let page = super::pdfimport::import(&file, &opened, &opts, true).unwrap().document;

    let refitted = load::refit_ai_layers(&first.doc, &page, |_| panic!("the unused font must not trigger a second read"));

    assert!(refitted.is_none());
}

fn built_carried_font_ai(content: &str, art: Option<[f64; 4]>, private: &str, chars: &[char]) -> Vec<u8> {
    let info = vectorcraft_text::FileFontInfo {
        family: "Zyxwvu Serif".into(),
        style: "Regular".into(),
        postscript: "Zyxwvu-Serif".into(),
        ascent: 280.0,
        descent: -100.0,
        fs_type: None,
    };
    let outline = kurbo::Shape::to_path(&kurbo::Rect::new(20.0, 0.0, 300.0, 250.0), 0.1);
    let glyphs: Vec<_> = chars.iter().map(|&ch| vectorcraft_text::FileGlyph { ch, outline: outline.clone(), advance: 400.0 }).collect();
    let bytes = vectorcraft_text::build_file_font(&info, &glyphs).unwrap();
    carried_font_pdf(content, art, private, &bytes, &"400 ".repeat(95), "Zyxwvu-Serif")
}

#[test]
fn a_kept_subset_missing_a_glyph_leaves_the_first_editing_read_as_it_is() {
    let file = built_carried_font_ai("BT /F1 14 Tf 50 50 Td (H) Tj ET", Some([0.0, 0.0, 100.0, 100.0]), &typed_document("Zyxwvu-Serif"), &['H']);
    let opts = LoadOptions::default();
    let first = load_with("partial.ai", &file, &LoadOptions { embedded_fonts: false, ..opts.clone() }).unwrap();
    assert!(first.editing_data);
    let opened = vectorcraft_pdf::open_pdf(&file, None).unwrap();
    assert!(vectorcraft_eps::PageFonts::wanted_by(&first.doc, opened.page_widths().embedded()));
    let page = super::pdfimport::import(&file, &opened, &opts, true).unwrap().document;
    let mut kept = false;
    page.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            kept |= t.plain_text() == "H" && !t.file_fonts_in_use().is_empty();
        }
    });
    assert!(kept, "the PDF import must keep the subset for H");

    let refitted = load::refit_ai_layers(&first.doc, &page, |_| panic!("a subset missing i must not trigger a second read"));

    assert!(refitted.is_none());

    let default_open = load_with("partial.ai", &file, &opts).unwrap();
    assert!(default_open.editing_data);
    assert_eq!(default_open.doc, first.doc);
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
    let file = built_carried_font_ai(CARRIED_FONT_TEXT, Some([0.0, 0.0, 100.0, 100.0]), &private, &['H', 'i']);
    let height = |options: LoadOptions| {
        let opened = load_with("short.ai", &file, &options).unwrap();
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
    assert!(height(LoadOptions { embedded_fonts: false, ..Default::default() }) > 8.0, "the substitute needs a taller frame");
    assert!((height(LoadOptions::default()) - 8.0).abs() < 1e-6, "the embedded font fits the original frame");
    let media = LoadOptions { crop: vectorcraft_pdf::CropTo::Media, ..Default::default() };
    assert!((height(media) - 8.0).abs() < 1e-6, "the embedded font fits when the editing copy opens after PDF import");
}

/// How many text objects and how many paths the open document holds.
fn texts_and_paths(s: &Session) -> (usize, usize) {
    let (mut texts, mut paths) = (0, 0);
    s.doc().unwrap().doc.walk(|c| {
        texts += usize::from(matches!(c.kind, NodeKind::Text(_)));
        paths += usize::from(matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }));
    });
    (texts, paths)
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

/// A placed `.ai` saved without its PDF part has type or outlines as `document.open` gives it with
/// the same options: `textAs` decides and `textAsDefault` doesn't apply.
#[test]
fn a_file_saved_without_its_pdf_part_places_its_type_as_it_opens() {
    let file = ai::ai(&typed_data(), PLACEHOLDER);
    for (options, outlined) in [
        (json!({}), false),
        (json!({"textAs": "text"}), false),
        (json!({"textAs": "outlines"}), true),
        (json!({"textAsDefault": "outlines"}), false),
        (json!({"textAsDefault": "outlines", "textAsDefaultForAi": true}), false),
        (json!({"textAs": "outlines", "textAsDefault": "text"}), true),
    ] {
        let mut opened = Session::new();
        open(&mut opened, "typed.ai", &file, options.clone()).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let mut p = json!({"name": "typed.ai", "dataBase64": vectorcraft_format::base64_encode(&file), "link": false, "crop": "bounding"});
        p.as_object_mut().unwrap().extend(options.as_object().unwrap().clone());
        let r = s.execute("file.place", &p).unwrap();
        for (how, (texts, paths)) in [("opened", texts_and_paths(&opened)), ("placed", texts_and_paths(&s))] {
            assert_eq!((texts, paths > 0), if outlined { (0, true) } else { (1, false) }, "{how} with {options}: {r}");
        }
    }
}

/// The preview of a page to place shows the type of a `.ai` saved without its PDF part as the
/// place brings it in.
#[test]
fn the_preview_of_a_file_saved_without_its_pdf_part_outlines_its_type_when_asked() {
    let file = ai::ai(&typed_data(), PLACEHOLDER);
    for (text_as, want) in [(vectorcraft_pdf::TextAs::Text, 1), (vectorcraft_pdf::TextAs::Outlines, 0)] {
        let opts = LoadOptions { text_as, crop: vectorcraft_pdf::CropTo::Bounding, ..Default::default() };
        let doc = crate::cmd::place::pdf_preview_document("typed.ai", &file, None, 0, &opts).unwrap();
        let mut texts = 0;
        doc.walk(|n| texts += usize::from(matches!(n.kind, NodeKind::Text(_))));
        assert_eq!(texts, want, "{text_as:?}");
    }
}

/// A file whose pages are only a placeholder and that carries a VectorCraft document gives that
/// document's type as `textAs` asks, read with the password given.
#[test]
fn a_placeholder_file_with_a_vectorcraft_document_gives_its_type_as_asked() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Hi"})).unwrap();
    let ai = s.execute("document.export", &json!({"format": "ai", "pdfCompatible": false})).unwrap();
    let locked = s.execute("document.exportPdf", &json!({"security": {"openPassword": "open"}})).unwrap();
    for (name, saved, password) in [("typed.ai", ai, None), ("locked.pdf", locked, Some("open"))] {
        let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
        for (text_as, outlined) in [(vectorcraft_pdf::TextAs::Text, false), (vectorcraft_pdf::TextAs::Outlines, true)] {
            let opts = LoadOptions { text_as, password: password.map(String::from), ..Default::default() };
            let placeholder = load::err(vectorcraft_pdf::PdfError::PlaceholderOnly);
            let (doc, _, whole) = page_or_editing_data(name, &bytes, None, &opts, 0, Err(placeholder)).unwrap();
            assert!(whole, "{name}: the document, not a page");
            let (mut texts, mut paths) = (0, 0);
            doc.walk(|n| {
                texts += usize::from(matches!(n.kind, NodeKind::Text(_)));
                paths += usize::from(matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }));
            });
            assert_eq!((texts, paths > 0), if outlined { (0, true) } else { (1, false) }, "{name} {text_as:?}");
        }
    }
}

/// The boxes of the paths of `doc`, which holds no type.
fn outline_boxes(doc: &Document) -> Vec<craft_geom::Rect> {
    let (mut texts, mut boxes) = (0, vec![]);
    doc.walk(|n| {
        texts += usize::from(matches!(n.kind, NodeKind::Text(_)));
        if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            boxes.extend(n.geometric_bounds());
        }
    });
    assert_eq!(texts, 0, "no type left");
    boxes
}

/// Checks that a file carrying `doc` places its type as the outlines of the text and the fonts that
/// `frames` have in `shown`, whether the file's page reads or is only a placeholder.
fn check_places_outlines_of(doc: Document, shown: &Document, frames: [NodeId; 2]) {
    let mut outlined = shown.clone();
    for id in frames {
        let work = &mut crate::cmd::flatten::LiveClipWork::default();
        assert!(crate::cmd::flatten::outline_text_in_place(&mut outlined, id, work, &|_| {}).unwrap().is_some());
    }
    let want = outline_boxes(&outlined);
    assert!(want.len() >= 2, "each frame's outlines: {want:?}");
    let mut s = Session::new();
    s.add_document(doc, None);
    let saved = s.execute("document.export", &json!({"format": "ai", "pdfCompatible": false})).unwrap();
    let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    let pdf = vectorcraft_pdf::open_pdf(&bytes, None).unwrap();
    let opts = LoadOptions { text_as: vectorcraft_pdf::TextAs::Outlines, ..Default::default() };
    let placeholder = load::err(vectorcraft_pdf::PdfError::PlaceholderOnly);
    for (page, read) in [("a page", Ok((Document::new(600.0, 300.0), vec![]))), ("a placeholder", Err(placeholder))] {
        let (doc, _, whole) = page_or_editing_data("threaded.ai", &bytes, Some(&pdf), &opts, 0, read).unwrap();
        assert!(whole, "{page}: the document, not a page");
        let got = outline_boxes(&doc);
        assert_eq!(got.len(), want.len(), "{page}: {got:?} {want:?}");
        for (g, w) in got.iter().zip(&want) {
            let off = [g.x0 - w.x0, g.y0 - w.y0, g.x1 - w.x1, g.y1 - w.y1];
            assert!(off.iter().fold(0.0_f64, |most, d| most.max(d.abs())) < 0.01, "{page}: {g:?} {w:?}");
        }
    }
}

/// Threaded type of a VectorCraft document that a file carries, set in a font the document keeps,
/// places as outlines in that font. Text its first frame has no room for shows in the next one.
#[test]
fn a_vectorcraft_documents_threaded_type_places_as_outlines_in_its_carried_font() {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (full, a, b) = thread_with_carried_font(&story);
    let first = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), imported_frame(&full, a));
    assert!(first.overflow, "the first frame has no room for its text in the carried font");
    let mut flowed = full.clone();
    load::initialize_file_threads(&mut flowed, false, true);
    check_places_outlines_of(full, &flowed, [a, b]);
    check_places_outlines_of(flowed.clone(), &flowed, [a, b]);
}

/// Threaded type whose frames each keep a font of their own places as outlines with each frame's
/// text in its font, though the first frame has room for more.
#[test]
fn threaded_type_places_as_outlines_with_each_frames_text_in_its_own_font() {
    let (doc, a, b) = thread_with_two_subsets("X\n", "iiii", 700.0);
    check_places_outlines_of(doc.clone(), &doc, [a, b]);
}

/// Two threaded frames that each keep their own subset of one font, `X` and `H i`, the first with
/// room for one of its two lines.
fn full_thread_with_two_subsets() -> (Document, NodeId, NodeId) {
    let (mut doc, a, b) = thread_with_two_subsets("X\nX", "iiii", 700.0);
    for id in [a, b] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        t.area.first_baseline = vectorcraft_doc::FirstBaseline::Fixed;
        t.area.first_baseline_min = 20.0;
        t.runs[0].style.leading = Some(100.0);
    }
    let first = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), imported_frame(&doc, a));
    assert!(first.overflow, "the first frame has no room for its second line");
    (doc, a, b)
}

/// The id of the face that frame `id` of `doc` keeps for its type.
fn kept_face(doc: &Document, id: NodeId) -> u32 {
    let faces = vectorcraft_text::FontDb::global().file_faces(imported_frame(doc, id));
    faces[0].as_ref().unwrap().id()
}

/// Text that moves to the next frame of a thread places as outlines in the subset of the frame it
/// comes from, beside text in the next frame's own subset of the same font.
#[test]
fn text_that_flows_to_a_frame_with_another_subset_places_as_outlines_in_its_own() {
    let (doc, a, b) = full_thread_with_two_subsets();
    let faces = [a, b].map(|id| kept_face(&doc, id));
    assert_ne!(faces[0], faces[1]);
    let mut shown = doc.clone();
    for (id, parts) in [(a, vec![("X\n", faces[0])]), (b, vec![("X", faces[0]), ("iiii", faces[1])])] {
        let NodeKind::Text(t) = &mut shown.node_mut(id).unwrap().kind else { panic!("not text") };
        let style = t.runs[0].style.clone();
        let run = |(text, face)| vectorcraft_doc::TextRun::new(text, vectorcraft_doc::CharStyle { file_font_id: Some(face), ..style.clone() });
        t.runs = parts.into_iter().map(run).collect();
        t.file_fonts = None;
        t.first_para_continues = false;
    }
    check_places_outlines_of(doc, &shown, [a, b]);
}

/// A frame that stays type after its thread flowed is bound to the subset that draws its text, and
/// its runs name no face, which a saved document can't hold.
#[test]
fn type_left_after_its_thread_flowed_is_bound_to_the_subset_that_draws_it() {
    let (mut doc, a, b) = full_thread_with_two_subsets();
    let [first, second] = [a, b].map(|id| kept_face(&doc, id));
    let flowed = load::reflow_threads_out_of_room(&mut doc);
    let named = |doc: &Document, id| imported_frame(doc, id).runs.iter().map(|r| (r.text.clone(), r.style.file_font_id)).collect::<Vec<_>>();
    assert_eq!(named(&doc, a), [("X\n".to_string(), Some(first))]);
    assert_eq!(named(&doc, b), [("X".to_string(), Some(first)), ("iiii".to_string(), Some(second))]);

    load::bind_type_left_in_flow(&mut doc, &flowed);
    assert_eq!(named(&doc, a), [("X\n".to_string(), None)]);
    assert_eq!(kept_face(&doc, a), first, "the first frame keeps its subset");
    // Neither subset draws all of the second frame's type.
    let last = imported_frame(&doc, b);
    assert_eq!(last.plain_text(), "Xiiii");
    assert_eq!(last.runs.iter().find_map(|r| r.style.file_font_id), None);
    assert!(last.file_fonts_in_use().is_empty());

    // A frame whose text all names its own subset is bound to it, not to the thread's first one that
    // covers the text too.
    let (mut doc, a, b) = thread_with_two_subsets("i\nH\n", "iiii", 700.0);
    let own = kept_face(&doc, b);
    assert_ne!(kept_face(&doc, a), own);
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.area.first_baseline = vectorcraft_doc::FirstBaseline::Fixed;
    t.area.first_baseline_min = 20.0;
    t.runs[0].style.leading = Some(100.0);
    let flowed = load::reflow_threads_out_of_room(&mut doc);
    assert_eq!(imported_frame(&doc, a).plain_text(), "i\n");
    // The frame holds only the text that names its own subset.
    let NodeKind::Text(t) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
    t.runs.retain(|r| r.style.file_font_id == Some(own));
    assert_eq!(t.plain_text(), "iiii");
    load::bind_type_left_in_flow(&mut doc, &flowed);
    assert_eq!(kept_face(&doc, b), own);
}

/// A paragraph that two frames share takes the style of the first frame's part when the thread
/// flows. Text whose font that changes flows and is drawn in the subset the file carries for its new
/// font, so what a frame has no room for in that subset shows in the next one.
#[test]
fn text_restyled_as_its_thread_flows_takes_the_subset_of_its_new_font() {
    let (first_part, second_part) = ("wide letters fill the frame ".repeat(3), "letters ".repeat(40));
    let (doc, a, b) = thread_with_carried_font(&first_part);
    let (style, font) = (imported_frame(&doc, a).runs[0].style.clone(), imported_frame(&doc, a).file_fonts_in_use()[0].clone());
    let mut s = Session::new();
    s.add_document(doc, None);
    let c = NodeId(s.execute("text.thread.add", &json!({"from": b.0, "at": [400, 10]})).unwrap()["id"].as_u64().unwrap());
    let mut doc = (*s.doc().unwrap().doc).clone();
    let images = doc.images.clone();
    let db = vectorcraft_text::FontDb::global();
    let other = vectorcraft_doc::CharStyle { font_family: "Zyxwvu Other".into(), ..style.clone() };
    for (id, text, name, style) in [(a, first_part.as_str(), "First", &style), (b, second_part.as_str(), "Second", &other), (c, "", "Second", &other)]
    {
        if id != c {
            doc.para_styles.push(serde_json::from_value(json!({"name": name, "char_attrs": {"font_family": style.font_family}})).unwrap());
        }
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        t.runs = vec![vectorcraft_doc::TextRun::new(text, style.clone())];
        t.set_all_paras(vectorcraft_doc::ParaStyle { style_name: Some(name.into()), ..Default::default() });
        t.file_fonts = (id == a).then(|| Box::new(vectorcraft_doc::FileFonts::new(vec![font.clone()], text)));
        assert!(db.bind_file_fonts(t, |key| images.get(key)));
    }
    let carried = kept_face(&doc, a);

    load::reflow_threads_out_of_room(&mut doc);
    let frames = [a, b, c].map(|id| imported_frame(&doc, id));
    assert_eq!(frames.map(|t| t.plain_text()).concat(), format!("{first_part}{second_part}"));
    for t in frames {
        assert!(!t.plain_text().is_empty(), "each frame shows some of the text");
        for r in &t.runs {
            assert_eq!((&r.style.font_family, r.style.file_font_id), (&font.family, Some(carried)), "{:?}", r.text);
        }
    }
    for t in &frames[..2] {
        assert!(!vectorcraft_text::layout(db, t).overflow, "a frame before the last has room for its text");
    }
}

/// Type of the editing data outlined keeps its transparency, opacity mask and effects, and is
/// shown and locked as the type was.
#[test]
fn outlined_type_of_the_editing_data_keeps_its_transparency_and_effects() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let id = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap()["id"].as_u64().unwrap());
    let mut doc = s.doc().unwrap().doc.as_ref().clone();
    let shadow = vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true };
    {
        let t = doc.node_mut(id).unwrap();
        t.opacity = 0.5;
        t.blend = vectorcraft_color::BlendMode::Multiply;
        t.isolate = true;
        t.locked = true;
        t.name = Some("Title".into());
        t.appearance.effects = vec![shadow.clone()];
    }
    let opts = LoadOptions { text_as: vectorcraft_pdf::TextAs::Outlines, ..Default::default() };
    let (doc, _) = load::outlined_if_asked(doc, vec![], &opts);
    let mut outlines = vec![];
    doc.walk(|n| {
        if n.extras().type_outlines {
            outlines.push(n.clone());
        }
    });
    let [o] = &outlines[..] else { panic!("one group of outlines: {outlines:?}") };
    assert_eq!((o.opacity, o.blend, o.isolate), (0.5, vectorcraft_color::BlendMode::Multiply, true));
    assert_eq!(o.appearance.effects, [shadow]);
    assert!(o.locked && o.visible);
    assert_eq!(o.name.as_deref(), Some("Title"));
}

/// Type of the editing data on a perspective plane, outlined: clipping type keeps the region it
/// clips to on the canvas, and other type keeps its place on the plane.
#[test]
fn outlined_type_in_perspective_of_the_editing_data_clips_and_draws_as_it_did() {
    use craft_geom::Shape;
    use vectorcraft_render::effects;

    let (mut s, rect) = crate::tests_persp_select::persp_session();
    let mut text = |y: f64| {
        let id = s.execute("text.create", &json!({"x": 430, "y": y, "text": "HELLO", "size": 48})).unwrap()["id"].as_u64().unwrap();
        s.execute("perspective.attach", &json!({"ids": [id], "plane": "right"})).unwrap();
        id
    };
    let (clip, drawn) = (text(400.0), text(300.0));
    let mask = s.execute("object.clippingMask.make", &json!({"ids": [rect.0, clip]})).unwrap()["id"].as_u64().unwrap();
    let doc = s.doc().unwrap().doc.as_ref().clone();
    let region = |d: &vectorcraft_doc::Document| effects::clip_outline(d.node(NodeId(mask)).unwrap()).unwrap().0.bounding_box();
    let want = region(&doc);
    let place = effects::bake_document(&doc).unwrap().node(NodeId(drawn)).unwrap().geometric_bounds().unwrap();
    let opts = LoadOptions { text_as: vectorcraft_pdf::TextAs::Outlines, ..Default::default() };
    let (doc, _) = load::outlined_if_asked(doc, vec![], &opts);
    let mut on_plane = vec![];
    doc.walk(|n| {
        assert!(!matches!(n.kind, NodeKind::Text(_)), "outlined");
        if n.geometric_bounds().is_some_and(|b| (b.x0 - place.x0).abs() < 1e-6 && (b.y1 - place.y1).abs() < 1e-6) {
            on_plane.push(n.id);
        }
    });
    assert!(!on_plane.is_empty(), "the outlines at {place:?}");
    let got = region(&doc);
    let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
    assert!(off.iter().all(|d| d.abs() < 0.01), "{got:?}, clipped to {want:?}");
}

/// Type in a clipping repeat that makes more objects than live evaluation allows stays type, and one
/// warning tells so.
#[test]
fn outlined_type_in_a_clipping_repeat_past_the_object_limit_stays_type_with_a_warning() {
    let _fonts = crate::adding_fonts();
    let clip = crate::tests_typeclip::type_clips().into_iter().find(|c| c.name.contains("repeat")).unwrap();
    let doc = clip.session.doc().unwrap().doc.as_ref().clone();
    let opts = LoadOptions { text_as: vectorcraft_pdf::TextAs::Outlines, ..Default::default() };
    let (doc, warnings) = vectorcraft_doc::live::with_generation_budget(1, || load::outlined_if_asked(doc, vec![], &opts));
    assert_eq!(warnings, ["type in a clipping path that makes too many objects was not converted to outlines"]);
    let mut types = 0;
    doc.walk(|n| types += usize::from(matches!(n.kind, NodeKind::Text(_))));
    assert_eq!(types, 1, "the repeat keeps its type");
}

/// Clipping type of the editing data, outlined: the group or layer it clips looks as it did, its
/// underline, strikethrough, color glyph art, strokes and frame left out of the region it clips to,
/// and the layer's ruler guides stay last.
#[test]
fn outlined_clipping_type_of_the_editing_data_keeps_its_region_and_paint() {
    use crate::tests_typeclip::{TypeClip, as_clipping_layer, picture, same_look, type_clips};

    let _fonts = crate::adding_fonts();
    let opts = LoadOptions { text_as: vectorcraft_pdf::TextAs::Outlines, ..Default::default() };
    let mut wrong = vec![];
    for TypeClip { name, session: s, mask } in type_clips() {
        for layer in [false, true] {
            let mut doc = Document::clone(&s.doc().unwrap().doc);
            let guide = layer.then(|| as_clipping_layer(&mut doc, mask));
            let mut type_id = None;
            doc.walk(|n| type_id = type_id.or(matches!(n.kind, NodeKind::Text(_)).then_some(n.id)));
            doc.node_mut(type_id.unwrap()).unwrap().locked = true;
            let before = picture(&doc);
            let (doc, _) = load::outlined_if_asked(doc, vec![], &opts);
            doc.walk(|n| assert!(!matches!(n.kind, NodeKind::Text(_)), "{name}: outlined"));
            vectorcraft_testkit::invariants::check_document(&doc).unwrap();
            if name.contains("in None") {
                let mut locked = false;
                doc.walk(|n| locked |= n.is_clipping_path() && n.locked);
                assert!(locked, "{name}: the clipping path stays locked");
            }
            if layer {
                assert_eq!(doc.layers[0].children().unwrap().last().map(|n| n.id), guide, "{name}: the ruler guide stays last");
            }
            wrong.extend(same_look(&format!("{name}, layer {layer}"), &before, &picture(&doc)).err());
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Threaded type of the editing data, its story all in its first frame as the editing data gives
/// it, outlined: each frame's outlines show the text that flows into it.
#[test]
fn outlined_threaded_type_of_the_editing_data_shows_the_text_of_every_frame() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let story = "The quick brown fox jumps over the lazy dog and keeps running far beyond the first frame. ".repeat(4);
    let a =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    // As the editing data gives it: the first frame holds the story, the second nothing yet.
    let mut doc = s.doc().unwrap().doc.as_ref().clone();
    let runs = |id: u64| match &doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.runs.clone(),
        _ => panic!("area type"),
    };
    let (shown, flowed) = (runs(a), runs(b));
    let empty: Vec<_> = flowed.iter().take(1).map(|r| vectorcraft_doc::TextRun { text: String::new(), ..r.clone() }).collect();
    for (id, put) in [(a, [shown, flowed].concat()), (b, empty)] {
        if let NodeKind::Text(t) = &mut doc.node_mut(NodeId(id)).unwrap().kind {
            t.runs = put;
            t.cached_bounds = None;
            t.cached_baselines.clear();
        }
    }
    let opts = LoadOptions { text_as: vectorcraft_pdf::TextAs::Outlines, ..Default::default() };
    let (doc, _) = load::outlined_if_asked(doc, vec![], &opts);
    let mut right = 0;
    doc.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && n.geometric_bounds().is_some_and(|r| r.x0 >= 190.0) {
            right += 1;
        }
    });
    assert!(right > 0, "the second frame's text is outlined where it flows");
    assert!(doc.text_threads.is_empty(), "outlined frames are in no thread: {:?}", doc.text_threads);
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

/// `data` as ASCII85, up to the `~>`.
fn ascii85(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(4) {
        let mut x = chunk.iter().enumerate().fold(0u32, |v, (i, b)| v | u32::from(*b) << (24 - 8 * i));
        let mut d = [0u8; 5];
        for c in d.iter_mut().rev() {
            *c = (x % 85) as u8 + b'!';
            x /= 85;
        }
        out.extend(d.iter().take(chunk.len() + 1).map(|c| char::from(*c)));
    }
    out.push_str("~>");
    out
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

/// The texts in the first layer.
fn texts(s: &Session) -> Vec<String> {
    let art = s.doc().unwrap().doc.layers[0].children().unwrap();
    art.iter().filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some(t.plain_text()) } else { None }).collect()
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

/// Two threaded frames whose story is set in a wide font the file carries for the first frame.
fn thread_with_carried_font(story: &str) -> (Document, NodeId, NodeId) {
    thread_with_named_carried_font(story, "Zyxwvu Carried")
}

fn thread_with_named_carried_font(story: &str, family: &str) -> (Document, NodeId, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let a =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    let mut doc = (*s.doc().unwrap().doc).clone();
    let (a, b) = (NodeId(a), NodeId(b));
    // Glyphs twice as wide as most fonts draw them.
    let mut chars: Vec<char> = story.chars().collect();
    chars.sort_unstable();
    chars.dedup();
    let glyphs: Vec<vectorcraft_text::FileGlyph> = chars
        .iter()
        .map(|&ch| vectorcraft_text::FileGlyph {
            ch,
            outline: kurbo::Shape::to_path(&kurbo::Rect::new(50.0, 0.0, 950.0, 700.0), 0.1),
            advance: 1000.0,
        })
        .collect();
    let style = "Regular";
    let info = vectorcraft_text::FileFontInfo {
        family: family.into(),
        style: style.into(),
        postscript: format!("{}-Regular", family.replace(' ', "")),
        ascent: 800.0,
        descent: -200.0,
        fs_type: None,
    };
    let blob = vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, vectorcraft_text::build_file_font(&info, &glyphs).unwrap());
    doc.images.insert("carried".into(), blob);
    let images = std::mem::take(&mut doc.images);
    let db = vectorcraft_text::FontDb::global();
    for id in [a, b] {
        let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) else { panic!("not text") };
        for r in &mut t.runs {
            (r.style.font_family, r.style.font_style) = (family.into(), style.into());
        }
        if id == a {
            let font = vectorcraft_doc::FileFont { family: family.into(), style: style.into(), key: "carried".into() };
            t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font], &t.plain_text())));
            assert!(db.bind_file_fonts(t, |k| images.get(k)));
        }
    }

    (with_bound_images(doc, images, &[a]), a, b)
}

/// `doc` with `images`, whose fonts its threaded type is bound to, put back. Type holds only a weak
/// reference to a font that its image resource owns, so a document returned without the images its
/// type was bound through would draw in a substitute. `bound` lists the frames bound to such fonts.
fn with_bound_images(mut doc: Document, images: std::collections::BTreeMap<String, vectorcraft_doc::ImageBlob>, bound: &[NodeId]) -> Document {
    doc.images = images;
    for id in bound {
        let t = imported_frame(&doc, *id);
        let faces = vectorcraft_text::FontDb::global().file_faces(t);
        assert_eq!(faces.iter().flatten().count(), t.runs.len(), "each run of frame {id:?} draws in a font the document carries");
        for font in t.file_fonts_in_use() {
            let owned = doc.images[&font.key].file_font.lock().unwrap().as_ref().map(|face| face.id());
            let drawn = t.file_fonts.as_ref().and_then(|fonts| fonts.face(&font.key)).map(|face| face.id());
            assert!(owned.is_some(), "the document owns the font {}", font.key);
            assert_eq!(drawn, owned, "frame {id:?} draws in the document's font {}", font.key);
        }
    }
    doc
}

fn imported_frame(doc: &Document, id: NodeId) -> &vectorcraft_doc::TextObject {
    match &doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t,
        _ => panic!("not text"),
    }
}

/// Runs in a frame without a binding fit as they would with the same font bound on every frame.
#[test]
fn a_threaded_story_in_a_font_the_file_carries_flows_and_stays_in_it() {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (mut doc, a, b) = thread_with_carried_font(&story);
    let font = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let images = doc.images.clone();
    let db = vectorcraft_text::FontDb::global();
    for (id, part) in [(a, &story[..5]), (b, &story[5..])] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        let style = t.runs[0].style.clone();
        t.runs = vec![vectorcraft_doc::TextRun::new(part, style)];
        if id == a {
            t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font.clone()], part)));
            assert!(db.bind_file_fonts(t, |k| images.get(k)));
        }
    }
    let mut fully_bound = doc.clone();
    let NodeKind::Text(t) = &mut fully_bound.node_mut(b).unwrap().kind else { panic!("not text") };
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font], &t.plain_text())));
    assert!(db.bind_file_fonts(t, |k| images.get(k)));
    load::initialize_file_threads(&mut fully_bound, false, true);
    load::initialize_file_threads(&mut doc, false, true);

    let (first, second) = (imported_frame(&doc, a), imported_frame(&doc, b));
    assert_eq!(first.plain_text(), imported_frame(&fully_bound, a).plain_text(), "the same face fits both versions of the story");
    assert_eq!(format!("{}{}", first.plain_text(), second.plain_text()), story);
    for t in [first, second] {
        assert!(!t.plain_text().is_empty());
        assert!(!t.file_fonts_in_use().is_empty(), "each frame is drawn in the carried font: {:?}", t.plain_text());
        assert!(t.runs.iter().all(|r| r.style.file_font_id.is_none()));
        let laid = vectorcraft_text::layout(db, t);
        // The caches are measured in the faces the frame is drawn in.
        assert_eq!(t.cached_baselines, laid.baselines(), "{:?}", t.plain_text());
        assert_eq!(t.cached_ink.map(|(b, _)| b), Some(laid.bounds), "{:?}", t.plain_text());
        assert!(laid.glyphs.iter().all(|g| db.is_file_font(g.font_id)), "{:?}", t.plain_text());
    }
    // The first frame holds what fits it in the carried font, measured in that font.
    assert!(!vectorcraft_text::layout(db, first).overflow, "{:?}", first.plain_text());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_document_folder_font_does_not_replace_a_threads_embedded_font() {
    use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font};

    let family = "Thread Folder Precedence Fixture";
    let story = "wide letters fill the frame ".repeat(6);
    let (mut expected, a, b) = thread_with_named_carried_font(&story, family);
    let mut doc = expected.clone();
    load::initialize_file_threads(&mut expected, false, true);
    let parts = [a, b].map(|id| imported_frame(&expected, id).plain_text());

    let dir = vectorcraft_testkit::temp_dir("thread-font-folder-precedence");
    let path = dir.join("Folder.ttf");
    let info = FileFontInfo { family: family.into(), style: "Regular".into(), ..Default::default() };
    let outline = kurbo::Shape::to_path(&kurbo::Rect::new(50.0, 0.0, 250.0, 700.0), 0.1);
    std::fs::write(&path, build_file_font(&info, &[FileGlyph { ch: 'x', outline, advance: 300.0 }]).unwrap()).unwrap();
    let _fonts = crate::adding_fonts();
    let db = FontDb::global();
    // Open documents count their font users from 1.
    let user = u64::MAX;
    assert!(db.use_document_fonts(user, db.read_unloaded_file(&path, u64::MAX).faces));
    std::fs::remove_file(path).unwrap();

    load::initialize_file_threads(&mut doc, false, true);
    let actual = [a, b].map(|id| imported_frame(&doc, id).plain_text());
    let mut session = Session::new();
    session.add_document(doc, None);
    let fonts = session.execute("text.fonts", &json!({})).unwrap();
    db.release_document_fonts(user);

    assert_eq!(actual, parts);
    let row = fonts.as_array().unwrap().iter().find(|f| f["family"] == family).unwrap();
    assert_eq!(row["missingGlyphs"], 0, "{row}");
}

/// A native save of an imported thread keeps its frame breaks and carried font on reopen.
#[test]
fn an_imported_thread_reopens_in_its_carried_font_after_a_native_save() {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (mut doc, a, b) = thread_with_carried_font(&story);
    let font = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    load::initialize_file_threads(&mut doc, false, true);
    let parts = [a, b].map(|id| imported_frame(&doc, id).plain_text());

    let mut without_carrying = doc.clone();
    crate::cmd::threads::reflow(&Document::new(1.0, 1.0), &mut without_carrying);
    assert_ne!(imported_frame(&without_carrying, a).plain_text(), parts[0], "reflow alone changes the first frame break");

    let mut s = Session::new();
    s.add_document(doc, None);
    let saved = s.execute("document.serialize", &json!({"format": "vectorcraft", "preview": false})).unwrap();
    s.execute("document.open", &json!({"name": "carried.vectorcraft", "dataBase64": saved["dataBase64"]})).unwrap();

    let doc = &s.doc().unwrap().doc;
    let db = vectorcraft_text::FontDb::global();
    for (id, part) in [a, b].into_iter().zip(parts) {
        let t = imported_frame(doc, id);
        assert_eq!(t.plain_text(), part);
        assert_eq!(t.file_fonts_in_use(), std::slice::from_ref(&font), "{part:?}");
        let laid = vectorcraft_text::layout(db, t);
        assert!(!laid.glyphs.is_empty(), "{part:?}");
        assert!(laid.glyphs.iter().all(|g| db.is_file_font(g.font_id)), "{part:?}");
    }
}

/// Text Wrap shapes rebuilt after the type is measured reflow an imported thread in its carried font.
#[test]
fn an_imported_thread_keeps_its_carried_font_when_wrap_shapes_change_after_measuring() {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (doc, a, b) = thread_with_carried_font(&story);
    let mut s = Session::new();
    s.add_document(doc, None);
    let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 70, "height": 30})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [r]})).unwrap();
    s.execute("object.textWrap.make", &json!({})).unwrap();
    let mut doc = (*s.doc().unwrap().doc).clone();
    // The wrap edit reflowed the story: bind the carried font to the first frame's new text, as
    // an import does.
    let images = doc.images.clone();
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    let font = vectorcraft_doc::FileFont { family: "Zyxwvu Carried".into(), style: "Regular".into(), key: "carried".into() };
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font], &t.plain_text())));
    assert!(vectorcraft_text::FontDb::global().bind_file_fonts(t, |k| images.get(k)));
    // The story flows first as if the file saved no wrap shapes for the first frame.
    assert!(!t.wrap.is_empty(), "the rectangle wraps the first frame");
    t.wrap.clear();
    load::initialize_file_threads(&mut doc, false, true);
    let unwrapped = imported_frame(&doc, a).plain_text();
    assert!(!imported_frame(&doc, a).file_fonts_in_use().is_empty());

    assert!(crate::cmd::textwrap::refresh_after_measurement(&mut doc).is_none());

    assert!(!imported_frame(&doc, a).wrap.is_empty(), "the wrap shapes were rebuilt");
    let wrapped = imported_frame(&doc, a).plain_text();
    assert!(wrapped.len() < unwrapped.len(), "the wrap takes room from the first frame: {wrapped:?} {unwrapped:?}");
    let db = vectorcraft_text::FontDb::global();
    for id in [a, b] {
        let t = imported_frame(&doc, id);
        if t.plain_text().is_empty() {
            continue;
        }
        assert!(!t.file_fonts_in_use().is_empty(), "{:?}", t.plain_text());
        let laid = vectorcraft_text::layout(db, t);
        assert!(laid.glyphs.iter().all(|g| db.is_file_font(g.font_id)), "{:?}", t.plain_text());
    }
    assert_eq!(format!("{}{}", imported_frame(&doc, a).plain_text(), imported_frame(&doc, b).plain_text()), story);
}

/// Frames in a carried font leave their thread when they are placed, which keeps their text and font;
/// in an installed font they stay threaded.
#[test]
fn placed_threads_in_a_carried_font_become_separate_frames() {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (mut doc, a, b) = thread_with_carried_font(&story);
    load::initialize_file_threads(&mut doc, false, true);
    assert!(!imported_frame(&doc, a).file_fonts_in_use().is_empty());
    let nodes: Vec<_> = doc.layers[0].children().unwrap().iter().map(|n| (**n).clone()).collect();

    assert!(imported_frame(&doc, b).first_para_continues, "the second frame starts inside the paragraph");

    let (copies, threads) = crate::cmd::place::copies(&mut Document::new(600.0, 300.0), &nodes, &doc.text_threads);
    assert!(threads.is_empty(), "{threads:?}");
    let continues = |node: &Node| matches!(&node.kind, NodeKind::Text(t) if t.first_para_continues);
    assert!(!copies.iter().any(|copy| continues(copy)), "each separate frame starts a paragraph");

    let mut installed = nodes;
    for node in &mut installed {
        let NodeKind::Text(t) = &mut node.kind else { panic!("not text") };
        t.file_fonts = None;
    }
    let (copies, threads) = crate::cmd::place::copies(&mut Document::new(600.0, 300.0), &installed, &[vec![a, b]]);
    assert_eq!(threads, [copies.iter().map(|n| n.id).collect::<Vec<_>>()]);
}

/// A thread in a carried font whose frames did not change is left as it is by a reflow.
#[test]
fn an_unchanged_thread_in_a_carried_font_is_left_alone_by_reflow() {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (mut doc, a, b) = thread_with_carried_font(&story);
    load::initialize_file_threads(&mut doc, false, true);
    let before = doc.clone();

    crate::cmd::fileio::reflow_threads_keeping_file_fonts(&before, &mut doc);

    for id in [a, b] {
        assert!(std::ptr::eq(before.node(id).unwrap(), doc.node(id).unwrap()), "frame {id:?} was rebuilt");
    }
    assert_eq!(doc.text_threads, before.text_threads);
}

/// A session with a story opened in two frames in the wide font its file carries, the frames, and the
/// text each holds.
fn session_with_carried_thread() -> (Session, [NodeId; 2], [String; 2]) {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (mut doc, a, b) = thread_with_carried_font(&story);
    load::initialize_file_threads(&mut doc, false, true);
    let parts = [a, b].map(|id| imported_frame(&doc, id).plain_text());
    assert_eq!(parts.concat(), story);
    let mut s = Session::new();
    s.add_document(doc, None);
    assert_in_carried_font(&s, [a, b], &parts);
    (s, [a, b], parts)
}

/// Each of `frames` holds its text of `parts` and draws all of it in the font the file carries.
fn assert_in_carried_font(s: &Session, frames: [NodeId; 2], parts: &[String; 2]) {
    let doc = &s.doc().unwrap().doc;
    for (id, part) in frames.into_iter().zip(parts) {
        assert_eq!(&imported_frame(doc, id).plain_text(), part, "frame {id:?}");
        assert_frame_in_carried_font(imported_frame(doc, id));
    }
}

fn assert_frame_in_carried_font(t: &vectorcraft_doc::TextObject) {
    let keys: Vec<&str> = t.file_fonts_in_use().iter().map(|f| f.key.as_str()).collect();
    assert_eq!(keys, ["carried"], "{:?}", t.plain_text());
    for r in &t.runs {
        assert_eq!(r.style.file_font_id, None, "{:?}", r.text);
    }
    let db = vectorcraft_text::FontDb::global();
    let laid = vectorcraft_text::layout(db, t);
    assert!(!laid.glyphs.is_empty(), "{:?}", t.plain_text());
    for g in &laid.glyphs {
        assert!(db.is_file_font(g.font_id), "{:?}", t.plain_text());
    }
    assert_eq!(t.cached_ink.map(|(b, _)| b), Some(laid.bounds), "{:?}", t.plain_text());
}

/// None of the type in frame `id` draws in a font the file carries.
fn assert_frame_in_named_font(doc: &Document, id: NodeId) {
    let db = vectorcraft_text::FontDb::global();
    let laid = vectorcraft_text::layout(db, imported_frame(doc, id));
    assert!(!laid.glyphs.is_empty(), "frame {id:?}");
    for g in &laid.glyphs {
        assert!(!db.is_file_font(g.font_id), "frame {id:?}");
    }
}

fn run_on(s: &mut Session, ids: &[NodeId], cmd: &str, params: &Value) {
    let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    s.execute(cmd, params).unwrap();
}

/// Moving a frame leaves the lines and the font of the thread as the file has them, and the other
/// frame as the same node. So do undo and redo.
#[test]
fn moving_a_frame_keeps_a_thread_in_its_carried_font() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    for (id, other) in [(a, b), (b, a)] {
        let before = Arc::clone(&s.doc().unwrap().doc);
        run_on(&mut s, &[id], "object.move", &json!({"dx": 7, "dy": 5}));
        assert_in_carried_font(&s, [a, b], &parts);
        assert!(std::ptr::eq(before.node(other).unwrap(), s.doc().unwrap().doc.node(other).unwrap()), "frame {other:?} was rebuilt");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_in_carried_font(&s, [a, b], &parts);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_in_carried_font(&s, [a, b], &parts);
    }
}

/// Each step of a drag shows the thread in the font the file carries, as the finished drag does.
#[test]
fn dragging_a_frame_keeps_a_thread_in_its_carried_font() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.begin_interaction("Move").unwrap();
    for dx in [4, 9] {
        s.preview("object.move", &json!({"dx": dx, "dy": 0})).unwrap();
        assert_in_carried_font(&s, [a, b], &parts);
    }
    s.commit_interaction().unwrap();
    assert_in_carried_font(&s, [a, b], &parts);
}

/// Resizing the second frame keeps the first frame's lines, and both frames draw in the carried font.
#[test]
fn resizing_a_later_frame_keeps_the_lines_before_it_in_the_carried_font() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    run_on(&mut s, &[b], "object.setBounds", &json!({"width": 120}));
    assert_in_carried_font(&s, [a, b], &parts);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_in_carried_font(&s, [a, b], &parts);
}

/// Resizing the middle frame redistributes the tail of the story and keeps the first node shared.
#[test]
fn resizing_the_middle_frame_keeps_an_unchanged_first_frame_shared() {
    let (mut s, [a, b], _) = session_with_carried_thread();
    let c = NodeId(s.execute("text.thread.add", &json!({"from": b.0, "at": [400, 10]})).unwrap()["id"].as_u64().unwrap());
    let before = s.doc().unwrap().doc.as_ref();
    let mut doc = before.clone();
    halve_frame(&mut doc, b);
    let edited = doc.clone();

    crate::cmd::fileio::reflow_edited_threads(before, &mut doc);

    assert!(imported_frame(&doc, b).plain_text().len() < imported_frame(&edited, b).plain_text().len());
    assert!(imported_frame(&doc, c).plain_text().len() > imported_frame(&edited, c).plain_text().len());
    assert_eq!(imported_frame(&doc, a), imported_frame(&edited, a));
    assert!(std::ptr::eq(doc.node(a).unwrap(), edited.node(a).unwrap()), "the first frame was rebuilt");
}

/// An edit of other art leaves the thread's frames as they are.
#[test]
fn an_edit_of_other_art_leaves_a_thread_in_its_carried_font() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    let other = s.execute("shape.rectangle", &json!({"x": 400, "y": 10, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    run_on(&mut s, &[NodeId(other)], "object.move", &json!({"dx": 7, "dy": 5}));
    assert_in_carried_font(&s, [a, b], &parts);
}

/// Deleting a frame pours its text into the frame that stays, in the font the file carries.
#[test]
fn deleting_a_frame_keeps_its_story_in_the_carried_font() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    run_on(&mut s, &[a], "edit.clear", &json!({}));
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(a).is_none(), "the frame is deleted");
    assert_eq!(imported_frame(doc, b).plain_text(), parts.concat());
    assert_frame_in_carried_font(imported_frame(doc, b));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_in_carried_font(&s, [a, b], &parts);
}

/// The text of a deleted frame flows into two frames in the font the file carries: the first of them
/// has room for the text it gets.
#[test]
fn deleting_a_frame_flows_its_text_through_the_others_in_the_carried_font() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    let c = NodeId(s.execute("text.thread.add", &json!({"from": b.0, "at": [400, 10]})).unwrap()["id"].as_u64().unwrap());
    let copied = crate::cmd::threads::copied_stories();
    run_on(&mut s, &[a], "edit.clear", &json!({}));
    assert_eq!(crate::cmd::threads::copied_stories() - copied, 1, "the story flows once");
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(a).is_none(), "the frame is deleted");
    assert_eq!([b, c].map(|id| imported_frame(doc, id).plain_text()).concat(), parts.concat());
    for id in [b, c] {
        assert_frame_in_carried_font(imported_frame(doc, id));
    }
    assert!(!vectorcraft_text::layout(vectorcraft_text::FontDb::global(), imported_frame(doc, b)).overflow);
}

/// Clearing a frame edits the story: the text that fills the frame is set in the font it names, or
/// its substitute, as after the deletion of a part of the frame's text.
#[test]
fn clearing_a_frame_of_a_thread_in_a_carried_font_sets_it_in_the_font_it_names() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    s.execute("text.editRange", &json!({"id": a.0, "start": 0, "end": parts[0].len(), "insert": ""})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!([a, b].map(|id| imported_frame(doc, id).plain_text()).concat(), parts[1]);
    for id in [a, b] {
        assert_frame_in_named_font(doc, id);
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert_in_carried_font(&s, [a, b], &parts);
}

/// A frame whose text an edit of another frame leaves as it was stays in the font the file carries,
/// also when it moves afterwards.
#[test]
fn a_frame_that_keeps_its_text_stays_in_its_carried_font_when_another_is_cleared() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    s.execute("text.editRange", &json!({"id": b.0, "start": 0, "end": parts[1].len(), "insert": ""})).unwrap();
    for _ in 0..2 {
        let doc = &s.doc().unwrap().doc;
        assert_eq!(imported_frame(doc, a).plain_text(), parts[0]);
        assert_eq!(imported_frame(doc, b).plain_text(), "");
        assert_frame_in_carried_font(imported_frame(doc, a));
        run_on(&mut s, &[a], "object.move", &json!({"dx": 7, "dy": 5}));
    }
}

/// Deleting only the type that a frame sets in the carried font edits that type's story, when type
/// in another font stays in the frame.
#[test]
fn deleting_a_frames_type_in_its_carried_font_sets_the_thread_in_the_font_it_names() {
    let (s, [a, b], parts) = session_with_carried_thread();
    let mut before = (*s.doc().unwrap().doc).clone();
    let images = before.images.clone();
    let NodeKind::Text(t) = &mut before.node_mut(a).unwrap().kind else { panic!("not text") };
    let plain = vectorcraft_doc::CharStyle { font_family: "Source Sans 3".into(), ..t.runs[0].style.clone() };
    t.runs[0].text = "wide ".into();
    t.runs.truncate(1);
    t.runs.push(vectorcraft_doc::TextRun::new("plain ", plain));
    let fonts = t.file_fonts.take().unwrap().fonts;
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(fonts, "wide plain ")));
    assert!(vectorcraft_text::FontDb::global().bind_file_fonts(t, |key| images.get(key)));
    let mut doc = before.clone();
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.runs.remove(0);

    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);

    let held = [a, b].map(|id| imported_frame(&doc, id).plain_text());
    assert_eq!(held.concat(), format!("plain {}", parts[1]));
    assert!(held[0].len() > "plain ".len(), "the next frame's text fills the room: {:?}", held[0]);
    for id in [a, b] {
        assert_frame_in_named_font(&doc, id);
    }
}

/// An edit of a frame without type in the carried font leaves the thread's type in that font, also the
/// type that moves into the edited frame.
#[test]
fn an_edit_of_type_in_another_font_keeps_the_carried_font_of_the_thread() {
    let (s, [a, b], parts) = session_with_carried_thread();
    let mut before = (*s.doc().unwrap().doc).clone();
    let NodeKind::Text(t) = &mut before.node_mut(a).unwrap().kind else { panic!("not text") };
    let plain = vectorcraft_doc::CharStyle { font_family: "Source Sans 3".into(), ..t.runs[0].style.clone() };
    t.runs = vec![vectorcraft_doc::TextRun::new("plain plain ", plain)];
    t.file_fonts = None;
    let mut doc = before.clone();
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.runs[0].text = "plain ".into();

    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);

    let held = [a, b].map(|id| imported_frame(&doc, id).plain_text());
    assert_eq!(held.concat(), format!("plain {}", parts[1]));
    assert!(held[0].len() > "plain ".len(), "the next frame's text fills the room: {:?}", held[0]);
    let keys: Vec<&str> = imported_frame(&doc, a).file_fonts_in_use().iter().map(|f| f.key.as_str()).collect();
    assert_eq!(keys, ["carried"], "{:?}", held[0]);
    assert_frame_in_carried_font(imported_frame(&doc, b));
}

/// Typing in a frame sets the thread in the font its runs name, or its substitute, as typing in one
/// type object does. Moving a frame afterwards leaves it there.
#[test]
fn typing_in_a_thread_in_a_carried_font_sets_it_in_the_font_it_names() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    s.execute("text.editRange", &json!({"id": b.0, "start": 0, "end": 0, "insert": "wide "})).unwrap();
    let typed = [a, b].map(|id| imported_frame(&s.doc().unwrap().doc, id).plain_text());
    assert_eq!(typed.concat(), format!("{}wide {}", parts[0], parts[1]));
    assert!(typed[0].len() > parts[0].len(), "the narrower substitute fits more text: {:?}", typed[0]);
    run_on(&mut s, &[a], "object.move", &json!({"dx": 7, "dy": 5}));
    let doc = &s.doc().unwrap().doc;
    assert_eq!([a, b].map(|id| imported_frame(doc, id).plain_text()), typed);
    for id in [a, b] {
        assert_frame_in_named_font(doc, id);
    }
    for _ in 0..2 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert_in_carried_font(&s, [a, b], &parts);
}

/// Setting an installed font on one frame sets that frame in it. The other frame stays in the font
/// the file carries.
#[test]
fn a_font_set_on_one_frame_leaves_the_other_in_its_carried_font() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    s.execute("text.setStyle", &json!({"ids": [a.0], "font": "Source Sans 3"})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let (first, last) = (imported_frame(doc, a), imported_frame(doc, b));
    assert_eq!(first.runs[0].style.font_family, "Source Sans 3");
    assert_eq!(format!("{}{}", first.plain_text(), last.plain_text()), parts.concat());
    let last_run = last.runs.last().unwrap();
    assert_eq!(last_run.style.font_family, "Zyxwvu Carried");
    let keys: Vec<&str> = last.file_fonts_in_use().iter().map(|f| f.key.as_str()).collect();
    assert_eq!(keys, ["carried"], "{:?}", last.plain_text());
}

/// A data set that holds the text a thread shows leaves the thread in the font the file carries, and
/// applying it is no undo step.
#[test]
fn applying_the_shown_data_set_keeps_a_thread_in_its_carried_font() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    s.execute("variable.define", &json!({"name": "Story", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Story", "ids": [a.0]})).unwrap();
    s.execute("dataset.capture", &json!({"name": "Shown"})).unwrap();
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("dataset.select", &json!({"name": "Shown"})).unwrap();
    assert_in_carried_font(&s, [a, b], &parts);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
}

/// A thread that carries no fonts flows after an edit as [`crate::cmd::threads::reflow`] flows it.
#[test]
fn a_thread_without_carried_fonts_flows_as_before() {
    let (mut before, a, b) = thread_with_carried_font("letters fill the frame in an installed font ".repeat(6).as_str());
    for id in [a, b] {
        let NodeKind::Text(t) = &mut before.node_mut(id).unwrap().kind else { panic!("not text") };
        t.file_fonts = None;
        for r in &mut t.runs {
            r.style.font_family = "Source Sans 3".into();
            r.style.size *= 2.0;
        }
    }
    let (mut plain, mut edited) = (before.clone(), before.clone());
    // Any frame that is another node than before flows its thread.
    for doc in [&mut plain, &mut edited] {
        let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
        t.cached_ink = None;
    }
    crate::cmd::threads::reflow(&before, &mut plain);
    crate::cmd::fileio::reflow_edited_threads(&before, &mut edited);
    assert_ne!(imported_frame(&edited, a).plain_text(), imported_frame(&before, a).plain_text(), "larger type moves text to the next frame");
    for id in [a, b] {
        assert_eq!(imported_frame(&edited, id), imported_frame(&plain, id), "frame {id:?}");
    }
}

/// Giving a restored thread one writing direction flows it in the font its file carries.
#[test]
fn a_thread_turned_to_one_direction_stays_in_its_carried_font() {
    let (s, [a, b], parts) = session_with_carried_thread();
    let mut doc = (*s.doc().unwrap().doc).clone();
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.vertical = true;
    crate::cmd::threads::share_orientation(&mut doc);
    assert!(imported_frame(&doc, b).vertical);
    assert_eq!([a, b].map(|id| imported_frame(&doc, id).plain_text()).concat(), parts.concat());
    for id in [a, b] {
        assert_frame_in_carried_font(imported_frame(&doc, id));
    }
}

/// Giving a restored thread one writing direction uses the named font or its substitute when a
/// frame has no binding for that font.
#[test]
fn a_thread_turned_to_one_direction_with_an_unbound_frame_stays_in_the_named_font() {
    let (s, [a, b], parts) = session_with_carried_thread();
    let mut doc = (*s.doc().unwrap().doc).clone();
    let NodeKind::Text(t) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
    t.vertical = true;
    t.file_fonts = None;

    crate::cmd::threads::share_orientation(&mut doc);

    assert!(!imported_frame(&doc, b).vertical);
    assert_eq!([a, b].map(|id| imported_frame(&doc, id).plain_text()).concat(), parts.concat());
    for id in [a, b] {
        assert_frame_in_named_font(&doc, id);
    }
}

/// Make the area frame `id` half as tall.
fn halve_frame(doc: &mut Document, id: NodeId) {
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
    let vectorcraft_doc::TextKind::Area { frame } = &mut t.kind else { panic!("not area type") };
    frame.transform(craft_geom::Affine::scale_non_uniform(1.0, 0.5));
}

/// Text that an edit moves between frames in the carried font leaves the font database's generation
/// as it was, so every other layout stays valid.
#[test]
fn an_edit_of_a_thread_in_a_carried_font_keeps_other_layouts() {
    // Other tests change the generation this one reads.
    if !crate::tests::in_own_process("cmd::fileio::tests_aiimport::an_edit_of_a_thread_in_a_carried_font_keeps_other_layouts") {
        return;
    }
    let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
    let (s, [a, b], parts) = session_with_carried_thread();
    let before = (*s.doc().unwrap().doc).clone();
    let mut doc = before.clone();
    halve_frame(&mut doc, a);
    let inputs = vectorcraft_text::layout_inputs();
    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);
    assert_eq!(vectorcraft_text::layout_inputs(), inputs);
    let first = imported_frame(&doc, a);
    assert!(first.plain_text().len() < parts[0].len(), "half the frame holds less: {:?}", first.plain_text());
    for id in [a, b] {
        assert_frame_in_carried_font(imported_frame(&doc, id));
    }
}

/// Type that takes the carried font from the paragraph style of the frame before it is measured in
/// that font, as the type that had it from the start.
#[test]
fn type_restyled_into_the_carried_font_as_a_thread_flows_is_measured_in_it() {
    let (s, [a, b], parts) = session_with_carried_thread();
    let story = parts.concat();
    let mut doc = (*s.doc().unwrap().doc).clone();
    for (name, family) in [("Carried", "Zyxwvu Carried"), ("Plain", "Source Sans 3")] {
        let font = json!({"font_family": family, "font_style": "Regular"});
        let mut style = vectorcraft_doc::TextStyleDef::new(name, serde_json::Map::new());
        style.char_attrs = font.as_object().cloned().unwrap();
        doc.para_styles.push(style);
    }
    let images = doc.images.clone();
    for (id, text, name, family) in [(a, &story[..5], "Carried", "Zyxwvu Carried"), (b, &story[5..], "Plain", "Source Sans 3")] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        let mut style = t.runs[0].style.clone();
        style.font_family = family.into();
        t.runs = vec![vectorcraft_doc::TextRun::new(text, style)];
        t.para.style_name = Some(name.into());
        t.file_fonts = None;
        if id == a {
            let font = vectorcraft_doc::FileFont { family: family.into(), style: "Regular".into(), key: "carried".into() };
            t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font], text)));
            assert!(vectorcraft_text::FontDb::global().bind_file_fonts(t, |k| images.get(k)));
        }
    }
    let mut before = doc.clone();
    let NodeKind::Text(t) = &mut before.node_mut(a).unwrap().kind else { panic!("not text") };
    t.para.style_name = Some("Plain".into());

    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);

    for (id, part) in [a, b].into_iter().zip(&parts) {
        let t = imported_frame(&doc, id);
        assert_eq!(&t.plain_text(), part);
        assert_frame_in_carried_font(t);
    }
}

/// A frame that keeps its text can return to the font its file carries after a family change.
#[test]
fn a_restyled_frame_can_return_to_its_carried_font() {
    let (mut doc, a, b) = thread_with_carried_font("wide\nw");
    let font = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    for (id, text) in [(a, "wide\n"), (b, "w")] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        let mut style = t.runs[0].style.clone();
        if id == b {
            // The last paragraph's line is taller than the first frame.
            style.size = 130.0;
        }
        t.runs = vec![vectorcraft_doc::TextRun::new(text, style)];
        t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font.clone()], text)));
    }
    load::initialize_file_threads(&mut doc, false, true);
    for id in [a, b] {
        assert_frame_in_carried_font(imported_frame(&doc, id));
    }

    for family in ["Source Sans 3", font.family.as_str()] {
        let before = doc.clone();
        let NodeKind::Text(t) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
        for r in &mut t.runs {
            r.style.font_family = family.into();
        }

        crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);

        assert_eq!(imported_frame(&doc, a).plain_text(), "wide\n");
        assert_eq!(imported_frame(&doc, b).plain_text(), "w");
        if family == "Source Sans 3" {
            assert_frame_in_named_font(&doc, b);
        }
    }
    for id in [a, b] {
        assert_frame_in_carried_font(imported_frame(&doc, id));
    }
}

/// Give the frames of `parts` their text in the carried font, the first frame's in capitals by its
/// paragraph style. Returns the document as it was before the first frame took that style.
fn style_first_frame_in_capitals(doc: &mut Document, parts: &[(NodeId, &str)]) -> Document {
    let first = parts[0].0;
    for (name, all_caps) in [("Caps", true), ("Plain", false)] {
        let mut style = vectorcraft_doc::TextStyleDef::new(name, serde_json::Map::new());
        style.char_attrs.insert("all_caps".into(), json!(all_caps));
        doc.para_styles.push(style);
    }
    let images = doc.images.clone();
    for &(id, text) in parts {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        let style = vectorcraft_doc::CharStyle { all_caps: id == first, font_family: "Zyxwvu Carried".into(), ..t.runs[0].style.clone() };
        t.runs = vec![vectorcraft_doc::TextRun::new(text, style)];
        let name = if id == first { "Caps" } else { "Plain" };
        t.set_all_paras(vectorcraft_doc::ParaStyle { style_name: Some(name.into()), ..Default::default() });
        let font = vectorcraft_doc::FileFont { family: "Zyxwvu Carried".into(), style: "Regular".into(), key: "carried".into() };
        t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font], text)));
        assert!(vectorcraft_text::FontDb::global().bind_file_fonts(t, |k| images.get(k)));
    }
    crate::cmd::threads::mark_continued(doc);
    let mut before = doc.clone();
    let NodeKind::Text(t) = &mut before.node_mut(first).unwrap().kind else { panic!("not text") };
    t.para.style_name = Some("Plain".into());
    before
}

/// Type that a paragraph style sets in capitals as its thread flows leaves a carried font without
/// them, which covers it as typed: the thread takes the substitute.
#[test]
fn type_restyled_into_capitals_its_carried_font_lacks_takes_the_substitute() {
    let story = format!("WIDE {}", "wide letters fill the frame ".repeat(4));
    let (mut doc, a, b) = thread_with_carried_font(&story);
    let before = style_first_frame_in_capitals(&mut doc, &[(a, &story[..5]), (b, &story[5..])]);

    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);

    assert_eq!([a, b].map(|id| imported_frame(&doc, id).plain_text()).concat(), story);
    for id in [a, b] {
        for r in &imported_frame(&doc, id).runs {
            assert!(r.style.all_caps, "{:?}", r.text);
        }
        assert_frame_in_named_font(&doc, id);
    }
}

/// Three frames in a carried font with the first paragraph restyled in capitals.
fn thread_with_first_paragraph_restyled() -> (Document, Document, [NodeId; 3]) {
    let (doc, a, b) = thread_with_carried_font("WIDE wide letters w");
    let mut s = Session::new();
    s.add_document(doc, None);
    let c = NodeId(s.execute("text.thread.add", &json!({"from": b.0, "at": [400, 10]})).unwrap()["id"].as_u64().unwrap());
    let mut doc = (*s.doc().unwrap().doc).clone();
    // Only the last frame has room for its letter: the first is 60 points tall, the second 100.
    halve_frame(&mut doc, b);
    let NodeKind::Text(t) = &mut doc.node_mut(c).unwrap().kind else { panic!("not text") };
    t.runs[0].style.size = 130.0;
    let before = style_first_frame_in_capitals(&mut doc, &[(a, "WIDE "), (b, "wide letters\n"), (c, "w")]);
    (before, doc, [a, b, c])
}

/// A frame with a paragraph of its own that keeps its text stays in the carried font when a paragraph
/// before it is set in capitals the font lacks.
#[test]
fn a_frame_that_keeps_its_text_stays_in_its_carried_font_when_another_is_restyled() {
    let (before, mut doc, [a, b, c]) = thread_with_first_paragraph_restyled();

    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);

    let held = [a, b, c].map(|id| imported_frame(&doc, id).plain_text());
    assert_eq!(held.concat(), "WIDE wide letters\nw");
    assert_eq!(held[2], "w");
    assert_frame_in_named_font(&doc, a);
    assert_frame_in_carried_font(imported_frame(&doc, c));
}

/// A resized frame uses the substitute even when it keeps its text and styles.
#[test]
fn a_resized_frame_that_keeps_its_text_takes_the_substitute() {
    let (before, mut doc, [_, _, c]) = thread_with_first_paragraph_restyled();
    let NodeKind::Text(t) = &mut doc.node_mut(c).unwrap().kind else { panic!("not text") };
    let vectorcraft_doc::TextKind::Area { frame } = &mut t.kind else { panic!("not area type") };
    frame.transform(craft_geom::Affine::scale_non_uniform(1.0, 0.99));

    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);

    assert_eq!(imported_frame(&doc, c).plain_text(), "w");
    assert_frame_in_named_font(&doc, c);
}

/// A frame that keeps its text and takes a new paragraph style uses the substitute when the story
/// gives up the carried font.
#[test]
fn a_restyled_frame_that_keeps_its_text_takes_the_substitute() {
    let (before, mut doc, [_, b, c]) = thread_with_first_paragraph_restyled();
    // The edited style after the break applies to the paragraph that starts in the last frame.
    let NodeKind::Text(t) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
    let caps = vectorcraft_doc::ParaStyle { style_name: Some("Caps".into()), ..Default::default() };
    t.set_paragraph_styles(vec![t.para.clone(), caps]);

    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);

    let last = imported_frame(&doc, c);
    assert_eq!(last.plain_text(), "w");
    assert_eq!(last.para_at(0).style_name.as_deref(), Some("Caps"));
    assert!(last.runs[0].style.all_caps);
    assert!(last.file_fonts_in_use().is_empty());
}

/// Put the art of `doc`'s first layer in a symbol, and open the symbol for editing on that layer.
fn open_in_symbol(doc: &mut Document) {
    let art = Node::group(doc.alloc_id(), doc.layers[0].children().unwrap().to_vec());
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Threaded".into(), dynamic: false, art: Arc::new(art) });
    doc.symbol_edit = Some(vectorcraft_doc::SymbolEdit {
        symbol: "Threaded".into(),
        layer: doc.layers[0].id,
        instance: None,
        xf: craft_geom::Affine::IDENTITY,
        group: true,
        changed: false,
        back_isolation: None,
        back_layer: None,
    });
}

/// Halve frame `id` of the symbol that `doc` edits, and lay out the editing layer and the stored art
/// as an edit does.
fn halve_frame_in_symbol(doc: &mut Document, id: NodeId) {
    let before = doc.clone();
    halve_frame(doc, id);
    crate::cmd::fileio::reflow_edited_threads(&before, doc);
    assert_ne!(imported_frame(doc, id).plain_text(), imported_frame(&before, id).plain_text(), "half the frame holds less");
    let mut wrap = crate::cmd::textwrap::WrapRefreshBudget::new();
    assert!(crate::cmd::symboledit::sync_text_layout(&before, &before, doc, &mut wrap).unwrap());
}

/// While a symbol is edited, its stored art takes the split and the font of the editing layer.
#[test]
fn a_thread_edited_in_a_symbol_stays_in_its_carried_font_in_the_definition() {
    let (s, [a, b], _) = session_with_carried_thread();
    let mut doc = (*s.doc().unwrap().doc).clone();
    open_in_symbol(&mut doc);
    halve_frame_in_symbol(&mut doc, a);

    let stored = doc.symbols[0].art.children().unwrap();
    assert_eq!(stored.iter().map(|n| n.id).collect::<Vec<_>>(), [a, b]);
    for node in stored {
        let NodeKind::Text(t) = &node.kind else { panic!("not text") };
        assert_eq!(t.plain_text(), imported_frame(&doc, node.id).plain_text());
        assert_frame_in_carried_font(t);
    }
}

/// A symbol's story in more carried fonts than one frame draws in is stored in all of them, as the
/// editing layer shows it, while no frame needs more.
#[test]
fn a_story_in_many_fonts_edited_in_a_symbol_keeps_them_in_the_definition() {
    let most = vectorcraft_doc::text::MAX_FILE_FONTS;
    let (mut doc, a, b, last) = thread_in_many_fonts(most);
    // Line breaks in the first frame's last font fill it, so the story in the wide font starts in the second.
    let images = doc.images.clone();
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.runs.last_mut().unwrap().text.push_str(&"\n".repeat(5));
    let fonts = t.file_fonts.take().unwrap().fonts;
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(fonts, &t.plain_text())));
    assert!(vectorcraft_text::FontDb::global().bind_file_fonts(t, |key| images.get(key)));
    load::initialize_file_threads(&mut doc, false, true);
    let mut s = Session::new();
    s.add_document(doc, None);
    let c = NodeId(s.execute("text.thread.add", &json!({"from": b.0, "at": [400, 10]})).unwrap()["id"].as_u64().unwrap());
    let mut doc = (*s.doc().unwrap().doc).clone();
    open_in_symbol(&mut doc);
    halve_frame_in_symbol(&mut doc, b);

    assert_eq!(imported_frame(&doc, a).file_fonts_in_use().len(), most);
    for id in [b, c] {
        assert!(imported_frame(&doc, id).file_fonts_in_use().contains(&last), "frame {id:?}");
    }
    let stored = doc.symbols[0].art.children().unwrap();
    assert_eq!(stored.len(), 3);
    for node in stored {
        let NodeKind::Text(t) = &node.kind else { panic!("not text") };
        let shown = imported_frame(&doc, node.id);
        assert_eq!(t.plain_text(), shown.plain_text());
        assert_eq!(t.file_fonts_in_use(), shown.file_fonts_in_use(), "{:?}", t.plain_text());
    }
}

/// A frame keeps only the thread's fonts that its final runs use.
#[test]
fn threaded_frames_keep_only_the_carried_fonts_they_use() {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (mut doc, a, b) = thread_with_carried_font(&story);
    let images = doc.images.clone();
    let db = vectorcraft_text::FontDb::global();
    let font = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.runs = vec![vectorcraft_doc::TextRun::new(story, t.runs[0].style.clone())];
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font.clone()], &t.plain_text())));
    assert!(db.bind_file_fonts(t, |k| images.get(k)));
    let mut other = font.clone();
    other.family = "Zyxwvu Other Carried".into();
    let NodeKind::Text(t) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
    let mut style = t.runs[0].style.clone();
    style.font_family = other.family.clone();
    t.runs = vec![vectorcraft_doc::TextRun::new("wide", style)];
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![other.clone()], "wide")));
    assert!(db.bind_file_fonts(t, |k| images.get(k)));

    let mut short = doc.clone();
    let NodeKind::Text(t) = &mut short.node_mut(a).unwrap().kind else { panic!("not text") };
    t.runs = vec![vectorcraft_doc::TextRun::new("wide ", t.runs[0].style.clone())];
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font.clone()], &t.plain_text())));
    assert!(db.bind_file_fonts(t, |k| images.get(k)));
    load::initialize_file_threads(&mut doc, false, true);
    load::initialize_file_threads(&mut short, false, true);

    let first = imported_frame(&doc, a);
    let last = imported_frame(&doc, b);
    assert!(first.runs.iter().all(|r| r.style.font_family == font.family));
    assert_eq!(first.file_fonts_in_use(), [font]);
    assert!(last.plain_text().ends_with("wide"));
    assert!(last.file_fonts_in_use().contains(&other));
    let empty = imported_frame(&short, b);
    assert!(empty.plain_text().is_empty());
    assert!(empty.file_fonts.is_none());
}

/// Create a two-frame story with independently embedded subsets of the same font.
fn thread_with_two_subsets(first_part: &str, second_part: &str, advance: f64) -> (Document, NodeId, NodeId) {
    let (mut doc, a, b) = thread_with_carried_font(first_part);
    let first = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let second = vectorcraft_doc::FileFont { key: "second-subset".into(), ..first.clone() };
    let glyphs: Vec<_> = "H i"
        .chars()
        .map(|ch| vectorcraft_text::FileGlyph {
            ch,
            outline: kurbo::Shape::to_path(&kurbo::Rect::new(50.0, 0.0, advance - 50.0, 700.0), 0.1),
            advance,
        })
        .collect();
    let info = vectorcraft_text::FileFontInfo {
        family: first.family.clone(),
        style: first.style.clone(),
        postscript: "ZyxwvuCarried-Regular".into(),
        ascent: 800.0,
        descent: -200.0,
        fs_type: None,
    };
    let bytes = vectorcraft_text::build_file_font(&info, &glyphs).unwrap();
    doc.images.insert(second.key.clone(), vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, bytes));
    let images = std::mem::take(&mut doc.images);
    let db = vectorcraft_text::FontDb::global();
    for (id, text, font) in [(a, first_part, first), (b, second_part, second)] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        t.runs = vec![vectorcraft_doc::TextRun::new(text, t.runs[0].style.clone())];
        t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font], text)));
        assert!(db.bind_file_fonts(t, |key| images.get(key)));
    }
    (with_bound_images(doc, images, &[a, b]), a, b)
}

/// An empty frame's subset of the same font leaves the story in the one its type is set in, and stays
/// on the frame.
#[test]
fn an_unused_saved_subset_does_not_veto_an_edits_carried_font() {
    let (doc, a, b) = thread_with_two_subsets("Hi", "", 400.0);
    let texts = [a, b].map(|id| imported_frame(&doc, id));
    assert_eq!(texts[1].file_fonts_in_use()[0].key, "second-subset");

    let (_, fonts) = load::fit_in_edited_fonts(&doc, &texts, |_| vec![]);
    assert_eq!(fonts.len(), 1);

    let mut resized = doc.clone();
    halve_frame(&mut resized, a);
    crate::cmd::fileio::reflow_edited_threads(&doc, &mut resized);
    assert_eq!(imported_frame(&resized, a).plain_text(), "Hi");
    assert_frame_in_carried_font(imported_frame(&resized, a));
    let empty = imported_frame(&resized, b);
    assert!(empty.plain_text().is_empty());
    assert_eq!(empty.file_fonts_in_use(), texts[1].file_fonts_in_use());
}

/// An empty first frame that names the story's font by another key leaves the story in it.
#[test]
fn an_empty_frames_other_key_for_the_same_font_leaves_the_story_in_it() {
    let (mut doc, a, b) = thread_with_two_subsets("Hi", "", 400.0);
    let same = doc.images["carried"].clone();
    doc.images.insert("second-subset".into(), same);
    let [last, first] = [a, b].map(|id| imported_frame(&doc, id));
    assert_eq!(first.file_fonts_in_use()[0].key, "second-subset");

    let (_, fonts) = load::fit_in_edited_fonts(&doc, &[first, last], |_| vec![]);
    assert_eq!(fonts.len(), 1);
}

#[test]
fn a_native_thread_reopens_with_each_frames_saved_subset() {
    assert_native_thread_keeps_saved_subsets("X\n", "iiii", 1000.0);
}

#[test]
fn a_native_thread_keeps_different_saved_subsets_that_both_cover_the_story() {
    assert_native_thread_keeps_saved_subsets("Hi\n", "iiii", 400.0);
}

fn assert_native_thread_keeps_saved_subsets(first_part: &str, second_part: &str, advance: f64) {
    let (mut doc, a, b) = thread_with_two_subsets(first_part, second_part, advance);
    let subsets = [a, b].map(|id| imported_frame(&doc, id).file_fonts_in_use()[0].clone());
    // Put the first baseline inside the frame and the second line beyond its bottom.
    for id in [a, b] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        t.area.first_baseline = vectorcraft_doc::FirstBaseline::Fixed;
        t.area.first_baseline_min = 20.0;
        t.runs[0].style.leading = Some(100.0);
    }

    let mut s = Session::new();
    s.add_document(doc, None);
    let saved = s.execute("document.serialize", &json!({"format": "vectorcraft", "preview": false})).unwrap();
    s.execute("document.open", &json!({"name": "subsets.vectorcraft", "dataBase64": saved["dataBase64"]})).unwrap();

    let doc = &s.doc().unwrap().doc;
    let db = vectorcraft_text::FontDb::global();
    for ((id, part), subset) in [(a, first_part), (b, second_part)].into_iter().zip(subsets) {
        let t = imported_frame(doc, id);
        assert_eq!(t.plain_text(), part);
        assert_eq!(t.file_fonts_in_use(), std::slice::from_ref(&subset), "{part:?} keeps its saved subset");
        let bytes = &doc.images[&subset.key].bytes;
        let laid = vectorcraft_text::layout(db, t);
        assert!(!laid.glyphs.is_empty(), "{part:?}");
        for g in laid.glyphs {
            assert!(db.is_file_font(g.font_id), "{part:?}");
            assert_eq!(db.face_by_id(g.font_id).unwrap().file_data(), bytes.as_slice(), "{part:?}");
        }
    }
}

#[test]
fn a_native_thread_keeps_a_partial_subset_when_reflow_leaves_a_frames_text_unchanged() {
    let (mut doc, a, b) = thread_with_two_subsets("HiX", "", 400.0);
    let complete = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let partial = vectorcraft_doc::FileFont { family: "Zyxwvu Partial Carried".into(), style: "Italic".into(), key: "second-subset".into() };
    let NodeKind::Text(last) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
    last.file_fonts = None;

    let images = doc.images.clone();
    let NodeKind::Text(first) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    let base = first.runs[0].style.clone();
    let mut alternate = base.clone();
    alternate.font_family = partial.family.clone();
    alternate.font_style = partial.style.clone();
    // The partial subset has i but lacks X.
    first.runs = vec![vectorcraft_doc::TextRun::new("H", base), vectorcraft_doc::TextRun::new("iX", alternate)];
    first.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![complete.clone(), partial.clone()], &first.plain_text())));
    assert!(vectorcraft_text::FontDb::global().bind_file_fonts(first, |key| images.get(key)));
    assert!(first.file_fonts_in_use().contains(&partial));

    let before = doc.clone();
    // The second frame changes, so the story flows again; all of it still fits the first frame.
    let _ = doc.node_mut(b);
    assert!(crate::cmd::threads::frames_changed(&before, &doc, &[b]));
    crate::cmd::fileio::reflow_threads_keeping_file_fonts(&before, &mut doc);

    let first = imported_frame(&doc, a);
    assert_eq!(first.plain_text(), "HiX");
    assert!(first.file_fonts_in_use().contains(&complete));
    assert!(first.file_fonts_in_use().contains(&partial));
}

#[test]
fn a_native_thread_drops_a_stale_reference_when_rebinding_a_covering_subset() {
    let (mut doc, a, b) = thread_with_two_subsets("H\nH", "i", 400.0);
    let chosen = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let mut stale = imported_frame(&doc, b).file_fonts_in_use()[0].clone();
    stale.family = "Zyxwvu Stale Carried".into();

    // The second line's own leading puts it past the bottom of the first frame.
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.area.first_baseline = vectorcraft_doc::FirstBaseline::Fixed;
    t.area.first_baseline_min = 20.0;
    t.runs[0].style.leading = Some(100.0);
    let mut style = t.runs[0].style.clone();
    style.font_family = stale.family.clone();
    t.runs.push(vectorcraft_doc::TextRun::new("X", style.clone()));
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![chosen.clone()], &t.plain_text())));

    // The saved subset covers this frame's i until reflow brings in X in the same family.
    let NodeKind::Text(t) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
    t.runs[0].style = style;
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![stale.clone()], &t.plain_text())));

    load::initialize_file_threads(&mut doc, false, false);

    assert_eq!(imported_frame(&doc, a).plain_text(), "H\n");
    let last = imported_frame(&doc, b);
    assert_eq!(last.plain_text(), "HXi");
    assert!(last.runs.iter().any(|r| r.style.font_family == stale.family && r.text.contains('X')));
    assert_eq!(last.file_fonts_in_use(), [chosen], "the changed frame keeps only its measuring subset");
}

#[test]
fn a_native_thread_drops_a_locally_covering_subset_when_the_frames_text_changes() {
    let (mut doc, a, b) = thread_with_two_subsets("H\nH", "i", 1000.0);
    let chosen = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let mut partial = imported_frame(&doc, b).file_fonts_in_use()[0].clone();
    partial.family = "Zyxwvu Locally Covered".into();

    // Only the first line fits here. The partial subset covers i on the second line but lacks X on the first.
    let NodeKind::Text(first) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    first.area.first_baseline = vectorcraft_doc::FirstBaseline::Fixed;
    first.area.first_baseline_min = 20.0;
    let mut base = first.runs[0].style.clone();
    base.leading = Some(100.0);
    let mut alternate = base.clone();
    alternate.font_family = partial.family.clone();
    first.runs = vec![
        vectorcraft_doc::TextRun::new("H", base.clone()),
        vectorcraft_doc::TextRun::new("X", alternate.clone()),
        vectorcraft_doc::TextRun::new("\nH", base),
        vectorcraft_doc::TextRun::new("i", alternate.clone()),
    ];
    first.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![chosen.clone()], &first.plain_text())));

    let NodeKind::Text(last) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
    last.runs[0].style = alternate;
    last.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![partial.clone()], &last.plain_text())));
    assert_eq!(last.file_fonts_in_use(), std::slice::from_ref(&partial));

    load::initialize_file_threads(&mut doc, false, false);

    assert_eq!(imported_frame(&doc, a).plain_text(), "HX\n");
    let last = imported_frame(&doc, b);
    assert_eq!(last.plain_text(), "Hii");
    assert_eq!(last.file_fonts_in_use(), [chosen], "the changed frame drops the subset that only covers its own slice");
}

#[test]
fn an_inactive_saved_subset_does_not_veto_a_native_threads_covering_subset() {
    let (mut doc, a, b) = thread_with_two_subsets("H\nH", "i", 400.0);
    let chosen = imported_frame(&doc, b).file_fonts_in_use()[0].clone();
    let inactive = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    assert_ne!(inactive.key, chosen.key);
    assert_eq!((&inactive.family, &inactive.style), (&chosen.family, &chosen.style));

    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.area.first_baseline = vectorcraft_doc::FirstBaseline::Fixed;
    t.area.first_baseline_min = 20.0;
    t.runs[0].style.leading = Some(100.0);
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![inactive], "HH")));
    assert!(t.file_fonts_in_use().is_empty());

    load::initialize_file_threads(&mut doc, false, false);

    let first = imported_frame(&doc, a);
    assert_eq!(first.plain_text(), "H\n");
    assert_eq!(first.file_fonts_in_use(), std::slice::from_ref(&chosen));
    let last = imported_frame(&doc, b);
    assert_eq!(last.plain_text(), "Hi");
    assert_eq!(last.file_fonts_in_use(), std::slice::from_ref(&chosen));
    let db = vectorcraft_text::FontDb::global();
    let laid = vectorcraft_text::layout(db, first);
    assert!(!laid.glyphs.is_empty());
    for glyph in laid.glyphs {
        assert_eq!(db.face_by_id(glyph.font_id).unwrap().file_data(), doc.images[&chosen.key].bytes.as_slice());
    }
}

#[test]
fn a_native_thread_does_not_reactivate_a_saved_reference_with_a_stale_hash() {
    let (mut doc, a, b) = thread_with_two_subsets("H\nH", "i", 400.0);
    let chosen = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let mut inactive = imported_frame(&doc, b).file_fonts_in_use()[0].clone();
    inactive.family = "Zyxwvu Inactive Carried".into();

    // Move the second line into the frame with the inactive reference.
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.area.first_baseline = vectorcraft_doc::FirstBaseline::Fixed;
    t.area.first_baseline_min = 20.0;
    t.runs[0].style.leading = Some(100.0);

    // The saved face covers i, but the frame no longer has the saved text.
    let NodeKind::Text(t) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
    t.runs[0].style.font_family = inactive.family.clone();
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![inactive], "ii")));
    assert!(t.file_fonts_in_use().is_empty());

    load::initialize_file_threads(&mut doc, false, false);

    let last = imported_frame(&doc, b);
    assert_eq!(last.plain_text(), "Hi");
    assert_eq!(last.file_fonts_in_use(), [chosen], "the saved reference with a stale hash stays inactive");
}

/// With no subset covering the whole story, the substitute determines its flow and draws every frame.
#[test]
fn a_thread_no_subset_covers_stays_in_the_substitute() {
    let first_part = format!("X {}", "H ".repeat(120));
    let second_part = "iiii";
    let (mut doc, a, b) = thread_with_two_subsets(&first_part, second_part, 1000.0);
    let mut unbound = doc.clone();
    for id in [a, b] {
        let NodeKind::Text(t) = &mut unbound.node_mut(id).unwrap().kind else { panic!("not text") };
        t.file_fonts = None;
    }

    load::initialize_file_threads(&mut unbound, false, true);
    load::initialize_file_threads(&mut doc, false, true);

    let (first, second) = (imported_frame(&doc, a), imported_frame(&doc, b));
    assert_eq!(first.plain_text(), imported_frame(&unbound, a).plain_text(), "the substitute determines where the first frame breaks");
    assert_eq!(format!("{}{}", first.plain_text(), second.plain_text()), format!("{first_part}{second_part}"));
    let db = vectorcraft_text::FontDb::global();
    for t in [first, second] {
        assert!(t.file_fonts_in_use().is_empty());
        let laid = vectorcraft_text::layout(db, t);
        assert!(!laid.glyphs.is_empty());
        assert!(laid.glyphs.iter().all(|g| !db.is_file_font(g.font_id)));
    }
}

/// A subset covering the whole story determines its flow and draws frames that use it.
#[test]
fn a_thread_measures_and_draws_in_the_subset_covering_the_story() {
    let first_part = "H ".repeat(120);
    let (mut doc, a, b) = thread_with_two_subsets(&first_part, "iiii", 1400.0);
    let second = imported_frame(&doc, b).file_fonts_in_use()[0].clone();
    let mut unbound = doc.clone();
    for id in [a, b] {
        let NodeKind::Text(t) = &mut unbound.node_mut(id).unwrap().kind else { panic!("not text") };
        t.file_fonts = None;
    }
    crate::cmd::threads::reflow(&Document::new(1.0, 1.0), &mut unbound);

    let mut only_complete = doc.clone();
    let NodeKind::Text(t) = &mut only_complete.node_mut(a).unwrap().kind else { panic!("not text") };
    t.file_fonts = None;
    load::initialize_file_threads(&mut only_complete, false, true);
    load::initialize_file_threads(&mut doc, false, true);

    let first = imported_frame(&doc, a);
    let flowed = first.plain_text();
    assert!(!flowed.is_empty() && flowed.chars().all(|ch| ch == 'H' || ch == ' '), "{flowed:?}");
    let substitute = imported_frame(&unbound, a).plain_text();
    assert!(flowed.len() < substitute.len(), "the wider subset fits less text in the first frame: {flowed:?} vs. {substitute:?}");
    assert_eq!(flowed, imported_frame(&only_complete, a).plain_text(), "the complete subset determines where the first frame breaks");
    assert_eq!(first.file_fonts_in_use(), [second], "the first frame draws in the same subset used to measure it");
}

/// Two threaded frames: the first sets a narrow letter in each of `families` fonts the file carries
/// for it, the second a story in one more, which flows back into the first. Returns the frames and
/// the second frame's font.
fn thread_in_many_fonts(families: usize) -> (Document, NodeId, NodeId, vectorcraft_doc::FileFont) {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (mut doc, a, b) = thread_with_carried_font(&story);
    let last = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let style = imported_frame(&doc, a).runs[0].style.clone();
    let mut fonts = vec![];
    let mut runs = vec![];
    for i in 0..families {
        let family = format!("Zyxwvu Narrow {i}");
        let info = vectorcraft_text::FileFontInfo {
            family: family.clone(),
            style: last.style.clone(),
            postscript: format!("ZyxwvuNarrow{i}-Regular"),
            ascent: 800.0,
            descent: -200.0,
            fs_type: None,
        };
        let outline = kurbo::Shape::to_path(&kurbo::Rect::new(5.0, 0.0, 45.0, 700.0), 0.1);
        let bytes = vectorcraft_text::build_file_font(&info, &[vectorcraft_text::FileGlyph { ch: 'n', outline, advance: 50.0 }]).unwrap();
        let key = format!("narrow-{i}");
        doc.images.insert(key.clone(), vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, bytes));
        fonts.push(vectorcraft_doc::FileFont { family: family.clone(), style: last.style.clone(), key });
        runs.push(vectorcraft_doc::TextRun::new("n", vectorcraft_doc::CharStyle { font_family: family, ..style.clone() }));
    }
    let images = std::mem::take(&mut doc.images);
    for (id, runs, fonts) in [(a, runs, fonts), (b, vec![vectorcraft_doc::TextRun::new(format!(" {story}"), style)], vec![last.clone()])] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        t.runs = runs;
        t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(fonts, &t.plain_text())));
        assert!(vectorcraft_text::FontDb::global().bind_file_fonts(t, |key| images.get(key)));
    }
    (with_bound_images(doc, images, &[a, b]), a, b, last)
}

/// A frame draws in at most [`vectorcraft_doc::text::MAX_FILE_FONTS`] carried fonts, so a story that
/// puts type in one more there is fitted with that type in the substitute it is drawn in.
#[test]
fn a_frame_with_more_fonts_than_it_draws_in_is_fitted_as_it_is_drawn() {
    let most = vectorcraft_doc::text::MAX_FILE_FONTS;
    let (mut doc, a, b, last) = thread_in_many_fonts(most);
    let mut without_last = doc.clone();
    let NodeKind::Text(t) = &mut without_last.node_mut(b).unwrap().kind else { panic!("not text") };
    t.file_fonts = None;
    load::initialize_file_threads(&mut without_last, false, true);
    load::initialize_file_threads(&mut doc, false, true);

    let first = imported_frame(&doc, a);
    assert!(first.plain_text().len() > most + 1, "the story flows into the first frame: {:?}", first.plain_text());
    assert_eq!(first.plain_text(), imported_frame(&without_last, a).plain_text(), "the last font's type is fitted in the substitute");
    assert_eq!(first.file_fonts_in_use().len(), most);
    assert!(!imported_frame(&doc, b).file_fonts_in_use().contains(&last));

    // With one font fewer the first frame draws in all it needs, the wide one included.
    let (mut doc, a, b, last) = thread_in_many_fonts(most - 1);
    load::initialize_file_threads(&mut doc, false, true);
    assert!(imported_frame(&doc, a).plain_text().len() < first_len(&without_last, a), "the wide font fits less text");
    assert!([a, b].iter().all(|id| imported_frame(&doc, *id).file_fonts_in_use().contains(&last)));
}

fn first_len(doc: &Document, id: NodeId) -> usize {
    imported_frame(doc, id).plain_text().len()
}

/// A story in more carried fonts than one frame draws in keeps them all while no frame needs more.
#[test]
fn a_story_in_many_fonts_keeps_them_when_each_frame_draws_in_few() {
    let most = vectorcraft_doc::text::MAX_FILE_FONTS;
    let (mut doc, a, b, last) = thread_in_many_fonts(most);
    // Line breaks in the first frame's last font fill it, so the second frame's story stays there.
    let images = doc.images.clone();
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.runs.last_mut().unwrap().text.push_str(&"\n".repeat(12));
    let fonts = t.file_fonts.take().unwrap().fonts;
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(fonts, &t.plain_text())));
    assert!(vectorcraft_text::FontDb::global().bind_file_fonts(t, |key| images.get(key)));
    // The same fonts in another thread, whose first frame needs one more than it draws in.
    let (other, c, d, _) = thread_in_many_fonts(most);
    let full = [c, d].map(|id| {
        let text = NodeKind::Text(Box::new(imported_frame(&other, id).clone()));
        let id = doc.alloc_id();
        doc.insert(Some(doc.layers[0].id), usize::MAX, Node::new(id, text)).unwrap();
        id
    });
    doc.text_threads.push(full.to_vec());

    load::initialize_file_threads(&mut doc, false, true);

    assert_eq!(imported_frame(&doc, a).file_fonts_in_use().len(), most);
    let second = imported_frame(&doc, b);
    assert!(second.plain_text().contains("wide letters"));
    assert!(second.file_fonts_in_use().contains(&last), "{:?}", second.file_fonts_in_use());
    assert!(full.iter().all(|id| !imported_frame(&doc, *id).file_fonts_in_use().contains(&last)), "the other thread has no room for it");
}

#[test]
fn point_type_listed_in_a_thread_keeps_its_own_font_and_stays_out_of_the_story() {
    let (mut doc, a, b) = thread_with_two_subsets("H\n", "HH", 400.0);
    let chosen = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let (point_doc, source, _) = thread_with_carried_font("X");
    let mut point = imported_frame(&point_doc, source).clone();
    point.kind = vectorcraft_doc::TextKind::Point;
    let mut own_font = point.file_fonts_in_use()[0].clone();
    own_font.key = "point-type-font".into();
    doc.images.insert(own_font.key.clone(), point_doc.images["carried"].clone());
    point.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![own_font.clone()], "X")));
    assert!(vectorcraft_text::FontDb::global().bind_file_fonts(&mut point, |key| doc.images.get(key)));
    let id = doc.alloc_id();
    doc.insert(Some(doc.layers[0].id), usize::MAX, Node::new(id, NodeKind::Text(Box::new(point)))).unwrap();
    doc.text_threads = vec![vec![a, id, b]];

    load::initialize_file_threads(&mut doc, false, true);

    assert_eq!(doc.text_threads, [vec![a, b]]);
    let first = imported_frame(&doc, a);
    assert_eq!(format!("{}{}", first.plain_text(), imported_frame(&doc, b).plain_text()), "H\nHH");
    assert_eq!(first.file_fonts_in_use(), [chosen]);
    let point = imported_frame(&doc, id);
    assert_eq!(point.plain_text(), "X");
    assert_eq!(point.file_fonts_in_use(), [own_font]);
}

#[test]
fn a_repeated_frame_keeps_the_fonts_of_its_first_thread() {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (mut doc, a, b) = thread_with_carried_font(&story);
    let first = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let mut later = first.clone();
    later.key = "later-thread-font".into();
    let blob = doc.images[&first.key].clone();
    doc.images.insert(later.key.clone(), blob);

    let mut text = imported_frame(&doc, a).clone();
    text.runs = vec![vectorcraft_doc::TextRun::new("wide", text.runs[0].style.clone())];
    text.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![later.clone()], "wide")));
    assert!(vectorcraft_text::FontDb::global().bind_file_fonts(&mut text, |key| doc.images.get(key)));
    let c = doc.alloc_id();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), usize::MAX, Node::new(c, NodeKind::Text(Box::new(text)))).unwrap();
    doc.text_threads = vec![vec![a, b, b], vec![c, b]];

    load::initialize_file_threads(&mut doc, false, true);

    assert_eq!(doc.text_threads, [vec![a, b]]);
    let (first_frame, repeated_frame) = (imported_frame(&doc, a), imported_frame(&doc, b));
    assert!(!repeated_frame.plain_text().is_empty());
    assert_eq!(format!("{}{}", first_frame.plain_text(), repeated_frame.plain_text()), story);
    assert_eq!(repeated_frame.file_fonts_in_use(), [first]);
    assert_eq!(imported_frame(&doc, c).file_fonts_in_use(), [later]);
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
