//! File → Print: `print.setup` saves the settings with the document (one undo step, kept in the
//! native file), `print.preview` lists what would print, `file.print` writes the PDF.

use serde_json::{Value, json};

use crate::*;

include!("../../../engine/src/tests/support/print.rs");

/// A 300 × 200 RGB document with a rectangle; and the rectangle's id.
fn session() -> (Session, u64) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap()["id"].as_u64().unwrap();
    (s, id)
}

/// While an opacity mask is edited, the editing layer neither prints nor counts as art that prints: a
/// mask shape far left of the masked object moves no page, and the job has the same objects as after the
/// edit.
#[test]
fn the_layer_of_an_edited_mask_does_not_print() {
    let (mut s, masked) = session();
    let mask = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"color": "#ffffff", "ids": [mask]})).unwrap();
    s.execute("print.setup", &json!({"settings": {"artboards": "ignore", "scaling": "tileFull", "autoRotate": false}})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [masked, mask]})).unwrap();
    s.execute("transparency.editOpacityMask", &json!({"id": masked})).unwrap();
    s.execute("shape.ellipse", &json!({"x": -300, "y": 20, "width": 40, "height": 40})).unwrap();
    assert!(s.doc().unwrap().doc.mask_edit.is_some());

    // The object starts at 10, with half of its stroke left of that.
    let near = |at: &Value| (at.as_f64().unwrap() - 10.0).abs() < 2.0;
    let preview = s.execute("print.preview", &json!({})).unwrap();
    assert!(near(&preview["sheets"][0]["area"][0]), "the preview: {}", preview["sheets"][0]);
    let tiling = s.execute("print.tiling", &json!({})).unwrap();
    assert!(near(&tiling["pages"][0]["page"][0]), "the pages on the canvas: {}", tiling["pages"][0]);
    let placed = s.execute("print.tiling.set", &json!({"origin": [20, 20]})).unwrap();
    assert!(near(&placed["tileOrigin"]["x"]), "10 pt from the printed area: {placed}");

    let objects = |s: &mut Session| vectorcraft_pdf::import(&print(s, json!({})).0).unwrap().node_count();
    let while_edited = objects(&mut s);
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    assert_eq!(objects(&mut s), while_edited);
}

/// While a symbol without an instance is edited, its art on the editing layer, far left of the object that
/// prints, moves no page and is not in the job.
#[test]
fn the_layer_of_an_edited_symbol_does_not_print() {
    let (mut s, _) = session();
    let dot = s.execute("shape.ellipse", &json!({"x": 40, "y": 20, "width": 20, "height": 20})).unwrap()["id"].clone();
    s.execute("symbol.new", &json!({"name": "Dot", "ids": [dot], "keepArt": true})).unwrap();
    s.execute("print.setup", &json!({"settings": {"artboards": "ignore", "scaling": "tileFull", "autoRotate": false}})).unwrap();
    s.execute("symbol.edit", &json!({"name": "Dot", "x": -300, "y": 20})).unwrap();
    assert!(s.doc().unwrap().doc.symbol_edit.is_some());

    // The rectangle starts at 10, with half of its stroke left of that.
    let near = |at: &Value| (at.as_f64().unwrap() - 10.0).abs() < 2.0;
    let preview = s.execute("print.preview", &json!({})).unwrap();
    assert!(near(&preview["sheets"][0]["area"][0]), "the preview: {}", preview["sheets"][0]);
    let tiling = s.execute("print.tiling", &json!({})).unwrap();
    assert!(near(&tiling["pages"][0]["page"][0]), "the pages on the canvas: {}", tiling["pages"][0]);
    let placed = s.execute("print.tiling.set", &json!({"origin": [20, 20]})).unwrap();
    assert!(near(&placed["tileOrigin"]["x"]), "10 pt from the printed area: {placed}");

    let objects = |s: &mut Session| vectorcraft_pdf::import(&print(s, json!({})).0).unwrap().node_count();
    let while_edited = objects(&mut s);
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    assert_eq!(objects(&mut s), while_edited);
}

#[test]
fn a_hidden_symbol_root_recovers_its_printed_link_and_warns_until_it_can() {
    use crate::tests_links::{Folder, RED, open, place, png, save, session, write};

    let dir = Folder::new("print-hidden-symbol-root");
    let source = dir.file("photo.png");
    let saved = dir.file("poster.vectorcraft");
    let pixels = png(600, 300, RED);
    write(&source, &pixels);
    let mut s = session();
    let id = place(&mut s, &source);
    let mut hidden = s.doc().unwrap().doc.node(id).unwrap().clone();
    hidden.visible = false;
    s.execute("symbol.new", &json!({"name": "Photo", "ids": [id.0]})).unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.symbols[0].art = std::sync::Arc::new(hidden);
    save(&mut s, &saved);
    std::fs::remove_file(&source).unwrap();
    open(&mut s, &saved);

    let fallback = "linked image output as its preview";
    let (_, reply) = print(&mut s, json!({}));
    assert!(reply["warnings"].to_string().contains(fallback), "{}", reply["warnings"]);
    write(&source, &pixels);
    let (_, reply) = print(&mut s, json!({}));
    assert!(!reply["warnings"].to_string().contains(fallback), "{}", reply["warnings"]);
}

fn print_with_a_missing_link_warns(format: &str, signature: &[u8]) {
    use crate::tests_links::{Folder, RED, open, place, png, save, session, write};

    let dir = Folder::new(&format!("print-missing-link-{format}"));
    let source = dir.file("photo.png");
    let saved = dir.file("poster.vectorcraft");
    write(&source, &png(600, 300, RED));
    let mut s = session();
    place(&mut s, &source);
    save(&mut s, &saved);
    let params = json!({"format": format});
    let (bytes, ready) = print(&mut s, params.clone());
    assert!(bytes.starts_with(signature));
    let fallback = "linked image output as its preview";
    assert!(!ready["warnings"].to_string().contains(fallback), "{ready}");

    std::fs::remove_file(&source).unwrap();
    open(&mut s, &saved);
    let (bytes, missing) = print(&mut s, params);
    assert!(bytes.starts_with(signature));
    assert!(missing["warnings"].to_string().contains(fallback), "{format} did not report the linked preview fallback");
}

#[test]
fn printing_pdf_warns_when_a_linked_image_falls_back_to_its_preview() {
    print_with_a_missing_link_warns("pdf", b"%PDF-");
}

#[test]
fn printing_postscript_warns_when_a_linked_image_falls_back_to_its_preview() {
    print_with_a_missing_link_warns("postscript", b"%!PS-Adobe");
}

#[test]
fn printing_warns_only_when_the_missing_link_layer_prints() {
    use crate::tests_links::{Folder, RED, open, place, png, save, session, write};
    use std::sync::Arc;

    let dir = Folder::new("print-missing-link-layer");
    let source = dir.file("photo.png");
    let saved = dir.file("poster.vectorcraft");
    write(&source, &png(600, 300, RED));
    let mut s = session();
    place(&mut s, &source);
    save(&mut s, &saved);
    std::fs::remove_file(&source).unwrap();
    open(&mut s, &saved);

    for (visible, printable, template, print_layers, expect_warning) in [
        (false, true, false, "visiblePrintable", false),
        (false, true, false, "visible", false),
        (false, true, false, "all", true),
        (true, false, false, "visiblePrintable", false),
        (true, false, false, "visible", true),
        (true, true, true, "all", false),
    ] {
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let layer = Arc::make_mut(&mut doc.layers[0]);
        layer.visible = visible;
        match &mut layer.kind {
            NodeKind::Layer { printable: prints, template: is_template, .. } => {
                *prints = printable;
                *is_template = template;
            }
            kind => panic!("expected a layer, got {kind:?}"),
        }
        for format in ["pdf", "postscript"] {
            let (_, reply) = print(&mut s, json!({"format": format, "settings": {"printLayers": print_layers}}));
            let warnings = &reply["warnings"];
            let warned = warnings.to_string().contains("linked image output as its preview");
            assert_eq!(warned, expect_warning, "{format}, {print_layers}, layer flags {visible}/{printable}/{template}: {warnings}");
        }
    }
}

#[test]
fn print_preview_and_output_keep_missing_link_warnings_off_hidden_objects() {
    use crate::tests_links::{Folder, RED, open, place, png, save, session, write};

    let dir = Folder::new("print-hidden-object");
    let source = dir.file("photo.png");
    let saved = dir.file("poster.vectorcraft");
    write(&source, &png(600, 300, RED));
    let mut s = session();
    let id = place(&mut s, &source);
    save(&mut s, &saved);
    std::fs::remove_file(&source).unwrap();
    open(&mut s, &saved);

    for visible in [true, false] {
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().visible = visible;
        for (command, format) in [("print.preview", None), ("file.print", Some("pdf")), ("file.print", Some("postscript"))] {
            let mut params = json!({"settings": {"printLayers": "all"}});
            if let Some(format) = format {
                params["format"] = json!(format);
            }
            let warnings = s.execute(command, &params).unwrap()["warnings"].to_string();
            assert_eq!(warnings.contains("linked image output as its preview"), visible, "{command}: {warnings}");
        }
    }
}

#[test]
fn print_fallback_warnings_follow_the_selected_sheets() {
    use crate::tests_links::{Folder, RED, open, png, save, write};

    let dir = Folder::new("print-fallback-on-selected-sheets");
    let image = dir.file("photo.png");
    let placed = dir.file("placed.vectorcraft");
    let saved = dir.file("poster.vectorcraft");
    write(&image, &png(600, 300, RED));
    let (child, _) = session();
    write(&placed, &vectorcraft_format::save_file(&child.doc().unwrap().doc));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 2})).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards[1].rect = craft_geom::Rect::new(1000.0, 0.0, 1300.0, 200.0);
    s.execute("file.place", &json!({"path": image, "at": [1150, 100]})).unwrap();
    s.execute("file.place", &json!({"path": placed, "at": [1150, 100]})).unwrap();
    save(&mut s, &saved);
    std::fs::remove_file(&image).unwrap();
    std::fs::remove_file(&placed).unwrap();
    open(&mut s, &saved);

    for (range, expects_warning) in [(2, true), (1, false)] {
        let settings = json!({"artboards": "range", "range": range.to_string()});
        for (command, params, field) in [
            ("print.preview", json!({"settings": settings}), "warnings"),
            ("file.print", json!({"settings": settings, "format": "pdf"}), "warnings"),
            ("file.print", json!({"settings": settings, "format": "postscript"}), "warnings"),
            ("document.preflight", json!({"output": "print", "artboards": [range - 1]}), "outputWarnings"),
        ] {
            let warnings = s.execute(command, &params).unwrap()[field].to_string();
            for kind in ["linked image", "placed document"] {
                assert_eq!(warnings.contains(&format!("{kind} output as its preview")), expects_warning, "{command}, sheet {range}: {warnings}");
            }
        }
    }
}

/// A session whose document places a file that holds `count` placed files without art, each read already.
fn session_placing(count: usize) -> Session {
    use std::sync::Arc;

    use craft_geom::{Affine, Rect};
    use vectorcraft_doc::{Document, ImageBlob, LinkInfo, Node, NodeId, NodeKind, PlacedDocument};

    let (mut s, _) = session();
    let frame = Rect::new(0.0, 0.0, 20.0, 20.0);
    let placement = |key: String| PlacedDocument {
        key,
        link: LinkInfo::new("/missing/vectorcraft-print-preflight-fixture.vectorcraft"),
        width: frame.width(),
        height: frame.height(),
        xf: Affine::translate((10.0, 10.0)),
        bounding: false,
        page_box: Default::default(),
        placement: Default::default(),
    };
    let preview = Arc::new(crate::tests_links::png(2, 2, crate::tests_links::RED));
    let data = ImageBlob::new("application/json", b"verified-test-placement".to_vec());
    let mut parent = Document::new(40.0, 40.0);
    let mut children = Vec::new();
    for i in 0..count {
        let child = placement(format!("preflight-policy-child-{i}"));
        let id = NodeId(1000 + i as u64);
        parent.images.insert(child.key.clone(), ImageBlob { proxy: Some(preview.clone()), ..data.clone() });
        let art = Node::group(id, vec![]);
        parent.keep_placed_read(&child, data.bytes.clone(), (Document::new(20.0, 20.0), art, frame));
        children.push(Arc::new(Node::new(id, NodeKind::PlacedDocument(Box::new(child)))));
    }

    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let root = placement("preflight-policy-root".into());
    let art = Node::group(NodeId(800), children);
    doc.keep_placed_read(&root, data.bytes.clone(), (parent, art, frame));
    doc.images.insert(root.key.clone(), data);
    let id = doc.alloc_id();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, Node::new(id, NodeKind::PlacedDocument(Box::new(root)))).unwrap();
    s
}

/// The warnings of previews in output drawn in pixels say that they count only part of the art when a
/// placed file that the output shows holds more placed files than are inspected. So does the check of a
/// document that prints as a bitmap.
#[test]
fn pixel_output_warns_when_it_inspects_only_part_of_the_placed_files() {
    for (count, shown, partial) in [(4096, true, false), (4097, true, true), (4097, false, false)] {
        let mut s = session_placing(count);
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
        std::sync::Arc::make_mut(&mut layer.children_mut().unwrap()[0]).visible = shown;
        let png = s.execute("document.serialize", &json!({"format": "png", "ppi": 72})).unwrap();
        let told = png["warnings"].to_string();
        assert_eq!(told.contains("count only part of the placed artwork"), partial, "{count}, shown: {shown}: {told}");
        s.execute("print.setup", &json!({"settings": {"advanced": {"printAsBitmap": true}}})).unwrap();
        let told = s.execute("document.preflight", &json!({"output": "print"})).unwrap()["outputWarnings"].to_string();
        assert_eq!(told.contains("checked only part of the placed artwork"), partial, "print, {count}, shown: {shown}: {told}");
    }
}

#[test]
fn bitmap_preflight_matches_print_preview_past_the_vector_placement_limit() {
    let mut s = session_placing(vectorcraft_doc::placed_document::MAX_PLACED_READS + 1);
    for bitmap in [false, true] {
        let settings = json!({"advanced": {"printAsBitmap": bitmap}});
        s.execute("print.setup", &json!({"settings": settings})).unwrap();
        let preflight = s.execute("document.preflight", &json!({"output": "print"})).unwrap();
        let preview = s.execute("print.preview", &json!({"settings": settings})).unwrap();
        for output in [&preflight["outputWarnings"], &preview["warnings"]] {
            assert_eq!(output.to_string().contains("source search reached its read limit"), !bitmap, "{output}");
        }
    }
}

#[test]
fn printing_finds_restored_relative_raster_and_placed_links_after_a_move() {
    use crate::tests_links::{Folder, RED, open, place, png, save, write};

    let old = Folder::new("print-relative-old");
    let moved = Folder::new("print-relative-moved");
    let saved = old.file("parent.vectorcraft");
    let moved_doc = moved.file("parent.vectorcraft");
    let raster = old.file("photo.png");
    let child = old.file("child.vectorcraft");
    let pixels = png(600, 300, RED);
    write(&raster, &pixels);
    let (mut source, _) = session();
    save(&mut source, &child);
    let child_bytes = std::fs::read(&child).unwrap();

    let (mut s, _) = session();
    let visible = s.doc().unwrap().doc.layers[0].id.0;
    place(&mut s, &raster);
    s.execute("file.place", &json!({"path": child})).unwrap();
    let hidden = s.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap();
    s.execute("layer.setCurrent", &json!({"id": hidden})).unwrap();
    let alternate = old.file("alternate.png");
    write(&alternate, &pixels);
    place(&mut s, &alternate);
    s.execute("layer.setProps", &json!({"id": hidden, "visible": false})).unwrap();
    s.execute("layer.setCurrent", &json!({"id": visible})).unwrap();
    save(&mut s, &saved);

    std::fs::rename(&saved, &moved_doc).unwrap();
    for path in [&raster, &child, &alternate] {
        std::fs::remove_file(path).unwrap();
    }
    open(&mut s, &moved_doc);
    let (_, missing) = print(&mut s, json!({}));
    let warnings = missing["warnings"].to_string();
    assert!(warnings.contains("linked image output as its preview") && warnings.contains("placed document output as its preview"), "{warnings}");

    write(&moved.file("alternate.png"), &pixels);
    write(&moved.file("child.vectorcraft"), &child_bytes);
    for format in ["pdf", "postscript"] {
        let (bytes, reply) = print(&mut s, json!({"format": format}));
        assert!(!reply["warnings"].to_string().contains("output as its preview"), "{format}: {}", reply["warnings"]);
        if format == "pdf" {
            let (output, _) = crate::cmd::fileio::page_document(&bytes, 0, &Default::default()).unwrap();
            let mut full_size = false;
            output.visit_images(|_, image| full_size |= image.width > vectorcraft_doc::links::PROXY_SIZE);
            assert!(full_size);
        }
    }
}

#[test]
fn print_preview_uses_output_format_for_graphics_and_ink_warnings() {
    let (mut s, _) = session();
    let settings = json!({
        "graphics": {"fonts": "complete", "autoFlatness": false},
        "output": {"mode": "separations", "inks": [{"name": "Cyan", "frequency": 75}]}
    });
    let default = s.execute("print.preview", &json!({"settings": settings})).unwrap();
    let pdf = s.execute("print.preview", &json!({"settings": settings, "format": "pdf"})).unwrap();
    let ps = s.execute("print.preview", &json!({"settings": settings, "format": "postscript"})).unwrap();
    assert_eq!(default, pdf);
    assert_eq!(pdf["sheets"], ps["sheets"]);
    let pdf_notes = pdf["warnings"].as_array().unwrap();
    let ps_notes = ps["warnings"].as_array().unwrap();
    for note in ["PDF print embeds subsets", "a fixed flatness", "halftone screens"] {
        assert!(pdf_notes.iter().filter_map(Value::as_str).any(|w| w.contains(note)), "{pdf_notes:?}");
        assert!(!ps_notes.iter().filter_map(Value::as_str).any(|w| w.contains(note)), "{ps_notes:?}");
    }
    assert!(ps_notes.iter().filter_map(Value::as_str).any(|w| w.contains("the document is RGB")), "{ps_notes:?}");
}

#[test]
fn print_formats_reject_invalid_values() {
    let (mut s, _) = session();
    for command in ["print.preview", "file.print"] {
        for value in [json!("svg"), json!(42)] {
            let err = s.execute(command, &json!({"format": value})).expect_err("the print format must be PDF or PostScript");
            assert!(matches!(&err, EngineError::BadParams { cmd, msg } if cmd == command && msg.contains("pdf or postscript")), "{err}");
        }
    }
    // Count the sheets without writing a file. An explicit format takes precedence over the suffix.
    for (format, expected) in [(Value::Null, "postscript"), (json!("pdf"), "pdf")] {
        let params = json!({"path": "job.ps", "format": format, "maxPages": 1, "settings": {"copies": 2}});
        assert_eq!(s.execute("file.print", &params).unwrap()["format"], expected);
    }
}

#[test]
fn print_preview_reports_when_postscript_ignores_a_printer_profile() {
    let (mut s, _) = session();
    for (format, mode, profile, ignored) in [
        ("postscript", "composite", vectorcraft_color::cms::SRGB, true),
        ("postscript", "composite", "", false),
        ("postscript", "separations", vectorcraft_color::cms::SRGB, false),
        ("pdf", "composite", vectorcraft_color::cms::SRGB, false),
    ] {
        let params = json!({"format": format, "settings": {"color": {"profile": profile}, "output": {"mode": mode}}});
        let preview = s.execute("print.preview", &params).unwrap();
        let warnings = preview["warnings"].as_array().unwrap();
        let ignores_profile = warnings.iter().filter_map(Value::as_str).any(|w| w.starts_with("the printer profile converts"));
        assert_eq!(ignores_profile, ignored, "{format} {mode} {profile}: {warnings:?}");
    }

    let params = json!({"format": "postscript", "settings": {"color": {"profile": "unavailable printer profile"}}});
    let err = s.execute("print.preview", &params).expect_err("an unknown profile is invalid");
    assert!(err.to_string().contains("color.profile"), "{err}");

    let (_, printed) = print(&mut s, json!({"format": "postscript", "settings": {"color": {"profile": vectorcraft_color::cms::SRGB}}}));
    let warnings = printed["warnings"].as_array().unwrap();
    assert_eq!(warnings.iter().filter_map(Value::as_str).filter(|w| w.starts_with("the printer profile converts")).count(), 1);
}

#[test]
fn print_preview_counts_an_artboard_background_as_printed_art() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "color": "#336699"})).unwrap();

    for settings in [json!({"skipBlank": true}), json!({"artboards": "ignore"})] {
        let params = json!({"settings": settings});
        let (_, pdf) = print(&mut s, params.clone());
        let (_, ps) = print(&mut s, json!({"settings": settings, "format": "postscript"}));
        assert_eq!(pdf["pages"], 1);
        assert_eq!(ps["pages"], pdf["pages"]);

        for format in ["pdf", "postscript"] {
            let preview =
                s.execute("print.preview", &json!({"settings": settings, "format": format})).unwrap_or_else(|e| panic!("{format} {settings}: {e}"));
            assert_eq!(preview["pages"], pdf["pages"]);
            assert_eq!(preview["sheets"][0]["area"], json!([0.0, 0.0, 300.0, 200.0]));
        }
    }

    s.execute("print.setup", &json!({"settings": {"skipBlank": true}})).unwrap();
    let preflight = s.execute("document.preflight", &json!({"output": "print"})).unwrap();
    assert_eq!(preflight["artboards"], json!([0]));

    for format in ["pdf", "postscript"] {
        let exclude = json!({"settings": {"skipBlank": true}, "includeArtboardFill": false, "format": format});
        let blank = s.execute("print.preview", &exclude).expect_err("a preview excluding the only background fill is blank");
        assert!(blank.to_string().contains("every artboard picked is blank"), "{blank}");
        assert!(s.execute("file.print", &exclude).is_err(), "the blank job is also rejected by file.print");
    }

    s.execute("artboard.setProps", &json!({"index": 0, "color": null})).unwrap();
    let blank = s.execute("print.preview", &json!({"settings": {"skipBlank": true}})).unwrap_err();
    assert!(blank.to_string().contains("every artboard picked is blank"));
}

#[test]
fn canceled_print_page_limit_does_not_return_or_record_a_count() {
    for format in ["pdf", "postscript"] {
        let (mut s, _) = session();
        let params = json!({"format": format, "maxPages": 1, "settings": {"copies": 2}});
        let count = s.execute("file.print", &params).unwrap();
        assert_eq!(count, json!({"format": format, "pages": 2}));
        let journal = s.journal.clone();
        let token = vectorcraft_doc::cancel::CancelToken::new();
        token.cancel();
        let result = vectorcraft_doc::cancel::scope(&token, None, || s.execute("file.print", &params));
        assert!(matches!(result, Err(EngineError::Cancelled)), "{result:?}");
        assert_eq!(s.journal, journal);
    }
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn canceled_native_print_keeps_output_and_journal_and_allows_replay() {
    for (format, with_path, stage) in [
        ("pdf", true, "Reading image plates"),
        ("pdf", false, "Reading image plates"),
        ("postscript", true, "Reading image plates"),
        ("postscript", false, "Reading image plates"),
        ("postscript", true, "Drawing PostScript sheets"),
        ("postscript", false, "Drawing PostScript sheets"),
    ] {
        std::thread::spawn(move || {
            let (mut s, _) = session();
            let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            doc.color_mode = vectorcraft_doc::ColorMode::Cmyk;
            let planes = vectorcraft_doc::separated::Separated::new(
                2,
                1,
                vec![
                    vectorcraft_doc::separated::InkPlate { name: "Cyan".into(), cmyk: [0.0; 4], data: vec![255, 0] },
                    vectorcraft_doc::separated::InkPlate { name: "Black".into(), cmyk: [0.0; 4], data: vec![0, 255] },
                ],
            )
            .unwrap();
            doc.images.insert("cancel-plates".into(), vectorcraft_doc::ImageBlob::separated_tiff(&planes, None, &[]).unwrap());
            let image = vectorcraft_doc::ImageObject {
                key: "cancel-plates".into(),
                width: 2,
                height: 1,
                xf: craft_geom::Affine::scale(50.0),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let node = vectorcraft_doc::Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)));
            doc.insert(doc.default_layer(), 0, node).unwrap();
            let before_doc = s.doc().unwrap().doc.clone();
            let before_journal = s.journal.clone();
            let before_undo = s.doc().unwrap().history.undo.len();
            let path = std::env::temp_dir().join(format!("vc-canceled-native-print-{}-{with_path}.{format}", std::process::id()));
            let sentinel = b"keep original print";
            std::fs::write(&path, sentinel).unwrap();
            let mut params = json!({"format": format, "settings": {"output": {"mode": "separations"}}});
            if with_path {
                params["path"] = json!(path.to_string_lossy());
            }
            let token = vectorcraft_doc::cancel::CancelToken::new();
            let cancel = token.clone();
            let sink: vectorcraft_doc::cancel::ProgressSink = std::rc::Rc::new(move |_, _, what| {
                if what == stage {
                    cancel.cancel();
                }
            });
            let result = vectorcraft_doc::cancel::scope(&token, Some(sink), || s.execute("file.print", &params));
            assert!(token.is_cancelled());
            assert!(matches!(result, Err(EngineError::Cancelled)), "canceled {format} print returned {result:?} with path={with_path}");
            assert_eq!(std::fs::read(&path).unwrap().as_slice(), sentinel);
            assert_eq!(s.journal, before_journal);
            assert_eq!(s.doc().unwrap().doc, before_doc);
            assert_eq!(s.doc().unwrap().history.undo.len(), before_undo);
            params.as_object_mut().unwrap().remove("path");
            let (bytes, report) = print(&mut s, params);
            assert_eq!(report["format"], format);
            let recorded = s.journal.last().unwrap().clone();
            assert_eq!(recorded.0, "file.print");
            let replayed = s.replay(&recorded.0, &recorded.1).unwrap();
            let replayed_bytes = vectorcraft_format::base64_decode(replayed["dataBase64"].as_str().unwrap()).unwrap();
            if format == "pdf" {
                let artboards = vectorcraft_pdf::import(&bytes).unwrap().artboards;
                assert_eq!(report["pages"].as_u64(), Some(artboards.len() as u64));
                assert_eq!(vectorcraft_pdf::import(&replayed_bytes).unwrap().artboards, artboards);
            } else {
                let text = std::str::from_utf8(&bytes).unwrap();
                let replayed_text = std::str::from_utf8(&replayed_bytes).unwrap();
                assert!(text.starts_with("%!PS-Adobe-3.0\n"));
                assert_eq!(report["pages"], 4);
                assert!(text.lines().any(|line| line == "%%Pages: 4"));
                assert_eq!(text.lines().filter(|line| line.starts_with("%%Page: ")).count(), 4);
                let stable = |text: &str| text.lines().filter(|line| !line.starts_with("%%CreationDate:")).map(str::to_owned).collect::<Vec<_>>();
                assert_eq!(stable(replayed_text), stable(text));
            }
            std::fs::remove_file(&path).unwrap();
        })
        .join()
        .unwrap();
    }
}

#[test]
fn setup_is_saved_with_the_document_as_one_undo_step() {
    let (mut s, _) = session();
    assert_eq!(s.execute("print.setup", &json!({})).unwrap()["settings"]["copies"], 1, "defaults before any setup");
    assert!(s.doc().unwrap().doc.print_setup.is_none(), "reading the settings changes nothing");
    let v = s.execute("print.setup", &json!({"settings": {"copies": 3, "media": "a4", "marks": {"trim": true}}})).unwrap();
    assert_eq!((v["settings"]["copies"].clone(), v["settings"]["media"].clone()), (json!(3), json!("a4")));
    let undo = s.doc().unwrap().history.undo.len();
    // Further options go over the saved ones; the same settings again are no new step.
    let v = s.execute("print.setup", &json!({"settings": {"collate": false}})).unwrap();
    let got = (v["settings"]["copies"].clone(), v["settings"]["collate"].clone(), v["settings"]["marks"]["trim"].clone());
    assert_eq!(got, (json!(3), json!(false), json!(true)));
    s.execute("print.setup", &json!({"settings": {"collate": false}})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    // Saved in the native file, and gone again after undoing both steps.
    let doc = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(doc, false)).unwrap();
    assert_eq!(back.print_setup, doc.print_setup);
    assert!(back.print_setup.as_ref().is_some_and(|p| p["copies"] == 3));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.print_setup.is_none());
    // Files from before print settings load without them.
    let mut v: Value = serde_json::from_slice(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    v.as_object_mut().unwrap().remove("print_setup");
    assert!(vectorcraft_format::load(v.to_string().as_bytes()).unwrap().print_setup.is_none());
}

/// The width, in whole points, of the first page `print.preview` lays out for the active document, the paper upright.
fn upright_page_width(s: &mut Session) -> f64 {
    let preview = s.execute("print.preview", &json!({"settings": {"autoRotate": false}})).unwrap();
    preview["sheets"][0]["width"].as_f64().unwrap().round()
}

#[test]
fn a_document_never_set_up_prints_on_the_regions_paper() {
    use crate::cmd::print::Region;

    let (mut s, _) = session();
    assert_eq!(upright_page_width(&mut s), 612.0, "Letter until the host gives a region");
    // Canada, Mexico and an American who measures in centimeters are metric and print on Letter. The last region is on
    // A4, for the Print Tiling check below.
    let regions = [
        ("en-US", "letter", 612.0),
        ("en-US-u-ms-metric", "letter", 612.0),
        ("fr-CA", "letter", 612.0),
        ("es-MX", "letter", 612.0),
        ("en-GB", "a4", 595.0),
        ("de-DE", "a4", 595.0),
    ];
    for (tag, media, width) in regions {
        s.use_print_region(&Region::from_tag(tag));
        assert_eq!(s.execute("print.setup", &json!({})).unwrap()["settings"]["media"], media, "{tag}");
        assert_eq!(upright_page_width(&mut s), width, "{tag}");
        let custom = s.execute("print.preview", &json!({"settings": {"media": "custom", "autoRotate": false}})).unwrap();
        assert_eq!(custom["sheets"][0]["width"].as_f64().unwrap().round(), width, "{tag}: a custom paper given no size");
        let tiling = s.execute("print.tiling", &json!({"settings": {"autoRotate": false}})).unwrap();
        let page = &tiling["pages"][0]["page"];
        assert_eq!((page[2].as_f64().unwrap() - page[0].as_f64().unwrap()).round(), width, "{tag}: {page}");
        let (pdf, _) = print(&mut s, json!({"settings": {"autoRotate": false}}));
        assert_eq!(vectorcraft_pdf::info(&pdf, None).unwrap().pages[0].width.round(), width, "{tag}");
        assert!(s.doc().unwrap().doc.print_setup.is_none(), "{tag}: printing saves no settings");
    }
    // The Print Tiling tool keeps the paper its pages were drawn on.
    s.execute("print.tiling.set", &json!({"origin": [10, 10]})).unwrap();
    assert_eq!(s.doc().unwrap().doc.print_setup.as_ref().unwrap()["media"], "a4");
}

#[test]
fn a_saved_setup_and_the_paper_kept_last_win_over_the_regions() {
    use crate::cmd::print::Region;

    let (mut s, _) = session();
    s.use_print_region(&Region::from_tag("de-DE"));
    s.execute("print.setup", &json!({"settings": {"media": "legal", "copies": 3}})).unwrap();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let v = s.execute("print.setup", &json!({})).unwrap()["settings"].clone();
    assert_eq!((&v["media"], &v["copies"]), (&json!("legal"), &json!(1)), "the paper kept last, and nothing else");
    // A kept paper that no longer reads, or whose size can't print, leaves the region's.
    for kept in [
        json!({"media": "no such paper"}),
        json!({"media": 7}),
        json!({"media": "custom", "width": 2.0, "height": 300.0}),
        json!({"media": "legal", "height": null}),
    ] {
        s.prefs.last_print_paper = kept.as_object().unwrap().clone();
        assert_eq!(s.first_print_settings(), s.default_print_settings(), "{kept}");
        assert_eq!(s.first_print_settings().media, vectorcraft_pdf::Media::A4, "{kept}");
    }
    // The settings saved with a document stay, whatever is kept.
    s.execute("print.setup", &json!({"settings": {"media": "tabloid"}})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    assert_eq!(s.first_print_settings().media, vectorcraft_pdf::Media::Tabloid);
    assert_eq!(s.execute("print.setup", &json!({})).unwrap()["settings"]["media"], "legal");
}

#[test]
fn overprint_black_is_saved_with_the_setup_and_in_presets() {
    let (mut s, _) = session();
    assert_eq!(s.execute("print.setup", &json!({})).unwrap()["settings"]["output"]["overprintBlack"], false, "off by default");
    let v = s.execute("print.setup", &json!({"settings": {"output": {"mode": "separations", "overprintBlack": true}}})).unwrap();
    assert_eq!(v["settings"]["output"]["overprintBlack"], true);
    let doc = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(doc, false)).unwrap();
    assert!(back.print_setup.as_ref().is_some_and(|p| p["output"]["overprintBlack"] == true), "kept in the native file");
    // Settings saved before the option load with it off; a value that is not true or false is refused.
    let old: vectorcraft_pdf::PrintSettings = serde_json::from_value(json!({"output": {"mode": "separations"}})).unwrap();
    assert!(!old.output.overprint_black);
    assert!(matches!(s.execute("print.setup", &json!({"settings": {"output": {"overprintBlack": "yes"}}})), Err(EngineError::BadParams { .. })));
    // Print presets keep it and list it as a change from [Default].
    let mut s = Session::new();
    s.execute("print.presets.save", &json!({"name": "Seps", "settings": {"output": {"overprintBlack": true}}})).unwrap();
    assert!(s.prefs.print_presets[0].settings.output.overprint_black);
    let v = s.execute("print.presets.list", &json!({})).unwrap();
    let changed: Vec<&str> = v["presets"][1]["changed"].as_array().unwrap().iter().map(|c| c["option"].as_str().unwrap()).collect();
    assert_eq!(changed, ["output.overprintBlack"]);
}

#[test]
fn the_scale_link_keeps_width_and_height_equal() {
    let (mut s, _) = session();
    let scale = |s: &mut Session, p: Value| s.execute("print.setup", &json!({ "settings": p })).unwrap()["settings"]["scale"].clone();
    assert_eq!(scale(&mut s, json!({})), json!({"width": 100.0, "height": 100.0, "linked": true}), "on for a new job");
    // Linked, one percentage sets the other, whichever it is.
    assert_eq!(scale(&mut s, json!({"scaling": "custom", "scale": {"width": 40}})), json!({"width": 40.0, "height": 40.0, "linked": true}));
    assert_eq!(scale(&mut s, json!({"scale": {"height": 250}})), json!({"width": 250.0, "height": 250.0, "linked": true}));
    assert_eq!(scale(&mut s, json!({"scale": {"width": 60, "height": 60.0}})), json!({"width": 60.0, "height": 60.0, "linked": true}));
    // Two different percentages with linked: true are refused and keep what was saved.
    let apart = s.execute("print.setup", &json!({"settings": {"scale": {"width": 50, "height": 200, "linked": true}}}));
    assert!(matches!(apart, Err(EngineError::BadParams { .. })), "{apart:?}");
    assert!(s.execute("print.preview", &json!({"settings": {"scale": {"width": 50, "height": 200, "linked": true}}})).is_err());
    // `linked: null` keeps the saved link, as null keeps any saved setting.
    let kept = s.execute("print.setup", &json!({"settings": {"scale": {"width": 50, "height": 200, "linked": null}}}));
    assert!(matches!(kept, Err(EngineError::BadParams { .. })), "{kept:?}");
    assert_eq!(scale(&mut s, json!({}))["width"], 60.0);
    // Without linked, two different percentages turn the link off and print as given.
    assert_eq!(scale(&mut s, json!({"scale": {"width": 50, "height": 200}})), json!({"width": 50.0, "height": 200.0, "linked": false}));
    assert_eq!(s.execute("print.preview", &json!({})).unwrap()["sheets"][0]["scale"], json!([50.0, 200.0]));
    // Unlinked, each changes alone; turning the link on sets the height to the width.
    assert_eq!(scale(&mut s, json!({"scale": {"height": 120}})), json!({"width": 50.0, "height": 120.0, "linked": false}));
    assert_eq!(scale(&mut s, json!({"scale": {"linked": true}})), json!({"width": 50.0, "height": 50.0, "linked": true}));
    assert_eq!(s.execute("print.preview", &json!({})).unwrap()["sheets"][0]["scale"], json!([50.0, 50.0]));
    // Kept in the native file and in print presets.
    let doc = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(doc, false)).unwrap();
    assert_eq!(back.print_setup.as_ref().map(|p| p["scale"].clone()), Some(json!({"width": 50.0, "height": 50.0, "linked": true})));
    s.execute("print.presets.save", &json!({"name": "Apart", "settings": {"scaling": "custom", "scale": {"width": 30, "height": 90}}})).unwrap();
    let preset = s.prefs.print_presets.iter().find(|p| p.name == "Apart").map(|p| p.settings.scale.clone());
    assert_eq!(preset.map(|p| (p.width, p.height, p.linked)), Some((30.0, 90.0, false)));
    assert_eq!(scale(&mut s, json!({}))["linked"], true, "saving a preset leaves the document's settings");
    let v = s.execute("print.setup", &json!({"preset": "Apart"})).unwrap();
    assert_eq!(v["settings"]["scale"], json!({"width": 30.0, "height": 90.0, "linked": false}));
}

#[test]
fn a_scale_saved_without_the_link_keeps_its_width_and_height() {
    let (mut s, _) = session();
    // Settings saved before the link had no `linked`: they print as they did, unlinked.
    let mut old = serde_json::to_value(vectorcraft_pdf::PrintSettings::default()).unwrap();
    old["scaling"] = json!("custom");
    old["scale"] = json!({"width": 50, "height": 200});
    let mut doc = (*s.doc().unwrap().doc).clone();
    doc.print_setup = Some(old);
    s.doc_mut().unwrap().doc = std::sync::Arc::new(doc);
    let pv = s.execute("print.preview", &json!({})).unwrap();
    assert_eq!(pv["sheets"][0]["scale"], json!([50.0, 200.0]));
    assert_eq!(pv["settings"]["scale"]["linked"], false);
    // One percentage changes alone until the link is turned on.
    assert_eq!(s.execute("print.preview", &json!({"settings": {"scale": {"width": 80}}})).unwrap()["sheets"][0]["scale"], json!([80.0, 200.0]));
}

#[test]
fn print_writes_the_saved_setup_with_overrides() {
    let (mut s, _) = session();
    s.execute("print.setup", &json!({"settings": {"media": "a4", "scaling": "fit"}})).unwrap();
    let (bytes, v) = print(&mut s, json!({"settings": {"copies": 2}}));
    assert_eq!(v["pages"], 2);
    let info = vectorcraft_pdf::info(&bytes, None).unwrap();
    assert_eq!(info.pages.len(), 2);
    // A4 turned landscape for the wide artboard.
    assert_eq!((info.pages[0].width.round(), info.pages[0].height.round()), (842.0, 595.0));
    assert_eq!(s.execute("print.setup", &json!({})).unwrap()["settings"]["copies"], 1, "printing doesn't change the saved setup");
    // To a file.
    let path = std::env::temp_dir().join(format!("vc-print-{}.pdf", std::process::id()));
    let v = s.execute("file.print", &json!({"path": path.to_string_lossy()})).unwrap();
    assert_eq!(v["pages"], 1);
    assert_eq!(std::fs::read(&path).unwrap().len() as u64, v["bytes"].as_u64().unwrap());
    let _ = std::fs::remove_file(&path);
}

/// A document with four 300 × 200 artboards, set up to print two copies, and a saved print preset
/// "Sheet" that prints artboard 4 only.
fn four_artboards_and_a_preset() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 4})).unwrap();
    s.execute("print.setup", &json!({"settings": {"copies": 2}})).unwrap();
    s.execute("print.presets.save", &json!({"name": "Sheet", "settings": {"artboards": "range", "range": "4"}})).unwrap();
    s
}

#[test]
fn print_takes_a_print_preset_by_name() {
    let mut s = four_artboards_and_a_preset();
    // The preset's settings stand in for the document's: one copy of artboard 4.
    let (bytes, v) = print(&mut s, json!({"preset": "sheet"}));
    assert_eq!((v["pages"].clone(), vectorcraft_pdf::info(&bytes, None).unwrap().pages.len()), (json!(1), 1));
    let (_, v) = print(&mut s, json!({"preset": "Sheet", "settings": {"copies": 3}}));
    assert_eq!(v["pages"], 3, "settings apply over the preset's");
    let (_, v) = print(&mut s, json!({"preset": "[Default]"}));
    assert_eq!(v["pages"], 4, "[Default]: every artboard, one copy");
    assert_eq!(s.execute("print.setup", &json!({})).unwrap()["settings"]["copies"], 2, "printing doesn't change the saved setup");
    // A PostScript file too.
    let v = s.execute("file.print", &json!({"preset": "Sheet", "format": "postscript"})).unwrap();
    assert_eq!(v["pages"], 1);
}

#[test]
fn an_unknown_print_preset_is_refused_with_the_presets() {
    let mut s = four_artboards_and_a_preset();
    for c in ["file.print", "print.preview", "print.setup"] {
        // Agents (MCP, the control channel) may pass `preset`.
        s.check_params(c, &json!({"preset": "Sheet", "settings": {}})).unwrap();
        let e = s.execute(c, &json!({"preset": "Nope"})).unwrap_err();
        assert!(matches!(e, EngineError::BadParams { .. }), "{c}: {e}");
        assert!(e.to_string().contains("no print preset named `Nope` (presets: [Default], Sheet)"), "{c}: {e}");
        assert!(matches!(s.execute(c, &json!({"preset": 4})), Err(EngineError::BadParams { .. })), "{c}");
    }
    assert_eq!(s.doc().unwrap().doc.print_setup.as_ref().unwrap()["copies"], 2);
}

#[test]
fn setup_with_a_preset_stores_its_settings() {
    let mut s = four_artboards_and_a_preset();
    let undo = s.doc().unwrap().history.undo.len();
    let v = s.execute("print.setup", &json!({"preset": "Sheet"})).unwrap();
    let got = (v["settings"]["copies"].clone(), v["settings"]["artboards"].clone(), v["settings"]["range"].clone());
    assert_eq!(got, (json!(1), json!("range"), json!("4")));
    let stored = s.doc().unwrap().doc.print_setup.clone().unwrap();
    assert_eq!(stored, v["settings"]);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    // The same preset again is no new step; settings apply over it.
    s.execute("print.setup", &json!({"preset": "Sheet"})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let v = s.execute("print.setup", &json!({"preset": "Sheet", "settings": {"collate": false}})).unwrap();
    assert_eq!((v["settings"]["range"].clone(), v["settings"]["collate"].clone()), (json!("4"), json!(false)));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.print_setup.as_ref().unwrap()["copies"], 2);
}

#[test]
fn preview_lists_pages_tiles_inks_and_warnings() {
    let (mut s, _) = session();
    let v = s.execute("print.preview", &json!({"settings": {"output": {"mode": "separations"}, "copies": 2}})).unwrap();
    assert_eq!(v["pages"], 8);
    assert_eq!(
        v["sheets"].as_array().unwrap().iter().map(|p| p["ink"].as_str().unwrap()).collect::<Vec<_>>(),
        ["Cyan", "Magenta", "Yellow", "Black"]
    );
    assert!(v["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("RGB")), "{}", v["warnings"]);
    assert_eq!(v["settings"]["copies"], 2);
    // In-RIP Separations: a page a sheet, with the plates the device makes in `inks`.
    let v = s.execute("print.preview", &json!({"settings": {"output": {"mode": "inRipSeparations"}, "copies": 2}, "format": "postscript"})).unwrap();
    assert_eq!((v["pages"].clone(), v["sheets"].as_array().unwrap().len(), v["sheets"][0]["ink"].clone()), (json!(2), 1, Value::Null));
    let names = |list: &Value| list.as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(names(&v["inks"]), ["Cyan", "Magenta", "Yellow", "Black"]);
    assert_eq!(names(&v["documentInks"]), names(&v["inks"]));
    let v = s.execute("print.preview", &json!({"settings": {"scaling": "tileFull", "scale": {"width": 400, "height": 400}}})).unwrap();
    let tiles = &v["tiles"][0];
    assert_eq!((tiles["columns"].clone(), tiles["rows"].clone()), (json!(2), json!(2)), "{v}");
    assert_eq!(v["pages"], 4);
    assert_eq!(v["sheets"][3]["tile"], 4);
}

#[test]
fn copies_per_sheet_print_a_grid_of_the_artboard() {
    // A 2 × 3.5 in card filled by a rectangle.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 144, "height": 252})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 144, "height": 252})).unwrap();
    let v = s.execute("print.setup", &json!({})).unwrap();
    assert_eq!((v["settings"]["copiesPerSheet"].clone(), v["settings"]["gutter"].clone()), (json!(false), json!(0.0)));
    // With an 18 pt gutter, Letter holds 3 × 3 copies; the first, at the top left, spans x 72 to 216.
    let set = json!({"settings": {"copiesPerSheet": true, "gutter": 18}});
    let v = s.execute("print.preview", &set).unwrap();
    let copies = v["sheets"][0]["copies"].as_array().unwrap();
    assert_eq!((v["pages"].clone(), copies.len(), copies[0].clone()), (json!(1), 9, json!([72.0, 0.0, 216.0, 252.0])));
    // The PDF draws the card's paths nine times.
    let cards = |bytes: &[u8]| {
        let mut n = 0;
        vectorcraft_pdf::import(bytes).unwrap().walk(|node| {
            n += usize::from(node.path_data().and_then(|p| p.bounds()).is_some_and(|b| (b.width().round(), b.height().round()) == (144.0, 252.0)))
        });
        n
    };
    let (bytes, v) = print(&mut s, set);
    assert_eq!(v["pages"], 1);
    let one = cards(&print(&mut s, json!({})).0);
    assert!(one > 0 && cards(&bytes) == 9 * one, "{one}");
    // PostScript places the art once per copy.
    let mut ps = |p: Value| {
        let v = s.execute("file.print", &p).unwrap();
        String::from_utf8(vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()).unwrap()
    };
    let one = ps(json!({"format": "postscript"})).matches(" cm\n").count();
    let grid = ps(json!({"format": "postscript", "settings": {"copiesPerSheet": true, "gutter": 18}})).matches(" cm\n").count();
    assert_eq!(grid, one + 8);
}

#[test]
fn print_presets_keep_copies_per_sheet_and_older_presets_leave_it_off() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 144, "height": 252})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 144, "height": 252})).unwrap();
    // [Default] prints one copy per sheet.
    let v = s.execute("print.presets.list", &json!({})).unwrap();
    assert_eq!((v["presets"][0]["settings"]["copiesPerSheet"].clone(), v["presets"][0]["settings"]["gutter"].clone()), (json!(false), json!(0.0)));
    // A saved preset keeps the option and the gutter, lists them as changed, and prints with them.
    s.execute("print.presets.save", &json!({"name": "Cards", "settings": {"copiesPerSheet": true, "gutter": 18}})).unwrap();
    let v = s.execute("print.presets.list", &json!({})).unwrap();
    let changed: Vec<&str> = v["presets"][1]["changed"].as_array().unwrap().iter().filter_map(|c| c["option"].as_str()).collect();
    assert_eq!(changed, ["copiesPerSheet", "gutter"]);
    let v = s.execute("print.preview", &json!({"preset": "Cards"})).unwrap();
    assert_eq!(v["sheets"][0]["copies"].as_array().map(Vec::len), Some(9));
    // The option survives export and import.
    let text = s.execute("print.presets.export", &json!({"names": ["Cards"]})).unwrap()["data"].as_str().unwrap().to_string();
    let mut t = Session::new();
    t.execute("print.presets.import", &json!({"data": text})).unwrap();
    assert_eq!((t.prefs.print_presets[0].settings.copies_per_sheet, t.prefs.print_presets[0].settings.gutter), (true, 18.0));
    // A presets file written without the option imports with it off and no gutter.
    let old = r#"{"format": "vcprintpresets", "presets": [{"name": "Old", "settings": {"copies": 2}}]}"#;
    t.execute("print.presets.import", &json!({"data": old})).unwrap();
    let q = &t.prefs.print_presets[1].settings;
    assert_eq!((q.copies, q.copies_per_sheet, q.gutter), (2, false, 0.0));
}

#[test]
fn bad_settings_are_bad_params() {
    let (mut s, _) = session();
    for p in [
        json!({"settings": "letter"}),
        json!({"settings": {"copies": 0}}),
        json!({"settings": {"copies": -1}}),
        json!({"settings": {"media": "quarto"}}),
        json!({"settings": {"artboards": "range", "range": "2"}}),
        json!({"settings": {"scaling": "tileFull", "overlap": 500}}),
        json!({"settings": {"gutter": 800}}),
    ] {
        for c in ["file.print", "print.preview"] {
            assert!(matches!(s.execute(c, &p), Err(EngineError::BadParams { .. })), "{c} {p}");
        }
    }
    // The setup refuses what it can check without laying the document out.
    assert!(matches!(s.execute("print.setup", &json!({"settings": {"copies": 1000}})), Err(EngineError::BadParams { .. })));
    assert!(s.doc().unwrap().doc.print_setup.is_none());
}

#[test]
fn raster_effects_print_as_images() {
    let (mut s, id) = session();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [id]})).unwrap();
    let (bytes, _) = print(&mut s, json!({}));
    assert!(String::from_utf8_lossy(&bytes).contains("/Image"));
}

#[test]
fn type_in_a_missing_family_warns_as_pdf_export_does() {
    let (mut s, _) = session();
    let id = s.execute("text.create", &json!({"x": 10, "y": 100, "text": "Ab", "font": "Nonexistent Sans Probe"})).unwrap()["id"].clone();
    let fallback = |v: &Value| -> Vec<String> {
        v["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.contains("fallback font")).map(str::to_string).collect()
    };
    let export = fallback(&s.execute("document.exportPdf", &json!({})).unwrap());
    assert!(export.first().is_some_and(|w| w.contains("Nonexistent Sans Probe")), "{export:?}");
    let (_, v) = print(&mut s, json!({}));
    assert_eq!(fallback(&v), export);
    // Type printed as an image (a raster effect, Print as Bitmap) is drawn in the fallback font too.
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [id]})).unwrap();
    for settings in [json!({}), json!({"advanced": {"printAsBitmap": true}})] {
        let (_, v) = print(&mut s, json!({ "settings": settings }));
        assert_eq!(fallback(&v), export, "{settings}");
    }
}

#[test]
fn print_warnings_include_art_visible_in_a_later_copy_on_the_sheet() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let font = "Nonexistent Copy Sheet Probe";
    s.execute("text.create", &json!({"x": 30, "y": 55, "text": "Ab", "font": font})).unwrap();
    for (case, repeated, x, warns) in [
        ("only a clipped repeat is visible", true, -105, true),
        ("a clipped first copy precedes a complete repeat", true, -65, true),
        ("a clipped repeat leaves the text off the sheet", true, -185, false),
        ("all copies are off the sheet", true, -205, false),
        ("a single copy is visible", false, 0, true),
    ] {
        let settings = json!({
            "media": "custom", "width": 220, "height": 120, "autoRotate": false,
            "copiesPerSheet": repeated, "placement": {"origin": "topLeft", "x": x}
        });
        let preview = s.execute("print.preview", &json!({"settings": settings})).unwrap();
        if x == -105 {
            let copies = preview["sheets"][0]["copies"].as_array().unwrap();
            assert_eq!(copies.len(), 2);
            assert!(copies[0][2].as_f64().unwrap() < 0.0);
            assert!(copies[1][2].as_f64().unwrap() > 30.0);
        }
        for (path, reply) in [
            ("preview", preview),
            ("PDF", print(&mut s, json!({"settings": settings})).1),
            ("PostScript", print(&mut s, json!({"settings": settings, "format": "postscript"})).1),
        ] {
            assert_eq!(reply["warnings"].to_string().contains(font), warns, "{case}, {path}: {}", reply["warnings"]);
        }

        s.execute("print.setup", &json!({"settings": settings})).unwrap();
        let preflight = s.execute("document.preflight", &json!({"output": "print"})).unwrap();
        let missing = preflight["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["code"] == "missingFont" && item["name"].as_str().is_some_and(|name| name.contains(font)));
        assert_eq!(missing, warns, "{case}, preflight: {}", preflight["findings"]);
    }
}

#[test]
fn zero_opacity_group_skips_preview_warnings_but_preflight_still_reports_its_missing_link() {
    use crate::tests_links::{Folder, RED, open, place, png, save, session, write};

    let dir = Folder::new("print-zero-opacity-link");
    let photo = dir.file("photo.png");
    let saved = dir.file("job.vectorcraft");
    write(&photo, &png(600, 300, RED));
    let mut s = session();
    let image = place(&mut s, &photo);
    save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &saved);
    let warning = "linked image output as its preview";
    let initial = s.execute("print.preview", &json!({})).unwrap();
    assert!(initial["warnings"].to_string().contains(warning));

    s.edit("Hide linked artwork under a zero-opacity group", |d, _| {
        let art = d.remove(image)?;
        let mut group = vectorcraft_doc::Node::group(d.alloc_id(), vec![art]);
        group.opacity = 0.0;
        d.insert(d.default_layer(), usize::MAX, group)?;
        Ok(())
    })
    .unwrap();
    let preview = s.execute("print.preview", &json!({})).unwrap();
    assert!(!preview["warnings"].to_string().contains(warning));
    let preflight = s.execute("document.preflight", &json!({"output":"print"})).unwrap();
    assert!(!preflight["outputWarnings"].to_string().contains(warning));
    assert!(preflight["findings"].to_string().contains("missingLink"));
}

#[test]
fn zero_opacity_image_that_shapes_a_knockout_still_warns_about_its_preview() {
    use crate::tests_links::{Folder, RED, open, place, png, save, session, write};
    use vectorcraft_doc::{Knockout, Node, NodeId};

    let dir = Folder::new("print-knockout-preview-link");
    let photo = dir.file("photo.png");
    let saved = dir.file("job.vectorcraft");
    write(&photo, &png(600, 300, RED));
    let mut s = session();
    let below = s.execute("shape.rectangle", &json!({"x": 190, "y": 140, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    let image = place(&mut s, &photo);
    save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &saved);
    let group = s
        .edit("Use the linked image as a knockout shape", |d, _| {
            let below = d.remove(NodeId(below))?;
            let mut upper = d.remove(image)?;
            std::sync::Arc::make_mut(&mut upper).opacity = 0.0;
            let id = d.alloc_id();
            let mut group = Node::group(id, vec![below, upper]);
            group.knockout = Knockout::On;
            d.insert(d.default_layer(), usize::MAX, group)?;
            Ok(id)
        })
        .unwrap();
    let warning = "linked image output as its preview";
    let preview = s.execute("print.preview", &json!({})).unwrap();
    let preflight = s.execute("document.preflight", &json!({"output": "print"})).unwrap();
    assert!(preview["warnings"].to_string().contains(warning) && preflight["outputWarnings"].to_string().contains(warning), "{preview} {preflight}");
    s.execute("transparency.set", &json!({"ids": [group.0], "knockout": "off"})).unwrap();
    let plain = s.execute("print.preview", &json!({})).unwrap();
    assert!(!plain["warnings"].to_string().contains(warning), "{plain}");
}

/// The warnings of `file.print` (PDF and PostScript) and `print.preview` list what the job
/// leaves out of the document or prints differently first, then the notes on the options.
#[test]
fn what_a_print_loses_comes_before_the_notes_on_the_options() {
    let (mut s, _) = session();
    s.execute("text.create", &json!({"x": 10, "y": 100, "text": "Ab", "font": "Nonexistent Sans Probe"})).unwrap();
    let notes = |v: &Value| -> Vec<String> { v["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).map(str::to_string).collect() };
    // A fixed flatness isn't written to a PDF: a note on the options, made before the type's.
    let fixed = json!({"settings": {"graphics": {"autoFlatness": false}}});
    for v in [print(&mut s, fixed.clone()).1, s.execute("print.preview", &fixed).unwrap()] {
        let n = notes(&v);
        assert!(n.iter().any(|w| w.contains("Nonexistent Sans Probe")), "{n:?}");
        assert!(n.last().is_some_and(|w| w.starts_with("a fixed flatness")), "{n:?}");
    }
    // PostScript doesn't apply the printer profile.
    let profile = json!({"format": "postscript", "settings": {"color": {"profile": vectorcraft_color::cms::SRGB}}});
    let n = notes(&s.execute("file.print", &profile).unwrap());
    assert!(n.iter().any(|w| w.contains("Nonexistent Sans Probe")), "{n:?}");
    assert!(n.last().is_some_and(|w| w.starts_with("the printer profile")), "{n:?}");
    // An artboard larger than Letter: copies per sheet that don't fit come after the art that
    // doesn't print.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 700, "height": 900})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 700, "height": 900})).unwrap();
    let n = notes(&print(&mut s, json!({"settings": {"copiesPerSheet": true}})).1);
    assert!(n.iter().any(|w| w.contains("part of it doesn't print")), "{n:?}");
    assert!(n.last().is_some_and(|w| w.ends_with("it prints one copy per sheet")), "{n:?}");
}

#[test]
fn type_that_does_not_fit_its_frame_is_named() {
    let (mut s, _) = session();
    let p = json!({"x": 10, "y": 100, "text": "Ab\nCd\nEf\nGh", "size": 12, "area": {"width": 100, "height": 20}});
    let id = s.execute("text.create", &p).unwrap()["id"].clone();
    let over = |v: &Value| -> Vec<String> {
        v["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.contains("fit its frame")).map(str::to_string).collect()
    };
    let (_, v) = print(&mut s, json!({}));
    assert_eq!(over(&v), [format!("1 text object doesn't fit its frame: the text past the end of the frame doesn't print (id {id})")]);
    assert_eq!(over(&v), over(&s.execute("print.preview", &json!({})).unwrap()));
    // Type printed as an image is named too.
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [id]})).unwrap();
    for settings in [json!({}), json!({"advanced": {"printAsBitmap": true}})] {
        let (_, v) = print(&mut s, json!({ "settings": settings }));
        assert_eq!(over(&v).len(), 1, "{settings}");
    }
    s.execute("text.areaOptions", &json!({"ids": [id], "height": 150})).unwrap();
    let (_, v) = print(&mut s, json!({}));
    assert_eq!(over(&v), Vec::<String>::new());
}

#[test]
fn for_a_printer_a_landscape_page_is_written_upright() {
    let (mut s, _) = session();
    let size = |pdf: &[u8]| vectorcraft_pdf::info(pdf, None).unwrap().pages.iter().map(|p| (p.width, p.height)).collect::<Vec<_>>();
    let settings = json!({"autoRotate": false, "orientation": "landscape"});
    let (saved, _) = print(&mut s, json!({"settings": settings}));
    assert_eq!(size(&saved), [(792.0, 612.0)]);
    let (spooled, v) = print(&mut s, json!({"settings": settings, "forPrinter": true}));
    assert_eq!(size(&spooled), [(612.0, 792.0)]);
    assert_eq!(v["pages"], 1);
}

#[test]
fn for_a_queue_that_makes_the_copies_the_pdf_holds_one() {
    let (mut s, _) = session();
    s.execute("artboard.new", &json!({"x": 400, "y": 0, "width": 200, "height": 100})).unwrap();
    let pages = |pdf: &[u8]| vectorcraft_pdf::info(pdf, None).unwrap().pages.len();
    for (collate, reverse) in [(true, false), (true, true), (false, false), (false, true)] {
        let settings = json!({"copies": 5, "collate": collate, "reverse": reverse});
        let (one, v) = print(&mut s, json!({"settings": settings, "spoolerCopies": true}));
        assert_eq!((v["pages"].clone(), v["copies"].clone(), v["collate"].clone()), (json!(10), json!(5), json!(collate)));
        assert_eq!(pages(&one), 2, "one copy of the two artboards");
        // A file holds every copy, and its reply names none for a queue.
        let (all, v) = print(&mut s, json!({"settings": settings}));
        assert_eq!((pages(&all), v["pages"].clone(), v.get("copies")), (10, json!(10), None));
    }
    // One copy of a separated job is every plate of it, and copies per sheet stay on their sheet.
    let separations = json!({"copies": 3, "output": {"mode": "separations"}});
    let (plates, v) = print(&mut s, json!({"settings": separations, "spoolerCopies": true}));
    assert_eq!(v["pages"], 3 * pages(&plates));
    let grid = json!({"copies": 3, "copiesPerSheet": true});
    let (sheets, v) = print(&mut s, json!({"settings": grid, "spoolerCopies": true}));
    assert_eq!((pages(&sheets), v["pages"].clone()), (2, json!(6)));
    // The page limit still counts every copy.
    let v = s.execute("file.print", &json!({"settings": {"copies": 5}, "spoolerCopies": true, "maxPages": 9})).unwrap();
    assert_eq!(v, json!({"pages": 10, "format": "pdf"}));
    // Only a PDF for a queue leaves the copies out.
    for p in
        [json!({"spoolerCopies": true, "path": "job.pdf"}), json!({"spoolerCopies": true, "format": "postscript"}), json!({"spoolerCopies": "yes"})]
    {
        assert!(matches!(s.execute("file.print", &p), Err(EngineError::BadParams { .. })), "{p}");
    }
}

#[test]
fn a_cmyk_document_prints_its_colors_as_document_colors_says() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "colorMode": "cmyk"})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [id], "color": {"c": 0, "m": 0, "y": 0, "k": 100}})).unwrap();
    // The fill as the PDF reads back, and whether the file holds an ICC profile.
    let fill = |s: &mut Session, p: Value| {
        let (pdf, _) = print(s, p);
        let doc = vectorcraft_pdf::import(&pdf).unwrap();
        let mut found = None;
        doc.walk(|n| {
            if let Some(Paint::Solid { color, .. }) = n.appearance.fill().map(|f| &f.paint) {
                found = Some(*color);
            }
        });
        (found.unwrap(), String::from_utf8_lossy(&pdf).contains("/ICCBased"))
    };
    let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
    let tagged = fill(&mut s, json!({}));
    assert_eq!(tagged, (black, true), "tagged by default");
    assert_eq!(fill(&mut s, json!({"documentColors": "profile"})), tagged);
    assert_eq!(fill(&mut s, json!({"documentColors": "device"})), (black, false));
    // Appearance of Black › Printing / Exporting applies where the colors are converted.
    let rgb = |s: &mut Session| match fill(s, json!({"documentColors": "srgb"})) {
        (Color::Rgb { r, g, b }, false) => [r, g, b],
        other => panic!("{other:?}"),
    };
    s.execute("prefs.set", &json!({"key": "blackOutput", "value": "accurate"})).unwrap();
    let [r, g, b] = rgb(&mut s);
    assert!(r > 0.05 && g > 0.05 && b > 0.05, "black ink as its profile shows it: {r} {g} {b}");
    s.execute("prefs.set", &json!({"key": "blackOutput", "value": "rich"})).unwrap();
    assert_eq!(rgb(&mut s), [0.0; 3]);
    for (p, says) in [
        (json!({"documentColors": "cmyk"}), "profile, device or srgb"),
        (json!({"documentColors": true}), "profile, device or srgb"),
        (json!({"documentColors": "srgb", "format": "postscript"}), "documentColors is for a PDF"),
    ] {
        let e = s.execute("file.print", &p).unwrap_err();
        assert!(matches!(e, EngineError::BadParams { .. }) && e.to_string().contains(says), "{p}: {e}");
    }
}

#[test]
fn print_preview_shows_reversed_sheets_in_actual_print_order() {
    let (mut s, _) = session();
    s.execute("artboard.new", &json!({"x": 400, "y": 0, "width": 100, "height": 200})).unwrap();
    for reverse in [false, true] {
        let settings = json!({"reverse": reverse, "copies": 3, "collate": false, "media": "letter"});
        let (ps, printed) = print(&mut s, json!({"settings": settings, "format": "postscript"}));
        let pages: Vec<_> = std::str::from_utf8(&ps).unwrap().lines().filter_map(|line| line.strip_prefix("%%PageBoundingBox: 0 0 ")).collect();
        let expected = if reverse { ["612 792", "792 612"] } else { ["792 612", "612 792"] };
        assert_eq!(pages, [expected[0]; 3].into_iter().chain([expected[1]; 3]).collect::<Vec<_>>());

        for format in ["pdf", "postscript"] {
            let preview = s.execute("print.preview", &json!({"settings": settings, "format": format})).unwrap();
            assert_eq!(preview["pages"], printed["pages"]);
            let sheets = preview["sheets"].as_array().unwrap();
            assert_eq!(sheets.len(), 2, "preview lists each sheet only once");
            let sizes: Vec<_> =
                sheets.iter().map(|sheet| format!("{} {}", sheet["width"].as_f64().unwrap(), sheet["height"].as_f64().unwrap())).collect();
            assert_eq!(sizes, expected, "{format}: preview should start with the first printed sheet (reverse={reverse})");
        }
    }
}

#[test]
fn a_spot_ink_converted_to_process_is_saved_and_listed_without_a_plate() {
    let (mut s, _) = session();
    s.execute("swatch.new", &json!({"name": "Gold", "color": {"model": "cmyk", "c": 0, "m": 0.2, "y": 0.8, "k": 0.1}, "spot": true})).unwrap();
    let ink = json!({"name": "Gold", "convertToProcess": true});
    let v = s.execute("print.setup", &json!({"settings": {"output": {"mode": "separations", "inks": [ink]}}})).unwrap();
    assert_eq!(v["settings"]["output"]["inks"], json!([{"name": "Gold", "print": true, "convertToProcess": true}]));
    let doc = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(doc, false)).unwrap();
    assert_eq!(back.print_setup.as_ref().map(|p| p["output"]["inks"][0]["convertToProcess"].clone()), Some(json!(true)), "kept in the file");
    let pv = s.execute("print.preview", &json!({})).unwrap();
    let names = |list: &Value| list.as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(names(&pv["inks"]), ["Cyan", "Magenta", "Yellow", "Black"], "no Gold plate");
    assert_eq!(names(&pv["documentInks"]), ["Cyan", "Magenta", "Yellow", "Black", "Gold"]);
    assert_eq!(pv["documentInks"][4]["convertToProcess"], json!(true));
    assert_eq!(pv["documentInks"][0].get("convertToProcess"), None, "written only when on");
}

#[test]
fn print_warnings_follow_a_translated_clipping_group() {
    use std::sync::Arc;

    use craft_geom::{Affine, Rect};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, Node, NodeKind};

    use crate::tests_links::{Folder, RED, open, place, png, save, session, write};

    let dir = Folder::new("print-translated-clip");
    let photo = dir.file("photo.png");
    let saved = dir.file("job.vectorcraft");
    write(&photo, &png(600, 300, RED));
    let mut s = session();
    let image = place(&mut s, &photo);
    save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &saved);
    let group = s
        .edit("Clip the image", |doc, _| {
            let mut image = doc.remove(image)?;
            let NodeKind::Image(im) = &mut Arc::make_mut(&mut image).kind else { panic!("expected a linked image") };
            im.xf = Affine::translate((-195.0, 40.0)) * Affine::scale_non_uniform(20.0 / f64::from(im.width), 20.0 / f64::from(im.height));
            let path = craft_geom::shapes::rectangle(Rect::new(-200.0, 35.0, -170.0, 65.0));
            let clip = Arc::new(Node::path(doc.alloc_id(), path, Appearance::basic(Paint::None, Paint::None, 0.0)));
            let id = doc.alloc_id();
            doc.insert(doc.default_layer(), usize::MAX, Node::new(id, NodeKind::Group { children: vec![clip, image], clip: true }))?;
            Ok(id)
        })
        .unwrap();
    let check = |s: &mut Session, visible| {
        for (command, params, field) in [
            ("print.preview", json!({}), "warnings"),
            ("file.print", json!({"format": "pdf"}), "warnings"),
            ("file.print", json!({"format": "postscript"}), "warnings"),
            ("document.preflight", json!({"output": "print"}), "outputWarnings"),
        ] {
            let warnings = s.execute(command, &params).unwrap()[field].to_string();
            assert_eq!(warnings.contains("linked image output as its preview"), visible, "{command}: {warnings}");
        }
    };
    check(&mut s, false);
    s.execute("effect.apply", &json!({"effect": "distort.transform", "ids": [group.0], "params": {"moveH": 250}})).unwrap();
    check(&mut s, true);
    s.execute("object.move", &json!({"ids": [image.0], "dx": 45, "dy": 0})).unwrap();
    check(&mut s, false);
}

#[test]
fn print_knockout_warning_excludes_the_gap_between_lower_objects() {
    use crate::tests_links::{Folder, RED, open, place, png, save, session, write};
    use vectorcraft_doc::{Knockout, Node, NodeId, NodeKind};

    let dir = Folder::new("print-disjoint-knockout");
    let photo = dir.file("photo.png");
    let saved = dir.file("job.vectorcraft");
    write(&photo, &png(600, 300, RED));
    let mut s = session();
    let mut rectangle =
        |x, width| NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 140, "width": width, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let left = rectangle(100, 30);
    let right = rectangle(270, 30);
    let silhouette = rectangle(100, 200);
    let image = place(&mut s, &photo);
    save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &saved);
    let shape = s
        .edit("Make a knockout with disjoint lower objects", |d, _| {
            let (left, right, silhouette, mut image) = (d.remove(left)?, d.remove(right)?, d.remove(silhouette)?, d.remove(image)?);
            let NodeKind::Image(im) = &mut std::sync::Arc::make_mut(&mut image).kind else { panic!("expected a linked image") };
            im.xf = craft_geom::Affine::translate((180.0, 140.0))
                * craft_geom::Affine::scale_non_uniform(40.0 / f64::from(im.width), 20.0 / f64::from(im.height));
            let shape_id = d.alloc_id();
            let mut shape = Node::group(shape_id, vec![silhouette, image]);
            shape.opacity = 0.0;
            let mut group = Node::group(d.alloc_id(), vec![left, right, std::sync::Arc::new(shape)]);
            group.knockout = Knockout::On;
            d.insert(d.default_layer(), usize::MAX, group)?;
            Ok(shape_id)
        })
        .unwrap();

    let warns =
        |s: &mut Session| s.execute("print.preview", &json!({})).unwrap()["warnings"].to_string().contains("linked image output as its preview");
    let in_gap = warns(&mut s);
    let move_right = |s: &mut Session, dx| {
        s.edit("Move lower art", |d, _| {
            d.node_mut(right).unwrap().transform(craft_geom::Affine::translate((dx, 0.0)), vectorcraft_doc::Scaling::default());
            Ok(())
        })
        .unwrap();
    };
    move_right(&mut s, -80.0);
    assert!(!in_gap && warns(&mut s), "only the overlap with lower artwork should warn (gap warned: {in_gap})");
    move_right(&mut s, 80.0);
    s.execute("effect.apply", &json!({"effect": "distort.transform", "ids": [shape.0], "params": {"moveH": 15}})).unwrap();
    assert!(!warns(&mut s), "moving within the gap still leaves the image clear of lower art");
    s.execute("effect.apply", &json!({"effect": "distort.transform", "ids": [shape.0], "params": {"moveH": 70}})).unwrap();
    assert!(warns(&mut s), "moving the image over the right object makes its preview matter");
}

#[test]
fn print_knockout_warning_includes_the_artboard_fill() {
    use crate::tests_links::{Folder, RED, open, place, png, save, session, write};

    let dir = Folder::new("print-artboard-fill-knockout");
    let photo = dir.file("photo.png");
    let saved = dir.file("job.vectorcraft");
    write(&photo, &png(600, 300, RED));
    let mut s = session();
    let image = place(&mut s, &photo);
    save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &saved);
    s.execute("artboard.setProps", &json!({"index": 0, "color": "#336699"})).unwrap();
    s.edit("Knock out the artboard fill", |d, _| {
        d.page_knockout = true;
        d.node_mut(image).unwrap().opacity = 0.0;
        Ok(())
    })
    .unwrap();

    let warning = "linked image output as its preview";
    let mut wrong = Vec::new();
    for format in ["pdf", "postscript"] {
        for command in ["print.preview", "file.print"] {
            for include in [true, false] {
                let reply = s.execute(command, &json!({"format": format, "includeArtboardFill": include})).unwrap();
                if reply["warnings"].to_string().contains(warning) != include {
                    wrong.push(format!("{command}/{format}/includeArtboardFill={include}: {}", reply["warnings"]));
                }
            }
        }
    }
    let preflight = s.execute("document.preflight", &json!({"output": "print"})).unwrap();
    if !preflight["outputWarnings"].to_string().contains(warning) {
        wrong.push(format!("document.preflight: {}", preflight["outputWarnings"]));
    }
    write(&photo, &png(600, 300, RED));
    let restored = s.execute("print.preview", &json!({})).unwrap();
    assert!(!restored["warnings"].to_string().contains(warning));
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn print_keeps_a_hidden_symbol_root_visible_inside_its_recovered_file_clip() {
    use crate::tests_links::{Folder, open, write};
    use std::sync::Arc;
    use vectorcraft_render::Renderer;

    let dir = Folder::new("print-hidden-root-file-clip");
    let source = dir.file("photo.eps");
    let svg = dir.file("art.svg");
    write(
        &svg,
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><image id="photo" href="photo.eps" width="200" height="100"/></svg>"#,
    );
    let mut s = Session::new();
    open(&mut s, &svg);
    let mut image = None;
    s.doc().unwrap().doc.visit_images(|n, _| image = Some(n.id));
    let id = image.expect("the missing EPS has an SVG placeholder");
    s.execute("symbol.new", &json!({"name": "Photo", "ids": [id.0]})).unwrap();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let symbol = Arc::make_mut(&mut doc.symbols[0].art);
    assert!(matches!(symbol.kind, vectorcraft_doc::NodeKind::Image(_)));
    symbol.visible = false;

    let render = || {
        let (reply, art) = cmd::print::preview_with_art(&s, &json!({}), &mut cmd::print::PreviewArtCache::default()).unwrap();
        let img = Renderer::new().render_region(&art.doc, craft_geom::Rect::new(0.0, 0.0, 200.0, 100.0), 1.0, false);
        (reply["warnings"].to_string().contains("linked image output as its preview"), img)
    };
    assert!(render().0, "the missing EPS uses its placeholder");
    let clipped = crate::tests::dcs::two_plates();
    let unclipped = String::from_utf8(clipped.clone()).unwrap().replacen("closepath clip newpath", "closepath newpath     ", 1);
    write(&source, unclipped.as_bytes());
    let (warns, img) = render();
    assert!(!warns && img.pixel(25, 25)[3] > 0 && img.pixel(175, 25)[3] > 0, "the unclipped source paints both halves");

    write(&source, &clipped);
    let (warns, img) = render();
    assert!(!warns && img.pixel(25, 25)[3] > 0 && img.pixel(175, 25)[3] == 0, "the restored file clip keeps the left half of the hidden symbol root");
}
