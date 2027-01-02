//! File → Package (`file.package`): the document with its linked files and fonts in a folder or a
//! zip, and the Document Info report it shares with Document Info › Save….

use serde_json::{Value, json};

#[cfg(not(target_arch = "wasm32"))]
use super::link_paths::reads_of;
use crate::tests_links::{BLUE, Folder, RED, open, place, png, save, session, write};
use crate::*;

include!("support/package.rs");

/// Package writes nothing when the native document cannot be saved.
#[test]
fn package_refuses_to_write_an_oversized_document() {
    let dir = Folder::new("package-too-much-art");
    let mut s = session();
    save(&mut s, &dir.file("drawing.vectorcraft"));
    let err = vectorcraft_format::with_save_node_budget(0, || s.execute("file.package", &json!({"folder": dir.file("out")}))).unwrap_err();
    assert!(err.to_string().contains(&vectorcraft_format::FormatError::TooMuchArt.to_string()), "{err}");
    assert!(!dir.0.join("out").exists());
}

#[test]
fn package_copies_the_files_a_linked_eps_files_native_document_places_beside_it() {
    let dir = Folder::new("package-placed-eps-links");
    let pic = dir.file("pics/photo.png");
    write(&pic, &png(600, 300, RED));
    let mut art = session();
    place(&mut art, &pic);
    std::fs::create_dir_all(dir.0.join("art")).unwrap();
    let src = dir.file("art/seal.eps");
    run(&mut art, "document.export", json!({"path": src, "format": "eps"}));
    let mut s = session();
    let placed = run(&mut s, "file.place", json!({"path": src}));
    assert_eq!(placed["linked"], true, "{placed}");
    save(&mut s, &dir.file("poster.vectorcraft"));
    // The EPS file takes a copy of the limit while its links are collected.
    let limited = |s: &mut Session, max| {
        cmd::package::COPIES_ALLOWED.set(Some(max));
        let r = s.execute("file.package", &json!({"folder": dir.file("out")}));
        cmd::package::COPIES_ALLOWED.set(None);
        r
    };
    assert!(limited(&mut s, 1).unwrap_err().to_string().contains("package dependencies in smaller parts"));
    assert!(!dir.0.join("out").exists());
    let r = limited(&mut s, 2).unwrap();
    assert_eq!((r["links"].as_u64(), r["missingLinks"].clone(), r["warnings"].clone()), (Some(2), json!([]), json!([])), "{r}");
    let root = dir.0.join("out/poster Folder");
    assert_eq!(std::fs::read(root.join("Links/photo.png")).unwrap(), png(600, 300, RED));
    // The copy of the EPS file finds the picture beside it, not its preview.
    std::fs::remove_dir_all(dir.0.join("art")).unwrap();
    std::fs::remove_dir_all(dir.0.join("pics")).unwrap();
    let copy = root.join("Links/seal.eps").to_string_lossy().into_owned();
    let shows_the_file = || {
        let bytes = std::fs::read(&copy).unwrap();
        let a = cmd::place::document::document_art("seal.eps", &bytes, Some(&copy), 1, false, vectorcraft_doc::PageBox::Crop, "t").unwrap();
        a.doc.images.values().any(|b| !b.is_proxy())
    };
    assert!(shows_the_file());
    std::fs::remove_file(root.join("Links/photo.png")).unwrap();
    assert!(!shows_the_file(), "the preview only");
}

/// With Copy Fonts off, Package reads no placed PDF page for its type: neither a page of a PDF it
/// copies nor a page of one another document placed and it copied already.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn package_reads_no_placed_pdf_page_without_copy_fonts() {
    use cmd::package::PAGES_READ;
    let dir = Folder::new("package-placed-pdf-no-fonts");
    let mut src = session();
    run(&mut src, "text.create", json!({"x": 10, "y": 40, "text": "One"}));
    run(&mut src, "artboard.new", json!({"x": 500, "y": 0, "width": 400, "height": 300}));
    run(&mut src, "text.create", json!({"x": 510, "y": 40, "text": "Two"}));
    let pdf = run(&mut src, "document.serialize", json!({"format": "pdf", "preserveEditing": false}));
    let path = dir.file("art/flyer.pdf");
    write(&path, &vectorcraft_format::base64_decode(pdf["dataBase64"].as_str().unwrap()).unwrap());
    let mut part = session();
    run(&mut part, "file.place", json!({"path": path, "page": 2}));
    let part_path = dir.file("art/part.vectorcraft");
    save(&mut part, &part_path);
    let mut s = session();
    run(&mut s, "file.place", json!({"path": path, "page": 1}));
    run(&mut s, "file.place", json!({"path": part_path}));
    save(&mut s, &dir.file("poster.vectorcraft"));
    // The PDF itself is read once, for its copy, though two documents place it.
    let cases = [(true, false, 0, 0, 1, "links"), (false, false, 0, 0, 0, "neither"), (true, true, 1, 2, 1, "both")];
    for (copy_links, copy_fonts, fonts, pages, files, out) in cases {
        let before = PAGES_READ.with(std::cell::Cell::get);
        let params = json!({"folder": dir.file(out), "copyLinks": copy_links, "copyFonts": copy_fonts});
        let (r, files_read) = reads_of("flyer.pdf", || run(&mut s, "file.package", params));
        let read = PAGES_READ.with(std::cell::Cell::get) - before;
        assert_eq!((r["fonts"].as_u64(), read, files_read), (Some(fonts), pages, files), "{out}: {r}");
    }
}

/// With Copy Fonts on, Package reads the type of a placed EPS file whose bytes a `.ai` file's
/// editing data included, as it reads a placed PDF page's.
#[test]
fn package_reads_a_placed_eps_files_type_for_copy_fonts() {
    use cmd::package::PAGES_READ;
    use vectorcraft_testkit::ai;
    let dir = Folder::new("package-placed-eps-fonts");
    let eps =
        "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 60 60\n%%EndComments\n/Helvetica findfont 12 scalefont setfont 10 10 moveto (Hi) show\n%%EOF\n";
    let src = dir.file("art/shape.eps");
    write(&src, eps.as_bytes());
    let src = src.replace('\\', "/");
    let place = format!(
        "%AI5_BeginPlace\n%%FileType: 0\n[1 0 0 1 20 20] 0 0 60 60 4 4 0\n({src})`\n%%BeginDocument: {src}\n{eps}\n%%EndDocument\n~\n%AI5_EndPlace\n"
    );
    let doc_path = dir.file("poster.ai");
    let page = "BT /F1 12 Tf 10 50 Td (Saved without its PDF part) Tj ET";
    write(&doc_path, &ai::ai(ai::editing_data(200.0, 100.0, &ai::layer("Art", &place)).as_bytes(), page));
    let mut s = session();
    open(&mut s, &doc_path);
    let mut placed = 0;
    s.doc().unwrap().doc.visit_placed(|_, _| placed += 1);
    assert_eq!(placed, 1);
    save(&mut s, &dir.file("poster.vectorcraft"));
    let before = PAGES_READ.with(std::cell::Cell::get);
    let r = run(&mut s, "file.package", json!({"folder": dir.file("out"), "copyLinks": false, "copyFonts": true}));
    assert_eq!(PAGES_READ.with(std::cell::Cell::get) - before, 1, "{r}");
    let listed = |r: &Value| r["fonts"].as_u64().unwrap_or(0) + r["skippedFonts"].as_array().map_or(0, |a| a.len() as u64);
    assert_eq!(listed(&r), 1, "the type's font: {r}");

    // Type only in an EPS file that the placed one, a legacy-format file, includes in turn.
    let prolog = "/Lb {10 {pop} repeat} def /Ln {pop} def /LB {} def /A {pop} def /` {gsave 5 {pop} repeat concat} def /~ {grestore} def";
    let typed =
        "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 60 60\n%%EndComments\n/Courier findfont 12 scalefont setfont 10 10 moveto (Hi) show\n%%EOF\n";
    let inner = format!("[1 0 0 1 0 0] 0 0 60 60 (inner.eps) `\n%%BeginDocument: inner.eps\n{typed}%%EndDocument\n~\n");
    let outer = format!(
        "%!PS-Adobe-3.0 EPSF-3.0\n%%Creator: VectorCraft\n%AI5_FileFormat 4.0\n%%BoundingBox: 0 0 60 60\n%%EndComments\n\
         %%BeginProlog\n{prolog}\n%%EndProlog\n%AI5_BeginLayer\n1 1 1 1 0 0 0 79 128 255 Lb\n(Back) Ln\n0 A\n\
         {inner}LB\n%AI5_EndLayer--\nshowpage\n%%EOF\n"
    );
    write(&dir.file("art/shape.eps"), outer.as_bytes());
    write(&doc_path, &ai::ai(ai::editing_data(200.0, 100.0, &ai::layer("Art", &place.replace(eps, &outer))).as_bytes(), page));
    // The document that has poster.vectorcraft closes before another one is saved there.
    run(&mut s, "file.close", json!({}));
    open(&mut s, &doc_path);
    save(&mut s, &dir.file("poster.vectorcraft"));
    let r = run(&mut s, "file.package", json!({"folder": dir.file("out2"), "copyLinks": false, "copyFonts": true}));
    assert_eq!(listed(&r), 1, "the inner file's font: {r}");

    // The included file is only in a pattern definition, outside the page's nodes.
    let pattern = format!("%AI3_BeginPattern: (Type)\n(Type) 0 0 60 60\n0 A\n0 Xw\n{inner}E\n%AI3_EndPattern\n");
    let outer = outer.replace(&inner, "").replace("%AI5_BeginLayer", &format!("{pattern}%AI5_BeginLayer"));
    let a = cmd::place::document::document_art("shape.eps", outer.as_bytes(), Some(&src), 1, false, vectorcraft_doc::PageBox::Crop, "t").unwrap();
    let pattern = a.doc.pattern("Type").expect("the pattern definition is read");
    let mut placements = 0;
    for n in &pattern.art {
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
            assert!(!matches!(n.kind, vectorcraft_doc::NodeKind::Text(_)), "the type is only in the included file");
            if let vectorcraft_doc::NodeKind::PlacedDocument(p) = &n.kind {
                placements += 1;
                let blob = &a.doc.images[&p.key];
                assert!(!blob.is_proxy());
                assert_eq!(blob.bytes.as_slice(), typed.as_bytes());
            }
        });
    }
    assert_eq!(placements, 1, "the pattern holds the included file");
    for n in &a.nodes {
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| assert!(!matches!(n.kind, vectorcraft_doc::NodeKind::PlacedDocument(_))));
    }
    write(&dir.file("art/shape.eps"), outer.as_bytes());
    write(&doc_path, &ai::ai(ai::editing_data(200.0, 100.0, &ai::layer("Art", &place.replace(eps, &outer))).as_bytes(), page));
    run(&mut s, "file.close", json!({}));
    open(&mut s, &doc_path);
    save(&mut s, &dir.file("poster.vectorcraft"));
    let r = run(&mut s, "file.package", json!({"folder": dir.file("out3"), "copyLinks": false, "copyFonts": true}));
    assert_eq!(listed(&r), 1, "the pattern's included file's font: {r}");
}

/// With Copy Fonts on, Package reads the type of an EPS file that a placed EPS file holds only in the art of a
/// brush or in a graph design of the document it carries.
#[test]
fn package_reads_the_type_of_files_in_the_brushes_and_graph_designs_of_a_placed_file() {
    let dir = Folder::new("package-placed-stored-art-fonts");
    let typed =
        "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 60 60\n%%EndComments\n/Courier findfont 12 scalefont setfont 10 10 moveto (Hi) show\n%%EOF\n";
    let inner = dir.file("art/inner.eps");
    write(&inner, typed.as_bytes());
    for (holder, command, params) in
        [("brush", "brush.new", json!({"type": "scatter", "name": "Stamps"})), ("design", "graph.design", json!({"new": "Stamps"}))]
    {
        let mut art = session();
        let id = place(&mut art, &inner);
        run(&mut art, "select.set", json!({"ids": [id.0]}));
        run(&mut art, command, params);
        run(&mut art, "edit.clear", json!({"ids": [id.0]}));
        run(&mut art, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50}));
        let outer = dir.file(&format!("art/{holder}.eps"));
        // Without the linked files, the document in the EPS file has only a preview of the inner file.
        run(&mut art, "document.export", json!({"path": outer, "format": "eps", "includeLinkedFiles": true}));
        let mut s = session();
        place(&mut s, &outer);
        save(&mut s, &dir.file(&format!("{holder}.vectorcraft")));
        let r = run(&mut s, "file.package", json!({"folder": dir.file("out"), "copyLinks": false, "copyFonts": true}));
        let listed = r["fonts"].as_u64().unwrap() + r["skippedFonts"].as_array().unwrap().len() as u64;
        assert_eq!(listed, 1, "{holder}: {r}");
    }
}

/// `dir/art/badge.ai`, saved without its PDF part, its art placing each of `pics` (600 × 300 px,
/// with a 2×1 preview) → its path.
fn ai_placing(dir: &Folder, pics: &[&str]) -> String {
    use vectorcraft_testkit::ai;
    let place = |pic: &str| {
        let pic = pic.replace('\\', "/");
        format!(
            "%AI5_BeginPlace\n[0.1 0 0 -0.1 20 80] 0 0 600 300 4 4 0\n({pic})`\n%AI26_BeginPlacedObjectPreview\n2 1 8 32 17 \x7f\x10\x10\x60\x7f\x10\x10\x60\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n"
        )
    };
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &pics.iter().map(|p| place(p)).collect::<String>()));
    let src = dir.file("art/badge.ai");
    write(&src, &ai::ai(data.as_bytes(), "BT /F1 12 Tf 10 50 Td (Saved without its PDF part) Tj ET"));
    src
}

#[test]
fn package_copies_the_files_a_linked_ai_files_editing_data_places_beside_it() {
    let dir = Folder::new("package-placed-ai");
    let pic = dir.file("art/photo.png");
    write(&pic, &png(600, 300, RED));
    let src = ai_placing(&dir, &[&pic]);
    let mut s = session();
    let placed = run(&mut s, "file.place", json!({"path": src}));
    assert_eq!(placed["linked"], true, "{placed}");
    save(&mut s, &dir.file("poster.vectorcraft"));
    let r = run(&mut s, "file.package", json!({"folder": dir.file("out")}));
    assert_eq!((r["links"].as_u64(), r["missingLinks"].clone(), r["warnings"].clone()), (Some(2), json!([]), json!([])), "{r}");
    let root = dir.0.join("out/poster Folder");
    assert_eq!(std::fs::read(root.join("Links/photo.png")).unwrap(), png(600, 300, RED));
    // The copy of the .ai finds the picture beside it, not its preview.
    std::fs::remove_dir_all(dir.0.join("art")).unwrap();
    let copy = root.join("Links/badge.ai").to_string_lossy().into_owned();
    let shows_the_file = || {
        let bytes = std::fs::read(&copy).unwrap();
        let a = cmd::place::document::document_art("badge.ai", &bytes, Some(&copy), 1, false, vectorcraft_doc::PageBox::Crop, "t").unwrap();
        a.doc.images.values().any(|b| !b.is_proxy())
    };
    assert!(shows_the_file());
    std::fs::remove_file(root.join("Links/photo.png")).unwrap();
    assert!(!shows_the_file(), "the preview only");
}

#[test]
fn package_warns_when_a_file_a_linked_ai_file_places_is_copied_under_another_name() {
    let dir = Folder::new("package-placed-ai-names");
    let (one, two) = (dir.file("art/a/photo.png"), dir.file("art/b/photo.png"));
    write(&one, &png(600, 300, RED));
    write(&two, &png(600, 300, BLUE));
    let src = ai_placing(&dir, &[&one, &two]);
    let mut s = session();
    run(&mut s, "file.place", json!({"path": src}));
    save(&mut s, &dir.file("poster.vectorcraft"));
    let r = run(&mut s, "file.package", json!({"folder": dir.file("out")}));
    let warnings = r["warnings"].as_array().unwrap();
    assert_eq!(r["links"].as_u64(), Some(3), "{r}");
    assert!(warnings.len() == 1 && warnings[0].as_str().unwrap().contains("looks for it as photo.png and shows the file of that name"), "{r}");
    // Moved, the copy of the .ai shows Links/photo.png for both, as the warning says.
    std::fs::remove_dir_all(dir.0.join("art")).unwrap();
    let copy = dir.0.join("out/poster Folder/Links/badge.ai").to_string_lossy().into_owned();
    let bytes = std::fs::read(&copy).unwrap();
    let a = cmd::place::document::document_art("badge.ai", &bytes, Some(&copy), 1, false, vectorcraft_doc::PageBox::Crop, "t").unwrap();
    assert_eq!(a.doc.images.values().filter(|b| !b.is_proxy()).count(), 1);
}

/// Without Relink, Package copies a placed document as it is and reads no preview or PDF from it.
#[test]
fn package_reads_no_preview_or_pdf_of_a_placed_document_without_relink() {
    use cmd::package::PARTS_READ;
    let dir = Folder::new("package-native-no-relink");
    let mut parent = poster_with_placed_document(&dir);
    let original = std::fs::read(dir.file("art/part.vectorcraft")).unwrap();
    for (relink, reads, out) in [(false, 0, "as is"), (true, 1, "relinked")] {
        let before = PARTS_READ.with(std::cell::Cell::get);
        let r = run(&mut parent, "file.package", json!({"folder": dir.file(out), "relink": relink}));
        assert_eq!((r["links"].as_u64(), PARTS_READ.with(std::cell::Cell::get) - before), (Some(2), reads), "{out}: {r}");
    }
    assert_eq!(std::fs::read(dir.0.join("as is/poster Folder/Links/part.vectorcraft")).unwrap(), original);
}
