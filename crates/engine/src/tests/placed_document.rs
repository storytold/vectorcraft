//! Placed documents: a VectorCraft document placed linked (`file.place`'s default for one read
//! from a file), drawn and output as vectors, saved with its preview, checked, updated and
//! relinked when the file changes, and turned into an editable copy (Break Link, Expand). A PDF
//! or `.ai` page places the same way.

use craft_geom::{Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node, NodeKind, PlacedDocument};

use crate::tests_links::{BLUE, Folder, RED, near, open, save, session, write};
use crate::*;

include!("support/placed_document.rs");

#[test]
fn print_preview_refreshes_a_restored_raster_inside_a_held_placement() {
    let dir = Folder::new("print-cache-nested-raster");
    let photo = dir.file("photo.png");
    let card = dir.file("card.vectorcraft");
    let pixels = crate::tests_links::png(600, 300, RED);
    write(&photo, &pixels);
    let mut s = session();
    crate::tests_links::place(&mut s, &photo);
    save(&mut s, &card);
    std::fs::remove_file(&photo).unwrap();

    let mut s = session();
    let id = place(&mut s, &card);
    assert!(!s.doc().unwrap().doc.images[&placed(&s, id).key].is_proxy());
    let mut cache = cmd::print::PreviewArtCache::default();
    let error = cmd::print::preview_with_art(&s, &json!({"includeArtboardFill":"invalid"}), &mut cache).unwrap_err();
    assert!(error.to_string().contains("includeArtboardFill"));
    assert!(cache.prepared_art().is_none(), "invalid parameters must not prepare linked art");
    let (preview, _) = cmd::print::preview_with_art(&s, &json!({}), &mut cache).unwrap();
    let warning = "linked image output as its preview";
    assert!(preview["warnings"].to_string().contains(warning), "{}", preview["warnings"]);
    write(&photo, &pixels);
    assert!(cache.invalidate_changed_links(s.doc().ok()));
    let (preview, _) = cmd::print::preview_with_art(&s, &json!({}), &mut cache).unwrap();
    assert!(!preview["warnings"].to_string().contains(warning), "{}", preview["warnings"]);
}

#[test]
fn print_preflight_reuses_prepared_links_until_a_file_changes() {
    let dir = Folder::new("print-preflight-recovered-cache");
    let photo = dir.file("photo.png");
    let saved = dir.file("job.vectorcraft");
    let pixels = crate::tests_links::png(600, 300, RED);
    write(&photo, &pixels);
    let mut job = session();
    crate::tests_links::place(&mut job, &photo);
    save(&mut job, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut job, &saved);
    write(&photo, &pixels);

    let params = json!({"output":"print"});
    let warning = "linked image output as its preview";
    let first = job.preflight_panel_report(&params).unwrap();
    let prepared = job.preflight_print_art.prepared_art().unwrap();
    assert!(!first["outputWarnings"].to_string().contains(warning));
    let again = job.preflight_panel_report(&params).unwrap();
    assert_eq!(again, first);
    assert!(std::sync::Arc::ptr_eq(&prepared, &job.preflight_print_art.prepared_art().unwrap()));
    job.preflight_print_link_check().unwrap()();
    assert!(!job.poll_preflight_print_links(), "a matching fingerprint keeps the cached artwork");
    let abandoned = job.preflight_print_link_check().unwrap();
    drop(abandoned);
    assert!(!job.poll_preflight_print_links());
    let verify = job.preflight_print_link_check().unwrap();
    assert!(job.preflight_print_link_check().is_none(), "only one check of this artwork is queued");
    assert!(!job.poll_preflight_print_links());
    let mut corrupt = pixels.clone();
    corrupt[0] ^= 1;
    write(&photo, &corrupt);
    // Reproduce a rewrite with unchanged metadata even on filesystems that report a new ctime.
    job.preflight_print_art.assume_current_link_stamps();
    let pending = job.preflight_panel_report(&params).unwrap();
    assert_eq!(pending["outputWarnings"], first["outputWarnings"], "the report keeps the prepared artwork until its content check completes");
    verify();
    assert!(job.poll_preflight_print_links());
    let changed = job.preflight_panel_report(&params).unwrap();
    assert!(changed["outputWarnings"].to_string().contains(warning));
    write(&photo, &pixels);
    job.preflight_print_art.assume_current_link_stamps();
    job.preflight_print_link_check().unwrap()();
    assert!(job.poll_preflight_print_links());
    assert_eq!(job.preflight_panel_report(&params).unwrap(), first);

    std::fs::remove_file(&photo).unwrap();
    let old_check = job.preflight_print_link_check().unwrap();
    let missing = job.preflight_panel_report(&params).unwrap();
    assert!(!std::sync::Arc::ptr_eq(&prepared, &job.preflight_print_art.prepared_art().unwrap()));
    assert!(missing["outputWarnings"].to_string().contains(warning));
    old_check();
    assert!(!job.poll_preflight_print_links(), "a completed check of discarded artwork is ignored");
}

#[test]
fn closing_a_document_releases_only_its_preflight_artwork() {
    use std::sync::Arc;

    let mut s = session();
    let current = s.add_document(vectorcraft_doc::Document::new(100.0, 100.0), None);
    s.preflight_panel_report(&json!({"output": "print"})).unwrap();
    let prepared = Arc::downgrade(&s.preflight_print_art.prepared_art().unwrap());

    assert!(s.close_document(0), "close the unrelated tab");
    assert!(prepared.upgrade().is_some(), "unrelated tab leaves cached art available");
    assert!(s.close_document(current - 1), "close the tab that owns cached art");
    assert!(prepared.upgrade().is_none(), "the prepared document is released");
}

#[test]
fn printing_over_the_artboard_page_limit_does_not_read_placed_art() {
    use crate::cmd::fileio::touched;

    let dir = Folder::new("print-page-limit-placed-art");
    let path = dir.file("source.vectorcraft");
    let saved = dir.file("parent.vectorcraft");
    star_source(&path, "print-page-limit-placed-art");
    let original = std::fs::read(&path).unwrap();
    let mut s = session();
    let id = place(&mut s, &path);
    save(&mut s, &saved);
    std::fs::remove_file(&path).unwrap();
    open(&mut s, &saved);
    assert!(s.doc().unwrap().doc.images[&placed(&s, id).key].is_proxy());
    write(&path, &original);

    for format in ["pdf", "postscript"] {
        let (reply, reads) = touched(|| s.execute("file.print", &json!({"format": format, "maxPages": 1, "settings": {"copies": 2}})).unwrap());
        assert_eq!(reply, json!({"format": format, "pages": 2}));
        assert!(!reads.contains(&path), "{format} read the placed file before rejecting the job");

        let invalid = json!({"format": format, "maxPages": 1, "settings": {"copies": 2}, "includeArtboardFill": "invalid"});
        let (error, reads) = touched(|| s.execute("file.print", &invalid).unwrap_err().to_string());
        assert!(error.contains("`includeArtboardFill` must be true or false"));
        assert!(!reads.contains(&path));

        let (reply, reads) = touched(|| s.execute("file.print", &json!({"format": format, "maxPages": 2, "settings": {"copies": 2}})).unwrap());
        assert!(reply["dataBase64"].is_string());
        assert!(reads.contains(&path), "{format} did not recover the placed file");
    }
}

/// A placed file read for drawing gives its art, symbols, patterns and graph designs without the
/// template sublayers inside a group with a fill of its own.
#[test]
fn a_placed_file_is_read_for_drawing_without_its_template_sublayers() {
    let dir = Folder::new("placed-template-read");
    for (sublayer, held) in [(Sublayer::Art, 1), (Sublayer::Template, 0)] {
        let src = dir.file("card.vectorcraft");
        dressed_group_source(&src, "fill", sublayer);
        let bytes = std::sync::Arc::new(std::fs::read(&src).unwrap());
        let p = PlacedDocument {
            link: vectorcraft_doc::LinkInfo { page: Some(1), ..vectorcraft_doc::LinkInfo::new(&src) },
            key: "card".into(),
            bounding: false,
            page_box: vectorcraft_doc::PageBox::Crop,
            width: 100.0,
            height: 80.0,
            xf: craft_geom::Affine::IDENTITY,
            placement: Default::default(),
        };
        let (doc, art, _) = crate::cmd::place::document::read_document(&p, &bytes).unwrap();
        let symbol = &*doc.symbols.iter().find(|s| s.name == "Dressed").expect("the symbol").art;
        let tile = &*doc.pattern("Dressed").expect("the pattern").art[0];
        let design = &*doc.graph_designs.iter().find(|g| g.name == "Dressed").expect("the graph design").art;
        assert_eq!([&art, symbol, tile, design].map(notes_in), [held; 4], "{sublayer:?}: the art, symbol, pattern and graph design");
    }
}

/// The art's bounds of a placed file, linked or as an editable copy, measure a symbol or a group
/// whose effect scales about the center of its art without the template sublayers in it.
#[test]
fn a_bounding_box_placement_measures_art_without_its_template_sublayers() {
    let dir = Folder::new("placed-template-bounds");
    for (kind, source) in [("symbol", dressed_symbol_source as fn(&str, &str, Sublayer)), ("group", dressed_group_source)] {
        let [art, template, empty] = [Sublayer::Art, Sublayer::Template, Sublayer::EmptyTemplate].map(|sublayer| {
            let src = dir.file("card.vectorcraft");
            source(&src, "distort.transform", sublayer);
            let bytes = std::fs::read(&src).unwrap();
            // What an editable copy is placed by.
            let copy = crate::cmd::place::document::document_art(&src, &bytes, Some(&src), 1, true, vectorcraft_doc::PageBox::Crop, "t").unwrap();
            let mut s = session();
            let r = s.execute("file.place", &json!({"path": src, "crop": "bounding", "at": [200, 150]})).unwrap();
            let p = placed(&s, NodeId(r["ids"][0].as_u64().unwrap()));
            assert_eq!((p.width, p.height), (copy.frame.width(), copy.frame.height()), "{kind}");
            copy.frame
        });
        assert_eq!(template, empty, "{kind}: a template sublayer is left out");
        assert_ne!(art, empty, "{kind}: an ordinary sublayer counts");
    }
}

/// A file placed without the memory for the inks of a CMYK image in it has no preview, since the
/// image would be missing from it, and says so. Placed again with the memory it has one.
#[test]
fn a_placed_file_has_no_preview_without_the_memory_for_an_images_inks() {
    use vectorcraft_doc::cmyk::{Inks, with_image_room};
    let dir = Folder::new("placed-no-inks");
    let src = dir.file("card.vectorcraft");
    let mut d = Document::new(40.0, 40.0);
    d.images.insert("inks".into(), vectorcraft_doc::ImageBlob::cmyk_tiff(&Inks::new(4, 4, [188, 0, 91, 23].repeat(16)).unwrap()).unwrap());
    let (id, layer, xf) = (d.alloc_id(), d.layers[0].id, craft_geom::Affine::scale(10.0));
    let im = vectorcraft_doc::ImageObject { key: "inks".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
    d.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
    write(&src, &vectorcraft_format::save_file(&d));
    let warning = crate::cmd::place::document::NO_PREVIEW_INKS;
    let placed_now = || {
        let mut s = session();
        let r = s.execute("file.place", &json!({"path": src, "at": [200, 150]})).unwrap();
        let key = placed(&s, NodeId(r["ids"][0].as_u64().unwrap())).key;
        (s.doc().unwrap().doc.images[&key].proxy.is_some(), r["warnings"].to_string().contains(warning))
    };
    assert_eq!(with_image_room(1, placed_now), (false, true), "(a preview, the warning)");
    // The document that holds the file without a preview takes one when it is placed again.
    let place_in = |s: &mut Session| s.execute("file.place", &json!({"path": src, "at": [200, 150]})).unwrap();
    let mut s = session();
    let r = with_image_room(1, || place_in(&mut s));
    let key = placed(&s, NodeId(r["ids"][0].as_u64().unwrap())).key;
    let has_preview = |s: &Session| s.doc().unwrap().doc.images[&key].proxy.is_some();
    assert!(!has_preview(&s));
    place_in(&mut s);
    assert!(has_preview(&s), "the preview of the later read is kept");
    assert_eq!(placed_now(), (true, false), "(a preview, the warning)");
}

/// A read without the memory for a CMYK image's inks leaves the preview the document already holds,
/// so its warning says that none was made, not that the file has none.
#[test]
fn a_read_without_the_memory_for_an_images_inks_keeps_the_preview_there_is() {
    use crate::cmd::place::document::{NO_PREVIEW_INKS, source, store};
    use vectorcraft_doc::cmyk::{Inks, with_image_room};
    let mut d = Document::new(40.0, 40.0);
    d.images.insert("inks".into(), vectorcraft_doc::ImageBlob::cmyk_tiff(&Inks::new(4, 4, [183, 0, 96, 31].repeat(16)).unwrap()).unwrap());
    let (id, layer, xf) = (d.alloc_id(), d.layers[0].id, craft_geom::Affine::scale(10.0));
    let im = vectorcraft_doc::ImageObject { key: "inks".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
    d.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
    let bytes = vectorcraft_format::save_file(&d);
    let read = || source("card.vectorcraft", &bytes, None, 1, false, Default::default(), "file.place").unwrap();
    let lacking = with_image_room(1, read);
    assert!(lacking.blob.proxy.is_none() && lacking.warnings.iter().any(|w| w == NO_PREVIEW_INKS), "{:?}", lacking.warnings);
    assert!(NO_PREVIEW_INKS.starts_with("no preview of the placed file was made"), "true whether or not the document holds one");
    let whole = read();
    let preview = whole.blob.proxy.clone().expect("a preview, with the memory");
    let mut host = Document::new(100.0, 100.0);
    store(&mut host, &whole, (&whole.key, false));
    store(&mut host, &lacking, (&whole.key, true));
    assert_eq!(host.images[&whole.key].proxy, Some(preview), "the preview stays");
}

/// Update Links says that a changed file has no preview, when there isn't the memory for the inks of
/// a CMYK image in it, and opening the document with links updated says it too.
#[test]
fn updating_a_placed_file_says_it_has_no_preview_without_the_memory_for_its_inks() {
    use vectorcraft_doc::cmyk::{Inks, with_image_room};
    let dir = Folder::new("placed-no-inks-update");
    let src = dir.file("card.vectorcraft");
    // Another width makes another file size, by which a changed file is told.
    let write_card = |inks: [u8; 4], width: f64| {
        let mut d = Document::new(width, 40.0);
        d.images.insert("inks".into(), vectorcraft_doc::ImageBlob::cmyk_tiff(&Inks::new(4, 4, inks.repeat(16)).unwrap()).unwrap());
        let (id, layer, xf) = (d.alloc_id(), d.layers[0].id, craft_geom::Affine::scale(10.0));
        let im =
            vectorcraft_doc::ImageObject { key: "inks".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
        d.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
        write(&src, &vectorcraft_format::save_file(&d));
    };
    let warning = format!("card.vectorcraft: {}", crate::cmd::place::document::NO_PREVIEW_INKS);
    write_card([187, 0, 92, 21], 40.0);
    let mut s = session();
    // Its artboard and its art's bounds, each read for itself.
    place(&mut s, &src);
    s.execute("file.place", &json!({"path": src, "at": [100, 150], "crop": "bounding"})).unwrap();
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    write_card([186, 0, 93, 200], 400.25);
    let mut opened = session();
    opened.execute("prefs.set", &json!({"key": "updateLinks", "value": "automatically"})).unwrap();
    let r = with_image_room(1, || open(&mut opened, &doc_path));
    assert_eq!(r["warnings"].as_array().unwrap().iter().filter(|w| **w == json!(warning)).count(), 1, "once for both: {r}");
    let r = with_image_room(1, || s.execute("links.update", &json!({}))).unwrap();
    assert_eq!(r["warnings"], json!([warning]), "{r}");
}

/// Placing a document says that a file placed in it has no preview, when the document lost that
/// file's bytes, so that the file is read again, and there isn't the memory for the inks of a CMYK
/// image in it.
#[test]
fn placing_a_document_says_that_a_file_in_it_has_no_preview() {
    use vectorcraft_doc::cmyk::{Inks, with_image_room};
    let dir = Folder::new("placed-no-inks-nested");
    let card = dir.file("card.vectorcraft");
    let mut d = Document::new(40.0, 40.0);
    d.images.insert("inks".into(), vectorcraft_doc::ImageBlob::cmyk_tiff(&Inks::new(4, 4, [185, 0, 94, 27].repeat(16)).unwrap()).unwrap());
    let (id, layer, xf) = (d.alloc_id(), d.layers[0].id, craft_geom::Affine::scale(10.0));
    let im = vectorcraft_doc::ImageObject { key: "inks".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
    d.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
    write(&card, &vectorcraft_format::save_file(&d));
    let mut s = session();
    // A file read without a preview isn't remembered, so it is read again below.
    let placed_card = with_image_room(1, || place(&mut s, &card));
    let key = placed(&s, placed_card).key;
    let mut poster = (*s.doc().unwrap().doc).clone();
    poster.images.remove(&key);
    let src = dir.file("poster.vectorcraft");
    write(&src, &vectorcraft_format::save_file(&poster));
    let warning = format!("card.vectorcraft: {}", crate::cmd::place::document::NO_PREVIEW_INKS);
    let placed_now = |link: bool| {
        let r = session().execute("file.place", &json!({"path": src, "at": [200, 150], "link": link})).unwrap();
        r["warnings"].as_array().is_some_and(|w| w.contains(&json!(warning)))
    };
    for link in [true, false] {
        assert!(with_image_room(1, || placed_now(link)), "link: {link}");
    }
    assert!(!placed_now(true), "the file has its preview once there is memory");
}

/// Updating a placed document, and opening one that places it with links updated, say that a hidden
/// file placed in it has no preview, by that file's name. The placed document itself has one, and
/// read again with the memory it brings no warning back.
#[test]
fn updating_a_placed_document_says_that_a_file_in_it_has_no_preview() {
    use vectorcraft_doc::cmyk::{Inks, with_image_room};
    let dir = Folder::new("placed-no-inks-nested-update");
    let card = dir.file("card.vectorcraft");
    let mut d = Document::new(40.0, 40.0);
    d.images.insert("inks".into(), vectorcraft_doc::ImageBlob::cmyk_tiff(&Inks::new(4, 4, [182, 0, 97, 35].repeat(16)).unwrap()).unwrap());
    let (id, layer, xf) = (d.alloc_id(), d.layers[0].id, craft_geom::Affine::scale(10.0));
    let im = vectorcraft_doc::ImageObject { key: "inks".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
    d.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
    write(&card, &vectorcraft_format::save_file(&d));
    let src = dir.file("poster.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    let mut s = session();
    place(&mut s, &src);
    let doc_path = dir.file("host.vectorcraft");
    save(&mut s, &doc_path);
    // The poster now also places the card, hidden, without the card's bytes.
    let mut p = session();
    let placed_card = with_image_room(1, || place(&mut p, &card));
    let key = placed(&p, placed_card).key;
    let mut poster = (*p.doc().unwrap().doc).clone();
    poster.images.remove(&key);
    poster.node_mut(placed_card).unwrap().visible = false;
    let (id, layer) = (poster.alloc_id(), poster.layers[0].id);
    poster.insert(Some(layer), 0, Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look(BLUE))).unwrap();
    write(&src, &vectorcraft_format::save_file(&poster));
    let warning = format!("card.vectorcraft: {}", crate::cmd::place::document::NO_PREVIEW_INKS);
    let mut opened = session();
    opened.execute("prefs.set", &json!({"key": "updateLinks", "value": "automatically"})).unwrap();
    let r = with_image_room(1, || open(&mut opened, &doc_path));
    assert_eq!(r["updatedLinks"].as_array().map(Vec::len), Some(1), "{r}");
    let notes: Vec<_> = r["warnings"].as_array().unwrap().iter().filter(|w| w.to_string().contains("no preview")).collect();
    assert_eq!(notes, [&json!(warning)], "the card's note alone: {r}");
    let r = with_image_room(1, || s.execute("links.update", &json!({}))).unwrap();
    assert_eq!(r["warnings"], json!([warning]), "{r}");
    let r = session().execute("file.place", &json!({"path": src, "at": [200, 150]})).unwrap();
    assert!(!r["warnings"].to_string().contains("no preview"), "the card has its preview once there is memory: {r}");
}

/// The art an SVG writes for a placed document holds the symbols and patterns that only the brush of
/// its file uses, and with SVG Tiny 1.2 too.
#[test]
fn written_svg_art_keeps_what_the_brushes_of_placed_files_use() {
    use std::sync::Arc;
    use vectorcraft_doc::{PatternDef, Symbol};

    let dir = Folder::new("placed-brush-resources");
    let src = dir.file("card.vectorcraft");
    let mut d = Document::new(100.0, 60.0);
    let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
    let tile = Node::path(d.alloc_id(), shapes::rectangle(rect), look(BLUE));
    d.patterns.push(PatternDef::new("Brush Tile", vec![Arc::new(tile)]));
    let fill = Appearance::basic(Paint::Pattern { pattern: "Brush Tile".into(), xf: Default::default() }, Paint::None, 0.0);
    let star = Node::path(d.alloc_id(), shapes::rectangle(rect), fill);
    d.symbols.push(Symbol { name: "Brush Star".into(), art: Arc::new(star), dynamic: false });
    let art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Brush Star".into(), xf: Default::default() });
    let scatter = vectorcraft_brush::Scatter { art, ..Default::default() };
    vectorcraft_brush::store(&mut d, &[vectorcraft_brush::Brush { name: "Stars".into(), kind: vectorcraft_brush::BrushKind::Scatter(scatter) }]);
    let mut stroked = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    stroked.stroke_mut().unwrap().brush = Some("Stars".into());
    let line = Node::path(d.alloc_id(), shapes::line((10.0, 30.0).into(), (90.0, 30.0).into()), stroked);
    d.insert(Some(d.layers[0].id), 0, line).unwrap();
    write(&src, &vectorcraft_format::save_file(&d));
    let mut s = session();
    place(&mut s, &src);
    let scoped = vectorcraft_brush::with_placed_brushes(&s.doc().unwrap().doc);
    let mounted = scoped.with_placed_art();
    let written = [
        ("svg", cmd::links::svg_written_art(&mounted, false, false)),
        ("tiny", cmd::links::svg_written_art(&mounted, false, true)),
        ("tiny source", cmd::links::svg_tiny_source_art(&mounted, false)),
    ];
    for (case, written) in written {
        let written = written.to_document();
        let symbols: Vec<_> = written.symbols.iter().map(|s| s.name.as_str()).collect();
        let patterns: Vec<_> = written.patterns.iter().map(|p| p.name.as_str()).collect();
        assert!(matches!(symbols[..], [name] if name.ends_with("Brush Star")), "{case}: {symbols:?}");
        assert!(matches!(patterns[..], [name] if name.ends_with("Brush Tile")), "{case}: {patterns:?}");
    }
}

/// The `.ai` editing copy for other apps draws a missing placed file as its preview, with the
/// pages or without them, and says so.
#[test]
fn ai_editing_copy_warns_about_missing_placed_files() {
    let dir = Folder::new("placed-ai-editing-copy-missing");
    let src = dir.file("logo.vectorcraft");
    star_source(&src, "placed-ai-editing-copy-missing-unique");
    let mut s = session();
    place(&mut s, &src);
    let parent = dir.file("parent.vectorcraft");
    save(&mut s, &parent);
    std::fs::remove_file(&src).unwrap();
    open(&mut s, &parent);
    let doc = &s.doc().unwrap().doc;
    let (_, missing) = cmd::place::document::full_documents(doc, Default::default());
    assert!(!missing.is_empty());
    for compatible in [true, false] {
        let enc = cmd::fileio::encode_all(doc, "ai", &json!({"pdfCompatible": compatible})).unwrap();
        for w in &missing {
            assert!(enc.warnings.contains(w), "pdfCompatible {compatible}: {w:?} not in {:?}", enc.warnings);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn opening_with_a_raised_token_skips_linked_pdf_reads() {
    use vectorcraft_doc::cancel::{self, CancelToken};

    use crate::cmd::fileio::FILES_READ;

    let dir = Folder::new("open-canceled-linked-pdfs");
    let a = dir.file("first.pdf");
    let b = dir.file("second.pdf");
    let mut s = session();
    for (path, color) in [(&a, RED), (&b, BLUE)] {
        pdf_source(path, "pdf", &[color], 0);
        place(&mut s, path);
    }
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    // Updating the links reads each PDF again, since its size changed.
    for path in [&a, &b] {
        let mut bytes = std::fs::read(path).unwrap();
        bytes.push(b'\n');
        write(path, &bytes);
    }

    // The document is in memory, so the cancel does not end the read before its links.
    let bytes = std::fs::read(&doc_path).unwrap();
    let open = || crate::cmd::fileio::read_for_open(&doc_path, &bytes, Some(doc_path.clone()), &json!({}), true, false).err();
    FILES_READ.with(|r| r.borrow_mut().clear());
    let token = CancelToken::new();
    token.cancel();
    let error = cancel::scope(&token, None, open);
    assert!(matches!(error, Some(EngineError::Cancelled)), "{error:?}");
    assert_eq!(FILES_READ.with(|r| r.take()), [""; 0]);
    assert!(open().is_none());
    assert_ne!(FILES_READ.with(|r| r.take()), [""; 0], "CONTROL: without a cancel the PDFs are read");
}

/// Size and hash checks leave a placed file on disk. A link without a hash needs the whole file.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_placed_files_change_is_told_without_reading_it_whole() {
    use crate::cmd::fileio::FILES_READ;
    use crate::cmd::links::{LinkBase, resolve};

    let dir = Folder::new("placed-link-hash");
    let source = dir.file("card.pdf");
    let mut s = session();
    pdf_source(&source, "pdf", &[RED], 0);
    let id = place(&mut s, &source);
    let bytes = std::fs::read(&source).unwrap();
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    let check = |bytes: &[u8], keep_hash: bool| {
        write(&source, bytes);
        std::fs::File::options().write(true).open(&source).unwrap().set_modified(old).unwrap();
        let mut doc = (*s.doc().unwrap().doc).clone();
        if !keep_hash {
            let NodeKind::PlacedDocument(p) = &mut doc.node_mut(id).unwrap().kind else { panic!("the placement stays") };
            p.link.hash = None;
        }
        FILES_READ.with(|r| r.borrow_mut().clear());
        let found = resolve(&mut doc, LinkBase::default(), false, false);
        let reads = if keep_hash { vec![] } else { vec![source.clone()] };
        assert_eq!(FILES_READ.with(|r| r.take()), reads);
        let NodeKind::PlacedDocument(p) = &doc.node(id).unwrap().kind else { panic!("the placement stays") };
        (found.missing.len(), found.modified.len(), p.link.modified)
    };
    // The same contents under another time: the link takes the time.
    assert_eq!(check(&bytes, true), (0, 0, Some(1_000_000_000_000)));
    let kept = placed(&s, id).link.modified;
    let mut rewritten = bytes.clone();
    *rewritten.last_mut().unwrap() ^= 1;
    assert_eq!(check(&rewritten, true), (0, 1, kept), "the same size");
    assert_eq!(check(&bytes[1..], true), (0, 1, kept), "another size");
    assert_eq!(check(&rewritten, false), (0, 1, kept), "without a hash");
}

/// An export reads a linked PDF that was replaced on disk once, however many of its pages are placed.
/// The next export reads it again.
#[test]
fn an_export_reads_a_replaced_file_once_for_all_its_placed_pages() {
    use crate::cmd::place::document::LINKED_TRIES;

    let dir = Folder::new("placed-replaced-pages");
    let (source, parent) = (dir.file("cards.pdf"), dir.file("parent.vectorcraft"));
    pdf_source(&source, "pdf", &[RED, BLUE, RED], 0);
    let mut s = session();
    for page in 1..=3 {
        s.execute("file.place", &json!({"path": source, "at": [200, 50 + page * 60], "page": page})).unwrap();
    }
    save(&mut s, &parent);
    std::fs::remove_file(&source).unwrap();
    let mut s = session();
    open(&mut s, &parent);
    pdf_source(&source, "pdf", &[BLUE, RED, BLUE], 3);
    for export in ["first", "second", "without a command"] {
        LINKED_TRIES.take();
        if export == "without a command" {
            crate::cmd::rasterfx::export_pdf_with_report(&s.doc().unwrap().doc, &Default::default()).unwrap();
        } else {
            s.execute("document.exportPdf", &json!({"compatibility": "1.3", "preserveEditing": false})).unwrap();
        }
        let mut tried = LINKED_TRIES.take();
        let all = tried.len();
        tried.sort_unstable();
        tried.dedup();
        assert_ne!(all, 0, "{export}: the file is looked for");
        assert_eq!(all, tried.len(), "{export}: {tried:?}");
    }
}

#[test]
fn printing_a_recovered_placement_clips_a_never_read_raster() {
    use vectorcraft_doc::placed_document::read;

    let dir = Folder::new("print-never-read-clip");
    let raster = dir.file("photo.eps");
    let source = dir.file("poster.ai");
    let saved = dir.file("parent.vectorcraft");
    placed_preview_source(&source, &raster, false);
    let bytes = std::fs::read(&source).unwrap();
    let mut s = session();
    let id = place(&mut s, &source);
    save(&mut s, &saved);
    std::fs::remove_file(&source).unwrap();
    open(&mut s, &saved);
    let p = placed(&s, id);
    assert!(s.doc().unwrap().doc.images[&p.key].is_proxy());

    write(&source, &bytes);
    write(&raster, &super::dcs::two_plates());
    let st = s.doc().unwrap();
    let (full, warnings) = crate::cmd::place::document::full_documents(&st.doc, Default::default());
    assert!(!warnings.iter().any(|warning| warning.contains("output as its preview")), "{warnings:?}");
    let _reads = full.use_prepared_placed_reads();
    let child = read(&p, &full.images[&p.key].bytes).unwrap();
    fn file_clip(n: &Node) -> Option<(Rect, Rect)> {
        if let NodeKind::Group { children, clip: true } = &n.kind
            && let (Some(path), Some(image)) = (n.clipping_path(), children.iter().find(|c| matches!(c.kind, NodeKind::Image(_))))
        {
            return Some((path.geometric_bounds()?, image.geometric_bounds()?));
        }
        n.children()?.iter().find_map(|child| file_clip(child))
    }
    let (clip, image) = file_clip(&child.art).expect("the recovered raster has a file clip");
    assert!(clip.width() < image.width() && clip.height() > 0.0);
    assert!(s.doc().unwrap().doc.images[&p.key].is_proxy());
}

/// Open checks and drawing must not recursively multiply each other's work.
#[test]
fn placed_eps_files_included_open_work_is_bounded() {
    let dir = Folder::new("placed-eps-open-work");
    let path = dir.file("deep.eps");
    write(&path, vectorcraft_testkit::ai::nested_included_eps(12).as_bytes());
    let mut s = session();
    let drawings = crate::cmd::place::document::DOCUMENT_READS.with(std::cell::Cell::get);
    let checks = vectorcraft_eps::included_eps_reads();
    open(&mut s, &path);
    let drawings = crate::cmd::place::document::DOCUMENT_READS.with(std::cell::Cell::get) - drawings;
    let checks = vectorcraft_eps::included_eps_reads() - checks;
    eprintln!("included EPS work: {drawings} drawing reads, {checks} open checks");
    // At most 8 drawing loads, each with at most 8 parses for checks, plus the outer import's 8.
    // Repeated structural reads share completed checks within each chain.
    assert!(drawings <= 8, "{drawings} drawing reads, {checks} open checks");
    assert!(checks <= 8 * 8 + 8, "{drawings} drawing reads, {checks} open checks");
    assert!(drawings > 0 && checks > 0, "both read paths were exercised");
}

/// A 300×20 TIFF of the CMYK color `inks`, half transparent.
fn see_through_inks([c, m, y, k]: [u8; 4]) -> Vec<u8> {
    use vectorcraft_render::encode::tiff::{ByteOrder, Compression, Image, Layout, Photometric, write as tiff};
    let data = [c, m, y, k, 128].repeat(300 * 20);
    let image = Image { width: 300, height: 20, data: &data, photometric: Photometric::Separated, samples: 5, bits: 8, alpha: true };
    let layout = Layout { byte_order: ByteOrder::Little, compression: Compression::None, ppi: 72.0, icc: None, xmp: None };
    tiff(&image, &layout).unwrap()
}

/// Saves a document linking to an image at `card`: one that has see-through inks, which became RGB as
/// it was read, when `inks`, and else an RGB one.
fn card_with_image(dir: &Folder, card: &str, inks: bool) {
    let photo = dir.file(if inks { "inks.tif" } else { "rgb.png" });
    if inks {
        write(&photo, &see_through_inks([0, 255, 0, 0]));
    } else {
        write(&photo, &crate::tests_links::png(300, 20, RED));
    }
    let mut s = session();
    crate::tests_links::place(&mut s, &photo);
    save(&mut s, card);
}

/// A file is read for placing and for drawing once in each color settings that show its inks in other
/// colors, and once for all settings when it shows no such inks. Each read, kept ones too, tells the
/// settings that its inks went through, and all of them share one copy of the file's bytes.
#[test]
fn a_placed_file_is_read_once_for_each_colors_of_its_inks() {
    use std::sync::Arc;
    use vectorcraft_color::cms;
    use vectorcraft_doc::placed_document::read;
    use vectorcraft_doc::source_icc::watch_inks;
    use vectorcraft_doc::{LinkInfo, PageBox};

    let dir = Folder::new("placed-ink-settings");
    let all = [cms::DEVICE_CMYK, cms::GENERIC_CMYK, cms::FOGRA51_CMYK].map(|cmyk| cms::for_document(None, Some(cmyk)));
    let drawn = || crate::cmd::place::document::DOCUMENT_READS.with(std::cell::Cell::get);
    for inks in [true, false] {
        let card = dir.file(if inks { "inks.vectorcraft" } else { "rgb.vectorcraft" });
        card_with_image(&dir, &card, inks);
        let bytes = std::fs::read(&card).unwrap();
        let place = || cmd::place::document::source(&card, &bytes, Some(&card), 1, false, PageBox::Crop, "file.place").unwrap();
        // The last settings twice: the second time from what is remembered.
        let sources = [0, 1, 2, 2].map(|i| cms::with_active(all[i].clone(), || watch_inks(place)));
        for ((_, noted), i) in sources.iter().zip([0, 1, 2, 2]) {
            let changed = noted.as_ref().map(|noted| all.each_ref().map(|now| noted.changed(now)));
            assert_eq!(changed, inks.then_some([i != 0, i != 1, i != 2]), "inks {inks}: placed in settings {i}");
        }
        let [first, second, third, again] = sources.map(|(source, _)| source);
        assert_eq!(first.blob.proxy != second.blob.proxy, inks, "the preview shows the inks of its settings");
        assert_eq!(third.blob.proxy, again.blob.proxy);
        let shared = [&second, &third, &again].map(|s| Arc::ptr_eq(&s.blob.bytes, &first.blob.bytes));
        assert_eq!(shared, [true; 3], "one copy of the bytes");

        let p = PlacedDocument {
            link: LinkInfo { page: Some(1), ..LinkInfo::new(&card) },
            key: first.key.clone(),
            bounding: false,
            page_box: first.page_box,
            width: first.frame.width(),
            height: first.frame.height(),
            xf: craft_geom::Affine::IDENTITY,
            placement: Default::default(),
        };
        let before = drawn();
        let show = |cms: &Arc<cms::Cms>| cms::with_active(cms.clone(), || watch_inks(|| read(&p, &first.blob.bytes).unwrap()));
        let shown = [0, 1, 2, 0, 1, 2].map(|i| show(&all[i]));
        assert_eq!(drawn() - before, 0, "inks {inks}: placing it kept a read for each settings");
        assert_eq!(Arc::ptr_eq(&shown[0].0, &shown[1].0), !inks, "inks {inks}: art of its own for other colors");
        for (i, (_, noted)) in shown.iter().enumerate() {
            let changed = noted.as_ref().map(|noted| all.each_ref().map(|now| noted.changed(now)));
            assert_eq!(changed, inks.then_some([i % 3 != 0, i % 3 != 1, i % 3 != 2]), "inks {inks}: shown in settings {}", i % 3);
        }
        let other = cms::for_document(None, Some(cms::FOGRA52_CMYK));
        let [new, kept] = [show(&other), show(&other)];
        assert_eq!(drawn() - before, usize::from(inks), "inks {inks}: read again for other colors alone");
        assert!(Arc::ptr_eq(&new.0, &kept.0));
    }
}

/// A document that places `card` and is assigned other CMYK profile `cmyk` after that, with the key of
/// the file, the preview made as it was placed, and the one made in the document's color settings. The
/// profile changes the color settings of the process: a test that calls this runs in one of its own.
fn placed_before_a_profile(card: &str, cmyk: &str) -> (Session, String, [std::sync::Arc<Vec<u8>>; 2]) {
    let mut s = session();
    let id = place(&mut s, card);
    let key = placed(&s, id).key;
    let old = s.doc().unwrap().doc.images[&key].proxy.clone().unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk": cmyk})).unwrap();
    let bytes = std::fs::read(card).unwrap();
    let now = crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc);
    let source = || cmd::place::document::source(card, &bytes, Some(card), 1, false, vectorcraft_doc::PageBox::Crop, "file.place").unwrap();
    let new = vectorcraft_color::cms::with_active(now, source).blob.proxy.unwrap();
    (s, key, [old, new])
}

/// A save and a recovery copy store the preview of a placed file in the colors its inks have in the
/// document, also when a profile was assigned after the file was placed. The open document keeps its own.
#[test]
fn a_save_stores_the_preview_of_a_placed_file_in_the_documents_colors() {
    use vectorcraft_color::cms;
    if !crate::tests::in_own_process("tests::placed_document::a_save_stores_the_preview_of_a_placed_file_in_the_documents_colors") {
        return;
    }
    let dir = Folder::new("placed-saved-colors");
    let card = dir.file("card.vectorcraft");
    card_with_image(&dir, &card, true);
    let mut seen = std::collections::BTreeSet::new();
    for (i, cmyk) in [cms::DEVICE_CMYK, cms::FOGRA52_CMYK].into_iter().enumerate() {
        let (mut s, key, [old, new]) = placed_before_a_profile(&card, cmyk);
        assert!(old != new, "{cmyk}: the inks show in other colors");
        let stored = cmd::links::with_previews_apart(&s.doc().unwrap().doc).images[&key].proxy.clone().unwrap();
        assert!(stored == new, "{cmyk}: what a save stores");
        let host = dir.file(&format!("host-{i}.vectorcraft"));
        save(&mut s, &host);
        assert!(s.doc().unwrap().doc.images[&key].proxy.as_ref() == Some(&old), "{cmyk}: the open document's own");
        let saved = vectorcraft_format::load(&std::fs::read(&host).unwrap()).unwrap();
        let blob = &saved.images[&key];
        assert!(blob.is_proxy() && blob.bytes == new, "{cmyk}: the saved file's");
        seen.insert(blob.bytes.to_vec());
    }
    assert_eq!(seen.len(), 2, "a preview for each profile");
}

#[test]
fn a_save_refreshes_the_preview_of_a_placed_file_after_another_read() {
    use vectorcraft_color::cms;
    use vectorcraft_doc::{ImageBlob, placed_document::prime};

    if !crate::tests::in_own_process("tests::placed_document::a_save_refreshes_the_preview_of_a_placed_file_after_another_read") {
        return;
    }
    let dir = Folder::new("placed-saved-new-read");
    let card = dir.file("card.vectorcraft");
    card_with_image(&dir, &card, true);
    let (s, key, [old, new]) = placed_before_a_profile(&card, cms::DEVICE_CMYK);
    let d = &s.doc().unwrap().doc;
    let stored = || cmd::links::with_previews_apart(d).images[&key].proxy.clone().unwrap();
    let first = stored();
    assert!(first == new && first != old, "the save uses the document's colors");

    let mut other = Document::new(100.0, 50.0);
    // An image keeps the read apart by link folder.
    other.images.insert("photo".into(), ImageBlob::new("image/png", crate::tests_links::png(1, 1, RED)));
    let frame = other.artboards[0].rect;
    let art = Node::path(other.alloc_id(), shapes::rectangle(frame), look(BLUE));
    d.visit_placed(|_, p| {
        cms::with_active(cmd::colormgmt::doc_cms(d), || prime(p, d.images[&key].bytes.clone(), (other.clone(), art.clone(), frame)));
    });

    let second = stored();
    assert!(second != first && second != old, "the save uses the new read's artwork");
}

/// The preview in an opened file counts as made in the document's color settings, so a save after a
/// profile is assigned makes it again from the file, though nothing drew the document before.
#[test]
fn a_preview_in_an_opened_file_is_made_again_after_a_profile_is_assigned() {
    use vectorcraft_color::cms;
    if !crate::tests::in_own_process("tests::placed_document::a_preview_in_an_opened_file_is_made_again_after_a_profile_is_assigned") {
        return;
    }
    let dir = Folder::new("placed-opened-colors");
    let (card, host) = (dir.file("card.vectorcraft"), dir.file("host.vectorcraft"));
    card_with_image(&dir, &card, true);
    let (mut s, key, [_, new]) = placed_before_a_profile(&card, cms::DEVICE_CMYK);
    let (mut s, unseen) = opened_with_an_unseen_preview(&mut s, &host, &key, Some(true));
    assert!(stored_preview(&s, &key) == unseen, "the document's own color settings");
    s.execute("edit.assignProfile", &json!({"cmyk": cms::FOGRA52_CMYK})).unwrap();
    let other = stored_preview(&s, &key);
    assert!(other != unseen && other != new, "another profile");
    s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    assert!(stored_preview(&s, &key) == unseen, "the first profile again");
}

/// Saves `s` to `host` and opens it in a session of its own, with a red preview of placed file `key` that was never
/// seen before and records `rich_black` when that is given → (the session, that preview).
fn opened_with_an_unseen_preview(s: &mut Session, host: &str, key: &str, rich_black: Option<bool>) -> (Session, std::sync::Arc<Vec<u8>>) {
    save(s, host);
    let mut d = vectorcraft_format::load(&std::fs::read(host).unwrap()).unwrap();
    let png = crate::tests_links::png(31, 3, RED);
    let bytes = if let Some(rich) = rich_black { vectorcraft_render::placed_document::with_black(png, rich) } else { png };
    let mut blob = vectorcraft_doc::ImageBlob::new("image/png", bytes);
    blob.proxy = Some(blob.bytes.clone());
    d.images.insert(key.to_owned(), blob.clone());
    write(host, &vectorcraft_format::save_file(&d));
    (opened(host), blob.bytes)
}

/// A session that opened `host` and has the bytes of its placed files at hand.
fn opened(host: &str) -> Session {
    let mut s = session();
    open(&mut s, host);
    let d = &s.doc().unwrap().doc;
    d.visit_placed(|_, p| assert!(vectorcraft_doc::placed_document::full_bytes(p, &d.images[&p.key]).is_some()));
    s
}

/// The preview of placed file `key` that a save of the front document of `s` stores.
fn stored_preview(s: &Session, key: &str) -> std::sync::Arc<Vec<u8>> {
    vectorcraft_doc::placed_document::saved_preview(&cmd::links::with_previews_apart(&s.doc().unwrap().doc).images[key]).unwrap().clone()
}

/// The preview of a placed file shows pure CMYK black as the canvas does. After Appearance of Black › On Screen
/// changes, a save stores a new one, also of an opened document, and so does placing the file again, unless the
/// file was read under the previous choice. A save under rich black also replaces a preview without a record of
/// its black while a read of the file is kept. It keeps the preview of a file that is missing.
#[test]
fn the_preview_of_a_placed_file_follows_the_black_on_screen() {
    if !crate::tests::in_own_process("tests::placed_document::the_preview_of_a_placed_file_follows_the_black_on_screen") {
        return;
    }
    let ink = Color::cmyk(0.0, 0.0, 0.0, 1.0);
    let gray = ink.to_rgb().map(|v| (v * 255.0).round() as u8);
    assert!(!near(gray, [0; 3]), "the profile shows the ink as a dark gray: {gray:?}");
    let shows = |preview: &[u8], black: [u8; 3]| {
        let picture = image::load_from_memory(preview).unwrap().to_rgb8();
        near(picture.get_pixel(picture.width() / 2, picture.height() / 2).0, black)
    };
    let choose = |s: &mut Session, black: &str| {
        s.execute("prefs.set", &json!({"key": "blackOnScreen", "value": black})).unwrap();
    };
    let dir = Folder::new("placed-black-on-screen");
    let (card, host) = (dir.file("card.vectorcraft"), dir.file("host.vectorcraft"));
    let mut d = Document::new_with_mode(100.0, 50.0, vectorcraft_doc::ColorMode::Cmyk);
    let art = Appearance::basic(Paint::solid(ink), Paint::None, 0.0);
    let (id, layer) = (d.alloc_id(), d.layers[0].id);
    d.insert(Some(layer), 0, Node::path(id, shapes::rectangle(d.artboards[0].rect), art)).unwrap();
    let bytes = vectorcraft_format::save_file(&d);
    write(&card, &bytes);

    let mut s = session();
    let id = place(&mut s, &card);
    let key = placed(&s, id).key;
    let own = |s: &Session| s.doc().unwrap().doc.images[&key].proxy.clone().unwrap();
    let rich = own(&s);
    assert!(shows(&rich, [0; 3]), "RGB black by default");
    assert!(stored_preview(&s, &key) == rich);
    choose(&mut s, "accurate");
    let params = json!({"path": card, "at": [200, 150]});
    let read = s.prepare_place(&params).unwrap().read().unwrap();
    choose(&mut s, "rich");
    s.place_read(read).unwrap();
    assert!(own(&s) == rich, "the background read keeps the preview that matches the screen");

    choose(&mut s, "accurate");
    let accurate = stored_preview(&s, &key);
    assert!(shows(&accurate, gray), "a save stores the ink's color");
    assert!(own(&s) == rich, "the open document keeps its own");
    place(&mut s, &card);
    assert!(own(&s) == accurate, "placing the file again brings the new one");
    choose(&mut s, "rich");
    assert!(stored_preview(&s, &key) == rich);

    save(&mut s, &host);
    let mut other = opened(&host);
    assert!(own(&other) == rich, "what the save stored");
    choose(&mut other, "accurate");
    assert!(stored_preview(&other, &key) == accurate, "an opened document");
    choose(&mut other, "rich");
    assert!(stored_preview(&other, &key) == rich);

    let (mut older, unrecorded) = opened_with_an_unseen_preview(&mut s, &host, &key, None);
    choose(&mut older, "accurate");
    assert!(stored_preview(&older, &key) == unrecorded, "accurate black keeps the unrecorded preview");
    choose(&mut older, "rich");
    save(&mut older, &host);
    let saved = vectorcraft_format::load(&std::fs::read(&host).unwrap()).unwrap();
    let preview = vectorcraft_doc::placed_document::saved_preview(&saved.images[&key]).unwrap();
    assert!(*preview == rich, "rich black replaces the unrecorded preview from the kept read");

    let mut unread = session();
    let unread_key = "unread-placed-black".to_owned();
    let mut blob = vectorcraft_doc::ImageBlob::new("application/octet-stream", bytes);
    blob.proxy = Some(unrecorded.clone());
    let doc = std::sync::Arc::make_mut(&mut unread.doc_mut().unwrap().doc);
    place_from(doc, std::slice::from_ref(&unread_key), &blob, &["unread"]);
    assert!(stored_preview(&unread, &unread_key) == unrecorded, "rich black keeps the preview when only the bytes are at hand");

    let missing_key = "missing-placed-black".to_owned();
    let tagged = vectorcraft_render::placed_document::with_black(unrecorded.to_vec(), false);
    let mut blob = vectorcraft_doc::ImageBlob::new("image/png", tagged);
    blob.proxy = Some(blob.bytes.clone());
    let doc = std::sync::Arc::make_mut(&mut unread.doc_mut().unwrap().doc);
    place_from(doc, std::slice::from_ref(&missing_key), &blob, &["missing"]);
    let missing = dir.file("missing.vectorcraft");
    save(&mut unread, &missing);
    let saved = vectorcraft_format::load(&std::fs::read(&missing).unwrap()).unwrap();
    let preview = vectorcraft_doc::placed_document::saved_preview(&saved.images[&missing_key]).unwrap();
    assert!(*preview == blob.bytes, "saving keeps the missing file's preview with its black record");

    place(&mut older, &card);
    assert!(own(&older) == rich, "placing the file replaces it");
}

/// Placing a file again after a profile was assigned gives the document the preview made then.
#[test]
fn placing_a_file_again_replaces_a_preview_in_other_colors() {
    if !crate::tests::in_own_process("tests::placed_document::placing_a_file_again_replaces_a_preview_in_other_colors") {
        return;
    }
    let dir = Folder::new("placed-again-colors");
    let card = dir.file("card.vectorcraft");
    card_with_image(&dir, &card, true);
    let (mut s, key, [old, new]) = placed_before_a_profile(&card, vectorcraft_color::cms::DEVICE_CMYK);
    assert!(old != new, "the inks show in other colors");
    let id = place(&mut s, &card);
    assert_eq!(placed(&s, id).key, key, "one file, one key");
    let blob = &s.doc().unwrap().doc.images[&key];
    assert!(!blob.is_proxy() && blob.proxy.as_ref() == Some(&new));
}

/// Equal files that link to images have a key and a preview for each folder: placing the second one
/// leaves the first one's preview, and a save makes that again in the document's colors.
#[test]
fn equal_placed_files_in_different_folders_have_previews_of_their_own() {
    if !crate::tests::in_own_process("tests::placed_document::equal_placed_files_in_different_folders_have_previews_of_their_own") {
        return;
    }
    let dir = Folder::new("placed-colors-first");
    let other = Folder::new("placed-colors-second");
    let card = dir.file("card.vectorcraft");
    let copy = other.file("card.vectorcraft");
    card_with_image(&dir, &card, true);
    std::fs::copy(&card, &copy).unwrap();
    std::fs::copy(dir.file("inks.tif"), other.file("inks.tif")).unwrap();

    let (mut s, key, [old, new]) = placed_before_a_profile(&card, vectorcraft_color::cms::DEVICE_CMYK);
    assert!(old != new, "the inks show in other colors");
    let id = place(&mut s, &copy);
    let own = placed(&s, id).key;
    assert_eq!(own, format!("{key} 2"), "a key for the second folder");
    let d = &s.doc().unwrap().doc;
    assert!(d.images[&key].proxy.as_ref() == Some(&old), "placing keeps the stored preview");
    assert!(d.images[&own].proxy.as_ref() == Some(&new), "the second folder's own");
    let saved = cmd::links::with_previews_apart(d);
    assert!(saved.images[&key].proxy.as_ref() == Some(&new), "saving makes the first folder's again");
}

/// The bytes of a document titled `title` that links to the image `photo` in its own folder, which it
/// has a gray preview of and has never read.
fn card_with_unread_photo(dir: &Folder, title: &str, photo: &str) -> Vec<u8> {
    use vectorcraft_doc::{ImageBlob, ImageObject, LinkInfo};

    let mut d = Document::new(100.0, 50.0);
    d.title = title.into();
    let mut preview = ImageBlob::new("image/png", crate::tests_links::png(4, 2, [128; 3]));
    preview.proxy = Some(preview.bytes.clone());
    d.images.insert("photo".into(), preview);
    let link = LinkInfo { relative: Some(photo.into()), ..LinkInfo::new(dir.file(&format!("gone/{photo}"))) };
    let xf = craft_geom::Affine::scale(25.0);
    let im = ImageObject { key: "photo".into(), width: 4, height: 2, xf, link: Some(link), placement: Default::default(), pixels: None };
    let (id, layer) = (d.alloc_id(), d.layers[0].id);
    d.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
    vectorcraft_format::save_file(&d)
}

/// Which of `photos` the art of placed document `id` holds, once the resources of the placed files are
/// in the document.
fn photos_shown(s: &Session, id: NodeId, photos: &[Vec<u8>]) -> Vec<usize> {
    let d = &s.doc().unwrap().doc;
    let mounted = d.with_read_resources().unwrap();
    let read = placed(s, id).art_read(Some(&mounted)).0.unwrap();
    (0..photos.len()).filter(|&i| read.doc.images.values().any(|blob| *blob.bytes == photos[i])).collect()
}

/// Two equal files in two folders, each with another image under the name they link to: each placed
/// document shows the image of its own folder, a third one shares the key of its folder, and one
/// relinked to the other folder takes that folder's key.
#[test]
fn equal_placed_files_show_the_images_of_their_own_folders() {
    let dir = Folder::new("placed-equal-files");
    let bytes = card_with_unread_photo(&dir, "equal files, own images", "photo.png");
    let photos = [crate::tests_links::png(8, 4, RED), crate::tests_links::png(12, 6, BLUE)];
    let cards = ["a", "b"].map(|folder| dir.file(&format!("{folder}/card.vectorcraft")));
    for (folder, photo) in ["a", "b"].into_iter().zip(&photos) {
        write(&dir.file(&format!("{folder}/card.vectorcraft")), &bytes);
        write(&dir.file(&format!("{folder}/photo.png")), photo);
    }
    let mut s = session();
    let [first, second, again] = [&cards[0], &cards[1], &cards[1]].map(|card| place(&mut s, card));
    let [a, b, c] = [first, second, again].map(|id| placed(&s, id).key);
    assert_eq!((b.as_str(), c.as_str()), (format!("{a} 2").as_str(), b.as_str()));
    assert_eq!([first, second, again].map(|id| photos_shown(&s, id, &photos)), [vec![0], vec![1], vec![1]]);
    let previews = [&a, &b].map(|key| s.doc().unwrap().doc.images[key].proxy.clone().unwrap());
    assert!(previews[0] != previews[1], "a preview for each folder");

    s.execute("links.relink", &json!({"ids": [second.0], "path": cards[0]})).unwrap();
    assert_eq!([second, again].map(|id| placed(&s, id).key), [a, b]);
    assert_eq!([second, again].map(|id| photos_shown(&s, id, &photos)), [vec![0], vec![1]]);
}

/// A document that stores one key for equal files in two folders has a key for each once it is opened,
/// with a preview of what the file shows in that folder.
#[test]
fn a_document_with_one_key_for_two_folders_opens_with_a_key_for_each() {
    let dir = Folder::new("placed-one-key");
    let bytes = card_with_unread_photo(&dir, "one key, two folders", "photo.png");
    let mut s = session();
    let ids = [("a", RED), ("b", BLUE)].map(|(folder, color)| {
        let card = dir.file(&format!("{folder}/card.vectorcraft"));
        write(&card, &bytes);
        write(&dir.file(&format!("{folder}/photo.png")), &crate::tests_links::png(8, 4, color));
        place(&mut s, &card)
    });
    let [key, copy] = ids.map(|id| placed(&s, id).key);
    let previews = [&key, &copy].map(|key| s.doc().unwrap().doc.images[key].proxy.clone().unwrap());
    let mut d = Document::clone(&s.doc().unwrap().doc);
    d.images.remove(&copy);
    d.edit_nodes_where(
        |n| matches!(&n.kind, NodeKind::PlacedDocument(p) if p.key == copy),
        |n| {
            if let NodeKind::PlacedDocument(p) = &mut n.kind {
                p.key.clone_from(&key);
            }
        },
    );
    let host = dir.file("host.vectorcraft");
    write(&host, &vectorcraft_format::save_file(&d));

    let mut s = session();
    open(&mut s, &host);
    let d = &s.doc().unwrap().doc;
    let mut shown = vec![];
    d.visit_placed(|_, p| shown.push(p.key.clone()));
    assert_eq!(shown, [key.clone(), format!("{key} 2")]);
    let blobs = [&shown[0], &shown[1]].map(|key| &d.images[key]);
    assert!(blobs[0].is_proxy() && blobs[1].is_proxy(), "previews alone are stored");
    assert!(blobs.map(|blob| blob.bytes.clone()) == previews, "each folder's own preview");
}

/// Copies object `id` of the front document.
fn copy(s: &mut Session, id: NodeId) {
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
}

/// Pastes the one object copied and returns the placed document it holds.
fn paste(s: &mut Session) -> (NodeId, PlacedDocument) {
    let pasted = s.execute("edit.paste", &json!({})).unwrap();
    let id = NodeId(pasted["ids"][0].as_u64().unwrap());
    (id, placed(s, id))
}

/// Writes `bytes` as `card.vectorcraft` into folders a and b of `dir` and returns the two paths.
fn two_cards(dir: &Folder, bytes: &[u8]) -> [String; 2] {
    ["a", "b"].map(|folder| {
        let card = dir.file(&format!("{folder}/card.vectorcraft"));
        write(&card, bytes);
        card
    })
}

/// Places the two files `cards`, each in a new document, and pastes the second into the first's document
/// twice. Returns the key of the placed files and the keys of the two pasted ones.
fn pasted_from_another_folder(cards: &[String; 2]) -> (String, [String; 2]) {
    let mut s = session();
    let first = place(&mut s, &cards[0]);
    let key = placed(&s, first).key;
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let second = place(&mut s, &cards[1]);
    let copied = placed(&s, second);
    assert_eq!(copied.key, key, "equal files");
    let [a, b] = [0, 1].map(|i| s.docs[i].doc.images[&key].clone());
    assert!(a == b, "the same content and preview");
    copy(&mut s, second);
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    let pasted = [paste(&mut s).1, paste(&mut s).1];
    assert_eq!([&pasted[0].link.path, &pasted[1].link.path], [&copied.link.path; 2]);
    assert_eq!(placed(&s, first).key, key);
    (key, pasted.map(|p| p.key))
}

/// Equal files in two folders whose linked image is missing in both have equal previews. One pasted into
/// a document that shows the other gets a key of its own, as its links lead to another folder, and a
/// second paste shares that key.
#[test]
fn a_pasted_placed_file_that_links_to_files_has_a_key_for_its_folder() {
    let dir = Folder::new("placed-pasted-folder");
    let cards = two_cards(&dir, &card_with_unread_photo(&dir, "pasted into another folder's key", "photo.png"));
    let (key, pasted) = pasted_from_another_folder(&cards);
    let own = format!("{key} 2");
    assert_eq!(pasted, [own.clone(), own]);
}

/// A placed file pasted into another document, where it gets a numbered key, and pasted back from there
/// has the key that its first document shows the folder under.
#[test]
fn a_placed_file_pasted_there_and_back_shares_the_key_of_its_folder() {
    let dir = Folder::new("placed-pasted-back");
    let cards = two_cards(&dir, &card_with_unread_photo(&dir, "pasted there and back", "photo.png"));
    let mut s = session();
    let first = place(&mut s, &cards[0]);
    let key = placed(&s, first).key;
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let second = place(&mut s, &cards[1]);
    copy(&mut s, second);
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    let (there, p) = paste(&mut s);
    assert_eq!(p.key, format!("{key} 2"));
    copy(&mut s, there);
    s.execute("document.activate", &json!({"index": 1})).unwrap();
    assert_eq!(paste(&mut s).1.key, key);
    assert_eq!(s.doc().unwrap().doc.images.keys().collect::<Vec<_>>(), [&key]);
}

/// Equal files that link to no file share one key in a document they are pasted into.
#[test]
fn a_pasted_placed_file_without_links_shares_the_key_of_another_folder() {
    let dir = Folder::new("placed-pasted-plain");
    let plain = dir.file("plain.vectorcraft");
    source(&plain, 40.0, 20.0, BLUE, 0);
    let cards = two_cards(&dir, &std::fs::read(&plain).unwrap());
    let (key, pasted) = pasted_from_another_folder(&cards);
    assert_eq!(pasted, [key.clone(), key]);
}

/// A pasted symbol, pattern or brush with a placed file in its art has a key of its own for that file
/// when the document shows an equal file from another folder.
#[test]
fn a_placed_file_in_a_pasted_definition_has_a_key_for_its_folder() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    let dir = Folder::new("placed-pasted-definitions");
    let cards = two_cards(&dir, &card_with_unread_photo(&dir, "pasted in definitions", "photo.png"));
    let mut s = session();
    let id = place(&mut s, &cards[1]);
    let PlacedDocument { key, link, .. } = placed(&s, id);
    let line = NodeId(s.execute("shape.line", &json!({"x1": 20, "y1": 150, "x2": 380, "y2": 150})).unwrap()["id"].as_u64().unwrap());
    let art = s.doc().unwrap().doc.node(id).unwrap().clone();
    let [instance, filled] = {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        vectorcraft_brush::store(
            d,
            &[Brush { name: "Card Dots".into(), kind: BrushKind::Scatter(Scatter { art: art.clone(), ..Default::default() }) }],
        );
        let art = std::sync::Arc::new(art);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Card".into(), art: art.clone() });
        d.patterns
            .push(vectorcraft_doc::PatternDef { tile: Rect::new(0.0, 0.0, 100.0, 50.0), ..vectorcraft_doc::PatternDef::new("Card", vec![art]) });
        let layer = d.layers[0].id;
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Card".into(), xf: craft_geom::Affine::IDENTITY });
        let fill = Appearance::basic(Paint::Pattern { pattern: "Card".into(), xf: Default::default() }, Paint::None, 0.0);
        let filled = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), fill);
        [instance, filled].map(|n| {
            let id = n.id;
            d.insert(Some(layer), 0, n).unwrap();
            id
        })
    };
    s.execute("brush.apply", &json!({"name": "Card Dots", "ids": [line.0]})).unwrap();

    for (kind, copied) in [("symbol", instance), ("pattern", filled), ("brush", line)] {
        s.execute("document.activate", &json!({"index": 0})).unwrap();
        copy(&mut s, copied);
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let first = place(&mut s, &cards[0]);
        let path = placed(&s, first).link.path;
        s.execute("edit.paste", &json!({})).unwrap();
        let mut shown = std::collections::BTreeSet::new();
        cmd::links::with_brush_art(&s.doc().unwrap().doc).visit_placed(|_, p| {
            shown.insert((p.link.path.clone(), p.key.clone()));
        });
        let own = [(path, key.clone()), (link.path.clone(), format!("{key} 2"))];
        assert_eq!(shown, std::collections::BTreeSet::from(own), "{kind}");
    }
}

/// Writes a card into folders a and b of `dir`, each with another photo under the name the card links to.
/// Returns the paths of the cards and the photos.
fn two_cards_with_photos(dir: &Folder, title: &str) -> ([String; 2], [Vec<u8>; 2]) {
    let cards = two_cards(dir, &card_with_unread_photo(dir, title, "photo.png"));
    let photos = [crate::tests_links::png(8, 4, RED), crate::tests_links::png(12, 6, BLUE)];
    for (folder, photo) in ["a", "b"].into_iter().zip(&photos) {
        write(&dir.file(&format!("{folder}/photo.png")), photo);
    }
    (cards, photos)
}

/// A placed file pasted after the object it was copied from was relinked to an equal file in another
/// folder and deleted has the preview it was copied with, not the one the document still stores under
/// its key.
#[test]
fn a_placed_file_pasted_after_its_relinked_object_is_deleted_keeps_its_preview() {
    let dir = Folder::new("placed-pasted-deleted");
    let (cards, photos) = two_cards_with_photos(&dir, "pasted after a relink and a delete");
    let mut s = session();
    let id = place(&mut s, &cards[0]);
    let PlacedDocument { key, link, .. } = placed(&s, id);
    let preview = |s: &Session, key: &str| s.doc().unwrap().doc.images[key].proxy.clone().unwrap();
    let copied = preview(&s, &key);
    copy(&mut s, id);
    s.execute("links.relink", &json!({"ids": [id.0], "path": cards[1]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
    assert!(preview(&s, &key) != copied, "the key has the preview of the other folder");
    let (pasted, p) = paste(&mut s);
    assert_eq!((&p.link.path, &p.key), (&link.path, &format!("{key} 2")));
    assert!(preview(&s, &p.key) == copied, "the preview it was copied with");
    assert_eq!(photos_shown(&s, pasted, &photos), [0]);
    let again = paste(&mut s).1;
    assert_eq!(again.key, p.key, "a second paste shares the key");
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.images.get_mut(&p.key).unwrap().proxy = Some(std::sync::Arc::new(crate::tests_links::png(6, 3, BLUE)));
    let again = paste(&mut s).1;
    assert_eq!(again.key, p.key, "also when its preview was made again since");
}

/// A placed file copied whole keeps its content when the document has only the preview of that file, under
/// another number, by the time it is pasted.
#[test]
fn a_placed_file_pasted_beside_its_preview_alone_keeps_its_content() {
    let dir = Folder::new("placed-pasted-beside-preview");
    let cards = two_cards(&dir, &card_with_unread_photo(&dir, "pasted beside a preview", "photo.png"));
    let mut s = session();
    let id = place(&mut s, &cards[0]);
    let key = placed(&s, id).key;
    copy(&mut s, id);
    let numbered = format!("{key} 2");
    let whole = {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let whole = d.images.remove(&key).unwrap();
        let preview = whole.proxy.clone().unwrap();
        let alone = vectorcraft_doc::ImageBlob { bytes: preview.clone(), proxy: Some(preview), ..whole.clone() };
        assert!(alone.is_proxy() && !whole.is_proxy());
        d.images.insert(numbered.clone(), alone);
        let NodeKind::PlacedDocument(p) = &mut d.node_mut(id).unwrap().kind else { panic!("expected a placed document") };
        p.key = numbered;
        whole
    };
    let p = paste(&mut s).1;
    assert_eq!(p.key, key);
    assert!(s.doc().unwrap().doc.images[&key].bytes == whole.bytes, "the whole file is stored");
}

/// A placed file pasted after a profile was assigned, the file was placed again from the same folder and
/// both objects were deleted keeps its key, with the preview in the document's colors.
#[test]
fn a_placed_file_pasted_after_its_preview_was_made_again_keeps_its_key() {
    if !crate::tests::in_own_process("tests::placed_document::a_placed_file_pasted_after_its_preview_was_made_again_keeps_its_key") {
        return;
    }
    let dir = Folder::new("placed-pasted-same-folder");
    let card = dir.file("card.vectorcraft");
    card_with_image(&dir, &card, true);
    let mut s = session();
    let id = place(&mut s, &card);
    let key = placed(&s, id).key;
    let preview = |s: &Session| s.doc().unwrap().doc.images[&key].proxy.clone().unwrap();
    let copied = preview(&s);
    copy(&mut s, id);
    s.execute("edit.assignProfile", &json!({"cmyk": vectorcraft_color::cms::DEVICE_CMYK})).unwrap();
    let again = place(&mut s, &card);
    let current = preview(&s);
    assert!(current != copied, "the inks show in other colors");
    s.execute("edit.clear", &json!({"ids": [id.0, again.0]})).unwrap();
    let (pasted, p) = paste(&mut s);
    assert_eq!(p.key, key);
    assert!(preview(&s) == current, "the preview in the document's colors");

    // A copy from a document that stores only the preview.
    s.execute("edit.clear", &json!({"ids": [pasted.0]})).unwrap();
    let mut only_preview = vectorcraft_doc::ImageBlob::new("image/png", copied.to_vec());
    only_preview.proxy = Some(only_preview.bytes.clone());
    s.clipboard.images.insert(key.clone(), only_preview);
    assert_eq!(paste(&mut s).1.key, key, "only the preview is copied");
    assert!(!s.doc().unwrap().doc.images[&key].is_proxy(), "the document keeps the file");
}

/// A placed file copied, relinked to an equal file in another folder and pasted back shows the images of
/// the folder it was copied with. The paste reads the file under its new key.
#[test]
fn a_placed_file_pasted_after_a_relink_shows_the_images_of_its_own_folder() {
    let dir = Folder::new("placed-pasted-relinked");
    let (cards, photos) = two_cards_with_photos(&dir, "pasted after a relink");
    let mut s = session();
    let id = place(&mut s, &cards[0]);
    let PlacedDocument { key, link, .. } = placed(&s, id);
    copy(&mut s, id);
    s.execute("links.relink", &json!({"ids": [id.0], "path": cards[1]})).unwrap();
    assert_eq!(placed(&s, id).key, key, "no other object shows the key");
    let (pasted, p) = paste(&mut s);
    let bytes = &s.doc().unwrap().doc.images[&p.key].bytes;
    assert!(vectorcraft_doc::placed_document::read_cached_file(&p, bytes).is_some(), "its art is at hand");
    assert_eq!((p.link.path, p.key), (link.path, format!("{key} 2")));
    assert_eq!([id, pasted].map(|id| photos_shown(&s, id, &photos)), [vec![1], vec![0]]);
}

/// A placed file pasted under a key of its own after a profile was assigned still has the preview it was
/// copied with, and a save makes that again in the document's colors.
#[test]
fn a_save_makes_the_preview_of_a_placed_file_pasted_under_another_key_again() {
    if !crate::tests::in_own_process("tests::placed_document::a_save_makes_the_preview_of_a_placed_file_pasted_under_another_key_again") {
        return;
    }
    let (dir, other) = (Folder::new("placed-pasted-colors-first"), Folder::new("placed-pasted-colors-second"));
    let (card, equal) = (dir.file("card.vectorcraft"), other.file("card.vectorcraft"));
    card_with_image(&dir, &card, true);
    std::fs::copy(&card, &equal).unwrap();
    std::fs::copy(dir.file("inks.tif"), other.file("inks.tif")).unwrap();

    let mut s = session();
    let id = place(&mut s, &card);
    let key = placed(&s, id).key;
    copy(&mut s, id);
    s.execute("links.relink", &json!({"ids": [id.0], "path": equal})).unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk": vectorcraft_color::cms::DEVICE_CMYK})).unwrap();
    let own = paste(&mut s).1.key;
    assert_eq!(own, format!("{key} 2"));
    let d = &s.doc().unwrap().doc;
    let old = d.images[&own].proxy.clone().unwrap();
    let saved = cmd::links::with_previews_apart(d);
    assert!(saved.images[&own].proxy.as_ref().is_some_and(|new| *new != old), "made again in the document's colors");
    assert!(saved.images[&own].proxy == saved.images[&key].proxy, "equal images in both folders");
}

/// A symbol whose placed file was relinked after its instance was copied stays the document's own: a paste
/// of the instance adds no image.
#[test]
fn a_pasted_instance_of_a_relinked_symbol_adds_no_placed_file() {
    let dir = Folder::new("placed-pasted-symbol");
    let cards = two_cards(&dir, &card_with_unread_photo(&dir, "pasted in a symbol", "photo.png"));
    let mut s = session();
    let id = place(&mut s, &cards[0]);
    let art = s.doc().unwrap().doc.node(id).unwrap().clone();
    let instance = {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Card".into(), art: std::sync::Arc::new(art) });
        let (instance, layer) = (d.alloc_id(), d.layers[0].id);
        let kind = NodeKind::SymbolInstance { symbol: "Card".into(), xf: craft_geom::Affine::IDENTITY };
        d.insert(Some(layer), 0, Node::new(instance, kind)).unwrap();
        d.remove(id).unwrap();
        instance
    };
    copy(&mut s, instance);
    assert_eq!(s.clipboard.symbols.len(), 1);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.update_links(|link| link.path.clone_from(&cards[1]));
    let mut paths = vec![];
    d.visit_placed(|_, p| paths.push(p.link.path.clone()));
    assert_eq!(paths, [cards[1].clone()]);
    let keys: Vec<String> = d.images.keys().cloned().collect();
    s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.images.keys().cloned().collect::<Vec<_>>(), keys);
}

/// A document in which each of `keys`, with the content `blob`, is placed from folder a and from folder b.
fn placed_from_two_folders(keys: &[String], blob: &vectorcraft_doc::ImageBlob) -> Document {
    let mut d = Document::new(100.0, 100.0);
    place_from(&mut d, keys, blob, &["a", "b"]);
    d
}

/// Places in `d` each of `keys`, with the content `blob`, from each of `folders`, which do not exist.
fn place_from(d: &mut Document, keys: &[String], blob: &vectorcraft_doc::ImageBlob, folders: &[&str]) {
    let layer = d.layers[0].id;
    for key in keys {
        d.images.insert(key.clone(), blob.clone());
        for folder in folders {
            let placed = PlacedDocument {
                link: vectorcraft_doc::LinkInfo::new(format!("/no-such-folder/{folder}/card.vectorcraft")),
                key: key.clone(),
                bounding: false,
                page_box: Default::default(),
                width: 40.0,
                height: 20.0,
                xf: craft_geom::Affine::IDENTITY,
                placement: Default::default(),
            };
            let id = d.alloc_id();
            d.insert(Some(layer), 0, Node::new(id, NodeKind::PlacedDocument(Box::new(placed)))).unwrap();
        }
    }
}

/// Pastes the files `keys`, with the content `blob`, placed from folder b into a document that has them
/// placed from folder a. Returns that document.
fn pasted_from_folder_b(keys: &[String], blob: &vectorcraft_doc::ImageBlob) -> Document {
    let mut s = session();
    place_from(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc), keys, blob, &["b"]);
    s.execute("select.all", &json!({})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    place_from(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc), keys, blob, &["a"]);
    let pasted = s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(pasted["ids"].as_array().unwrap().len(), keys.len());
    Document::clone(&s.doc().unwrap().doc)
}

/// Pasted files are checked for links up to the read limit. One past it gets a key for its folder, though
/// it links to nothing.
#[test]
fn pasted_files_without_links_share_keys_up_to_the_read_limit() {
    use vectorcraft_doc::placed_document::MAX_PLACED_READS;

    let bytes = vectorcraft_format::save_file(&Document::new(40.0, 20.0));
    let blob = vectorcraft_doc::ImageBlob::new("application/octet-stream", bytes);
    let keys: Vec<String> = (0..=MAX_PLACED_READS).map(|i| format!("no-links-pasted-{i:04}")).collect();
    let d = pasted_from_folder_b(&keys, &blob);
    let added: Vec<&String> = d.images.keys().filter(|key| !keys.contains(key)).collect();
    assert_eq!(added, [&format!("{} 2", keys[MAX_PLACED_READS])]);
}

/// A pasted file that can't be read gets a key for its folder, with the preview that was copied.
#[test]
fn a_pasted_file_that_cannot_be_read_has_a_key_for_its_folder() {
    let mut preview = vectorcraft_doc::ImageBlob::new("image/png", crate::tests_links::png(4, 2, RED));
    preview.proxy = Some(preview.bytes.clone());
    let d = pasted_from_folder_b(&["unreadable-pasted".into()], &preview);
    let mut shown = std::collections::BTreeMap::new();
    d.visit_placed(|_, p| {
        shown.insert(p.key.clone(), p.link.path.clone());
    });
    let expected = [("unreadable-pasted", "a"), ("unreadable-pasted 2", "b")]
        .map(|(key, folder)| (key.to_owned(), format!("/no-such-folder/{folder}/card.vectorcraft")));
    assert_eq!(shown, std::collections::BTreeMap::from(expected));
    assert!(d.images["unreadable-pasted 2"] == preview, "the preview that was copied");
}

/// A file that links to nothing keeps one key for two folders. That is checked for a limited number of
/// files, and the ones past it get a key for each folder.
#[test]
fn files_without_links_keep_one_key_for_two_folders_up_to_the_read_limit() {
    use vectorcraft_doc::placed_document::MAX_PLACED_READS;

    let _session = session();
    let bytes = vectorcraft_format::save_file(&Document::new(40.0, 20.0));
    let blob = vectorcraft_doc::ImageBlob::new("application/octet-stream", bytes);
    let keys: Vec<String> = (0..=MAX_PLACED_READS).map(|i| format!("no-links-two-folders-{i:04}")).collect();
    let mut d = placed_from_two_folders(&keys, &blob);
    cmd::place::document::keep_folders_apart(&mut d);
    let added: Vec<&String> = d.images.keys().filter(|key| !keys.contains(key)).collect();
    assert_eq!(added, [&format!("{} 2", keys[MAX_PLACED_READS])]);
}

/// A file that can't be read gets a key for each folder, each with the preview that was stored.
#[test]
fn a_file_that_cannot_be_read_keeps_its_preview_under_a_key_for_each_folder() {
    let _session = session();
    let mut preview = vectorcraft_doc::ImageBlob::new("image/png", crate::tests_links::png(4, 2, RED));
    preview.proxy = Some(preview.bytes.clone());
    let mut d = placed_from_two_folders(&["unreadable-two-folders".into()], &preview);
    cmd::place::document::keep_folders_apart(&mut d);
    let mut shown = std::collections::BTreeMap::new();
    d.visit_placed(|_, p| {
        shown.insert(p.link.path.clone(), p.key.clone());
    });
    let keys: std::collections::BTreeSet<&str> = shown.values().map(String::as_str).collect();
    assert_eq!(keys.into_iter().collect::<Vec<_>>(), ["unreadable-two-folders", "unreadable-two-folders 2"]);
    let stored: Vec<_> = shown.values().map(|key| d.images[key].proxy.clone()).collect();
    assert!(stored == [preview.proxy.clone(), preview.proxy], "both keep the stored preview");
}

/// A save makes the preview of a placed file again when no read of the file is kept any more, as an
/// image it links to can have changed, and stores the one made last when that image is gone. A copy of
/// the file's bytes shows the read that is kept, as on the canvas.
#[test]
fn a_save_makes_a_preview_again_once_the_read_it_was_made_from_is_dropped() {
    use vectorcraft_doc::placed_document::{read, read_cached_same_file};

    if !crate::tests::in_own_process("tests::placed_document::a_save_makes_a_preview_again_once_the_read_it_was_made_from_is_dropped") {
        return;
    }
    let dir = Folder::new("placed-preview-dropped-read");
    let (card, photo) = (dir.file("card.vectorcraft"), dir.file("photo.tif"));
    write(&card, &card_with_unread_photo(&dir, "a preview made again", "photo.tif"));
    write(&photo, &see_through_inks([0, 255, 0, 0]));
    let (s, key, [old, new]) = placed_before_a_profile(&card, vectorcraft_color::cms::DEVICE_CMYK);
    assert!(old != new, "the inks show in other colors");
    let mut d = Document::clone(&s.doc().unwrap().doc);
    let stored = |d: &Document| cmd::links::with_previews_apart(d).images[&key].proxy.clone().unwrap();
    // Another file read under the key takes the place of the read.
    let drop_read = |d: &Document| {
        let mut p = None;
        d.visit_placed(|_, placed| p = Some(placed.clone()));
        let (p, bytes) = (p.unwrap(), &d.images[&key].bytes);
        let other = std::sync::Arc::new(vectorcraft_format::save_file(&Document::new(100.0, 50.0)));
        vectorcraft_color::cms::with_active(crate::cmd::colormgmt::doc_cms(d), || {
            assert!(read_cached_same_file(&p, bytes).is_some(), "a read of the file is kept");
            read(&p, &other).expect("the other file is read");
            assert!(read_cached_same_file(&p, bytes).is_none(), "no read of the file is kept");
        });
    };
    let first = stored(&d);
    assert!(first == new, "the image as it was");
    write(&photo, &see_through_inks([255, 0, 0, 0]));
    assert!(stored(&d) == first, "the same read");
    let blob = d.images.get_mut(&key).unwrap();
    blob.bytes = std::sync::Arc::new(blob.bytes.to_vec());
    assert!(stored(&d) == first, "the same read for a copy of the bytes");
    drop_read(&d);
    let second = stored(&d);
    assert!(second != first && second != old, "the changed image");
    std::fs::remove_file(&photo).unwrap();
    drop_read(&d);
    assert!(stored(&d) == second, "the image is gone");
}

/// A caller confined to some folders and the person at the keyboard each get reads of their own of a
/// placed file, in each color settings and whoever placed and drew it first: a linked image outside the
/// folders shows its stored preview to the confined caller alone.
#[test]
fn a_placed_file_is_read_apart_for_callers_that_may_read_different_files() {
    use vectorcraft_color::cms;
    use vectorcraft_doc::placed_document::{read, read_cached, read_in_active_colors, unread_links};
    use vectorcraft_doc::{LinkInfo, PageBox};

    let (dir, other) = (Folder::new("placed-ink-scope"), Folder::new("placed-ink-scope-other"));
    let (card, outside) = (dir.file("card.vectorcraft"), other.file("outside.png"));
    card_with_image(&dir, &card, true);
    write(&outside, &crate::tests_links::png(600, 300, RED));
    let mut s = session();
    open(&mut s, &card);
    crate::tests_links::place(&mut s, &outside);
    save(&mut s, &card);

    let root = std::path::Path::new(&card).parent().unwrap();
    let roots = crate::file_access::AutomationRoots::new(&[root], &[]).unwrap().unwrap();
    let all = [cms::DEVICE_CMYK, cms::GENERIC_CMYK, cms::FOGRA51_CMYK].map(|cmyk| cms::for_document(None, Some(cmyk)));
    let bytes = std::fs::read(&card).unwrap();
    let source = || cmd::place::document::source(&card, &bytes, Some(&card), 1, false, PageBox::Crop, "file.place").unwrap();
    let place = || cms::with_active(all[0].clone(), source);
    let placed = |source: &cmd::place::document::Source| PlacedDocument {
        link: LinkInfo { page: Some(1), ..LinkInfo::new(&card) },
        key: source.key.clone(),
        bounding: false,
        page_box: source.page_box,
        width: source.frame.width(),
        height: source.frame.height(),
        xf: craft_geom::Affine::IDENTITY,
        placement: Default::default(),
    };
    let unread = |source: &cmd::place::document::Source, i: usize| {
        cms::with_active(all[i].clone(), || unread_links(&read(&placed(source), &source.blob.bytes).unwrap().doc))
    };
    let within = |source: &cmd::place::document::Source, i: usize| crate::file_access::confine(Some(&roots), || unread(source, i));

    let confined = crate::file_access::confine(Some(&roots), place);
    assert_eq!(within(&confined, 0), 1, "placed by a confined caller");
    assert_eq!(unread(&confined, 1), 0, "read again by the person");
    assert_eq!(within(&confined, 1), 1, "and by the confined caller after that");

    let own = place();
    assert_eq!(unread(&own, 0), 0, "placed by the person");
    assert_eq!(within(&own, 2), 1, "read again by the confined caller");
    assert_eq!(unread(&own, 2), 0, "and by the person after that");
    assert_eq!(within(&own, 0), 1, "the person's read is not the confined caller's");

    // A caller that may not read the file itself is given its art only when its document holds the
    // file's bytes.
    let outer = std::path::Path::new(&outside).parent().unwrap();
    let elsewhere = crate::file_access::AutomationRoots::new(&[outer], &[]).unwrap().unwrap();
    let p = placed(&own);
    let shown = |roots, blob| {
        crate::file_access::confine(Some(roots), || {
            read_in_active_colors(&p, blob);
            read_cached(&p).is_some()
        })
    };
    assert!(shown(&roots, None), "its file may be read");
    assert!(!shown(&elsewhere, None), "its file may not be read");
    assert!(shown(&elsewhere, Some(&own.blob)), "its document holds the file");

    // The commands of a script that may read the folder alone, each with a gate of its own.
    let gate = || crate::file_access::ScriptGate {
        read: crate::file_access::ScriptScope::of_folder(root),
        write: Default::default(),
        documents: vec![],
        held: vec![],
        linked: Default::default(),
        also: None,
    };
    let script = || crate::file_access::with_script_gate(gate(), place);
    let [first, again, person] = [script(), script(), place()].map(|source| source.blob.bytes);
    assert!(!std::sync::Arc::ptr_eq(&first, &own.blob.bytes), "a script's command is not given the person's read");
    assert!(std::sync::Arc::ptr_eq(&again, &first), "the script's next command is given the script's");
    assert!(std::sync::Arc::ptr_eq(&person, &own.blob.bytes), "and the person the person's");
}

#[test]
fn a_canceled_placement_does_not_cache_art_with_an_unresolved_pdf() {
    use vectorcraft_doc::cancel::{self, CancelToken};
    use vectorcraft_doc::placed_document::{key_for, read_cached};
    use vectorcraft_doc::{PageBox, links::hash_bytes};

    let dir = Folder::new("placed-canceled-nested-pdf");
    let (pdf, card) = (dir.file("logo.pdf"), dir.file("card.vectorcraft"));
    pdf_source(&pdf, "pdf", &[RED], 0);
    let pdf_bytes = std::fs::read(&pdf).unwrap();
    let pdf_key = key_for(&hash_bytes(&pdf_bytes), 1, false, PageBox::Crop);
    let mut d = Document::new(100.0, 50.0);
    // The card stores the link without the PDF bytes, so resolving it reads the PDF.
    let nested = PlacedDocument {
        link: vectorcraft_doc::LinkInfo { page: Some(1), ..cmd::links::link_info(&pdf, &pdf_bytes) },
        key: pdf_key.clone(),
        bounding: false,
        page_box: PageBox::Crop,
        width: 100.0,
        height: 50.0,
        xf: craft_geom::Affine::IDENTITY,
        placement: Default::default(),
    };
    let node = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(nested)));
    d.insert(Some(d.layers[0].id), 0, node).unwrap();
    let bytes = vectorcraft_format::save_file(&d);
    write(&card, &bytes);

    let token = CancelToken::new();
    token.cancel();
    let result = cancel::scope(&token, None, || cmd::place::document::source(&card, &bytes, Some(&card), 1, false, PageBox::Crop, "file.place"));
    assert!(matches!(result, Err(EngineError::Cancelled)));

    let mut s = session();
    let id = place(&mut s, &card);
    let art = read_cached(&placed(&s, id)).unwrap();
    assert_eq!(art.doc.images[&pdf_key].bytes.as_slice(), pdf_bytes.as_slice());
}

#[test]
fn saved_for_older_apps_with_a_precision_the_placed_art_is_rounded_too() {
    let dir = Folder::new("placed-precision");
    let src = dir.file("triangle.vectorcraft");
    let mut d = Document::new(100.0, 100.0);
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    let points = [(3.4876474632797176, 1.0), (90.0, 2.123456789), (40.0, 80.0)].map(|(x, y)| craft_geom::Point::new(x, y));
    let path = craft_geom::PathData::single(craft_geom::path::SubPath::polyline(&points, true));
    d.insert(Some(layer), 0, Node::path(id, path, look(BLUE))).unwrap();
    write(&src, &vectorcraft_format::save_file(&d));
    let mut s = session();
    place(&mut s, &src);
    // The coordinates of every anchor and handle in a file's layers.
    fn coords(v: &Value, out: &mut Vec<f64>) {
        match v {
            Value::Object(o) => {
                for a in o.get("anchors").and_then(Value::as_array).into_iter().flatten() {
                    out.extend(["p", "in", "out"].iter().filter_map(|k| a[*k].as_array()).flatten().filter_map(Value::as_f64));
                }
                o.values().for_each(|c| coords(c, out));
            }
            Value::Array(a) => a.iter().for_each(|c| coords(c, out)),
            _ => {}
        }
    }
    let mut saved = |p: Value| {
        let file: Value = serde_json::from_slice(&decode(&s.execute("document.serialize", &p).unwrap())).unwrap();
        assert!(!file.to_string().contains("placeddocument"), "{file}");
        let mut out = vec![];
        coords(&file["document"]["layers"], &mut out);
        out
    };
    let at4 = |x: f64| (x * 1e4).round() / 1e4 == x;
    let exact = saved(json!({"format": "vectorcraft", "version": 3}));
    assert!(exact.len() >= 6 && !exact.iter().all(|x| at4(*x)), "{exact:?}");
    let rounded = saved(json!({"format": "vectorcraft", "version": 3, "precision": 4}));
    assert_eq!(rounded.len(), exact.len());
    assert!(rounded.iter().all(|x| at4(*x)), "{rounded:?}");
    // The preview shows the rounded art the older app opens, not the placed file's exact art.
    let file = decode(&s.execute("file.saveCopy", &json!({"version": 3, "precision": 0, "preview": true})).unwrap());
    let preview = vectorcraft_format::preview(&file);
    assert!(preview.is_some());
    assert_eq!(preview, crate::cmd::fileio::preview_png(&vectorcraft_format::load(&file).unwrap()).unwrap());
    assert_ne!(preview, crate::cmd::fileio::preview_png(&s.doc().unwrap().doc).unwrap());
}

/// Saved for an older version, a placed document held only in stored brushes' art (a scatter
/// brush's art and a pattern brush's tile) is saved as the art it shows, with the resources that art
/// uses, and a precision save's preview shows that art as the file holds it, rounded. The current
/// version keeps it placed.
#[test]
fn saved_for_older_apps_placed_documents_in_brush_art_become_their_art() {
    let dir = Folder::new("placed-brush-older");
    let src = dir.file("badge.vectorcraft");
    // A symbol `Star` and a triangle off the whole-point grid.
    let mut d = Document::new(100.0, 100.0);
    let layer = d.layers[0].id;
    let star = Node::path(vectorcraft_doc::NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look(BLUE));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Star".into(), art: std::sync::Arc::new(star) });
    let id = d.alloc_id();
    d.insert(Some(layer), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Star".into(), xf: craft_geom::Affine::IDENTITY })).unwrap();
    let points = [(3.4876474632797176, 10.5), (96.5, 2.4876), (40.4876, 97.5)].map(|(x, y)| craft_geom::Point::new(x, y));
    let path = craft_geom::PathData::single(craft_geom::path::SubPath::polyline(&points, true));
    let id = d.alloc_id();
    d.insert(Some(layer), 1, Node::path(id, path, look(RED))).unwrap();
    write(&src, &vectorcraft_format::save_file(&d));
    let mut s = session();
    let id = place(&mut s, &src);
    let art = s.doc().unwrap().doc.node(id).unwrap().clone();
    s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let scatter = vectorcraft_brush::Scatter { art: art.clone(), ..Default::default() };
        let pattern = vectorcraft_brush::PatternBrush { side: art, ..Default::default() };
        vectorcraft_brush::store(
            d,
            &[
                vectorcraft_brush::Brush { name: "Badge Dots".into(), kind: vectorcraft_brush::BrushKind::Scatter(scatter) },
                vectorcraft_brush::Brush { name: "Badge Band".into(), kind: vectorcraft_brush::BrushKind::Pattern(pattern) },
            ],
        );
        assert!(!d.has_placed(), "only the brushes hold it");
    }
    let line = s.execute("shape.line", &json!({"x1": 20, "y1": 150, "x2": 380, "y2": 150})).unwrap()["id"].clone();
    s.execute("brush.apply", &json!({"name": "Badge Dots", "ids": [line]})).unwrap();
    // The placed documents in each brush's art.
    let placed_in_brushes = |d: &Document| {
        let mut n = 0;
        for b in vectorcraft_brush::library(d) {
            for art in b.art() {
                art.walk(&mut |c| n += usize::from(matches!(c.kind, NodeKind::PlacedDocument(_))));
            }
        }
        n
    };
    let prefix = vectorcraft_doc::placed_document::RESOURCE_PREFIX;
    let older = vectorcraft_format::PLACED_SINCE - 1;
    let old =
        vectorcraft_format::load(&decode(&s.execute("document.serialize", &json!({"format": "vectorcraft", "version": older})).unwrap())).unwrap();
    assert_eq!(placed_in_brushes(&old), 0, "{}", old.unknown[vectorcraft_brush::DOC_KEY]);
    assert_eq!(vectorcraft_brush::library(&old).len(), 2);
    for b in vectorcraft_brush::library(&old) {
        assert!(matches!(b.art()[0].kind, NodeKind::Group { .. }), "{}: {}", b.name, b.art()[0].kind_label());
    }
    assert!(old.symbols.iter().any(|s| s.name.starts_with(prefix)), "the art's symbol is saved with it");
    let again = vectorcraft_format::load(&vectorcraft_format::save_file(&old)).unwrap();
    assert_eq!(again.symbols, old.symbols, "a later save of that file keeps it");
    let current = vectorcraft_format::load(&decode(&s.execute("document.serialize", &json!({"format": "vectorcraft"})).unwrap())).unwrap();
    assert_eq!(placed_in_brushes(&current), 2, "the current version keeps them placed");
    assert!(current.symbols.iter().all(|s| !s.name.starts_with(prefix)));
    let v4 = vectorcraft_format::load(&decode(&s.execute("document.serialize", &json!({"format": "vectorcraft", "version": 4})).unwrap())).unwrap();
    assert_eq!(placed_in_brushes(&v4), 2, "version 4 keeps them placed too");
    // With a precision, the preview shows the brushes' art as the file holds it, rounded.
    let file = decode(&s.execute("file.saveCopy", &json!({"version": older, "precision": 0, "preview": true})).unwrap());
    let saved = vectorcraft_format::load(&file).unwrap();
    assert_eq!(placed_in_brushes(&saved), 0);
    let preview = vectorcraft_format::preview(&file);
    assert!(preview.is_some());
    assert_eq!(preview, crate::cmd::fileio::preview_png(&saved).unwrap());
    assert_ne!(preview, crate::cmd::fileio::preview_png(&s.doc().unwrap().doc).unwrap());
}

/// The copies that Expand makes for the steps of a blend count against its limit together. The copy
/// of a placed document outside a blend does not.
#[test]
fn expand_limits_the_copies_of_placed_documents_in_blends() {
    use std::collections::HashSet;

    use crate::cmd::{expand::expand_placed_under, expand_intertwines, place::document::Passes};
    let dir = Folder::new("placed-expand-blend-limit");
    let mut s = session();
    let blend = blend_of_placed(&mut s, &dir, false);
    let alone = place(&mut s, &dir.file("blue.vectorcraft"));
    let doc = &s.doc().unwrap().doc;
    // The objects that `id` holds once it is expanded, and what is left of `limit`.
    let objects = |doc: &Document, limit: usize, id: NodeId| {
        let (mut d, mut left) = (Document::clone(doc), limit);
        expand_placed_under(&mut d, &[id], &mut left, &mut HashSet::new(), &mut Passes::default())
            .map(|_| (d.node(id).unwrap().count_with_masks(), left))
    };
    let (one, left) = objects(doc, 7, alone).unwrap();
    assert!(one > 1 && left == 7, "{one}, {left}");
    let whole = 6 * one + 1;
    let error = objects(doc, whole - 1, blend).unwrap_err().to_string();
    assert!(error.contains("the blends would make too many objects"), "{error}");
    assert_eq!(objects(doc, whole + 2, blend).unwrap(), (whole, 2), "the group and its keys and steps");

    let mut masked = Document::clone(doc);
    let keys: Vec<_> = masked.node(blend).unwrap().children().unwrap().iter().map(|n| n.id).collect();
    for &key in &keys {
        let bounds = masked.node(key).unwrap().geometric_bounds().unwrap();
        let art = Node::path(masked.alloc_id(), shapes::rectangle(bounds), look([255; 3]));
        masked.node_mut(key).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
    }
    let (masked_whole, _) = objects(&masked, whole * 3, blend).unwrap();
    assert!(masked_whole > whole, "the copies keep their masks");
    assert_eq!(objects(&masked, masked_whole, blend).unwrap(), (masked_whole, 0));
    assert!(objects(&masked, masked_whole - 1, blend).unwrap_err().to_string().contains("the blends would make too many objects"));

    let mut intertwined = Document::clone(doc);
    for key in keys {
        let mut placed = intertwined.node(key).unwrap().clone();
        placed.id = intertwined.alloc_id();
        let area = shapes::rectangle(placed.geometric_bounds().unwrap());
        let mut raised = Node::path(intertwined.alloc_id(), area.clone(), look(BLUE));
        raised.extras_mut().intertwine = Some(Box::new(area));
        *intertwined.node_mut(key).unwrap() = Node::new(key, NodeKind::Intertwine { children: vec![placed.into(), raised.into()] });
    }
    // Each of the six steps adds an Intertwine group, a path, and a raised copy with its two clip objects.
    let intertwined_whole = whole + 6 * 5;
    let group = intertwined.alloc_id();
    intertwined.wrap(&[blend, alone], |children| Node::new(group, NodeKind::Intertwine { children })).unwrap();
    for id in [blend, alone] {
        intertwined.node_mut(id).unwrap().extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0))));
    }
    let copies = |limit| {
        let (mut d, mut left) = (Document::clone(&intertwined), limit);
        let mut blends = HashSet::new();
        expand_placed_under(&mut d, &[group], &mut left, &mut blends, &mut Passes::default())?;
        expand_intertwines(&mut d, &[group], &HashSet::new(), &blends, &mut left)?;
        assert_eq!(d.node(blend).unwrap().count_with_masks(), intertwined_whole);
        assert_eq!(d.node(group).unwrap().children().unwrap().len(), 4, "both raised members are copied");
        Ok::<_, crate::EngineError>(left)
    };
    assert_eq!(copies(intertwined_whole * 2).unwrap(), 0, "both copies of the blend include the expanded inner groups");
    assert!(copies(intertwined_whole * 2 - 1).unwrap_err().to_string().contains("the blends would make too many objects"));
}

/// The steps of a blend from a placed document to a path carry the path's fill, which the canvas does
/// not draw on a placed document. The groups they become do not have it.
#[test]
fn expand_placed_blend_steps_drop_unused_paint() {
    use std::collections::HashSet;

    use crate::cmd::{expand::expand_placed_under, place::document::Passes};
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec, MAX_GENERATED};

    let dir = Folder::new("placed-expand-blend-step-paint");
    let src = dir.file("blue.vectorcraft");
    source(&src, 40.0, 20.0, BLUE, 0);
    let mut s = session();
    let placed = place(&mut s, &src);
    let mut doc = Document::clone(&s.doc().unwrap().doc);
    let layer = doc.layers[0].id;
    let path = doc.alloc_id();
    doc.insert(Some(layer), usize::MAX, Node::path(path, shapes::rectangle(Rect::new(280.0, 140.0, 320.0, 160.0)), look(RED))).unwrap();
    let blend = doc.alloc_id();
    // The first of two steps copies the placed key at one third of the distance.
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(2), ..BlendSpec::default() });
    doc.wrap(&[placed, path], |children| Node::new(blend, NodeKind::Blend { children, spec })).unwrap();

    let groups = |mut doc: Document, mut passes: Passes| {
        let mut left = MAX_GENERATED;
        expand_placed_under(&mut doc, &[blend], &mut left, &mut HashSet::new(), &mut passes).unwrap();
        let children = doc.node(blend).unwrap().children().unwrap();
        let groups: Vec<_> = children.iter().filter(|n| matches!(n.kind, NodeKind::Group { .. })).collect();
        assert_eq!(groups.len(), 2, "the placed key and its generated step become groups");
        groups.iter().any(|n| !n.appearance.items.is_empty())
    };
    assert!(!groups(doc.clone(), Passes::default()));
    assert!(!groups(doc, Passes::new(true)));
}

/// The largest difference between the drawings of `a` and `b` in one channel of one pixel.
fn look_apart(a: &Document, b: &Document) -> u8 {
    let page = Rect::new(0.0, 0.0, 400.0, 300.0);
    let draw = |d: &Document| vectorcraft_render::Renderer::new().render_region(d, page, 1.0, true);
    let (a, b) = (draw(a), draw(b));
    assert_eq!(a.pixels.len(), b.pixels.len());
    a.pixels.iter().zip(&b.pixels).map(|(a, b)| a.abs_diff(*b)).max().unwrap()
}

/// The fill and stroke of a group around a placed document paint its other members, before and after
/// Expand. A placed document's own fill is not drawn, and the group of its art does not have it.
#[test]
fn expand_draws_painted_groups_and_placed_documents_as_before() {
    let dir = Folder::new("placed-expand-group-paint");
    let src = dir.file("blue.vectorcraft");
    source(&src, 60.0, 40.0, BLUE, 2);
    let stroke = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(255, 0, 0)), 6.0);
    for (command, params) in [("object.expand", json!({"fill": false, "stroke": false})), ("links.embed", json!({}))] {
        let mut s = session();
        let id = place(&mut s, &src);
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(id).unwrap().appearance = look(RED).into();
        let mut selected = id;
        if command == "object.expand" {
            let layer = doc.layers[0].id;
            let (path, group) = (doc.alloc_id(), doc.alloc_id());
            doc.insert(Some(layer), usize::MAX, Node::path(path, shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), look(BLUE))).unwrap();
            doc.wrap(&[id, path], |children| Node::group(group, children)).unwrap();
            doc.node_mut(group).unwrap().appearance = stroke.clone().into();
            selected = group;
        }
        s.select(|_, sel| sel.set([selected])).unwrap();
        let before = s.doc().unwrap().doc.clone();
        s.execute(command, &params).unwrap();
        let after = s.doc().unwrap().doc.clone();
        let made = after.node(id).unwrap();
        assert!(matches!(made.kind, NodeKind::Group { .. }) && made.appearance.items.is_empty(), "{command}: {:?}", made.appearance.items);
        let apart = look_apart(&before, &after);
        assert!(apart <= 8, "{command}: a pixel changed by {apart}");
    }
}

#[test]
fn flattening_regression_adjusted_alpha_images_are_detected_after_baking() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-adjusted-alpha");
    for alpha in [128, 255] {
        for adjusted in [false, true] {
            let src = dir.file(&format!("image-{alpha}-{adjusted}.vectorcraft"));
            let mut d = Document::new(100.0, 50.0);
            d.images.insert("pic".into(), flatten_image(alpha));
            let mut n = flatten_image_node(d.alloc_id(), Rect::new(0.0, 0.0, 100.0, 50.0));
            if adjusted {
                n.appearance.effects.push(vectorcraft_doc::Effect { id: "adjust.hueSaturation".into(), params: json!({"hue": 120}), visible: true });
            }
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            write(&src, &vectorcraft_format::save_file(&d));
            let mut s = session();
            let id = place(&mut s, &src);
            let preview = s.execute("flattener.preview", &json!({"ids": [id.0]})).unwrap();
            assert_eq!(preview["counts"]["allAffected"], 0, "pixel alpha alone does not affect ordinary preview");
            let opts = cmd::flatten::FlattenOptions { no_transparency: Some(Default::default()), ..Default::default() };
            let flat = cmd::flatten::flatten_document(&s.doc().unwrap().doc, &opts).unwrap();
            assert_eq!(flat.is_some(), alpha < 255, "alpha {alpha}, adjusted {adjusted}");
            let pdf = s.execute("document.exportPdf", &json!({"standard": "pdfX3"})).unwrap();
            assert!(!String::from_utf8_lossy(&decode(&pdf)).contains("/SMask"), "alpha {alpha}, adjusted {adjusted}");
        }
    }
}

#[test]
fn flattening_regression_solid_pattern_transparency_is_detected() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-solid-pattern");
    for (opacity, visible, transparent) in [(0.5, true, true), (1.0, true, false), (0.5, false, false)] {
        let src = dir.file(&format!("tile-{opacity}-{visible}.vectorcraft"));
        let mut d = Document::new(100.0, 50.0);
        let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look(RED));
        art.opacity = opacity;
        art.visible = visible;
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(art)]));
        let n = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)),
            Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, Paint::None, 0.0),
        );
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        write(&src, &vectorcraft_format::save_file(&d));
        let mut s = session();
        let id = place(&mut s, &src);
        assert_eq!(cmd::flatten::placed_art_shows_transparency(&s.doc().unwrap().doc, &Default::default()), transparent);
        let before = picture(&s);
        let r = s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap();
        assert_eq!(r["vector"].as_u64().unwrap() > 0, transparent, "{r}");
        assert!(changed(&before, &picture(&s)) < 0.01);
    }
}

#[test]
fn flattening_regression_placed_bristle_opacity_counts_after_outlining() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-bristle-opacity");
    for (opacity, visible, transparent) in [(40.0, true, true), (100.0, true, false), (40.0, false, false)] {
        let src = dir.file(&format!("stroke-{opacity}-{visible}.vectorcraft"));
        let mut d = Document::new(100.0, 50.0);
        vectorcraft_brush::store(
            &mut d,
            &[vectorcraft_brush::Brush {
                name: "Strands".into(),
                kind: if opacity < 100.0 {
                    vectorcraft_brush::BrushKind::Bristle(vectorcraft_brush::Bristle { opacity, ..Default::default() })
                } else {
                    vectorcraft_brush::BrushKind::Calligraphic(Default::default())
                },
            }],
        );
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(200, 30, 30)), 1.0);
        appearance.stroke_mut().unwrap().brush = Some("Strands".into());
        let mut n = Node::path(d.alloc_id(), shapes::line(craft_geom::Point::new(10.0, 25.0), craft_geom::Point::new(90.0, 25.0)), appearance);
        n.visible = visible;
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        write(&src, &vectorcraft_format::save_file(&d));
        let mut s = session();
        let id = place(&mut s, &src);
        assert_eq!(cmd::flatten::placed_art_shows_transparency(&s.doc().unwrap().doc, &Default::default()), transparent);
        let before = picture(&s);
        let r = s.execute("object.flattenTransparency", &json!({"ids": [id.0], "preset": "high", "balance": 0, "lineArtPpi": 600})).unwrap();
        assert_eq!(r["rasterized"].as_u64().unwrap() > 0, transparent, "{r}");
        let after = picture(&s);
        if visible {
            let ink = |pixels: &[u8]| pixels.as_chunks::<4>().0.iter().map(|p| f64::from(p[0].saturating_sub(p[1]))).sum::<f64>();
            assert!(ink(&before) > 0.0);
            assert!(
                ink(&after) > ink(&before) * 0.9 && ink(&after) < ink(&before) * 1.1,
                "the strands keep their visible color: before {}, after {}",
                ink(&before),
                ink(&after)
            );
        }
        assert!(changed(&before, &after) < 0.01, "opacity {opacity}, visible {visible}");
    }
}

#[test]
fn flattening_regression_cyclic_symbols_do_not_recurse_during_placed_detection() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-cyclic-symbol");
    let src = dir.file("cycle.vectorcraft");
    let mut d = Document::new(100.0, 50.0);
    let cyclic = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Cycle".into(), xf: Default::default() });
    d.symbols.push(vectorcraft_doc::Symbol { name: "Cycle".into(), art: Arc::new(cyclic.clone()), dynamic: false });
    d.insert(Some(d.layers[0].id), 0, cyclic).unwrap();
    for raster in [false, true] {
        let mut file = d.clone();
        if raster {
            let paint = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient {
                kind: vectorcraft_color::GradientKind::Diamond,
                ..Default::default()
            });
            let mut gradient = Node::path(
                file.alloc_id(),
                shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)),
                Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0),
            );
            gradient.opacity = 0.25;
            file.insert(Some(file.layers[0].id), 0, gradient).unwrap();
        }
        write(&src, &vectorcraft_format::save_file(&file));
        let mut s = session();
        let id = place(&mut s, &src);
        assert_eq!(cmd::flatten::placed_art_shows_transparency(&s.doc().unwrap().doc, &Default::default()), raster);
        let result = s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap();
        assert_eq!(result["rasterized"].as_u64().unwrap() > 0, raster, "{result}");
        assert_eq!(result["vector"], 0);
    }
}

#[test]
fn flattening_regression_host_symbol_cycles_during_placed_detection() {
    let dir = Folder::new("flatten-host-symbol-cycle");
    let src = dir.file("opaque.vectorcraft");
    let mut file = Document::new(100.0, 50.0);
    let rect = Node::path(file.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look(RED));
    file.insert(Some(file.layers[0].id), 0, rect).unwrap();
    write(&src, &vectorcraft_format::save_file(&file));
    for mutual in [false, true] {
        let mut s = session();
        place(&mut s, &src);
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let cyclic = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Cycle".into(), xf: Default::default() });
        let mut art = cyclic.clone();
        if mutual {
            art.kind = NodeKind::SymbolInstance { symbol: "Other".into(), xf: Default::default() };
            d.symbols.push(vectorcraft_doc::Symbol { name: "Other".into(), art: Arc::new(cyclic.clone()), dynamic: false });
        }
        d.symbols.push(vectorcraft_doc::Symbol { name: "Cycle".into(), art: Arc::new(art), dynamic: false });
        d.insert(Some(d.layers[0].id), 0, cyclic).unwrap();
        assert!(!cmd::flatten::placed_art_shows_transparency(d, &Default::default()));
        let mut transparent = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look(RED));
        transparent.opacity = 0.5;
        d.insert(Some(d.layers[0].id), usize::MAX, transparent).unwrap();
        assert!(cmd::flatten::placed_art_shows_transparency(d, &Default::default()), "visible art after the cycle still counts");
    }
}

#[test]
fn flattening_regression_pattern_symbols_and_brushes_count_as_tile_art() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-pattern-resources");
    for brushed in [false, true] {
        let src = dir.file(&format!("tile-{brushed}.vectorcraft"));
        let mut d = Document::new(100.0, 50.0);
        let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look(RED));
        art.opacity = 0.5;
        let tile = if brushed {
            vectorcraft_brush::store(
                &mut d,
                &[vectorcraft_brush::Brush {
                    name: "Tile brush".into(),
                    kind: vectorcraft_brush::BrushKind::Art(vectorcraft_brush::ArtBrush {
                        art,
                        colorization: vectorcraft_brush::Colorization::None,
                        ..Default::default()
                    }),
                }],
            );
            let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(200, 30, 30)), 1.0);
            appearance.stroke_mut().unwrap().brush = Some("Tile brush".into());
            Node::path(d.alloc_id(), shapes::line(craft_geom::Point::new(0.0, 25.0), craft_geom::Point::new(100.0, 25.0)), appearance)
        } else {
            d.symbols.push(vectorcraft_doc::Symbol { name: "Tile symbol".into(), art: Arc::new(art), dynamic: false });
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Tile symbol".into(), xf: Default::default() })
        };
        let mut pattern = vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(tile)]);
        pattern.tile = Rect::new(0.0, 0.0, 100.0, 50.0);
        d.patterns.push(pattern);
        let shape = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)),
            Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, Paint::None, 0.0),
        );
        d.insert(Some(d.layers[0].id), 0, shape).unwrap();
        write(&src, &vectorcraft_format::save_file(&d));
        let mut s = session();
        let id = place(&mut s, &src);
        assert!(cmd::flatten::placed_art_shows_transparency(&s.doc().unwrap().doc, &Default::default()), "brushed {brushed}");
        let before = picture(&s);
        let center = (150 * 400 + 200) * 4;
        assert!(before[center] > before[center + 1] && before[center + 1] > RED[1], "the tile shows translucent red artwork: brushed {brushed}");
        let result = s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap();
        assert!(result["vector"].as_u64().unwrap() > 0, "{result}");
        let after = picture(&s);
        assert!(changed(&before, &after) < 0.01, "brushed {brushed}, changed {}", changed(&before, &after));
    }
}

/// A document at `path` whose art brush `Pale`, a red rectangle of `opacity`, paints a line across
/// the 100×50 artboard; in an envelope that bends nothing when `enveloped`.
fn pale_brush_source(path: &str, opacity: f32, enveloped: bool) {
    let mut d = Document::new(100.0, 50.0);
    let mut stroke = pale_brushed(&mut d, opacity, shapes::line((0.0, 20.0).into(), (100.0, 30.0).into()));
    if enveloped {
        stroke = in_envelope(&mut d, stroke);
    }
    d.insert(Some(d.layers[0].id), 0, stroke).unwrap();
    write(path, &vectorcraft_format::save_file(&d));
}

/// `art` in an envelope that bends nothing, with an id from `d`.
fn in_envelope(d: &mut Document, art: Node) -> Node {
    let kind = vectorcraft_doc::live::EnvelopeKind::Warp { style: "arch".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
    Node::new(
        d.alloc_id(),
        NodeKind::Envelope {
            content: vec![Arc::new(art)],
            kind: Box::new(kind),
            frame: Box::new(craft_geom::Affine::IDENTITY),
            options: Default::default(),
            fidelity: 50.0,
            editing: false,
        },
    )
}

/// See-through brush art of a placed document counts as transparency when the placed document, or
/// the stroke in its file, is in an envelope: files without transparency get it flattened.
#[test]
fn see_through_brushes_of_an_enveloped_placed_document_flatten_in_files_without_transparency() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-enveloped-brush");
    let note =
        |v: &Value| v["warnings"].as_array().is_some_and(|w| w.iter().any(|w| w.as_str().is_some_and(|w| w.contains("transparency is flattened"))));
    for (in_file, pale) in [(false, true), (false, false), (true, true), (true, false)] {
        let case = format!("envelope in the file {in_file}, see-through {pale}");
        let src = dir.file(&format!("stroke-{in_file}-{pale}.vectorcraft"));
        pale_brush_source(&src, if pale { 0.5 } else { 1.0 }, in_file);
        let mut s = session();
        let id = place(&mut s, &src);
        if !in_file {
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 0})).unwrap();
        }
        assert_eq!(cmd::flatten::placed_art_shows_transparency(&s.doc().unwrap().doc, &Default::default()), pale, "{case}");
        let v = s.execute("document.exportPdf", &json!({"compatibility": "1.3", "preserveEditing": false})).unwrap();
        assert_eq!(note(&v), pale, "{case}: {:?}", v["warnings"]);
        let (page, _) = cmd::fileio::page_document(&decode(&v), 0, &Default::default()).unwrap();
        assert!(!page.layers.iter().any(|l| l.shows_transparency()), "{case}");
        // Clear of the 1 pt line that the stroke draws without its brush.
        let pixel = vectorcraft_render::Renderer::new().render_region(&page, Rect::new(0.0, 0.0, 400.0, 300.0), 1.0, true).pixel(200, 140);
        let expected = if pale { RED.map(|c| c.midpoint(255)) } else { RED };
        assert!(near([pixel[0], pixel[1], pixel[2]], expected), "{case}: {pixel:?}");
        let v = s.execute("document.exportEps", &json!({"previewFormat": "none", "thumbnails": false})).unwrap();
        assert_eq!(note(&v), pale, "{case}: {:?}", v["warnings"]);
    }
}

/// See-through brush art in an envelope in a pattern tile of the document counts as transparency,
/// with a placed document in the document or without one, and its flattened image is opaque.
#[test]
fn see_through_brushes_enveloped_in_a_pattern_tile_are_flattened() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-enveloped-tile-brush");
    let note =
        |v: &Value| v["warnings"].as_array().is_some_and(|w| w.iter().any(|w| w.as_str().is_some_and(|w| w.contains("transparency is flattened"))));
    let src = dir.file("opaque.vectorcraft");
    pale_brush_source(&src, 1.0, false);
    for (with_placed, pale) in [(true, true), (true, false), (false, true), (false, false)] {
        let case = format!("placed document {with_placed}, see-through {pale}");
        let mut s = session();
        if with_placed {
            place(&mut s, &src);
        }
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let stroke = pale_brushed(d, if pale { 0.5 } else { 1.0 }, shapes::line((0.0, 20.0).into(), (100.0, 30.0).into()));
        let tile = in_envelope(d, stroke);
        let rect = Rect::new(0.0, 0.0, 100.0, 50.0);
        let mut pattern = vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(tile)]);
        pattern.tile = rect;
        d.patterns.push(pattern);
        let shape = Node::path(
            d.alloc_id(),
            shapes::rectangle(rect),
            Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, Paint::None, 0.0),
        );
        let id = shape.id;
        d.insert(Some(d.layers[0].id), 0, shape).unwrap();
        let shows = if with_placed { cmd::flatten::placed_art_shows_transparency } else { cmd::flatten::symbol_art_shows_transparency };
        assert_eq!(shows(d, &Default::default()), pale, "{case}");
        let v = s.execute("document.exportPdf", &json!({"compatibility": "1.3", "preserveEditing": false})).unwrap();
        assert_eq!(note(&v), pale, "{case}: {:?}", v["warnings"]);
        let v = s.execute("document.exportEps", &json!({"previewFormat": "none", "thumbnails": false})).unwrap();
        assert_eq!(note(&v), pale, "{case}: {:?}", v["warnings"]);
        let r = s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap();
        assert_eq!(r["rasterized"].as_u64().unwrap() > 0, pale, "{case}: {r}");
        // Clear of the 1 pt line that the stroke draws without its brush.
        let pixel = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, rect, 1.0, false).pixel(50, 10);
        let expected = if pale { RED.map(|c| c.midpoint(255)) } else { RED };
        assert!(near([pixel[0], pixel[1], pixel[2]], expected) && pixel[3] == 255, "{case}: {pixel:?}");
    }
}

/// See-through brush art counts in the copies of a Repeat, but not on the boundary of a Repeater or
/// in its pattern fill, which are not painted. The opacity of a boundary that does not clip the
/// copies does not count either.
#[test]
fn placed_detection_counts_the_brushes_that_a_repeat_paints() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-repeated-brush");
    let cases =
        [(false, true, false, false), (false, false, false, false), (true, true, false, true), (true, false, true, true), (true, false, true, false)];
    for (repeater, pale_copies, pale_boundary, clipped) in cases {
        let src = dir.file(&format!("stroke-{repeater}-{pale_copies}.vectorcraft"));
        pale_brush_source(&src, if pale_copies { 0.5 } else { 1.0 }, false);
        let mut s = session();
        let id = place(&mut s, &src);
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let copied = Arc::new(d.node(id).unwrap().clone());
        let spec = if repeater {
            let area = shapes::rectangle(Rect::new(50.0, 50.0, 350.0, 250.0));
            let mut boundary = pale_brushed(d, if pale_boundary { 0.5 } else { 1.0 }, area);
            let stroke = Node::path(d.alloc_id(), shapes::line((0.0, 20.0).into(), (100.0, 30.0).into()), (*boundary.appearance).clone());
            let tile = in_envelope(d, stroke);
            d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(tile)]));
            let fill = vectorcraft_doc::FillLayer::new(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() });
            boundary.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(fill));
            if !clipped {
                boundary.opacity = 0.5;
            }
            let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![copied], Arc::new(boundary));
            let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("repeater fixture") };
            grid.clipped = clipped;
            spec
        } else {
            vectorcraft_doc::RepeatSpec::grid(vec![copied], 2.0, 2.0)
        };
        d.node_mut(id).unwrap().visible = false;
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
        d.insert(Some(d.layers[0].id), 0, repeat).unwrap();
        let shows = cmd::flatten::placed_art_shows_transparency(d, &Default::default());
        assert_eq!(shows, pale_copies, "repeater {repeater}, see-through boundary {pale_boundary}, clipped {clipped}");
    }
}

/// See-through brush art of the document's own strokes, with no document placed in it, is
/// flattened in files without transparency: a stroke on its own, in an envelope and in a symbol.
#[test]
fn see_through_brushes_of_the_document_flatten_in_files_without_transparency() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for holder in ["layer", "envelope", "symbol"] {
        for pale in [true, false] {
            let case = format!("{holder}, see-through {pale}");
            let mut s = session();
            let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let mut n = pale_brushed(d, if pale { 0.5 } else { 1.0 }, shapes::line((100.0, 140.0).into(), (300.0, 160.0).into()));
            if holder == "envelope" {
                n = in_envelope(d, n);
            } else if holder == "symbol" {
                d.symbols.push(vectorcraft_doc::Symbol { name: "Brushed".into(), art: Arc::new(n), dynamic: false });
                n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Brushed".into(), xf: Default::default() });
            }
            let id = n.id;
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            assert_eq!(cmd::flatten::brush_art_shows_transparency(d, &Default::default()), pale, "{case}");
            let v = s.execute("document.exportPdf", &json!({"compatibility": "1.3", "preserveEditing": false})).unwrap();
            assert_eq!(warns_flattened(&v), pale, "{case}: {:?}", v["warnings"]);
            let (page, _) = cmd::fileio::page_document(&decode(&v), 0, &Default::default()).unwrap();
            assert!(!page.layers.iter().any(|l| l.shows_transparency()), "{case}");
            // Clear of the 1 pt line that the stroke draws without its brush.
            let pixel = vectorcraft_render::Renderer::new().render_region(&page, Rect::new(0.0, 0.0, 400.0, 300.0), 1.0, true).pixel(200, 140);
            let expected = if pale { RED.map(|c| c.midpoint(255)) } else { RED };
            assert!(near([pixel[0], pixel[1], pixel[2]], expected), "{case}: {pixel:?}");
            let v = s.execute("document.exportEps", &json!({"previewFormat": "none", "thumbnails": false})).unwrap();
            assert_eq!(warns_flattened(&v), pale, "{case}: {:?}", v["warnings"]);
            let v = s.execute("file.print", &json!({"format": "postscript"})).unwrap();
            assert_eq!(warns_flattened(&v), pale, "{case}: {:?}", v["warnings"]);
            let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            d.node_mut(id).unwrap().visible = false;
            assert!(!cmd::flatten::brush_art_shows_transparency(d, &Default::default()), "{case}: a hidden object paints nothing");
        }
    }
}

/// The see-through brush of a clipping path's stroke is flattened in files without transparency, all
/// of its art included, for a clip group and a clipping layer: the art it clips stays clipped. The
/// clipping path can be the pieces of its strokes, and the brush's art a placed document.
#[test]
fn see_through_brushes_of_clipping_paths_flatten_in_files_without_transparency() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-clip-brush");
    let kinds = [(false, "path"), (true, "path"), (true, "pieces"), (false, "placed art"), (true, "placed art")];
    for (layer, kind) in kinds {
        for pale in [true, false] {
            let case = format!("{kind}, clipping layer {layer}, see-through {pale}");
            let opacity = if pale { 0.5 } else { 1.0 };
            let mut s = session();
            let tip = (kind == "placed art").then(|| {
                let src = dir.file(&format!("tip-{pale}.vectorcraft"));
                let mut file = Document::new(40.0, 40.0);
                let mut art = Node::path(file.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), look(RED));
                art.opacity = opacity;
                file.insert(Some(file.layers[0].id), 0, art).unwrap();
                write(&src, &vectorcraft_format::save_file(&file));
                let id = place(&mut s, &src);
                s.doc().unwrap().doc.node(id).unwrap().clone()
            });
            let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            // The brush paints a band of 25 pt on each side of the path (20 pt with the placed art).
            let mut clip = pale_brushed(d, opacity, shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)));
            if let Some(art) = tip {
                let scatter = vectorcraft_brush::Scatter { art, ..Default::default() };
                vectorcraft_brush::store(
                    d,
                    &[vectorcraft_brush::Brush { name: "Pale".into(), kind: vectorcraft_brush::BrushKind::Scatter(scatter) }],
                );
            }
            if kind == "pieces" {
                clip = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
                clip.extras_mut().clip_pieces = true;
            } else {
                clip.set_clipping_path(true);
            }
            let id = clip.id;
            let clipped = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 300.0)), look(BLUE));
            let mut children = vec![Arc::new(clip), Arc::new(clipped)];
            if !layer {
                let group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
                children = vec![Arc::new(group)];
            }
            let l = Arc::make_mut(&mut d.layers[0]);
            *l.children_mut().unwrap() = children;
            l.set_clips(layer);
            let shows = if kind == "placed art" { cmd::flatten::placed_art_shows_transparency } else { cmd::flatten::brush_art_shows_transparency };
            assert_eq!(shows(d, &Default::default()), pale, "{case}");
            let before = picture(&s);
            let v = s.execute("document.exportPdf", &json!({"compatibility": "1.3", "preserveEditing": false})).unwrap();
            assert_eq!(warns_flattened(&v), pale, "{case}: {:?}", v["warnings"]);
            let (page, _) = cmd::fileio::page_document(&decode(&v), 0, &Default::default()).unwrap();
            assert!(!page.layers.iter().any(|l| l.shows_transparency()), "{case}");
            let after = vectorcraft_render::Renderer::new().render_region(&page, Rect::new(0.0, 0.0, 400.0, 300.0), 1.0, true).pixels;
            let brushed = if pale { RED.map(|c| c.midpoint(255)) } else { RED };
            for image in [&before, &after] {
                assert!(near(picture_at(image, 200, 90), brushed), "{case}: {:?}", picture_at(image, 200, 90));
                assert!(near(picture_at(image, 200, 150), BLUE), "{case}: {:?}", picture_at(image, 200, 150));
                assert!(near(picture_at(image, 20, 20), [255; 3]), "{case}: {:?}", picture_at(image, 20, 20));
            }
            for (command, params) in
                [("document.exportEps", json!({"previewFormat": "none", "thumbnails": false})), ("file.print", json!({"format": "postscript"}))]
            {
                let v = s.execute(command, &params).unwrap();
                assert_eq!(warns_flattened(&v), pale, "{command}, {case}: {:?}", v["warnings"]);
            }
            let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            d.node_mut(id).unwrap().visible = false;
            assert!(!shows(d, &Default::default()), "{case}: a hidden clipping path paints nothing");
        }
    }
}

/// A brush paints see-through art with bristles, or through a symbol or pattern that its art names.
/// The short line holds one copy of the scatter brushes, the long line several.
#[test]
fn brush_detection_follows_bristles_symbols_and_patterns() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let rect = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let kinds = [("calligraphic", 1.0), ("bristle", 0.5), ("symbol", 0.5), ("symbol", 1.0), ("pattern", 0.5), ("pattern", 1.0)];
    for ((kind, opacity), length) in kinds.into_iter().flat_map(|k| [(k, 200.0), (k, 25.0)]) {
        let case = format!("{kind}, opacity {opacity}, length {length}");
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut art = Node::path(d.alloc_id(), rect.clone(), look(RED));
        art.opacity = opacity;
        let scatter = |art| BrushKind::Scatter(Scatter { art, ..Default::default() });
        let brush = match kind {
            "calligraphic" => BrushKind::Calligraphic(Default::default()),
            "bristle" => BrushKind::Bristle(Default::default()),
            "symbol" => {
                d.symbols.push(vectorcraft_doc::Symbol { name: "Dot".into(), art: Arc::new(art), dynamic: false });
                scatter(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Default::default() }))
            }
            _ => {
                d.patterns.push(vectorcraft_doc::PatternDef::new("Dots", vec![Arc::new(art)]));
                let paint = Paint::Pattern { pattern: "Dots".into(), xf: Default::default() };
                scatter(Node::path(d.alloc_id(), rect.clone(), Appearance::basic(paint, Paint::None, 0.0)))
            }
        };
        vectorcraft_brush::store(d, &[Brush { name: "Tip".into(), kind: brush }]);
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        appearance.stroke_mut().unwrap().brush = Some("Tip".into());
        let stroke = Node::path(d.alloc_id(), shapes::line((100.0, 150.0).into(), (100.0 + length, 150.0).into()), appearance);
        let id = stroke.id;
        d.insert(Some(d.layers[0].id), 0, stroke).unwrap();
        assert_eq!(cmd::flatten::brush_art_shows_transparency(d, &Default::default()), opacity < 1.0, "{case}");
        if kind == "symbol" {
            let before = picture(&s);
            let r = s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap();
            assert_eq!(r["vector"].as_u64().unwrap() > 0, opacity < 1.0, "{case}: {r}");
            let after = picture(&s);
            // In the first copy, clear of the line itself.
            for image in [&before, &after] {
                let expected = if opacity < 1.0 { RED.map(|c| c.midpoint(255)) } else { RED };
                assert!(near(picture_at(image, 120, 162), expected), "{case}: {:?}", picture_at(image, 120, 162));
            }
        }
    }
}

/// A brushed stroke with no paint in a dynamic symbol's art paints nothing until an instance gives
/// it a paint. Its see-through brush then counts.
#[test]
fn brush_detection_counts_strokes_that_a_symbol_override_paints() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for (opacity, painted) in [(0.5, true), (0.5, false), (1.0, true)] {
        let mut d = Document::new(400.0, 300.0);
        let mut art = pale_brushed(&mut d, opacity, shapes::line((0.0, 0.0).into(), (200.0, 20.0).into()));
        art.appearance.set_stroke(Paint::None);
        d.symbols.push(vectorcraft_doc::Symbol { name: "Line".into(), art: Arc::new(art), dynamic: true });
        let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Line".into(), xf: Default::default() });
        if painted {
            let paint = Some(Paint::solid(Color::BLACK));
            instance.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { stroke: paint, ..Default::default() });
        }
        d.insert(Some(d.layers[0].id), 0, instance).unwrap();
        let shows = cmd::flatten::brush_art_shows_transparency(&d, &Default::default());
        assert_eq!(shows, painted && opacity < 1.0, "opacity {opacity}, painted {painted}");
    }
}

/// A pattern tile of the document whose only transparency is the brush art of a stroke in an
/// envelope counts, in the check before an export and in the plan of the flattening.
#[test]
fn see_through_brushes_of_enveloped_tile_art_flatten_the_pattern() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for pale in [true, false] {
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let stroke = pale_brushed(d, if pale { 0.5 } else { 1.0 }, shapes::line((0.0, 20.0).into(), (100.0, 30.0).into()));
        let mut tile = vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(in_envelope(d, stroke))]);
        tile.tile = Rect::new(0.0, 0.0, 100.0, 50.0);
        d.patterns.push(tile);
        let paint = Paint::Pattern { pattern: "Tile".into(), xf: Default::default() };
        let shape = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)), Appearance::basic(paint, Paint::None, 0.0));
        let id = shape.id;
        d.insert(Some(d.layers[0].id), 0, shape).unwrap();
        assert_eq!(cmd::flatten::symbol_art_shows_transparency(d, &Default::default()), pale, "see-through {pale}");
        let preview = s.execute("flattener.preview", &json!({"ids": [id.0], "highlight": "transparentObjects"})).unwrap();
        assert_eq!(preview["counts"]["transparentObjects"].as_u64().unwrap() > 0, pale, "see-through {pale}: {preview}");
        for (command, params) in [
            ("document.exportPdf", json!({"compatibility": "1.3", "preserveEditing": false})),
            ("document.exportEps", json!({"previewFormat": "none", "thumbnails": false})),
            ("file.print", json!({"format": "postscript"})),
        ] {
            let v = s.execute(command, &params).unwrap();
            assert_eq!(warns_flattened(&v), pale, "{command}, see-through {pale}: {:?}", v["warnings"]);
        }
        let before = picture(&s);
        let r = s.execute("object.flattenTransparency", &json!({"ids": [id.0], "lineArtPpi": 72})).unwrap();
        assert_eq!(r["rasterized"].as_u64().unwrap() > 0, pale, "see-through {pale}: {r}");
        let after = picture(&s);
        // Clear of the 1 pt line that the tile draws without the brush.
        for image in [&before, &after] {
            let expected = if pale { RED.map(|c| c.midpoint(255)) } else { RED };
            assert!(near(picture_at(image, 250, 115), expected), "see-through {pale}: {:?}", picture_at(image, 250, 115));
        }
    }
}

/// In a document without placed documents, the see-through brush art in a pattern tile counts when
/// the copies of a Repeater are filled with the pattern, but not when only its boundary is.
#[test]
fn symbol_detection_leaves_out_the_pattern_on_the_boundary_of_a_repeater() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for on_copies in [true, false] {
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let stroke = pale_brushed(d, 0.5, shapes::line((0.0, 20.0).into(), (100.0, 30.0).into()));
        let tile = in_envelope(d, stroke);
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(tile)]));
        let tiled = Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, Paint::None, 0.0);
        let (copy_look, boundary_look) = if on_copies { (tiled, look(RED)) } else { (look(RED), tiled) };
        let copied = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(60.0, 60.0, 90.0, 90.0)), copy_look);
        let boundary = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(50.0, 50.0, 350.0, 250.0)), boundary_look);
        let spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(copied)], Arc::new(boundary));
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
        d.insert(Some(d.layers[0].id), 0, repeat).unwrap();
        assert_eq!(cmd::flatten::symbol_art_shows_transparency(d, &Default::default()), on_copies, "pattern on the copies {on_copies}");
    }
}

/// The see-through symbol in the brush art of a clip group's clipping path counts in a document with
/// a pattern, but not when that clip group is a clipping path itself, which paints nothing. A symbol
/// instance used as a clipping path paints nothing either.
#[test]
fn symbol_detection_leaves_out_clipping_paths_that_paint_nothing() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for (kind, counts) in [("clip group", true), ("nested clip group", false), ("symbol instance", false)] {
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut dot = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look(RED));
        d.patterns.push(vectorcraft_doc::PatternDef::new("Unused", vec![Arc::new(dot.clone())]));
        dot.opacity = 0.5;
        d.symbols.push(vectorcraft_doc::Symbol { name: "Dot".into(), art: Arc::new(dot), dynamic: false });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Default::default() });
        let blue = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 300.0)), look(BLUE));
        let clip = if kind == "symbol instance" {
            instance
        } else {
            let mut clip = pale_brushed(d, 1.0, shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)));
            let scatter = vectorcraft_brush::Scatter { art: instance, ..Default::default() };
            vectorcraft_brush::store(d, &[vectorcraft_brush::Brush { name: "Pale".into(), kind: vectorcraft_brush::BrushKind::Scatter(scatter) }]);
            clip.set_clipping_path(true);
            clip
        };
        let children = vec![Arc::new(clip), Arc::new(d.reid(&blue))];
        let mut group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
        if kind == "nested clip group" {
            group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(group), Arc::new(blue)], clip: true });
        }
        d.insert(Some(d.layers[0].id), 0, group).unwrap();
        assert_eq!(cmd::flatten::symbol_art_shows_transparency(d, &Default::default()), counts, "{kind}");
        let v = s.execute("file.print", &json!({"format": "postscript"})).unwrap();
        assert_eq!(warns_flattened(&v), counts, "{kind}: {:?}", v["warnings"]);
    }
}

/// Opaque frame paint must not hide source transparency from export and print detection.
#[test]
fn flattening_regression_decorated_placed_transparency_detection() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-decorated-detection");
    let mut missed = vec![];
    for resource in ["opacity", "symbol", "pattern", "brush", "image", "opaque"] {
        let src = dir.file(&format!("{resource}.vectorcraft"));
        let mut d = Document::new(100.0, 50.0);
        let rect = Rect::new(0.0, 0.0, 100.0, 50.0);
        let mut art = Node::path(d.alloc_id(), shapes::rectangle(rect), look(RED));
        if resource != "opaque" {
            art.opacity = 0.5;
        }
        let n = match resource {
            "symbol" => {
                d.symbols.push(vectorcraft_doc::Symbol { name: "Pale".into(), art: Arc::new(art), dynamic: false });
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Pale".into(), xf: Default::default() })
            }
            "pattern" => {
                let mut pattern = vectorcraft_doc::PatternDef::new("Pale", vec![Arc::new(art)]);
                pattern.tile = rect;
                d.patterns.push(pattern);
                Node::path(
                    d.alloc_id(),
                    shapes::rectangle(rect),
                    Appearance::basic(Paint::Pattern { pattern: "Pale".into(), xf: Default::default() }, Paint::None, 0.0),
                )
            }
            "brush" => {
                vectorcraft_brush::store(
                    &mut d,
                    &[vectorcraft_brush::Brush {
                        name: "Pale".into(),
                        kind: vectorcraft_brush::BrushKind::Art(vectorcraft_brush::ArtBrush {
                            art,
                            colorization: vectorcraft_brush::Colorization::None,
                            ..Default::default()
                        }),
                    }],
                );
                let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(200, 30, 30)), 1.0);
                appearance.stroke_mut().unwrap().brush = Some("Pale".into());
                Node::path(d.alloc_id(), shapes::line(craft_geom::Point::new(0.0, 25.0), craft_geom::Point::new(100.0, 25.0)), appearance)
            }
            "image" => {
                d.images.insert("pic".into(), flatten_image(128));
                flatten_image_node(d.alloc_id(), rect)
            }
            _ => art,
        };
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        write(&src, &vectorcraft_format::save_file(&d));
        for nested in [false, true] {
            // The counts of the placement without paint of its own, which is the first one.
            let mut plain = None;
            for own in ["none", "stroke", "fill"] {
                let mut s = session();
                let id = place(&mut s, &src);
                Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().appearance = match own {
                    "stroke" => Appearance::basic(Paint::None, Paint::solid(Color::rgb8(0, 0, 255)), 8.0),
                    "fill" => look([0, 255, 0]),
                    _ => Appearance::default(),
                }
                .into();
                if nested {
                    let outer = dir.file(&format!("outer-{resource}-{own}.vectorcraft"));
                    save(&mut s, &outer);
                    s = session();
                    place(&mut s, &outer);
                }
                for pixel_alpha in [false, true] {
                    let o = cmd::flatten::FlattenOptions { no_transparency: pixel_alpha.then(Default::default), ..Default::default() };
                    let expected = resource != "opaque" && (resource != "image" || pixel_alpha);
                    let got = cmd::flatten::placed_art_shows_transparency(&s.doc().unwrap().doc, &o);
                    if got != expected {
                        missed.push((resource, own, nested, pixel_alpha, expected));
                    }
                }
                if matches!(resource, "opacity" | "opaque") {
                    let printed = s.execute("file.print", &json!({"format": "postscript"})).unwrap();
                    let warned = |text: &str| printed["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains(text));
                    // The job flattens the see-through art, so none of it is written opaque.
                    if (warned("transparency is flattened"), warned("is written opaque: EPS")) != (resource == "opacity", false) {
                        missed.push((resource, own, nested, false, resource == "opacity"));
                    }
                }
                // A placed document draws only its file's art, so its own paint changes nothing.
                let result = s.execute("object.flattenTransparency", &json!({})).unwrap();
                let counts = (result["rasterized"].as_u64().unwrap(), result["vector"].as_u64().unwrap());
                if matches!(resource, "opacity" | "opaque") {
                    assert_eq!(counts.0 + counts.1 > 0, resource == "opacity", "{resource}, own paint {own}, nested {nested}: {result}");
                }
                assert_eq!(counts, *plain.get_or_insert(counts), "{resource}, own paint {own}, nested {nested}: {result}");
            }
        }
    }
    assert!(missed.is_empty(), "source transparency detection mismatches: {missed:?}");
}

/// Detection still inspects host pattern fills when a document also contains a placement.
#[test]
fn flattening_regression_placed_detection_keeps_host_pattern_checks() {
    let dir = Folder::new("flatten-detection-host-pattern");
    let src = dir.file("opaque.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    for symbol in [false, true] {
        for transparent in [false, true] {
            let mut s = session();
            place(&mut s, &src);
            let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
            let mut tile = Node::path(d.alloc_id(), shapes::rectangle(rect), look(RED));
            tile.opacity = if transparent { 0.5 } else { 1.0 };
            let mut pattern = vectorcraft_doc::PatternDef::new("Host tile", vec![Arc::new(tile)]);
            pattern.tile = rect;
            d.patterns.push(pattern);
            let mut n = Node::path(
                d.alloc_id(),
                shapes::rectangle(rect),
                Appearance::basic(Paint::Pattern { pattern: "Host tile".into(), xf: Default::default() }, Paint::None, 0.0),
            );
            if symbol {
                d.symbols.push(vectorcraft_doc::Symbol { name: "Host symbol".into(), art: Arc::new(n), dynamic: false });
                n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Host symbol".into(), xf: Default::default() });
            }
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            assert_eq!(cmd::flatten::placed_art_shows_transparency(d, &Default::default()), transparent, "symbol {symbol}");
        }
    }
}

#[test]
fn flattening_regression_mesh_tiles_count_visible_transparency() {
    let dir = Folder::new("flatten-mesh-tiles");
    for (opacity, point_opacity, inherited, visible, missing, transparent) in [
        (1.0, 0.25, false, true, false, true),
        (0.5, 1.0, false, true, false, true),
        (1.0, 1.0, true, true, false, true),
        (1.0, 1.0, false, true, false, false),
        (0.5, 1.0, false, false, false, false),
        (0.5, 1.0, false, true, true, false),
        (1.0, 0.25, false, false, false, false),
        (1.0, 0.25, false, true, true, false),
    ] {
        let src = dir.file(&format!("mesh-{opacity}-{point_opacity}-{inherited}-{visible}-{missing}.vectorcraft"));
        let mut d = Document::new(100.0, 50.0);
        let rect = Rect::new(0.0, 0.0, 100.0, 50.0);
        let points = vectorcraft_doc::live::grid_points(rect, 1, 1)
            .into_iter()
            .map(|p| vectorcraft_doc::MeshPoint::new(p, Color::BLACK, point_opacity, Default::default()))
            .collect();
        let mut mesh = Node::new(d.alloc_id(), NodeKind::Mesh(vectorcraft_doc::GradientMesh { rows: 1, cols: 1, points }));
        mesh.opacity = opacity;
        mesh.visible = visible;
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(mesh)]);
        if inherited {
            group.opacity = 0.5;
        }
        if !missing {
            d.patterns.push(vectorcraft_doc::PatternDef::new("Mesh tile", vec![Arc::new(group)]));
        }
        let path = Node::path(
            d.alloc_id(),
            shapes::rectangle(rect),
            Appearance::basic(Paint::Pattern { pattern: "Mesh tile".into(), xf: Default::default() }, Paint::None, 0.0),
        );
        d.insert(Some(d.layers[0].id), 0, path).unwrap();
        write(&src, &vectorcraft_format::save_file(&d));
        let mut s = session();
        place(&mut s, &src);
        assert_eq!(
            cmd::flatten::placed_art_shows_transparency(&s.doc().unwrap().doc, &Default::default()),
            transparent,
            "opacity {opacity}, points {point_opacity}, inherited {inherited}, visible {visible}, missing {missing}"
        );
    }
}

#[test]
fn flattening_regression_brush_placements_read_prefixed_resources() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-brush-placements");
    for nested in [false, true] {
        for (opacity, broken) in [(0.5, false), (1.0, false), (0.5, true)] {
            let leaf = dir.file(&format!("leaf-{nested}-{opacity}-{broken}.vectorcraft"));
            let mut source = Document::new(100.0, 50.0);
            let mut art = Node::path(source.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look(RED));
            art.opacity = opacity;
            source.symbols.push(vectorcraft_doc::Symbol { name: "Page paint".into(), art: Arc::new(art), dynamic: false });
            let instance = Node::new(source.alloc_id(), NodeKind::SymbolInstance { symbol: "Page paint".into(), xf: Default::default() });
            source.insert(Some(source.layers[0].id), 0, instance).unwrap();
            write(&leaf, &vectorcraft_format::save_file(&source));
            let mut s = session();
            let id = place(&mut s, &leaf);
            s.execute("brush.new", &json!({"type": "scatter", "name": "Pages", "ids": [id.0]})).unwrap();
            s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
            let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            if broken {
                vectorcraft_format::with_brush_art(d, |d| {
                    d.edit_nodes_where(
                        |n| matches!(n.kind, NodeKind::PlacedDocument(_)),
                        |n| {
                            if let NodeKind::PlacedDocument(p) = &mut n.kind {
                                p.key = "missing-placement".into();
                                p.link.path = dir.file("missing.vectorcraft");
                            }
                        },
                    )
                });
                d.images.clear();
            }
            let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            appearance.stroke_mut().unwrap().brush = Some("Pages".into());
            let stroke =
                Node::path(d.alloc_id(), shapes::line(craft_geom::Point::new(100.0, 150.0), craft_geom::Point::new(300.0, 150.0)), appearance);
            let mut target = stroke.id;
            d.insert(Some(d.layers[0].id), 0, stroke).unwrap();
            if nested {
                let parent = dir.file(&format!("parent-{opacity}-{broken}.vectorcraft"));
                write(&parent, &vectorcraft_format::save_file(&s.doc().unwrap().doc));
                s = session();
                target = place(&mut s, &parent);
            }
            let d = &s.doc().unwrap().doc;
            assert_eq!(
                cmd::flatten::placed_art_shows_transparency(d, &Default::default()),
                opacity < 1.0 && !broken,
                "nested {nested}, opacity {opacity}, broken {broken}"
            );
            if !broken {
                let before = picture(&s);
                let out = s.execute("object.flattenTransparency", &json!({"ids": [target.0], "lineArtPpi": 72})).unwrap();
                assert_eq!(out["vector"].as_u64().unwrap() > 0, opacity < 1.0, "{out}");
                let after = picture(&s);
                assert!(after.as_chunks::<4>().0.iter().any(|p| p[0] > p[1]), "the brush still paints red");
                assert!(changed(&before, &after) < 0.01);
            }
        }
    }
}

#[test]
fn flattening_regression_retained_tiles_seed_the_plan() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for kind in ["object", "fill", "symbol", "nested"] {
        for (opacity, missing) in [(0.5, false), (1.0, false), (0.5, true)] {
            let mut d = Document::new(100.0, 50.0);
            let rect = Rect::new(0.0, 0.0, 100.0, 50.0);
            let mut tile = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 50.0)), look(RED));
            if kind == "fill" {
                if let vectorcraft_doc::AppearanceItem::Fill(fill) = &mut tile.appearance.items[0] {
                    fill.opacity = opacity;
                }
            } else {
                tile.opacity = opacity;
            }
            if kind == "symbol" {
                d.symbols.push(vectorcraft_doc::Symbol { name: "Tile art".into(), art: Arc::new(tile), dynamic: false });
                tile = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Tile art".into(), xf: Default::default() });
            } else if kind == "nested" {
                let mut inner = vectorcraft_doc::PatternDef::new("Inner", vec![Arc::new(tile)]);
                inner.tile = rect;
                d.patterns.push(inner);
                tile = Node::path(
                    d.alloc_id(),
                    shapes::rectangle(rect),
                    Appearance::basic(Paint::Pattern { pattern: "Inner".into(), xf: Default::default() }, Paint::None, 0.0),
                );
            }
            if !missing {
                let mut pattern = vectorcraft_doc::PatternDef::new("Retained", vec![Arc::new(tile)]);
                pattern.tile = rect;
                d.patterns.push(pattern);
            }
            let path = Node::path(
                d.alloc_id(),
                shapes::rectangle(rect),
                Appearance::basic(Paint::Pattern { pattern: "Retained".into(), xf: Default::default() }, Paint::None, 0.0),
            );
            let id = path.id;
            d.insert(Some(d.layers[0].id), 0, path).unwrap();
            let root = d.layers[0].id;
            assert_eq!(cmd::expand::expand_transparent_image_patterns_within(&mut d, root, &Default::default(), &|_, _| false, 0).unwrap(), 0);
            for preserve_alpha in [false, true] {
                let case = format!("{kind}, opacity {opacity}, missing {missing}, preserveAlpha {preserve_alpha}");
                let mut s = session();
                s.doc_mut().unwrap().doc = Arc::new(d.clone());
                let preview = s.execute("flattener.preview", &json!({"ids": [id.0], "highlight": "transparentObjects"})).unwrap();
                assert_eq!(preview["counts"]["transparentObjects"].as_u64().unwrap() > 0, opacity < 1.0 && !missing, "{case}: {preview}");
                let before = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, rect, 1.0, !preserve_alpha);
                let result = s
                    .execute(
                        "object.flattenTransparency",
                        &json!({"ids": [id.0], "lineArtPpi": 72, "preserveAlpha": preserve_alpha, "antiAlias": false}),
                    )
                    .unwrap();
                assert_eq!(result["rasterized"].as_u64().unwrap() > 0, opacity < 1.0 && !missing, "{case}: {result}");
                if !missing {
                    let after = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, rect, 1.0, false);
                    let (want, got) = (before.pixel(20, 25), after.pixel(20, 25));
                    assert_eq!(after.pixel(75, 25)[3], 0, "{kind}: empty tile space stays transparent");
                    assert_eq!(got[3], want[3], "{kind}: interior alpha must follow preserveAlpha");
                    for (a, b) in want.into_iter().zip(got) {
                        assert!(a.abs_diff(b) <= 2, "the tile must follow preserveAlpha {preserve_alpha}: {want:?} != {got:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn flattening_regression_print_skips_templates_and_bitmap_warning_preparation() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-template-print");
    let src = dir.file("pale.vectorcraft");
    strips_source(&src, &[], &[Paint::solid(Color::BLACK)], 0.5);
    let mut s = session();
    place(&mut s, &src);
    let layer = s.doc().unwrap().doc.layers[0].id;
    for nested in [false, true] {
        for template in [true, false] {
            s.execute("layer.setProps", &json!({"id": layer.0, "template": template})).unwrap();
            if nested {
                let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
                let mut outer = Node::layer(d.alloc_id(), "Outer", vectorcraft_doc::LayerColor::Preset(0));
                outer.children_mut().unwrap().push(d.layers.remove(0));
                d.layers.push(Arc::new(outer));
            }
            for bitmap in [true, false] {
                let preparations = cmd::flatten::scratch_constructions();
                let result = s
                    .execute(
                        "file.print",
                        &json!({"format": "postscript", "settings": {
                            "printLayers": "all", "advanced": {"printAsBitmap": bitmap, "bitmapResolution": 72}
                        }}),
                    )
                    .unwrap();
                if bitmap {
                    assert_eq!(cmd::flatten::scratch_constructions(), preparations, "bitmap output skips the flattener warning pass");
                }
                let warned = result["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().starts_with("transparency is flattened"));
                assert_eq!(warned, !template && !bitmap, "nested {nested}, template {template}, bitmap {bitmap}: {}", result["warnings"]);
            }
        }
    }
}

#[test]
fn flattening_regression_mesh_point_coverage_keeps_faint_art() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-mesh-point-coverage");
    for (visible, opacity) in [(true, 0.5), (true, 1.0), (false, 1.0)] {
        let src = dir.file(&format!("mesh-{visible}-{opacity}.vectorcraft"));
        let mut d = Document::new(100.0, 50.0);
        let points = vectorcraft_doc::live::grid_points(Rect::new(0.0, 0.0, 100.0, 50.0), 1, 1)
            .into_iter()
            .map(|p| vectorcraft_doc::MeshPoint::new(p, Color::rgb8(200, 30, 30), 0.25, Default::default()))
            .collect();
        let mut mesh = Node::new(d.alloc_id(), NodeKind::Mesh(vectorcraft_doc::GradientMesh { rows: 1, cols: 1, points }));
        mesh.opacity = opacity;
        mesh.visible = visible;
        d.insert(Some(d.layers[0].id), 0, mesh).unwrap();
        write(&src, &vectorcraft_format::save_file(&d));
        for preserve_alpha in [false, true] {
            let mut s = session();
            let id = place(&mut s, &src);
            let region = Rect::new(0.0, 0.0, 400.0, 300.0);
            let before = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 1.0, !preserve_alpha);
            assert_eq!(cmd::flatten::placed_art_shows_transparency(&s.doc().unwrap().doc, &Default::default()), visible);
            let out = s
                .execute(
                    "object.flattenTransparency",
                    &json!({"ids": [id.0], "preset": "high", "lineArtPpi": 72, "gradientPpi": 72, "preserveAlpha": preserve_alpha}),
                )
                .unwrap();
            assert_eq!(out["rasterized"].as_u64().unwrap() > 0, visible, "{out}");
            let after = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 1.0, !preserve_alpha);
            let (want, got) = (before.pixel(200, 150), after.pixel(200, 150));
            for (a, b) in want.into_iter().zip(got) {
                assert!(a.abs_diff(b) <= 2, "visible {visible}, preserveAlpha {preserve_alpha}: {want:?} != {got:?}");
            }
        }
    }
}

#[test]
fn flattening_regression_host_tiles_prepare_linked_pages_before_export_probe() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-host-linked-tile");
    for opacity in [0.5, 1.0] {
        let src = dir.file(&format!("tile-{opacity}.vectorcraft"));
        strips_source(&src, &[], &[Paint::solid(Color::BLACK)], opacity);
        for used in [false, true] {
            for missing in [false, true] {
                let mut s = session();
                let id = place(&mut s, &src);
                let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
                let mut tile = (*d.remove(id).unwrap()).clone();
                if missing {
                    if let NodeKind::PlacedDocument(p) = &mut tile.kind {
                        p.key = "missing".into();
                        p.link.path = dir.file("missing.vectorcraft");
                    }
                    d.images.clear();
                }
                d.patterns.push(vectorcraft_doc::PatternDef::new("Linked tile", vec![Arc::new(tile)]));
                if used {
                    let path = Node::path(
                        d.alloc_id(),
                        shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)),
                        Appearance::basic(Paint::Pattern { pattern: "Linked tile".into(), xf: Default::default() }, Paint::None, 0.0),
                    );
                    d.insert(Some(d.layers[0].id), 0, path).unwrap();
                }
                assert_eq!(
                    cmd::flatten::placed_art_shows_transparency(d, &Default::default()),
                    used && !missing && opacity < 1.0,
                    "used {used}, missing {missing}, opacity {opacity}"
                );
                assert_eq!(
                    cmd::flatten::flatten_expanded(d, &Default::default()).unwrap().is_some(),
                    used && !missing && opacity < 1.0,
                    "the export gate sees linked tile art"
                );
            }
        }
    }
}

#[test]
fn rendering_more_than_a_frames_nested_placements_reports_the_drawing_limit() {
    use std::sync::Arc;

    let dir = Folder::new("nested-placement-export-limit");
    let leaf = dir.file("leaf.vectorcraft");
    let card = dir.file("card.vectorcraft");
    source(&leaf, 40.0, 20.0, BLUE, 0);
    let mut nested = session();
    let id = place(&mut nested, &leaf);
    {
        let d = Arc::make_mut(&mut nested.doc_mut().unwrap().doc);
        let placement = d.node(id).unwrap().clone();
        for i in 1..10 {
            let mut copy = placement.clone();
            copy.id = d.alloc_id();
            d.insert(Some(d.layers[0].id), i, copy).unwrap();
        }
    }
    save(&mut nested, &card);
    let mut host = session();
    let id = place(&mut host, &card);
    let warning = crate::cmd::rasterfx::NESTED_PLACEMENT_LIMIT;
    let before = vectorcraft_render::refused_placed_expansions();
    let control = host.execute("document.export", &json!({"format": "png"})).unwrap();
    assert_eq!(vectorcraft_render::refused_placed_expansions(), before, "one card fits the drawing limit");
    assert!(!control["warnings"].to_string().contains(warning));
    let mut ids = vec![id.0];
    {
        let d = Arc::make_mut(&mut host.doc_mut().unwrap().doc);
        let placement = d.node(id).unwrap().clone();
        // 410 copies of ten nested placements: 4100 draws on one frame.
        for i in 1..410 {
            let mut copy = placement.clone();
            copy.id = d.alloc_id();
            ids.push(copy.id.0);
            d.insert(Some(d.layers[0].id), i, copy).unwrap();
        }
    }
    // The optional PNG preview can hit the frame's drawing limit, but
    // the editable native document must retain all 410 placed cards.
    let before = vectorcraft_render::refused_placed_expansions();
    let saved = host.execute("file.saveCopy", &json!({"format": "vectorcraft", "preview": true, "pdfCompatible": false})).unwrap();
    assert_ne!(vectorcraft_render::refused_placed_expansions(), before, "the embedded preview reached the drawing limit");
    assert!(!saved["warnings"].as_array().unwrap().iter().any(|w| w.as_str() == Some(warning)));
    let bytes = decode(&saved);
    assert!(vectorcraft_format::preview(&bytes).is_some());
    let restored = vectorcraft_format::load(&bytes).unwrap();
    assert_eq!(restored.layers[0].children().unwrap().len(), 410);
    assert!(restored.layers[0].children().unwrap().iter().all(|n| matches!(n.kind, NodeKind::PlacedDocument(_))));
    // Rasterize changes the document, so exercise its image-making command last.
    let cases = [
        ("document.export", json!({"format": "png"}), "warnings"),
        ("document.exportForWeb.preview", json!({"format": "png24", "image": true}), "warnings"),
        ("file.print", json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true, "bitmapResolution": 72}}}), "warnings"),
        ("object.rasterize", json!({"ids": ids, "ppi": 72}), "warningDetails"),
    ];
    for (command, params, field) in cases {
        let before = vectorcraft_render::refused_placed_expansions();
        let result = host.execute(command, &params).unwrap();
        assert_ne!(vectorcraft_render::refused_placed_expansions(), before, "{command} reached the drawing limit");
        let count = result[field].as_array().unwrap().iter().filter(|w| w.as_str() == Some(warning)).count();
        assert_eq!(count, 1, "{command}: the drawing warning is distinct from read limits: {}", result[field]);
        if command == "object.rasterize" {
            assert!(result["id"].as_u64().is_some(), "Rasterize produced its image");
        } else {
            assert!(!result["dataBase64"].as_str().unwrap().is_empty(), "{command} produced output");
        }
    }
}

fn nested_placements_on_second_artboard(dir: &Folder) -> Session {
    use craft_geom::Affine;
    use std::sync::Arc;
    use vectorcraft_doc::{Artboard, Effect};

    let leaf = dir.file("leaf.vectorcraft");
    let card = dir.file("card.vectorcraft");
    source(&leaf, 40.0, 20.0, BLUE, 0);
    let mut nested = session();
    let id = place(&mut nested, &leaf);
    {
        let d = Arc::make_mut(&mut nested.doc_mut().unwrap().doc);
        let placement = d.node(id).unwrap().clone();
        for i in 1..10 {
            let mut copy = placement.clone();
            copy.id = d.alloc_id();
            d.insert(Some(d.layers[0].id), i, copy).unwrap();
        }
    }
    save(&mut nested, &card);

    let mut host = session();
    let id = place(&mut host, &card);
    {
        let d = Arc::make_mut(&mut host.doc_mut().unwrap().doc);
        let second = Artboard { id: 2, rect: Rect::new(1000.0, 0.0, 1400.0, 300.0), ..d.artboards[0].clone() };
        d.artboards.push(second);
        let mut placement = (*d.remove(id).unwrap()).clone();
        let NodeKind::PlacedDocument(p) = &mut placement.kind else { panic!("expected placement") };
        p.xf = Affine::translate((1000.0, 0.0)) * p.xf;
        // One effect raster draws 410 cards of ten nested placements each. Its image
        // only reaches the second artboard, well outside the first page's bleed.
        let children = (0..410)
            .map(|_| {
                let mut copy = placement.clone();
                copy.id = d.alloc_id();
                Arc::new(copy)
            })
            .collect();
        let mut group = Node::group(d.alloc_id(), children);
        group.appearance.effects.push(Effect {
            id: "stylize.dropShadow".into(),
            params: json!({"x": 3, "y": 3, "blur": 2, "opacity": 75}),
            visible: true,
        });
        let rect = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 50.0, 50.0)), look(BLUE));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, rect).unwrap();
        d.insert(Some(layer), 1, group).unwrap();
    }
    host
}

#[test]
fn print_warns_of_placement_refusals_only_on_the_selected_artboard() {
    let dir = Folder::new("nested-placement-print-scope");
    let mut host = nested_placements_on_second_artboard(&dir);
    let warning = crate::cmd::rasterfx::NESTED_PLACEMENT_LIMIT;
    for (range, expected, pages) in [("1", 0, 1), ("2", 1, 1), ("1-2", 1, 2)] {
        let before = vectorcraft_render::refused_placed_expansions();
        let result = host.execute("file.print", &json!({"format": "pdf", "settings": {"artboards": "range", "range": range}})).unwrap();
        assert_ne!(vectorcraft_render::refused_placed_expansions(), before, "whole-document preparation reached the drawing limit");
        assert_eq!(result["pages"], pages);
        assert!(!result["dataBase64"].as_str().unwrap().is_empty(), "the selected page prints");
        let count = result["warnings"].as_array().unwrap().iter().filter(|w| w.as_str() == Some(warning)).count();
        assert_eq!(count, expected, "only artboard 2 prints an affected raster: {}", result["warnings"]);
    }
}

#[test]
fn advanced_print_flattener_warns_only_on_the_artboard_with_refused_placements() {
    let dir = Folder::new("nested-placement-advanced-print-scope");
    let mut host = nested_placements_on_second_artboard(&dir);
    {
        let d = std::sync::Arc::make_mut(&mut host.doc_mut().unwrap().doc);
        let id = d.layers[0].children().unwrap()[1].id;
        let group = d.node_mut(id).unwrap();
        // No raster effect: it is the Advanced transparency flattener, not
        // the earlier raster-effects pass, that will render this group.
        group.appearance.effects.clear();
        group.opacity = 0.5;
        // Give the translucent group an overlapping backdrop on sheet two.
        let backdrop = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(1000.0, 0.0, 1400.0, 300.0)), look(BLUE));
        d.insert(Some(d.layers[0].id), 1, backdrop).unwrap();
    }
    host.execute(
        "flattener.presets.save",
        &json!({
            "name": "Placement raster proof", "preset": "low", "balance": 0, "lineArtPpi": 72, "gradientPpi": 72
        }),
    )
    .unwrap();
    let warning = crate::cmd::rasterfx::NESTED_PLACEMENT_LIMIT;
    for (range, expected) in [("1", 0), ("2", 1)] {
        let before = vectorcraft_render::refused_placed_expansions();
        let result = host
            .execute(
                "file.print",
                &json!({
                    "format": "pdf",
                    "settings": {"artboards": "range", "range": range, "advanced": {"flattenerPreset": "Placement raster proof"}}
                }),
            )
            .unwrap();
        assert_ne!(vectorcraft_render::refused_placed_expansions(), before, "the whole-document flattener reached the drawing limit");
        assert_eq!(result["pages"], 1);
        assert!(!result["dataBase64"].as_str().unwrap().is_empty(), "the selected page prints");
        let count = result["warnings"].as_array().unwrap().iter().filter(|w| w.as_str() == Some(warning)).count();
        assert_eq!(count, expected, "only the second sheet includes the affected transparency raster: {}", result["warnings"]);
    }
}

#[test]
fn advanced_print_observes_refusals_in_a_shared_raster_across_artboards() {
    let dir = Folder::new("nested-placement-shared-raster-print");
    let mut host = nested_placements_on_second_artboard(&dir);
    {
        let d = std::sync::Arc::make_mut(&mut host.doc_mut().unwrap().doc);
        let id = d.layers[0].children().unwrap()[1].id;
        let group = d.node_mut(id).unwrap();
        group.appearance.effects.clear();
        group.opacity = 0.5;
        // The first 409 cards consume 4090 admissions on artboard two.
        // The last card, in the same translucent raster, is on artboard one.
        let card = std::sync::Arc::make_mut(group.children_mut().unwrap().last_mut().unwrap());
        let NodeKind::PlacedDocument(p) = &mut card.kind else { panic!("a placed card") };
        p.xf = craft_geom::Affine::translate((-1000.0, 0.0)) * p.xf;
    }
    host.execute(
        "flattener.presets.save",
        &json!({
            "name": "Shared placement raster", "preset": "low", "balance": 0, "lineArtPpi": 72, "gradientPpi": 72
        }),
    )
    .unwrap();
    let warning = crate::cmd::rasterfx::NESTED_PLACEMENT_LIMIT;
    for (range, expected) in [("1", 1), ("2", 0)] {
        let before = vectorcraft_render::refused_placed_expansions();
        let result = host
            .execute(
                "file.print",
                &json!({
                    "format": "pdf", "settings": {"artboards": "range", "range": range, "advanced": {"flattenerPreset": "Shared placement raster"}}
                }),
            )
            .unwrap();
        assert_ne!(vectorcraft_render::refused_placed_expansions(), before, "both sheets use the same full raster admission allowance");
        assert_eq!(result["pages"], 1);
        assert!(!decode(&result).is_empty());
        let count = result["warnings"].as_array().unwrap().iter().filter(|w| w.as_str() == Some(warning)).count();
        assert_eq!(count, expected, "only the last card on sheet one is refused: {}", result["warnings"]);
    }
}

#[test]
fn vector_exports_warn_of_placement_refusals_only_on_the_selected_artboard() {
    let dir = Folder::new("nested-placement-vector-scope");
    let mut host = nested_placements_on_second_artboard(&dir);
    let warning = crate::cmd::rasterfx::NESTED_PLACEMENT_LIMIT;
    // The native file's optional PDF copy pre-renders the effect, but
    // the editable document retains all the group's placements.
    let before = vectorcraft_render::refused_placed_expansions();
    let saved = host.execute("file.saveCopy", &json!({"format": "vectorcraft", "preview": false, "pdfCompatible": true})).unwrap();
    assert_ne!(vectorcraft_render::refused_placed_expansions(), before, "the PDF copy reached the drawing limit");
    assert!(!saved["warnings"].as_array().unwrap().iter().any(|w| w.as_str() == Some(warning)));
    let bytes = decode(&saved);
    assert!(vectorcraft_format::pdf_content(&bytes).is_some());
    let restored = vectorcraft_format::load(&bytes).unwrap();
    let group = &restored.layers[0].children().unwrap()[1];
    assert_eq!(group.children().unwrap().len(), 410);

    for (range, expected) in [("1", 0), ("2", 1)] {
        let before = vectorcraft_render::refused_placed_expansions();
        let result =
            host.execute("document.export", &json!({"format": "eps", "range": range, "previewFormat": "none", "thumbnails": false})).unwrap();
        assert_ne!(vectorcraft_render::refused_placed_expansions(), before, "whole-document EPS preparation reached the drawing limit");
        assert!(!decode(&result).is_empty());
        let count = result["warnings"].as_array().unwrap().iter().filter(|w| w.as_str() == Some(warning)).count();
        assert_eq!(count, expected, "only artboard 2 exports an affected raster: {}", result["warnings"]);
    }

    for (range, expected) in [("1", 0), ("2", 1)] {
        let before = vectorcraft_render::refused_placed_expansions();
        let emf = host.execute("document.export", &json!({"format": "emf", "range": range})).unwrap();
        assert_ne!(vectorcraft_render::refused_placed_expansions(), before, "whole-document EMF preparation reached the drawing limit");
        assert!(!decode(&emf).is_empty());
        assert_eq!(emf["warnings"].as_array().unwrap().iter().filter(|w| w.as_str() == Some(warning)).count(), expected);
        let before = vectorcraft_render::refused_placed_expansions();
        let pdf = host.execute("document.exportPdf", &json!({"range": range, "preserveEditing": false})).unwrap();
        if expected == 1 {
            assert_ne!(vectorcraft_render::refused_placed_expansions(), before, "the written PDF effect reaches the drawing limit");
        }
        assert!(!decode(&pdf).is_empty());
        assert_eq!(pdf["warnings"].as_array().unwrap().iter().filter(|w| w.as_str() == Some(warning)).count(), expected);
    }

    // A drop shadow may be kept as a filter in SVG; an explicitly pixel
    // effect on the group necessarily requires raster preparation.
    {
        let d = std::sync::Arc::make_mut(&mut host.doc_mut().unwrap().doc);
        let id = d.layers[0].children().unwrap()[1].id;
        d.node_mut(id).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: "sketch.tornEdges".into(), params: json!({}), visible: true });
    }
    for (range, expected) in [("1", 0), ("2", 1)] {
        let before = vectorcraft_render::refused_placed_expansions();
        let result = host.execute("document.export", &json!({"format": "svg", "range": range})).unwrap();
        assert_ne!(vectorcraft_render::refused_placed_expansions(), before, "whole-document SVG preparation reached the drawing limit");
        assert!(!decode(&result).is_empty());
        let count = result["warnings"].as_array().unwrap().iter().filter(|w| w.as_str() == Some(warning)).count();
        assert_eq!(count, expected, "only artboard 2 exports an affected raster: {}", result["warnings"]);
    }
}

#[test]
fn pdf13_placement_refusal_warning_follows_the_written_artboards() {
    let dir = Folder::new("nested-placement-pdf13-scope");
    let mut host = nested_placements_on_second_artboard(&dir);
    {
        let d = std::sync::Arc::make_mut(&mut host.doc_mut().unwrap().doc);
        let id = d.layers[0].children().unwrap()[1].id;
        let group = d.node_mut(id).unwrap();
        group.appearance.effects.clear();
        group.opacity = 0.5;
        let backdrop = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(1000.0, 0.0, 1400.0, 300.0)), look(BLUE));
        d.insert(Some(d.layers[0].id), 1, backdrop).unwrap();
    }
    let warning = crate::cmd::rasterfx::NESTED_PLACEMENT_LIMIT;
    for (range, expected) in [("1", 0), ("2", 1)] {
        let before = vectorcraft_render::refused_placed_expansions();
        let result = host
            .execute(
                "document.export",
                &json!({
                    "format": "pdf", "compatibility": "1.3", "range": range, "preserveEditing": false,
                    "flattener": {"balance": 0, "lineArtPpi": 72, "gradientPpi": 72}
                }),
            )
            .unwrap();
        assert_ne!(vectorcraft_render::refused_placed_expansions(), before, "PDF 1.3 flattens the whole artwork");
        assert!(!decode(&result).is_empty());
        let count = result["warnings"].as_array().unwrap().iter().filter(|w| w.as_str() == Some(warning)).count();
        assert_eq!(count, expected, "only written affected art must warn: {}", result["warnings"]);
    }
}

/// Raster effects prepared in definition-local coordinates must report their
/// nested-placement refusals on the artboard where the definition is actually
/// used, not the artboard at the definition's own origin.
#[test]
fn vector_exports_scope_nested_placement_refusals_to_translated_definitions() {
    use craft_geom::Affine;
    use std::sync::Arc;
    use vectorcraft_doc::Symbol;

    for symbol in [true, false] {
        let kind = if symbol { "symbol" } else { "placed-file" };
        let dir = Folder::new(&format!("nested-placement-translated-{kind}"));
        let mut host = nested_placements_on_second_artboard(&dir);
        let mut group = {
            let d = Arc::make_mut(&mut host.doc_mut().unwrap().doc);
            let id = d.layers[0].children().unwrap()[1].id;
            d.remove(id).unwrap()
        };
        // Keep the same external card links, but put the children back in
        // local coordinates so the containing definition moves them.
        for card in Arc::make_mut(&mut group).children_mut().unwrap() {
            let NodeKind::PlacedDocument(p) = &mut Arc::make_mut(card).kind else { panic!("a placed card") };
            p.xf = Affine::translate((-1000.0, 0.0)) * p.xf;
        }
        if symbol {
            let d = Arc::make_mut(&mut host.doc_mut().unwrap().doc);
            d.symbols.push(Symbol { name: "Shadowed cards".into(), art: group, dynamic: false });
            let instance =
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Shadowed cards".into(), xf: Affine::translate((1000.0, 0.0)) });
            d.insert(Some(d.layers[0].id), 1, instance).unwrap();
        } else {
            let NodeKind::PlacedDocument(card) = &group.children().unwrap()[0].kind else { panic!("a placed card") };
            let card_key = card.key.clone();
            let mut source = host.doc().unwrap().doc.as_ref().clone();
            source.artboards.truncate(1);
            let rectangle = source.layers[0].children().unwrap()[0].id;
            source.remove(rectangle).unwrap();
            source.insert(Some(source.layers[0].id), 0, Arc::unwrap_or_clone(group)).unwrap();
            // Save beside leaf.vectorcraft and card.vectorcraft so relative
            // links, as well as the original absolute links, remain readable.
            let file = dir.file("shadowed-cards.vectorcraft");
            write(&file, &vectorcraft_format::save_file(&source));
            let d = Arc::make_mut(&mut host.doc_mut().unwrap().doc);
            d.images.remove(&card_key);
            let id = place(&mut host, &file);
            let d = Arc::make_mut(&mut host.doc_mut().unwrap().doc);
            let NodeKind::PlacedDocument(p) = &mut d.node_mut(id).unwrap().kind else { panic!("a placed definition") };
            p.xf = Affine::translate((1000.0, 0.0)) * p.xf;
        }

        let warning = crate::cmd::rasterfx::NESTED_PLACEMENT_LIMIT;
        for (range, expected) in [("1", 0), ("2", 1)] {
            for (command, params) in [
                ("document.export", json!({"format": "emf", "range": range})),
                ("document.exportPdf", json!({"range": range, "preserveEditing": false})),
            ] {
                let before = vectorcraft_render::refused_placed_expansions();
                let result = host.execute(command, &params).unwrap();
                if expected == 1 {
                    assert_ne!(
                        vectorcraft_render::refused_placed_expansions(),
                        before,
                        "{kind} {command}: the written definition reaches the drawing limit"
                    );
                }
                assert!(!decode(&result).is_empty());
                let count = result["warnings"].as_array().unwrap().iter().filter(|w| w.as_str() == Some(warning)).count();
                assert_eq!(count, expected, "{kind} {command} artboard {range}: {}", result["warnings"]);
            }
        }
    }
}

/// Both legacy AI's expanded artwork and the separate AI editing copy can
/// rasterize a shadowed group; saving must report its refused placements even
/// when no PDF-compatible page draws anything.
#[test]
fn ai_saves_report_nested_placement_refusals_in_legacy_and_editing_art() {
    let dir = Folder::new("nested-placement-ai-save");
    let mut host = nested_placements_on_second_artboard(&dir);
    let warning = crate::cmd::rasterfx::NESTED_PLACEMENT_LIMIT;
    for (kind, options) in [
        ("legacy", json!({"format": "ai", "aiVersion": "7", "range": "2"})),
        ("editing-only", json!({"format": "ai", "pdfCompatible": false, "editingData": true})),
    ] {
        if kind == "editing-only" {
            // The private AI writer cannot keep a styled group of direct placed
            // documents. A group of symbol instances is supported; its symbol
            // reads the same card, so the look must sample the same 4100 nested
            // placements while making its shadow, not merely write the links.
            use craft_geom::Affine;
            use std::sync::Arc;
            use vectorcraft_doc::Symbol;

            let d = Arc::make_mut(&mut host.doc_mut().unwrap().doc);
            let group = d.layers[0].children().unwrap()[1].id;
            let mut card = Node::clone(&d.node(group).unwrap().children().unwrap()[0]);
            card.id = d.alloc_id();
            let name = "Linked card";
            d.symbols.push(Symbol { name: name.into(), art: Arc::new(card), dynamic: false });
            for child in d.node_mut(group).unwrap().children_mut().unwrap() {
                *child = Arc::new(Node::new(child.id, NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY }));
            }
        }
        let before = vectorcraft_render::refused_placed_expansions();
        let result = host.execute("file.saveCopy", &options).unwrap();
        assert_ne!(vectorcraft_render::refused_placed_expansions(), before, "{kind} editing artwork reached the drawing limit");
        let bytes = decode(&result);
        assert!(!bytes.is_empty(), "{kind} saved editable artwork");
        let count = result["warnings"].as_array().unwrap().iter().filter(|w| w.as_str() == Some(warning)).count();
        assert_eq!(count, 1, "{kind} save reports the drawing-limit warning exactly once: {}", result["warnings"]);
    }
}

/// A halftone sampled after exhausting the frame's placement allowance must
/// not be cached without its warning for the next export.
#[test]
fn vector_halftone_warns_about_refused_placements_on_every_export() {
    use std::sync::Arc;
    use vectorcraft_render::effects::{addons::halftone::HALFTONE, new_effect};

    let dir = Folder::new("nested-placement-halftone-export");
    let mut host = nested_placements_on_second_artboard(&dir);
    {
        let d = Arc::make_mut(&mut host.doc_mut().unwrap().doc);
        let id = d.layers[0].children().unwrap()[1].id;
        let group = d.node_mut(id).unwrap();
        group.appearance.effects = vec![new_effect(HALFTONE, &json!({"frequency": 6, "clip": false})).unwrap()];
    }
    let warning = crate::cmd::rasterfx::NESTED_PLACEMENT_LIMIT;
    for attempt in 1..=2 {
        let before = vectorcraft_render::refused_placed_expansions();
        let result = host.execute("document.export", &json!({"format": "png", "artboard": 1, "ppi": 72})).unwrap();
        assert_ne!(vectorcraft_render::refused_placed_expansions(), before, "export {attempt} reaches the placement limit while sampling its dots");
        assert!(!decode(&result).is_empty());
        let count = result["warnings"].as_array().unwrap().iter().filter(|w| w.as_str() == Some(warning)).count();
        assert_eq!(count, 1, "export {attempt} must report the refusal once: {}", result["warnings"]);
    }
}
