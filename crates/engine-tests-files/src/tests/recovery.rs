//! Data Recovery: `file.recovery.save/list/restore/discard`, copies removed on save, revert and
//! close, complex documents skipped, each app's own area (another running app's copies are never
//! offered: locks, heartbeats, announcements; a paused app repairs its copies), and the folder
//! store with real file locks.

use std::sync::Arc;

use serde_json::json;

use crate::cmd::recovery::{FolderStore, MemoryStore, RecoveryStore};
use crate::*;

include!("../../../engine/src/tests/support/recovery.rs");

/// The titles of the copies `file.recovery.list` offers after a crash (neither open here nor
/// kept by a running app).
fn offered(s: &mut Session) -> Vec<String> {
    let l = s.execute("file.recovery.list", &json!({})).unwrap();
    l["copies"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["open"] == false && c["running"] == false)
        .map(|c| c["title"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn native_recovery_copies_leave_out_the_pdf() {
    let (mut s, store) = session();
    let r = s.execute("file.recovery.save", &json!({})).unwrap();
    let file = format!("{}.vectorcraft", r["saved"][0]["file"].as_str().unwrap());
    let bytes = store.read(&file).unwrap();
    assert!(vectorcraft_format::pdf_content(&bytes).is_none());
    assert_eq!(vectorcraft_format::load(&bytes).unwrap().node_count(), s.doc().unwrap().doc.node_count());
}

const RECOVERY_FONT_FAMILY: &str = "Recovery Carried Font Regression";
const RECOVERY_FONT_BYTES: &[u8] = include_bytes!("../../../../assets/fonts/Inter-Regular.ttf");

fn carried_font_copy() -> (Arc<MemoryStore>, vectorcraft_doc::NodeId) {
    use vectorcraft_doc::{CharStyle, FILE_FONT_MIME, FileFont, FileFonts, ImageBlob, Node, NodeKind, TextObject};

    let (mut s, store) = session();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.images.insert("recovered-font".into(), ImageBlob::new(FILE_FONT_MIME, RECOVERY_FONT_BYTES.to_vec()));
    // An uninstalled family ensures the fixture must be read from the recovered resource.
    let style = CharStyle { font_family: RECOVERY_FONT_FAMILY.into(), size: 20.0, ..Default::default() };
    let mut text = TextObject::point(kurbo::Point::new(10.0, 40.0), "x", style);
    text.file_fonts = Some(Box::new(FileFonts::new(
        vec![FileFont { family: RECOVERY_FONT_FAMILY.into(), style: "Regular".into(), key: "recovered-font".into() }],
        "x",
    )));
    let id = doc.alloc_id();
    doc.insert(Some(doc.layers[0].id), usize::MAX, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();
    let saved = s.execute("file.recovery.save", &json!({})).unwrap();
    let file = saved["saved"][0]["file"].as_str().unwrap();
    let lean = vectorcraft_format::load(&store.read(&format!("{file}.vectorcraft")).unwrap()).unwrap();
    assert!(lean.images.is_empty(), "the font travels in the recovery store, not the document entry");
    drop(s);
    (store, id)
}

#[test]
fn recovered_carried_fonts_bind_after_their_resources_are_restored() {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_text::FontDb;

    let (store, id) = carried_font_copy();
    let mut s = relaunch(&store);
    let reply = s.execute("file.recovery.restore", &json!({})).unwrap();
    assert_eq!(reply["restored"].as_array().unwrap().len(), 1, "{reply}");
    assert!(reply["failed"].as_array().unwrap().is_empty(), "{reply}");
    assert!(reply["restored"][0]["warnings"].as_array().unwrap().is_empty(), "{reply}");
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.images["recovered-font"].bytes.as_slice(), RECOVERY_FONT_BYTES);
    let NodeKind::Text(text) = &doc.node(id).unwrap().kind else { panic!("text") };
    let db = FontDb::global();
    let laid = vectorcraft_text::layout(db, text);
    assert_eq!(laid.glyphs.len(), 1);
    let face = db.face_by_id(laid.glyphs[0].font_id).unwrap();
    assert_eq!(face.file_data(), RECOVERY_FONT_BYTES, "layout uses the recovered font's exact bytes");
}

#[test]
fn a_recovered_document_uses_fonts_beside_its_original_file() {
    if !super::in_own_process("tests::recovery::a_recovered_document_uses_fonts_beside_its_original_file") {
        return;
    }
    let dir = vectorcraft_testkit::TempDir::new("recovered-beside-font");
    let folder = dir.join("Fonts");
    std::fs::create_dir(&folder).unwrap();
    let family = "Beside Recovered Sans";
    let bytes = vectorcraft_text::test_fonts::named_copy(true, (family, "Regular", "Version 1.000", "BesideRecoveredSans-Regular")).unwrap();
    std::fs::write(folder.join("Recovered.ttf"), bytes).unwrap();
    std::fs::write(folder.join("Broken.ttf"), b"bad font").unwrap();
    let (mut s, store) = session();
    s.doc_mut().unwrap().links_from = Some(dir.join("original.vectorcraft").to_string_lossy().into_owned());
    s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Recovered", "font": family})).unwrap();
    let saved = s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(saved["saved"].as_array().unwrap().len(), 1);
    drop(s);

    let mut s = relaunch(&store);
    crate::tests::stop_font_search_clock();
    s.execute("prefs.set", &json!({"key": "loadDocumentFonts", "value": true})).unwrap();
    let reply = s.execute("file.recovery.restore", &json!({})).unwrap();
    assert!(reply["restored"][0]["warnings"].to_string().contains("Broken.ttf"), "{reply}");
    let fonts = s.execute("text.documentFonts", &json!({})).unwrap();
    assert_eq!(fonts["fonts"][0]["family"], family);
    assert_eq!(fonts["looked"], true);
}

#[test]
fn recovered_missing_or_corrupt_carried_fonts_report_the_actual_refusal() {
    for missing in [true, false] {
        let (store, id) = carried_font_copy();
        let blob = store.list().unwrap().into_iter().find(|name| name.ends_with(".blob")).unwrap();
        if missing {
            store.remove(&blob).unwrap();
        } else {
            store.write(&blob, b"not a font").unwrap();
        }
        let mut s = relaunch(&store);
        let reply = s.execute("file.recovery.restore", &json!({})).unwrap();
        assert_eq!(reply["restored"].as_array().unwrap().len(), 1, "{reply}");
        assert!(reply["failed"].as_array().unwrap().is_empty(), "{reply}");
        let warnings = reply["restored"][0]["warnings"].as_array().unwrap();
        assert!(
            warnings.iter().any(|note| note.as_str().is_some_and(|note| note.contains(RECOVERY_FONT_FAMILY) && note.contains("substitute"))),
            "missing={missing}: {reply}"
        );
        let vectorcraft_doc::NodeKind::Text(text) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("text") };
        assert!(vectorcraft_text::FontDb::global().file_faces(text).is_empty(), "missing={missing}");
    }
}

#[test]
fn restored_recovery_copies_keep_the_original_pdf_preference() {
    let dir = crate::tests_links::Folder::new("recovered-pdf-preference");
    for pdf in [false, true] {
        let (mut s, store) = session();
        s.execute("file.saveAs", &json!({"path": dir.file(&format!("original-{pdf}.vectorcraft")), "pdfCompatible": pdf})).unwrap();
        s.execute("shape.ellipse", &json!({"x": 80, "y": 20, "width": 20, "height": 20})).unwrap();
        let copied = s.execute("file.recovery.save", &json!({})).unwrap();
        let file = format!("{}.vectorcraft", copied["saved"][0]["file"].as_str().unwrap());
        assert!(vectorcraft_format::pdf_content(&store.read(&file).unwrap()).is_none());
        drop(s);
        let mut s = relaunch(&store);
        assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
        assert_eq!(s.doc().unwrap().save_options.get("pdfCompatible"), Some(&json!(pdf)));
        let saved = s.execute("document.save", &json!({})).unwrap();
        let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
        assert_eq!(vectorcraft_format::pdf_content(&bytes).is_some(), pdf);
    }
}

#[test]
fn restored_recovery_copies_keep_the_original_preview_choice() {
    let dir = crate::tests_links::Folder::new("recovered-preview-choice");
    for preview in [false, true] {
        let (mut s, store) = session();
        s.execute("file.saveAs", &json!({"path": dir.file(&format!("original-{preview}.vectorcraft")), "preview": preview})).unwrap();
        s.execute("shape.ellipse", &json!({"x": 80, "y": 20, "width": 20, "height": 20})).unwrap();
        let copied = s.execute("file.recovery.save", &json!({})).unwrap();
        let file = format!("{}.vectorcraft", copied["saved"][0]["file"].as_str().unwrap());
        assert!(vectorcraft_format::preview(&store.read(&file).unwrap()).is_none(), "the copy itself has none");
        drop(s);
        let mut s = relaunch(&store);
        assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
        assert_eq!(s.doc().unwrap().save_options.get("preview"), Some(&json!(preview)));
        let saved = s.execute("document.save", &json!({})).unwrap();
        let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
        assert_eq!(vectorcraft_format::preview(&bytes).is_some(), preview);
    }
}

#[test]
fn recovered_standard_svg_save_as_keeps_physical_size() {
    let dir = crate::tests_links::Folder::new("recovered-standard-svg-sizing");
    let source = dir.file("source.svg");
    std::fs::write(&source, r#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#).unwrap();
    let store = Arc::new(MemoryStore::default());
    let mut s = relaunch(&store);
    let opened = s.execute("document.open", &json!({"path": source, "svgSizing": "standard"})).unwrap();
    assert_eq!(opened["restored"], false, "{opened}");
    assert_eq!(s.doc().unwrap().doc.artboards[0].rect.width(), 72.0);
    s.execute("shape.ellipse", &json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
    let copied = s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(copied["saved"].as_array().unwrap().len(), 1, "{copied}");
    drop(s);

    let mut s = relaunch(&store);
    assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    let path = dir.file("recovered.svg");
    s.execute("file.saveAs", &json!({"path": path, "svg": {"decimals": 2}})).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let root = text.split_once("<svg ").unwrap().1.split_once('>').unwrap().0;
    assert!(root.contains("width=\"72pt\""), "{root}");
    let mut reopened = Session::new();
    let opened = reopened.execute("document.open", &json!({"path": path, "svgSizing": "standard"})).unwrap();
    assert_eq!(opened["restored"], false, "reopen reads the SVG output: {opened}");
    assert_eq!(reopened.doc().unwrap().doc.artboards[0].rect.width(), 72.0);
}

#[test]
fn recovered_restored_svg_preserve_editing_keeps_external_size() {
    for physical in [false, true] {
        let dir = crate::tests_links::Folder::new("recovered-restored-svg-sizing");
        let input = dir.file("source.svg");
        let mut source = Session::new();
        source.execute("file.new", &json!({"width": 96, "height": 48})).unwrap();
        source.execute("document.setUnits", &json!({"units": "pixels"})).unwrap();
        source
            .execute("document.save", &json!({"path": input, "svg": {"preserveEditing": true, "units": if physical { "pt" } else { "px" }}}))
            .unwrap();
        let store = Arc::new(MemoryStore::default());
        let mut s = relaunch(&store);
        let opened = s.execute("document.open", &json!({"path": input, "svgSizing": "standard"})).unwrap();
        assert_eq!(opened["restored"], true);
        let rect = s.doc().unwrap().doc.artboards[0].rect;
        s.execute("shape.ellipse", &json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
        s.execute("file.recovery.save", &json!({})).unwrap();
        drop(s);
        let mut s = relaunch(&store);
        assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
        let output = dir.file("recovered.svg");
        s.execute("file.saveAs", &json!({"path": output, "svg": {"preserveEditing": true}, "useRememberedOptions": false})).unwrap();
        let text = std::fs::read_to_string(&output).unwrap();
        let (external, _, _) = vectorcraft_svg::import_finding_with_sizing(
            &text,
            &Default::default(),
            &Default::default(),
            if physical { vectorcraft_svg::ImportSizing::Standard } else { vectorcraft_svg::ImportSizing::Legacy },
        )
        .unwrap();
        assert_eq!(external.artboards[0].rect, rect, "{text}");
    }
}

#[test]
fn recovered_unsaved_documents_keep_inheriting_the_current_pdf_preference() {
    let dir = crate::tests_links::Folder::new("recovered-inherited-pdf-choice");
    let (mut s, store) = session();
    s.execute("file.recovery.save", &json!({})).unwrap();
    assert!(s.doc().unwrap().save_options.get("pdfCompatible").is_none());
    s.execute("file.new", &json!({"width": 10, "height": 10})).unwrap();
    s.execute("file.saveAs", &json!({"path":dir.file("other.vectorcraft"),"pdfCompatible":false})).unwrap();
    assert!(s.execute("file.recovery.save", &json!({})).unwrap()["saved"].as_array().unwrap().is_empty());
    let latest_preferences = s.prefs.clone();
    drop(s);
    let mut s = relaunch(&store);
    // The host loads its latest preferences before offering recovery.
    s.prefs = latest_preferences;
    assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    assert!(s.doc().unwrap().save_options.get("pdfCompatible").is_none());
    let saved = s.execute("document.save", &json!({})).unwrap();
    let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    assert!(vectorcraft_format::pdf_content(&bytes).is_none());
}

#[test]
fn recovery_save_writes_modified_documents_once() {
    let (mut s, store) = session();
    // A clean second document gets no copy.
    s.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
    let r = s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(r["saved"].as_array().unwrap().len(), 1, "{r}");
    let area = s.recovery.own_area().unwrap().to_string();
    assert_eq!(r["saved"][0]["file"], format!("{area}/Untitled-1-1"));
    assert_eq!(store.list().unwrap(), [format!("{area}/Untitled-1-1.json"), format!("{area}/Untitled-1-1.vectorcraft")]);
    let doc = store.read(&format!("{area}/Untitled-1-1.vectorcraft")).unwrap();
    assert_eq!(vectorcraft_format::load(&doc).unwrap().node_count(), s.documents()[0].doc.node_count());
    assert!(vectorcraft_format::preview(&doc).is_none(), "a recovery copy carries no preview");
    // Unchanged since: nothing written again.
    let again = s.execute("file.recovery.save", &json!({})).unwrap();
    assert!(again["saved"].as_array().unwrap().is_empty());
    assert_eq!(again["skipped"][0]["reason"], "unchanged since its last recovery copy");
    // Changed: the same copy is rewritten.
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap();
    let r = s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(r["saved"][0]["file"], format!("{area}/Untitled-1-1"));
    assert_eq!(copies(store.as_ref()), ["Untitled-1-1"]);
    // The list shows it as the copy of an open document, not one to offer.
    let l = s.execute("file.recovery.list", &json!({})).unwrap();
    assert_eq!((l["copies"][0]["title"].as_str(), l["copies"][0]["open"].as_bool()), (Some("Untitled-1"), Some(true)));
    assert_eq!(l["location"], "memory");
    assert!(offered(&mut s).is_empty());
}

/// Selecting other art drops the Puppet Warp pins, which a copy never holds: no new copy is written.
#[test]
fn dropping_puppet_warp_pins_writes_no_new_copy() {
    let (mut s, _) = session();
    let id = s.doc().unwrap().selection.objects[0];
    s.execute("object.puppetWarp", &json!({"id": id.0, "pins": [[35, 20]], "moved": [[35, 20]], "rest": true})).unwrap();
    assert!(s.doc().unwrap().doc.puppet.is_some());
    let r = s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(r["saved"].as_array().unwrap().len(), 1, "{r}");
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.puppet.is_none());
    let again = s.execute("file.recovery.save", &json!({})).unwrap();
    assert!(again["saved"].as_array().unwrap().is_empty(), "{again}");
    assert_eq!(again["skipped"][0]["reason"], "unchanged since its last recovery copy");
}

#[test]
fn a_crash_leaves_copies_that_restore_modified_and_titled() {
    let (mut s, store) = session();
    s.doc_mut().unwrap().path = Some("/art/Poster.svg".into());
    s.doc_mut().unwrap().format = "svg";
    s.execute("file.recovery.save", &json!({})).unwrap();
    let nodes = s.doc().unwrap().doc.node_count();
    let crashed = s.recovery.own_area().unwrap().to_string();
    drop(s);

    let mut s = relaunch(&store);
    let l = s.execute("file.recovery.list", &json!({})).unwrap();
    let copy = &l["copies"][0];
    assert_eq!(copy["file"], format!("{crashed}/Poster-1"));
    assert_eq!((copy["path"].as_str(), copy["open"].as_bool(), copy["running"].as_bool()), (Some("/art/Poster.svg"), Some(false), Some(false)));
    let r = s.execute("file.recovery.restore", &json!({})).unwrap();
    assert_eq!(r["restored"][0]["title"], "Poster [Recovered]");
    let st = s.doc().unwrap();
    assert_eq!(st.title(), "Poster [Recovered]");
    assert!(st.is_dirty() && st.recovered, "restored documents are unsaved");
    assert_eq!((st.path.as_deref(), st.format, st.doc.node_count()), (Some("/art/Poster.svg"), "svg", nodes));
    // The copy moved into this session's area; the crashed one's area is gone.
    let mine = s.recovery.own_area().unwrap().to_string();
    assert_eq!(st.recovery.as_ref().unwrap().file, format!("{mine}/Poster-1"));
    assert_eq!(store.areas().unwrap(), std::slice::from_ref(&mine));
    // Save asks for a path (suggesting the original file) rather than overwriting it.
    let saved = s.execute("document.save", &json!({})).unwrap();
    assert!(saved.get("dataBase64").is_some(), "no path: {saved}");
    assert_eq!(saved["name"], "Poster.svg");
    // Restored once: nothing is left to restore.
    assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 0);
    assert!(s.execute("file.recovery.restore", &json!({"file": format!("{mine}/Poster-1")})).is_err(), "an open document's copy");
}

#[test]
fn canceled_restore_leaves_the_copy_available_for_retry() {
    use vectorcraft_doc::cancel::{CancelToken, scope};

    let (mut s, store) = session();
    let saved = s.execute("file.recovery.save", &json!({})).unwrap();
    let file = saved["saved"][0]["file"].as_str().unwrap();
    drop(s);

    let mut s = relaunch(&store);
    let token = CancelToken::new();
    token.cancel();
    for params in [json!({"file": file}), json!({})] {
        let result = scope(&token, None, || s.execute("file.recovery.restore", &params));
        assert!(matches!(result, Err(EngineError::Cancelled)));
        assert!(s.documents().is_empty());
        let listed = s.execute("file.recovery.list", &json!({})).unwrap();
        assert_eq!(listed["copies"][0]["file"], file);
    }

    assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    assert_eq!(s.documents().len(), 1);
}

#[test]
fn canceled_restore_returns_the_copy_already_opened() {
    use vectorcraft_doc::cancel::{CancelToken, scope};

    struct CancelOnRead {
        inner: Arc<MemoryStore>,
        entry: String,
        token: CancelToken,
    }

    impl RecoveryStore for CancelOnRead {
        fn list(&self) -> std::result::Result<Vec<String>, String> {
            self.inner.list()
        }
        fn areas(&self) -> std::result::Result<Vec<String>, String> {
            let mut areas = self.inner.areas()?;
            areas.push("unreadable".into());
            Ok(areas)
        }
        fn list_area(&self, area: &str) -> std::result::Result<Vec<String>, String> {
            if area == "unreadable" { Err("fixture area is unreadable".into()) } else { self.inner.list_area(area) }
        }
        fn read(&self, name: &str) -> std::result::Result<Vec<u8>, String> {
            if name == self.entry {
                self.token.cancel();
            }
            self.inner.read(name)
        }
        fn write(&self, name: &str, bytes: &[u8]) -> std::result::Result<(), String> {
            self.inner.write(name, bytes)
        }
        fn remove(&self, name: &str) -> std::result::Result<(), String> {
            self.inner.remove(name)
        }
        fn location(&self) -> String {
            self.inner.location()
        }
        fn lock(&self, area: &str) -> std::result::Result<cmd::recovery::Lock, String> {
            self.inner.lock(area)
        }
    }

    let (mut s, store) = session();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    let saved = s.execute("file.recovery.save", &json!({})).unwrap();
    let mut files: Vec<_> = saved["saved"].as_array().unwrap().iter().map(|row| row["file"].as_str().unwrap()).collect();
    files.sort_unstable();
    let second = files[1];
    drop(s);

    let token = CancelToken::new();
    let mut s = Session::new();
    s.recovery.set_store(Arc::new(CancelOnRead { inner: store, entry: format!("{second}.vectorcraft"), token: token.clone() }));
    let result = scope(&token, None, || s.execute("file.recovery.restore", &json!({}))).unwrap();
    assert!(token.is_cancelled());
    assert_eq!(result["cancelled"], true);
    assert_eq!(s.documents().len(), 1);
    assert_eq!(result["restored"].as_array().unwrap().len(), 1);
    assert_eq!(result["restored"][0]["file"], s.doc().unwrap().recovery.as_ref().unwrap().file.as_str());
    assert_eq!(result["failed"], json!([]));
    assert_eq!(result["warnings"].as_array().unwrap().len(), 1, "cancellation keeps the discovery warning");

    let listed = s.execute("file.recovery.list", &json!({})).unwrap();
    let pending = listed["copies"].as_array().unwrap().iter().find(|row| row["file"] == second).unwrap();
    assert_eq!(pending["open"], false);
    let result = s.execute("file.recovery.restore", &json!({"file": second})).unwrap();
    assert!(result.get("cancelled").is_none());
    assert_eq!(restored(result), 1);
    assert_eq!(s.documents().len(), 2);
}

/// A threaded frame whose first paragraph continues from the frame before is restored without
/// that paragraph's first-line indent.
#[test]
fn a_restored_copy_keeps_continued_paragraphs_in_threaded_frames() {
    let store = Arc::new(MemoryStore::default());
    let mut s = relaunch(&store);
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let story = "The quick brown fox jumps over the lazy dog and keeps running far beyond the first frame of this story. ".repeat(4);
    let a =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a, b], "leftIndent": 0, "firstLineIndent": 24})).unwrap();
    let continues = |s: &Session| match &s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(b)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.first_para_continues,
        _ => panic!("not text"),
    };
    assert!(continues(&s));
    s.execute("file.recovery.save", &json!({})).unwrap();
    drop(s);

    let mut s = relaunch(&store);
    assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    assert!(continues(&s), "the second frame continues the first frame's paragraph");
}

#[test]
fn a_restored_copy_still_refuses_to_replace_the_file_an_import_left_things_out_of() {
    let (mut s, store) = session();
    s.doc_mut().unwrap().path = Some("/art/Poster.eps".into());
    s.doc_mut().unwrap().imported_from = Some("/art/Poster.eps".into());
    s.doc_mut().unwrap().also_imported_from = vec!["/art/Second.ttf".into()];
    s.doc_mut().unwrap().import_losses = vec!["hidden layers have art this can't read".into()];
    s.execute("file.recovery.save", &json!({})).unwrap();
    drop(s);

    let mut s = relaunch(&store);
    s.execute("file.recovery.restore", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.imported_from.as_deref(), Some("/art/Poster.eps"));
    assert_eq!(st.also_imported_from, ["/art/Second.ttf"]);
    assert_eq!(st.import_losses, ["hidden layers have art this can't read"]);
}

/// Opening the file a document was converted from finds the document's restored copy too, and one
/// copied after it was saved under a name stands for that file only.
#[test]
fn a_restored_copy_still_counts_as_the_file_it_was_converted_from() {
    const FILE: &str = "/art/mark.fh9";
    let is_file = |path: &str| path == FILE;
    for saved in [false, true] {
        let store = Arc::new(MemoryStore::default());
        let mut s = relaunch(&store);
        cmd::fileio::open_bytes(&mut s, FILE, &vectorcraft_freehand::synth::demo(), Some(FILE.into())).unwrap();
        assert_eq!(s.index_of_file(is_file, true), Some(0));
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
        if saved {
            s.doc_mut().unwrap().path = Some("/art/Named.vectorcraft".into());
        }
        s.execute("file.recovery.save", &json!({})).unwrap();
        drop(s);

        let mut s = relaunch(&store);
        assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
        assert_eq!(s.index_of_file(is_file, true), (!saved).then_some(0), "saved: {saved}");
        assert_eq!(s.index_of_file(is_file, false), None, "it is not the document's own file");
    }
}

/// The restored copy of an opened template keeps the format of the template's file. One copied after
/// the document was saved under a name has only that file.
#[test]
fn a_restored_copy_keeps_the_format_of_an_opened_template() {
    const FILE: &str = "/art/Card.vctemplate";
    for saved in [false, true] {
        let (mut s, store) = session();
        let st = s.doc_mut().unwrap();
        st.links_from = Some(FILE.into());
        st.links_format = Some("template");
        if saved {
            st.path = Some("/art/Named.vectorcraft".into());
        }
        s.execute("file.recovery.save", &json!({})).unwrap();
        drop(s);

        let mut s = relaunch(&store);
        assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
        let st = s.doc().unwrap();
        let expected = if saved { (Some("/art/Named.vectorcraft"), None) } else { (Some(FILE), Some("template")) };
        assert_eq!((st.links_from.as_deref(), st.links_format), expected, "saved: {saved}");
    }
}

/// The name of the one copy `file.recovery.save` writes now, `None` when the copies are current.
fn copied(s: &mut Session) -> Option<String> {
    let r = s.execute("file.recovery.save", &json!({})).unwrap();
    let saved = r["saved"].as_array().unwrap();
    assert!(saved.len() < 2, "{r}");
    saved.first().map(|copy| copy["file"].as_str().unwrap().to_string())
}

/// Save a Copy can give the file of an opened template another format. The copy is then written again, so
/// the restored document still refuses to replace that file through a link. The web build has no links.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_restored_copy_protects_the_format_a_save_a_copy_gave_the_opened_template() {
    use super::lossy_exports::REPLACES_DRAWING;

    let dir = vectorcraft_testkit::TempDir::new("recovery-template-format");
    let (drawing, link) = (dir.join("Card.vctemplate"), dir.join("alias.vctemplate"));
    session().0.execute("file.saveAsTemplate", &json!({"path": drawing})).unwrap();
    let store = Arc::new(MemoryStore::default());
    let mut s = relaunch(&store);
    s.execute("document.open", &json!({"path": drawing})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 5, "height": 5})).unwrap();
    let copy = copied(&mut s);
    assert!(copy.is_some());
    s.execute("file.saveCopy", &json!({"path": drawing, "format": "svg"})).unwrap();
    assert_eq!(copied(&mut s), copy, "the copy records the file's new format");
    assert_eq!(copied(&mut s), None, "and is written for it once");
    drop(s);

    let mut s = relaunch(&store);
    assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    assert_eq!(copied(&mut s), None, "the restored document has its copy");
    std::fs::hard_link(&drawing, &link).unwrap();
    let svg = std::fs::read(&drawing).unwrap();
    let e = s.execute("file.saveAsTemplate", &json!({"path": link})).unwrap_err().to_string();
    assert!(e.contains(REPLACES_DRAWING), "{e}");
    assert_eq!(std::fs::read(&link).unwrap(), svg);
}

/// Save a Copy over the file an import left things out of ends the protection of that file, also for the
/// restored document.
#[test]
fn a_restored_copy_does_not_protect_an_imported_file_that_was_written_over() {
    let dir = vectorcraft_testkit::TempDir::new("recovery-import-replaced");
    let file = dir.join("Poster.svg").to_string_lossy().into_owned();
    std::fs::write(&file, b"the original").unwrap();
    let (mut s, store) = session();
    let st = s.doc_mut().unwrap();
    st.imported_from = Some(file.clone());
    st.import_losses = vec!["hidden layers".into()];
    let copy = copied(&mut s);
    s.execute("file.saveCopy", &json!({"path": file, "acknowledgeLoss": true})).unwrap();
    assert_eq!(s.doc().unwrap().imported_from, None);
    assert_eq!(copied(&mut s), copy);
    drop(s);

    let mut s = relaunch(&store);
    assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    let st = s.doc().unwrap();
    assert_eq!((st.imported_from.as_deref(), st.import_losses.len()), (None, 0));
}

/// A Save As that ends after newer edits were copied leaves those edits unsaved and gives the document
/// another file: the restored document has that file.
#[test]
fn a_restored_copy_has_the_file_a_save_as_gave_the_document_after_it_was_copied() {
    use crate::cmd::fileio::{SaveMode, save_job, save_plan};

    let dir = vectorcraft_testkit::TempDir::new("recovery-save-as");
    let [first, second] = ["first", "second"].map(|name| dir.join(format!("{name}.vectorcraft")).to_string_lossy().into_owned());
    let (mut s, store) = session();
    s.execute("document.save", &json!({"path": first})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap();
    let uid = s.doc().unwrap().uid;
    let plan = save_plan(&s, SaveMode::SaveAs, &json!({"path": second})).unwrap();
    let job = save_job(&mut s, plan).unwrap();
    job.write(|_, _| Ok(())).unwrap();
    s.execute("shape.ellipse", &json!({"x": 130, "y": 10, "width": 20, "height": 20})).unwrap();
    let copy = copied(&mut s);
    assert!(copy.is_some());
    job.complete(&mut s, uid);
    assert!(s.doc().unwrap().is_dirty(), "the newer edit is not in the saved file");
    assert_eq!(copied(&mut s), copy);
    drop(s);

    let mut s = relaunch(&store);
    assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    assert_eq!(s.doc().unwrap().path, Some(second));
}

/// A file replaced between its read and its conversion has other contents than the document, so
/// opening it again reads it.
#[test]
fn a_document_of_a_file_replaced_as_it_opened_does_not_stand_for_it() {
    let path = std::env::temp_dir().join(format!("vc-replaced-while-opening-{}.fh9", std::process::id()));
    let name = path.to_string_lossy().to_string();
    let read = vectorcraft_freehand::synth::demo();
    for (on_disk, found) in [(read.clone(), Some(0)), ([&read[..], &[0]].concat(), None)] {
        std::fs::write(&path, on_disk).unwrap();
        let mut s = Session::new();
        cmd::fileio::open_bytes(&mut s, &name, &read, Some(name.clone())).unwrap();
        assert_eq!(s.index_of_file(|file| file == name, true), found);
    }
    // Replaced by a file of the same size before the app's job decodes what it read.
    std::fs::write(&path, &read).unwrap();
    let stamp = SourceFile::stamp_of(&name);
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
    let from = cmd::fileio::ReadFrom { path: Some(name.clone()), stamp };
    let file = cmd::fileio::read_stamped_for_open(&name, (&read).into(), from, &json!(null), false, false, false).unwrap();
    let mut s = Session::new();
    cmd::fileio::open_read(&mut s, file).unwrap();
    assert_eq!(s.index_of_file(|file| file == name, true), None);
    std::fs::remove_file(&path).unwrap();
}

/// Files of one size are told apart by their modification times as the file system gives them: before
/// the Unix epoch, and by less than a millisecond. A time that stays is the same file, also after
/// Data Recovery restored the document.
#[test]
fn a_converted_file_is_told_from_one_of_its_size_by_its_exact_time() {
    use std::time::{Duration, UNIX_EPOCH};
    let path = std::env::temp_dir().join(format!("vc-exact-file-time-{}.fh9", std::process::id()));
    let name = path.to_string_lossy().to_string();
    std::fs::write(&path, vectorcraft_freehand::synth::demo()).unwrap();
    // The time the file system kept, which some round.
    let dated = |time| {
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
        std::fs::metadata(&path).unwrap().modified().unwrap()
    };
    let old = UNIX_EPOCH - Duration::from_secs(60);
    let recent = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let [older, after] = [UNIX_EPOCH - Duration::from_secs(120), UNIX_EPOCH + Duration::from_secs(60)];
    for (read, now) in [(old, older), (old, after), (recent, recent + Duration::from_micros(1))] {
        let store = Arc::new(MemoryStore::default());
        let mut s = relaunch(&store);
        let kept = dated(read);
        s.execute("document.open", &json!({"path": name})).unwrap();
        let found = |s: &Session| s.index_of_file(|file| file == name, true);
        assert_eq!(found(&s), Some(0), "{read:?}");
        let same = (dated(now) == kept).then_some(0);
        assert_eq!(found(&s), same, "{read:?}, now {now:?}");
        dated(read);
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
        s.execute("file.recovery.save", &json!({})).unwrap();
        drop(s);

        let mut s = relaunch(&store);
        assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
        assert_eq!(found(&s), Some(0), "restored, {read:?}");
        dated(now);
        assert_eq!(found(&s), same, "restored, {read:?}, now {now:?}");
    }
    std::fs::remove_file(&path).unwrap();
}

/// A copy keeps every file the document was read from; one that names only the first, as copies
/// without `other_losses` do, restores that one.
#[test]
fn a_restored_copy_asks_about_each_file_it_was_read_from() {
    use vectorcraft_engine::cmd::fileio::overwrite_losses;

    let (mut s, store) = session();
    let st = s.doc_mut().unwrap();
    st.path = Some("/art/Poster.svg".into());
    st.imported_from = Some("/art/Poster.eps".into());
    st.import_losses = vec!["hidden layers".into()];
    st.other_losses = serde_json::from_value(json!({"files": [{"file": "/art/Poster.svg", "losses": ["a filter"]}]})).unwrap();
    s.execute("file.recovery.save", &json!({})).unwrap();
    drop(s);
    let lost = |s: &Session, file: &str| overwrite_losses(s.doc().unwrap(), file, &json!({})).map(<[String]>::to_vec);

    let entry = |extension: &str| store.list().unwrap().into_iter().find(|name| name.ends_with(extension)).unwrap();
    let (details, copy) = (entry(".json"), entry(".vectorcraft"));
    let mut meta: serde_json::Value = serde_json::from_slice(&store.read(&details).unwrap()).unwrap();
    let bytes = store.read(&copy).unwrap();
    let mut s = relaunch(&store);
    assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    assert_eq!(lost(&s, "/art/Poster.eps"), Some(vec!["hidden layers".to_string()]));
    assert_eq!(lost(&s, "/art/Poster.svg"), Some(vec!["a filter".to_string()]));
    assert_eq!(lost(&s, "/art/Other.svg"), None);

    assert!(meta.as_object_mut().unwrap().remove("other_losses").is_some(), "{meta}");
    let store = Arc::new(MemoryStore::default());
    store.write(&details, &serde_json::to_vec(&meta).unwrap()).unwrap();
    store.write(&copy, &bytes).unwrap();
    let mut s = relaunch(&store);
    assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    assert_eq!(lost(&s, "/art/Poster.eps"), Some(vec!["hidden layers".to_string()]));
    assert_eq!(lost(&s, "/art/Poster.svg"), None);
}

/// A restored copy of a PDF opened with its text as outlines reverts to the PDF that way.
#[test]
fn a_restored_copy_keeps_the_text_choice_its_pdf_opened_with() {
    let (mut s, store) = session();
    s.doc_mut().unwrap().path = Some("/art/Flyer.pdf".into());
    s.doc_mut().unwrap().format = "pdf";
    s.doc_mut().unwrap().opened_text_as = vectorcraft_pdf::TextAs::Outlines;
    s.doc_mut().unwrap().opened_from_pdf_content = true;
    s.execute("file.recovery.save", &json!({})).unwrap();
    drop(s);

    let mut s = relaunch(&store);
    s.execute("file.recovery.restore", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert_eq!((st.opened_text_as, st.opened_from_pdf_content), (vectorcraft_pdf::TextAs::Outlines, true));
}

#[test]
fn another_running_apps_copies_are_never_offered() {
    let store = Arc::new(MemoryStore::default());
    let mut a = session_in(&store);
    a.execute("file.recovery.save", &json!({})).unwrap();
    let a_file = format!("{}/Untitled-1-1", a.recovery.own_area().unwrap());
    // B runs at the same time: A's copy is listed as running, never offered or taken.
    let mut b = session_in(&store);
    b.execute("file.recovery.save", &json!({})).unwrap();
    let l = b.execute("file.recovery.list", &json!({})).unwrap();
    let rows = l["copies"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|c| c["file"] == a_file.as_str() && c["running"] == true));
    assert!(offered(&mut b).is_empty());
    assert_eq!(restored(b.execute("file.recovery.restore", &json!({})).unwrap()), 0);
    assert!(b.execute("file.recovery.discard", &json!({})).unwrap()["discarded"].as_array().unwrap().is_empty());
    let e = b.execute("file.recovery.discard", &json!({"file": a_file})).unwrap_err().to_string();
    assert!(e.contains("running"), "{e}");
    assert_eq!(copies(store.as_ref()).len(), 2, "nothing deleted");
    // A quits normally: its area goes, and B still has nothing to offer.
    a.execute("file.close", &json!({})).unwrap();
    cmd::recovery::forget_all(&mut a);
    assert!(offered(&mut b).is_empty());
    assert_eq!(copies(store.as_ref()), ["Untitled-1-1"], "B's own copy");
}

#[test]
fn a_crashed_apps_copies_are_offered_once_its_lock_is_released() {
    let store = Arc::new(MemoryStore::default());
    let mut a = session_in(&store);
    a.execute("file.recovery.save", &json!({})).unwrap();
    let mut b = relaunch(&store);
    assert!(offered(&mut b).is_empty(), "A still runs");
    drop(a);
    assert_eq!(offered(&mut b), ["Untitled-1"]);
    // Restored by B, the copy is B's: C, launched at the same time, can't take it.
    let mut c = relaunch(&store);
    assert_eq!(restored(b.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    assert!(offered(&mut c).is_empty(), "B owns the copy now");
    assert_eq!(restored(c.execute("file.recovery.restore", &json!({})).unwrap()), 0);
}

#[test]
fn heartbeats_hold_areas_where_the_store_has_no_locks() {
    let store = Arc::new(MemoryStore::without_locks());
    store.set_now(10_000);
    let mut a = session_in(&store);
    a.execute("file.recovery.save", &json!({})).unwrap();
    let mut b = relaunch(&store);
    b.prefs.autosave_interval = 2;
    // Three intervals (6 minutes) without a heartbeat: until then A counts as running.
    store.set_now(10_000 + 359);
    assert!(offered(&mut b).is_empty());
    // A beats (as the app does every minute): fresh again.
    cmd::recovery::heartbeat(&mut a);
    store.set_now(10_000 + 359 + 300);
    assert!(offered(&mut b).is_empty());
    assert_eq!(restored(b.execute("file.recovery.restore", &json!({})).unwrap()), 0);
    // A stops beating (it crashed): its copies are offered once three intervals have passed.
    drop(a);
    store.set_now(10_000 + 359 + 361);
    assert_eq!(offered(&mut b), ["Untitled-1"]);
    let mut c = relaunch(&store);
    // B restores the copies one by one (as the dialog does): its own heartbeat on A's area doesn't
    // stop it, and C sees the area taken.
    let file = b.execute("file.recovery.list", &json!({})).unwrap()["copies"][0]["file"].as_str().unwrap().to_string();
    b.execute("file.recovery.restore", &json!({"file": file})).unwrap();
    assert!(offered(&mut c).is_empty());
    assert_eq!(b.doc().unwrap().title(), "Untitled-1 [Recovered]");
    // Never under three minutes, whatever the interval.
    let store = Arc::new(MemoryStore::without_locks());
    let mut a = session_in(&store);
    a.execute("file.recovery.save", &json!({})).unwrap();
    drop(a);
    let mut b = relaunch(&store);
    b.prefs.autosave_interval = 1;
    store.set_now(1_000_000 + 179);
    assert!(offered(&mut b).is_empty());
    store.set_now(1_000_000 + 181);
    assert_eq!(offered(&mut b), ["Untitled-1"]);
}

/// Issue #367: a tab whose timers were paused (a background tab) long enough for its heartbeat to
/// go stale, while another tab discards the copies it takes for crash leftovers.
#[test]
fn a_paused_app_writes_its_copies_again_and_is_running_again() {
    let store = Arc::new(MemoryStore::without_locks());
    let mut a = session_in(&store);
    a.execute("file.recovery.save", &json!({})).unwrap();
    let a_file = format!("{}/Untitled-1-1", a.recovery.own_area().unwrap());
    let mut b = relaunch(&store);
    b.prefs.autosave_interval = 1;
    assert!(b.execute("file.recovery.discard", &json!({})).unwrap()["discarded"].as_array().unwrap().is_empty());
    // A is paused past three minutes: with heartbeats alone, B can't tell it from a crash.
    store.set_now(1_000_000 + 186);
    assert_eq!(b.execute("file.recovery.discard", &json!({})).unwrap()["discarded"], json!([a_file.clone()]));
    assert!(copies(store.as_ref()).is_empty());
    // A resumes: its heartbeat finds the copy gone and the next save writes it again, unchanged
    // document or not.
    store.set_now(1_000_000 + 200);
    assert_eq!(cmd::recovery::heartbeat(&mut a), [a.doc().unwrap().uid]);
    assert!(a.doc().unwrap().recovery.is_none());
    let r = a.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(r["saved"][0]["file"], a_file.as_str(), "{r}");
    assert_eq!(copies(store.as_ref()), ["Untitled-1-1"]);
    assert!(cmd::recovery::heartbeat(&mut a).is_empty(), "nothing missing any more");
    // A's heartbeat is newer than the one B wrote taking the area over: A runs again for B.
    let l = b.execute("file.recovery.list", &json!({})).unwrap();
    assert_eq!((l["copies"][0]["file"].as_str(), l["copies"][0]["running"].as_bool()), (Some(a_file.as_str()), Some(true)));
    assert!(b.execute("file.recovery.discard", &json!({})).unwrap()["discarded"].as_array().unwrap().is_empty());
    assert!(b.execute("file.recovery.discard", &json!({"file": a_file})).is_err());
    // A recovery save alone repairs too (no heartbeat in between).
    store.set_now(1_000_000 + 600);
    let mut c = relaunch(&store);
    c.prefs.autosave_interval = 1;
    c.execute("file.recovery.discard", &json!({})).unwrap();
    assert!(copies(store.as_ref()).is_empty());
    assert_eq!(a.execute("file.recovery.save", &json!({})).unwrap()["saved"].as_array().unwrap().len(), 1);
    assert_eq!(copies(store.as_ref()), ["Untitled-1-1"]);
}

/// Issue #367 where the store can tell a paused app from a gone one (the browser's Web Locks): the
/// paused app's copies are never taken, however old its heartbeat.
#[test]
fn announced_areas_stay_held_while_their_app_is_paused() {
    let store = Arc::new(MemoryStore::announcing());
    let mut a = session_in(&store);
    a.execute("file.recovery.save", &json!({})).unwrap();
    let a_file = format!("{}/Untitled-1-1", a.recovery.own_area().unwrap());
    store.set_now(1_000_000 + 3600);
    let mut b = relaunch(&store);
    assert!(offered(&mut b).is_empty());
    assert!(b.execute("file.recovery.discard", &json!({})).unwrap()["discarded"].as_array().unwrap().is_empty());
    assert_eq!(restored(b.execute("file.recovery.restore", &json!({})).unwrap()), 0);
    assert!(b.execute("file.recovery.discard", &json!({"file": a_file})).unwrap_err().to_string().contains("running"));
    assert_eq!(copies(store.as_ref()), ["Untitled-1-1"]);
    // A crashes: the browser releases its lock, and its copies are offered once its heartbeat is
    // stale too.
    drop(a);
    assert_eq!(offered(&mut b), ["Untitled-1"]);
    assert_eq!(restored(b.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    // B's area is announced in turn.
    let mut c = relaunch(&store);
    store.set_now(1_000_000 + 7200);
    assert!(offered(&mut c).is_empty());
}

#[test]
fn an_app_that_leaves_has_its_copies_offered_at_once() {
    for store in [MemoryStore::without_locks(), MemoryStore::announcing(), MemoryStore::default()] {
        let store = Arc::new(store);
        let mut a = session_in(&store);
        a.execute("file.recovery.save", &json!({})).unwrap();
        let mut b = relaunch(&store);
        assert!(offered(&mut b).is_empty(), "A still runs");
        // A can't go on (its page lost its graphics): its copies stay, for the next app at once.
        cmd::recovery::leave(&mut a);
        assert!(a.doc().unwrap().recovery.is_none());
        assert_eq!(copies(store.as_ref()), ["Untitled-1-1"]);
        assert_eq!(offered(&mut b), ["Untitled-1"]);
        assert_eq!(restored(b.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    }
}

/// The folder copies go to: the `recoveryFolder` preference, trimmed, when it names one, else the
/// folder the app sets; none with a store the host installed. The web build has no folders.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_folder_in_use_is_the_preference_or_the_apps() {
    let mut s = Session::new();
    assert_eq!(cmd::recovery::folder(&s), None);
    s.recovery.set_default_folder(Some("/app/recovery".into()));
    assert_eq!(cmd::recovery::folder(&s), Some(("/app/recovery".into(), false)));
    s.prefs.recovery_folder = " \t ".into();
    assert_eq!(cmd::recovery::folder(&s), Some(("/app/recovery".into(), false)));
    s.prefs.recovery_folder = "  /chosen/copies ".into();
    assert_eq!(cmd::recovery::folder(&s), Some(("/chosen/copies".into(), true)));
    s.recovery.set_store(Arc::new(MemoryStore::default()));
    assert_eq!(cmd::recovery::folder(&s), None);
}

#[test]
fn folder_areas_are_locked_by_running_apps() {
    let dir = std::env::temp_dir().join(format!("vc-recovery-locks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let folder = dir.to_string_lossy().to_string();
    let app = |dirty: bool| {
        let mut s = Session::new();
        s.prefs.recovery_folder = folder.clone();
        s.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        if dirty {
            s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
        }
        s
    };
    let mut a = app(true);
    a.execute("file.recovery.save", &json!({})).unwrap();
    let area = a.recovery.own_area().unwrap().to_string();
    assert!(dir.join(&area).join(".lock").is_file() && dir.join(&area).join("Untitled-1-1.vectorcraft").is_file());
    // The lock file is held: another app (another handle) can't take it.
    let store = FolderStore::new(&dir);
    assert!(matches!(store.lock(&area), Ok(cmd::recovery::Lock::Busy)));
    let mut b = app(false);
    assert!(offered(&mut b).is_empty());
    assert!(b.execute("file.recovery.discard", &json!({})).unwrap()["discarded"].as_array().unwrap().is_empty());
    assert!(dir.join(&area).join("Untitled-1-1.vectorcraft").is_file());
    // A crashes (its handle closes): B offers its copy, and restoring it tidies A's folder away.
    drop(a);
    assert_eq!(offered(&mut b), ["Untitled-1"]);
    b.execute("file.recovery.restore", &json!({})).unwrap();
    assert!(!dir.join(&area).exists(), "the crashed app's folder is removed");
    let mine = b.recovery.own_area().unwrap().to_string();
    assert!(dir.join(&mine).join("Untitled-1-1.vectorcraft").is_file());
    // An empty folder a crash left (no copies) is tidied by the next list.
    drop(store.lock("123-1").unwrap());
    assert!(dir.join("123-1").join(".lock").is_file());
    b.execute("file.recovery.list", &json!({})).unwrap();
    assert!(!dir.join("123-1").exists());
    // B quits with nothing unsaved: its folder goes too.
    b.execute("file.close", &json!({})).unwrap();
    b.execute("file.close", &json!({})).unwrap();
    cmd::recovery::forget_all(&mut b);
    assert!(!dir.join(&mine).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The recovery folder can be one the user keeps other folders in (the desktop): listing, restoring
/// and discarding copies, and quitting, never lock, empty or remove a folder the store didn't make,
/// even one named like an area that has a lock file of its own (#9667).
#[test]
fn folders_the_store_did_not_make_are_left_alone() {
    let dir = std::env::temp_dir().join(format!("vc-recovery-foreign-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let user = dir.join("data-tracking");
    let named = dir.join("2024-1");
    std::fs::create_dir_all(&user).unwrap();
    std::fs::create_dir_all(&named).unwrap();
    std::fs::write(user.join("data-tracking.txt"), b"mine").unwrap();
    std::fs::write(named.join("notes.json"), b"{}").unwrap();
    std::fs::write(named.join(".lock"), b"").unwrap();
    let (a, area) = saved_in(&dir);
    drop(a);
    let mut b = Session::new();
    b.prefs.recovery_folder = dir.to_string_lossy().to_string();
    assert_eq!(offered(&mut b), ["Untitled-1"], "the crashed app's copy is still offered");
    b.execute("file.recovery.restore", &json!({})).unwrap();
    b.execute("file.recovery.discard", &json!({})).unwrap();
    b.execute("file.recovery.list", &json!({})).unwrap();
    b.execute("file.close", &json!({})).unwrap();
    cmd::recovery::forget_all(&mut b);
    assert!(!dir.join(&area).exists(), "the store's own areas still go");
    assert_eq!(std::fs::read(user.join("data-tracking.txt")).unwrap(), b"mine");
    assert!(!user.join(".lock").exists(), "no lock file is made in a folder the store didn't make");
    assert!(named.join("notes.json").is_file() && named.join(".lock").is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Recovery listing is the desktop startup action. Unmarked originals stay byte-for-byte intact
/// through named and bulk commands, including legitimate old drafts with separate image entries.
#[test]
fn unmarked_recovery_areas_are_copy_only() {
    let scratch = crate::tests_links::Folder::new("legacy-recovery-copy-only");
    let root = std::path::Path::new(&scratch.0);
    for name in ["1x", "2x", "123-1"] {
        std::fs::create_dir(root.join(name)).unwrap();
        std::fs::write(root.join(name).join("sentinel.txt"), b"not recovery").unwrap();
    }
    let ordinary = root.join("123-1/drawing.vectorcraft");
    let lock = root.join("123-1/.lock");
    std::fs::write(&lock, b"unrelated lock").unwrap();
    let (mut original, _) = session();
    original.execute("file.saveAs", &json!({"path":ordinary})).unwrap();
    let (mut old, area) = saved_in(root);
    let blob = crate::tests_links::png(1, 1, [20, 40, 60]);
    Arc::make_mut(&mut old.doc_mut().unwrap().doc).images.insert("legacy".into(), vectorcraft_doc::ImageBlob::new("image/png", blob.clone()));
    old.execute("file.recovery.save", &json!({})).unwrap();
    let legacy = root.join(&area);
    std::fs::remove_file(legacy.join(".vectorcraft-recovery-area")).unwrap();
    let details = legacy.join("Untitled-1-1.json");
    let mut meta: serde_json::Value = serde_json::from_slice(&std::fs::read(&details).unwrap()).unwrap();
    meta["path"] = json!(&ordinary);
    std::fs::write(&details, serde_json::to_vec(&meta).unwrap()).unwrap();
    let inventory = |p: &std::path::Path| -> std::collections::BTreeMap<_, _> {
        std::fs::read_dir(p)
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                (e.file_name(), std::fs::read(e.path()).unwrap())
            })
            .collect()
    };

    let user_files = inventory(ordinary.parent().unwrap());
    let mut next = Session::new();
    next.prefs.recovery_folder = root.to_string_lossy().into_owned();
    let old_id = format!("{area}/Untitled-1-1");
    let listed = next.execute("file.recovery.list", &json!({})).unwrap();
    assert!(listed["copies"].as_array().unwrap().iter().any(|row| row["file"] == old_id && row["running"] == true));
    drop(old);
    // Reproduce the released on-disk layout: no receipts, an empty ordinary lock, and the
    // document, its JSON and the image named in that JSON. Hold the lock as an old process would.
    for e in std::fs::read_dir(&legacy).unwrap().flatten() {
        if e.file_name().to_string_lossy().starts_with(".vc-") {
            std::fs::remove_file(e.path()).unwrap();
        }
    }
    let path = legacy.join(".lock");
    std::fs::write(&path, b"").unwrap();
    let old_files = inventory(&legacy);
    assert_eq!(old_files.len(), 4);
    assert!(old_files.keys().any(|name| name.to_string_lossy().ends_with(".blob")));
    let live = std::fs::OpenOptions::new().read(true).write(true).open(path).unwrap();
    live.try_lock().unwrap();
    assert!(offered(&mut next).is_empty());
    assert_eq!(restored(next.execute("file.recovery.restore", &json!({})).unwrap()), 0);
    drop(live);
    for name in ["1x", "2x"] {
        assert_eq!(std::fs::read(root.join(name).join("sentinel.txt")).unwrap(), b"not recovery");
        assert!(!root.join(name).join(".lock").exists());
    }
    assert!(next.execute("file.recovery.discard", &json!({"file":"123-1/drawing"})).is_err(), "an ordinary native document must not be discarded");
    assert!(next.execute("file.recovery.discard", &json!({"file":old_id})).is_err(), "a legacy draft must not be discarded");
    assert_eq!(next.execute("file.recovery.discard", &json!({})).unwrap()["discarded"], json!([]));
    assert_eq!(restored(next.execute("file.recovery.restore", &json!({"file":old_id})).unwrap()), 1);
    assert_eq!(next.doc().unwrap().doc.images["legacy"].bytes.as_slice(), blob.as_slice());
    assert!(next.doc().unwrap().path.is_none(), "Save must not overwrite the unverified legacy original");
    assert_eq!(inventory(&legacy), old_files);
    let mut bulk = Session::new();
    bulk.prefs.recovery_folder = root.to_string_lossy().into_owned();
    assert_eq!(restored(bulk.execute("file.recovery.restore", &json!({})).unwrap()), 1, "not the ordinary drawing");
    cmd::recovery::forget_all(&mut bulk);
    cmd::recovery::forget_all(&mut next);
    assert_eq!(inventory(&legacy), old_files);
    assert_eq!(inventory(ordinary.parent().unwrap()), user_files);
}

/// Retirement cannot drop the only proof of ownership when a draft and its resources survive.
#[test]
fn populated_area_cannot_be_retired() {
    let scratch = crate::tests_links::Folder::new("recovery-incomplete-retirement");
    let root = std::path::Path::new(&scratch.0);
    let (mut old, area) = saved_in(root);
    Arc::make_mut(&mut old.doc_mut().unwrap().doc)
        .images
        .insert("carried".into(), vectorcraft_doc::ImageBlob::new("image/png", crate::tests_links::png(1, 1, [20, 40, 60])));
    old.execute("file.recovery.save", &json!({})).unwrap();
    let store = FolderStore::new(root);
    // Simulate retirement being reached with files still present after a failed list/unlink.
    drop(old);
    let cmd::recovery::Lock::Held(hold) = store.lock(&area).unwrap() else { panic!("expected a held area") };
    assert!(store.retire(&area, Some(hold.as_ref())).unwrap().is_none());
    assert!(root.join(&area).join(".vectorcraft-recovery-area").is_file());
    assert!(root.join(&area).join(".lock").is_file());
    drop(hold);
    let mut next = Session::new();
    next.prefs.recovery_folder = root.to_string_lossy().into_owned();
    assert_eq!(offered(&mut next), ["Untitled-1"]);
    assert_eq!(restored(next.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    assert_eq!(next.doc().unwrap().doc.images["carried"].bytes.as_slice(), crate::tests_links::png(1, 1, [20, 40, 60]));
}

/// A folder the store made holds the copies it wrote, but a user or another app can drop other files
/// in it. Quitting, a later launch and Discard remove only entries named as the store names its own,
/// and an area that still holds anything else is kept, so those files are never deleted (#9667).
#[cfg(unix)]
#[test]
fn cleanup_removes_only_entries_the_store_wrote() {
    let scratch = crate::tests_links::Folder::new("recovery-owned-entries");
    let root = std::path::Path::new(&scratch.0);
    let (mut current, area) = saved_in(root);
    Arc::make_mut(&mut current.doc_mut().unwrap().doc)
        .images
        .insert("carried".into(), vectorcraft_doc::ImageBlob::new("image/png", crate::tests_links::png(1, 1, [9, 8, 7])));
    current.execute("file.recovery.save", &json!({})).unwrap();
    let owner = root.join(&area);
    let names = || {
        let mut v: Vec<String> = std::fs::read_dir(&owner).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    };
    let written = names();
    assert!(
        written.iter().any(|n| n.ends_with(".vectorcraft"))
            && written.iter().any(|n| n.ends_with(".json"))
            && written.iter().any(|n| n.ends_with(".blob"))
    );
    // Names that look a little like the store's own, and ones that look nothing like them.
    let foreign: [(&str, &[u8]); 5] =
        [("notes.txt", b"a note"), ("notes.json", b"{}"), ("photo.blob", b"pixels"), ("img-1.blob", b"not a store image"), ("keeps-me", b"x")];
    for (name, bytes) in foreign {
        std::fs::write(owner.join(name), bytes).unwrap();
    }
    let kept = |names: &[String]| {
        for (name, bytes) in foreign {
            assert_eq!(std::fs::read(owner.join(name)).unwrap(), bytes, "{name} must keep its bytes");
            assert!(names.iter().any(|n| n == name), "{name} must still be listed");
        }
    };
    // Quitting with nothing unsaved removes its own entries and nothing else.
    cmd::recovery::forget_all(&mut current);
    assert!(owner.is_dir(), "the folder that still holds files the store did not write must not be removed");
    let left = names();
    kept(&left);
    let mut expected: Vec<String> = foreign.iter().map(|(n, _)| n.to_string()).chain([".lock".into(), ".vectorcraft-recovery-area".into()]).collect();
    expected.sort();
    assert_eq!(left, expected, "the store's own copy, details and image went; the rest and the proof of ownership stayed");
    // A later launch, and Discard, leave the area alone: it holds files the store did not write.
    let mut next = other_app(root);
    next.execute("file.recovery.list", &json!({})).unwrap();
    next.execute("file.recovery.discard", &json!({})).unwrap();
    cmd::recovery::forget_all(&mut next);
    assert_eq!(names(), expected);
    kept(&names());
}

/// A legacy copy is restored under a name the store gives its own copies, so the area it lands in
/// cleans up after the document and its details like any other (#9667).
#[cfg(unix)]
#[test]
fn a_restored_legacy_copy_is_named_the_way_the_store_names_its_own() {
    let scratch = crate::tests_links::Folder::new("recovery-legacy-restore-name");
    let root = std::path::Path::new(&scratch.0);
    std::fs::create_dir(root.join("123-1")).unwrap();
    std::fs::write(root.join("123-1/.lock"), b"").unwrap();
    let (mut original, _) = session();
    original.execute("file.saveAs", &json!({"path": root.join("123-1/drawing-1.vectorcraft")})).unwrap();
    let mut next = other_app(root);
    assert_eq!(restored(next.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    let own = root.join(next.recovery.own_area().unwrap());
    let mut names: Vec<String> = std::fs::read_dir(&own).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names.iter().filter(|n| n.starts_with(".vc-")).count(), 2);
    names.retain(|n| !n.starts_with(".vc-"));
    assert_eq!(names, [".lock", ".vectorcraft-recovery-area", "drawing-1-1.json", "drawing-1-1.vectorcraft"]);
    // Quitting with the restored document saved or closed takes the area away with it.
    next.execute("file.close", &json!({})).unwrap();
    cmd::recovery::forget_all(&mut next);
    assert!(!own.exists());
}

/// Saving a recovery copy sweeps the images no copy names any more, but only entries named as the
/// store names its own images: a file of another name in the folder is left alone (#9667).
#[cfg(unix)]
#[test]
fn a_recovery_save_sweeps_only_images_the_store_wrote() {
    let scratch = crate::tests_links::Folder::new("recovery-sweep-owned");
    let root = std::path::Path::new(&scratch.0);
    let (mut current, area) = saved_in(root);
    let owner = root.join(&area);
    let orphan = "img-0123456789abcdef0123456789abcdef-3.blob";
    FolderStore::new(root).write(&format!("{area}/{orphan}"), b"old").unwrap();
    let foreign = "img-0123456789abcdef0123456789abcdef-4.blob";
    for (name, bytes) in [(foreign, &b"mine"[..]), ("photo.blob", b"pixels"), ("img-1.blob", b"not a store image")] {
        std::fs::write(owner.join(name), bytes).unwrap();
    }
    current.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 5, "height": 5})).unwrap();
    current.execute("file.recovery.save", &json!({})).unwrap();
    assert!(!owner.join(orphan).exists(), "an image no copy names goes");
    assert_eq!(std::fs::read(owner.join(foreign)).unwrap(), b"mine");
    assert_eq!(std::fs::read(owner.join("photo.blob")).unwrap(), b"pixels");
    assert_eq!(std::fs::read(owner.join("img-1.blob")).unwrap(), b"not a store image");
}

/// The marker is checked within a fixed budget: a file of any other size does not
/// mark the folder, and neither does a link to a file that holds the marker's text (#9667).
#[cfg(unix)]
#[test]
fn a_marker_of_another_size_or_a_link_does_not_mark_a_folder() {
    let scratch = crate::tests_links::Folder::new("recovery-marker-budget");
    let root = std::path::Path::new(&scratch.0);
    let store = FolderStore::new(root);
    store.write("1-1/Untitled-1-1.vectorcraft", b"copy").unwrap();
    assert!(store.made("1-1"), "the store's own marker marks its folder");
    let mark = root.join("1-1/.vectorcraft-recovery-area");
    let text = std::fs::read(&mark).unwrap();
    // The same text followed by a sparse gigabyte: only a fixed prefix can be read.
    std::fs::OpenOptions::new().write(true).open(&mark).unwrap().set_len(text.len() as u64 + (1 << 30)).unwrap();
    assert!(!store.made("1-1"));
    // The right text behind a link.
    std::fs::remove_file(&mark).unwrap();
    std::fs::write(root.join("elsewhere"), &text).unwrap();
    std::os::unix::fs::symlink(root.join("elsewhere"), &mark).unwrap();
    assert!(!store.made("1-1"));
    // And the genuine marker again.
    std::fs::remove_file(&mark).unwrap();
    std::fs::write(&mark, &text).unwrap();
    assert!(store.made("1-1"));
}

/// A genuine owned area must remain recoverable after a failed listing or a failed draft unlink.
#[cfg(unix)]
#[test]
fn cleanup_failures_keep_the_complete_recovery_payload() {
    use std::os::unix::fs::PermissionsExt as _;
    if rustix::process::geteuid().is_root() {
        return;
    }
    for mode in [0o300, 0o500] {
        let scratch = crate::tests_links::Folder::new("recovery-cleanup-failure");
        let root = &scratch.0;
        let (mut current, area) = saved_in(root);
        let owner = root.join(&area);
        Arc::make_mut(&mut current.doc_mut().unwrap().doc)
            .images
            .insert("carried".into(), vectorcraft_doc::ImageBlob::new("image/png", crate::tests_links::png(1, 1, [10, 20, 30])));
        current.execute("file.recovery.save", &json!({})).unwrap();
        let inventory = || {
            std::fs::read_dir(&owner)
                .unwrap()
                .map(|e| {
                    let e = e.unwrap();
                    (e.file_name(), std::fs::read(e.path()).unwrap())
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let before = inventory();
        assert!(before.keys().any(|name| name.to_string_lossy().ends_with(".blob")));
        std::fs::set_permissions(&owner, std::fs::Permissions::from_mode(mode)).unwrap();
        cmd::recovery::forget_all(&mut current);
        std::fs::set_permissions(&owner, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(inventory(), before, "mode {mode:o}");
        let mut next = other_app(root);
        assert_eq!(offered(&mut next), ["Untitled-1"]);
        assert_eq!(restored(next.execute("file.recovery.restore", &json!({})).unwrap()), 1);
        assert_eq!(next.doc().unwrap().doc.images["carried"].bytes.as_slice(), crate::tests_links::png(1, 1, [10, 20, 30]));
        assert!(!owner.exists(), "complete cleanup still reclaims the now-empty owned area");
    }
}

/// The copies are unsaved documents: on Unix the folders the store makes are owner-only, and a
/// store folder that already exists (one picked in Preferences) keeps its mode.
#[cfg(unix)]
#[test]
fn the_folder_store_makes_owner_only_folders() {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let base = std::env::temp_dir().join(format!("vc-recovery-modes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    // A store folder that doesn't exist yet is made with the first copy, owner-only like its area.
    let new = base.join("new");
    let store = FolderStore::new(&new);
    store.write("1-1/Untitled-1-1.vectorcraft", b"copy").unwrap();
    assert_eq!(mode(&new), 0o700);
    assert_eq!(mode(&new.join("1-1")), 0o700);
    assert!(matches!(store.lock("1-2"), Ok(cmd::recovery::Lock::Held(_))));
    assert_eq!(mode(&new.join("1-2")), 0o700);
    // A folder that already exists keeps its mode; the area made inside it is owner-only.
    let picked = base.join("picked");
    std::fs::create_dir_all(&picked).unwrap();
    std::fs::set_permissions(&picked, std::fs::Permissions::from_mode(0o755)).unwrap();
    FolderStore::new(&picked).write("2-1/Untitled-1-1.vectorcraft", b"copy").unwrap();
    assert_eq!(mode(&picked), 0o755);
    assert_eq!(mode(&picked.join("2-1")), 0o700);
    let _ = std::fs::remove_dir_all(&base);
}

/// An entry that is a link (the copy's metadata names it) is not followed out of the store.
#[cfg(unix)]
#[test]
fn the_folder_store_reads_no_linked_entries() {
    let base = std::env::temp_dir().join(format!("vc-recovery-links-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let store = FolderStore::new(&base);
    store.write("1-1/Untitled-1-1.vectorcraft", b"copy").unwrap();
    std::fs::write(base.join("outside"), b"private").unwrap();
    std::os::unix::fs::symlink(base.join("outside"), base.join("1-1").join("img")).unwrap();
    assert_eq!(store.read("1-1/Untitled-1-1.vectorcraft").unwrap(), b"copy");
    assert!(store.read("1-1/img").is_err());
    let _ = std::fs::remove_dir_all(&base);
}

/// A write to an entry that is a link (the copy's metadata names it) must not follow it out of the
/// store: the file behind the link keeps its bytes.
#[cfg(unix)]
#[test]
fn the_folder_store_writes_no_linked_entries() {
    let base = std::env::temp_dir().join(format!("vc-recovery-write-links-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let store = FolderStore::new(&base);
    store.write("1-1/Untitled-1-1.vectorcraft", b"copy").unwrap();
    std::fs::write(base.join("outside"), b"private").unwrap();
    std::os::unix::fs::symlink(base.join("outside"), base.join("1-1").join("img")).unwrap();
    assert!(store.write("1-1/img", b"copy").is_err());
    assert_eq!(std::fs::read(base.join("outside")).unwrap(), b"private");
    let _ = std::fs::remove_dir_all(&base);
}

/// A file where a folder of the store's path should be: the error names that file, not the area
/// folder or the copy below it, for a write, a lock, a read, a listing, a removal and a recovery
/// save.
#[cfg(unix)]
#[test]
fn folder_errors_name_a_file_in_the_way() {
    let base = std::env::temp_dir().join(format!("vc-recovery-file-in-way-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let file = base.join("file");
    std::fs::write(&file, b"").unwrap();
    let folder = file.join("recovery");
    let store = FolderStore::new(&folder);
    let mut s = Session::new();
    s.prefs.recovery_folder = folder.to_string_lossy().to_string();
    s.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    let errors = [
        ("write", store.write("1-1/Untitled-1-1.vectorcraft", b"copy").err()),
        ("lock", store.lock("1-2").err()),
        ("read", store.read("1-1/Untitled-1-1.vectorcraft").err()),
        ("list", store.list().err()),
        ("remove", store.remove("1-1/Untitled-1-1.vectorcraft").err()),
        ("save", s.execute("file.recovery.save", &json!({})).err().map(|e| e.to_string())),
    ];
    let _ = std::fs::remove_dir_all(&base);
    let named = format!("{} is not a folder: ", file.display());
    let wrong: Vec<_> = errors.iter().filter(|(_, e)| !e.as_deref().is_some_and(|e| e.contains(&named))).collect();
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// A folder of the store's path that is missing and can't be made: a write or a lock names it as
/// the folder it couldn't make, and a read names it as missing. An area folder that can't be made
/// in a store folder that is there is named the same way.
#[cfg(unix)]
#[test]
fn folder_errors_name_a_missing_folder_that_cannot_be_made() {
    use std::os::unix::fs::PermissionsExt as _;
    let base = std::env::temp_dir().join(format!("vc-recovery-missing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let closed = base.join("closed");
    std::fs::create_dir_all(&closed).unwrap();
    std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o500)).unwrap();
    let gone = closed.join("gone");
    let store = FolderStore::new(gone.join("recovery"));
    let unmade = format!("couldn't make {}: ", gone.display());
    let area = FolderStore::new(&closed).write("1-1/Untitled-1-1.vectorcraft", b"copy").err();
    let errors = [
        ("write", store.write("1-1/Untitled-1-1.vectorcraft", b"copy").err(), unmade.clone()),
        ("lock", store.lock("1-2").err(), unmade),
        ("read", store.read("1-1/Untitled-1-1.vectorcraft").err(), format!("{} is missing", gone.display())),
        ("area", area, format!("couldn't make {}: ", closed.join("1-1").display())),
    ];
    std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o700)).unwrap();
    let _ = std::fs::remove_dir_all(&base);
    // An account that can write anywhere (root) makes the folders, so the test has nothing to check.
    if errors[0].1.is_none() {
        return;
    }
    let wrong: Vec<_> = errors.iter().filter(|(_, e, named)| !e.as_deref().is_some_and(|e| e.starts_with(named.as_str()))).collect();
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// When every folder on the way is there, an error names the folder it happened on.
#[cfg(unix)]
#[test]
fn folder_errors_name_the_folder_when_every_folder_is_there() {
    use std::os::unix::fs::PermissionsExt as _;
    let base = std::env::temp_dir().join(format!("vc-recovery-unreadable-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let unreadable = base.join("unreadable");
    std::fs::create_dir_all(&unreadable).unwrap();
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o300)).unwrap();
    let listed = FolderStore::new(&unreadable).list();
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let _ = std::fs::remove_dir_all(&base);
    // An account that can read any folder (root) lists it, so the test has nothing to check.
    let Err(err) = listed else { return };
    assert!(err.starts_with(&format!("{}: ", unreadable.display())), "{err}");
}

/// A store in memory that notes each removal of an area (its lock file and folder, then its empty
/// folder) and whether the area was still held then.
#[derive(Default)]
struct Tidying {
    inner: MemoryStore,
    removals: std::sync::Mutex<Vec<(&'static str, bool)>>,
}

impl Tidying {
    fn note(&self, what: &'static str, area: &str) {
        let held = matches!(self.inner.lock(area), Ok(cmd::recovery::Lock::Busy));
        self.removals.lock().unwrap().push((what, held));
    }
}

impl RecoveryStore for Tidying {
    fn list(&self) -> std::result::Result<Vec<String>, String> {
        self.inner.list()
    }
    fn read(&self, name: &str) -> std::result::Result<Vec<u8>, String> {
        self.inner.read(name)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> std::result::Result<(), String> {
        self.inner.write(name, bytes)
    }
    fn remove(&self, name: &str) -> std::result::Result<(), String> {
        self.inner.remove(name)
    }
    fn location(&self) -> String {
        self.inner.location()
    }
    fn lock(&self, area: &str) -> std::result::Result<cmd::recovery::Lock, String> {
        self.inner.lock(area)
    }
    fn remove_area(&self, area: &str) {
        self.note("area", area);
    }
    fn remove_empty_area(&self, area: &str) {
        self.note("empty folder", area);
    }
    fn now(&self) -> Option<i64> {
        self.inner.now()
    }
}

/// An app tidying an area away (a crashed app's, or its own when it quits) removes it while it
/// still holds it, so another app taking a new area of that name can't lock it in between. Once it
/// let the area go, it removes the folder again if that is empty.
#[test]
fn areas_are_removed_while_still_held() {
    let store = Arc::new(Tidying::default());
    let app = || {
        let mut s = Session::new();
        s.recovery.set_store(store.clone());
        s.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
        s
    };
    let mut a = app();
    a.execute("file.recovery.save", &json!({})).unwrap();
    drop(a);
    let mut b = app();
    assert_eq!(b.execute("file.recovery.discard", &json!({})).unwrap()["discarded"].as_array().unwrap().len(), 1);
    b.execute("file.recovery.save", &json!({})).unwrap();
    b.execute("file.close", &json!({})).unwrap();
    cmd::recovery::forget_all(&mut b);
    let tidy = [("area", true), ("empty folder", false)];
    assert_eq!(*store.removals.lock().unwrap(), [tidy, tidy].concat(), "discard's tidy, then quitting");
}

/// A session keeping its copies in folder `dir`, with one modified document whose copy is written.
fn saved_in(dir: &std::path::Path) -> (Session, String) {
    let mut s = Session::new();
    s.prefs.recovery_folder = dir.to_string_lossy().to_string();
    s.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    s.execute("file.recovery.save", &json!({})).unwrap();
    let area = s.recovery.own_area().unwrap().to_string();
    (s, area)
}

/// The area's lock file was removed while its app runs: the next recovery save locks the area
/// again, so another app neither offers nor discards its copy.
#[cfg(unix)]
#[test]
fn a_recovery_save_locks_the_area_again_when_its_lock_file_was_removed() {
    use cmd::recovery::Lock;
    let dir = std::env::temp_dir().join(format!("vc-recovery-relock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut a, area) = saved_in(&dir);
    std::fs::remove_file(dir.join(&area).join(".lock")).unwrap();
    a.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(a.recovery.own_area(), Some(area.as_str()));
    let mut b = other_app(&dir);
    assert!(offered(&mut b).is_empty());
    assert!(b.execute("file.recovery.discard", &json!({})).unwrap()["discarded"].as_array().unwrap().is_empty());
    assert!(dir.join(&area).join("Untitled-1-1.vectorcraft").is_file());
    assert!(matches!(FolderStore::new(&dir).lock(&area), Ok(Lock::Busy)));
    drop(a);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The whole area was removed while its app runs: the next recovery save makes it again, locked,
/// with the copy written again.
#[cfg(unix)]
#[test]
fn a_recovery_save_makes_the_area_again_when_it_was_removed() {
    use cmd::recovery::Lock;
    let dir = std::env::temp_dir().join(format!("vc-recovery-remade-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut a, area) = saved_in(&dir);
    std::fs::remove_dir_all(dir.join(&area)).unwrap();
    let r = a.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(r["saved"][0]["file"], format!("{area}/Untitled-1-1").as_str(), "{r}");
    assert!(dir.join(&area).join("Untitled-1-1.vectorcraft").is_file());
    assert!(matches!(FolderStore::new(&dir).lock(&area), Ok(Lock::Busy)));
    assert!(offered(&mut other_app(&dir)).is_empty());
    drop(a);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Another app locked the area after its lock file was removed: the next heartbeat takes a new
/// area, and the document is to be copied again there. Its copy in the old area stays until then.
#[cfg(unix)]
#[test]
fn an_area_another_app_locked_meanwhile_is_left_for_a_new_one() {
    use cmd::recovery::Lock;
    let dir = std::env::temp_dir().join(format!("vc-recovery-moved-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut a, area) = saved_in(&dir);
    std::fs::remove_file(dir.join(&area).join(".lock")).unwrap();
    let store = FolderStore::new(&dir);
    let Ok(Lock::Held(other)) = store.lock(&area) else { panic!("the other app locks the area") };
    let uid = a.doc().unwrap().uid;
    assert_eq!(cmd::recovery::heartbeat(&mut a), [uid]);
    let mine = a.recovery.own_area().unwrap().to_string();
    assert_ne!(mine, area);
    assert!(a.doc().unwrap().recovery.is_none());
    assert!(dir.join(&area).join("Untitled-1-1.vectorcraft").is_file(), "kept until the new copy is written");
    let r = a.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(r["saved"][0]["file"], format!("{mine}/Untitled-1-1").as_str(), "{r}");
    let left = dir.join(&area).join("Untitled-1-1.vectorcraft");
    assert!(left.is_file(), "do not remove a copy while another app holds its area");
    assert!(matches!(store.lock(&mine), Ok(Lock::Busy)));
    drop(other);
    cmd::recovery::heartbeat(&mut a);
    assert!(!left.exists(), "retry once the old area can be held safely");
    assert!(offered(&mut other_app(&dir)).is_empty());
    drop(a);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A background save prepared before losing the lock must not overwrite the old crash copy.
/// The heartbeat saves it in the new area and later retires the old copy under its lock.
#[cfg(unix)]
#[test]
fn a_background_copy_does_not_write_into_an_area_it_no_longer_holds() {
    use cmd::recovery::Lock;
    let dir = std::env::temp_dir().join(format!("vc-recovery-inflight-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut a, area) = saved_in(&dir);
    a.execute("shape.ellipse", &json!({"x": 10, "y": 10, "width": 5, "height": 5})).unwrap();
    let store: Arc<dyn RecoveryStore> = Arc::new(FolderStore::new(&dir));
    let (jobs, _) = cmd::recovery::jobs(&mut a, &store).unwrap();
    assert_eq!(jobs.len(), 1);
    std::fs::remove_file(dir.join(&area).join(".lock")).unwrap();
    let Ok(Lock::Held(other)) = store.lock(&area) else { panic!("the other app locks the area") };
    cmd::recovery::heartbeat(&mut a);
    let old = dir.join(&area).join("Untitled-1-1.vectorcraft");
    let original = std::fs::read(&old).unwrap();
    for j in jobs {
        assert!(j.write().unwrap_err().contains("owned and held"));
    }
    assert!(a.doc().unwrap().recovery.is_none());
    assert_eq!(std::fs::read(&old).unwrap(), original);
    let uid = a.doc().unwrap().uid;
    assert_eq!(cmd::recovery::heartbeat(&mut a), [uid], "the next heartbeat has it copied again");
    let r = a.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(r["saved"].as_array().unwrap().len(), 1, "{r}");
    assert!(old.is_file());
    drop(other);
    assert!(cmd::recovery::heartbeat(&mut a).is_empty());
    assert!(!old.exists());
    assert!(offered(&mut other_app(&dir)).is_empty());
    drop(a);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Another app locked the area meanwhile and the document is unchanged since its copy: the next
/// recovery save still writes the copy, in the new area.
#[cfg(unix)]
#[test]
fn a_recovery_save_copies_unchanged_documents_into_the_new_area() {
    use cmd::recovery::Lock;
    let dir = std::env::temp_dir().join(format!("vc-recovery-unchanged-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut a, area) = saved_in(&dir);
    std::fs::remove_file(dir.join(&area).join(".lock")).unwrap();
    let Ok(Lock::Held(other)) = FolderStore::new(&dir).lock(&area) else { panic!("the other app locks the area") };
    let r = a.execute("file.recovery.save", &json!({})).unwrap();
    let mine = a.recovery.own_area().unwrap().to_string();
    assert_ne!(mine, area);
    assert_eq!(r["saved"][0]["file"], format!("{mine}/Untitled-1-1").as_str(), "{r}");
    assert!(dir.join(&mine).join("Untitled-1-1.vectorcraft").exists());
    let left = dir.join(&area).join("Untitled-1-1.vectorcraft");
    assert!(left.is_file());
    drop(other);
    cmd::recovery::heartbeat(&mut a);
    assert!(!left.exists());
    drop(a);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A copy left under another instance's lock waits for that lock after save, revert or close.
/// On quit it is left recoverable instead of being deleted without the lock.
#[cfg(unix)]
#[test]
fn copies_left_behind_go_when_their_document_is_saved_reverted_or_closed() {
    use cmd::recovery::Lock;
    let base = std::env::temp_dir().join(format!("vc-recovery-leftgo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dir = base.join("recovery");
    let path = base.join("doc.vectorcraft").to_string_lossy().to_string();
    let left = |area: &str| std::fs::read_dir(dir.join(area)).unwrap().flatten().any(|e| e.path().extension().is_some_and(|x| x == "vectorcraft"));
    for how in ["save", "revert", "close", "quit"] {
        let (mut a, _) = saved_in(&dir);
        a.execute("document.save", &json!({"path": path})).unwrap();
        a.execute("shape.ellipse", &json!({"x": 10, "y": 10, "width": 5, "height": 5})).unwrap();
        a.execute("file.recovery.save", &json!({})).unwrap();
        let area = a.recovery.own_area().unwrap().to_string();
        std::fs::remove_file(dir.join(&area).join(".lock")).unwrap();
        let Ok(Lock::Held(other)) = FolderStore::new(&dir).lock(&area) else { panic!("the other app locks the area") };
        cmd::recovery::heartbeat(&mut a);
        assert!(left(&area), "{how}");
        match how {
            "save" => a.execute("document.save", &json!({"path": path})).map(drop).unwrap(),
            "revert" => a.execute("file.revert", &json!({})).map(drop).unwrap(),
            "close" => a.execute("file.close", &json!({})).map(drop).unwrap(),
            _ => cmd::recovery::forget_all(&mut a),
        }
        assert!(left(&area), "{how}: preserve a copy if another app holds its area");
        drop(other);
        if how == "quit" {
            assert_eq!(offered(&mut other_app(&dir)).len(), 1);
        } else {
            cmd::recovery::heartbeat(&mut a);
            assert!(!left(&area), "{how}: retry after unlock");
        }
        drop(a);
    }
    let _ = std::fs::remove_dir_all(&base);
}

/// The lock file was removed: the next heartbeat locks the area again, before any recovery save.
#[cfg(unix)]
#[test]
fn a_heartbeat_locks_the_area_again_when_its_lock_file_was_removed() {
    use cmd::recovery::Lock;
    let dir = std::env::temp_dir().join(format!("vc-recovery-beatlock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut a, area) = saved_in(&dir);
    std::fs::remove_file(dir.join(&area).join(".lock")).unwrap();
    assert!(cmd::recovery::heartbeat(&mut a).is_empty(), "the copy is still there");
    assert_eq!(a.recovery.own_area(), Some(area.as_str()));
    assert!(matches!(FolderStore::new(&dir).lock(&area), Ok(Lock::Busy)));
    assert!(offered(&mut other_app(&dir)).is_empty());
    drop(a);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The lock file was removed and can't be made again (the area folder can't be written to now):
/// the session takes a new area and writes its copy there.
#[cfg(unix)]
#[test]
fn an_area_whose_lock_file_cannot_be_made_again_is_left_for_a_new_one() {
    use std::os::unix::fs::PermissionsExt as _;

    use cmd::recovery::Lock;
    // Permissions don't stop the superuser.
    if rustix::process::geteuid().is_root() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("vc-recovery-readonly-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut a, area) = saved_in(&dir);
    std::fs::remove_file(dir.join(&area).join(".lock")).unwrap();
    std::fs::set_permissions(dir.join(&area), std::fs::Permissions::from_mode(0o500)).unwrap();
    let r = a.execute("file.recovery.save", &json!({})).unwrap();
    let mine = a.recovery.own_area().unwrap().to_string();
    assert_ne!(mine, area);
    assert_eq!(r["saved"][0]["file"], format!("{mine}/Untitled-1-1").as_str(), "{r}");
    assert!(matches!(FolderStore::new(&dir).lock(&mine), Ok(Lock::Busy)));
    std::fs::set_permissions(dir.join(&area), std::fs::Permissions::from_mode(0o700)).unwrap();
    drop(a);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A copy left behind that can't be removed when its document is saved (its area can't be written
/// to now) stays the session's own: it isn't offered here, and a later heartbeat removes it.
#[cfg(unix)]
#[test]
fn a_copy_left_behind_that_cannot_be_removed_yet_stays_the_sessions_own() {
    use std::os::unix::fs::PermissionsExt as _;

    use cmd::recovery::Lock;
    // Permissions don't stop the superuser.
    if rustix::process::geteuid().is_root() {
        return;
    }
    let base = std::env::temp_dir().join(format!("vc-recovery-leftstuck-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dir = base.join("recovery");
    let path = base.join("doc.vectorcraft").to_string_lossy().to_string();
    let (mut a, area) = saved_in(&dir);
    std::fs::remove_file(dir.join(&area).join(".lock")).unwrap();
    let Ok(Lock::Held(other)) = FolderStore::new(&dir).lock(&area) else { panic!("the other app locks the area") };
    cmd::recovery::heartbeat(&mut a);
    std::fs::set_permissions(dir.join(&area), std::fs::Permissions::from_mode(0o500)).unwrap();
    a.execute("document.save", &json!({"path": path})).unwrap();
    std::fs::set_permissions(dir.join(&area), std::fs::Permissions::from_mode(0o700)).unwrap();
    let copy = dir.join(&area).join("Untitled-1-1.vectorcraft");
    assert!(copy.is_file());
    drop(other);
    assert!(offered(&mut a).is_empty());
    cmd::recovery::heartbeat(&mut a);
    assert!(!copy.exists());
    drop(a);
    let _ = std::fs::remove_dir_all(&base);
}

/// A copy left in an area the session had to leave is still the session's own after the app that
/// locked that area is gone: the session neither offers nor discards it.
#[cfg(unix)]
#[test]
fn a_copy_left_behind_is_not_offered_by_its_own_app() {
    use cmd::recovery::Lock;
    let dir = std::env::temp_dir().join(format!("vc-recovery-leftmine-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut a, area) = saved_in(&dir);
    std::fs::remove_file(dir.join(&area).join(".lock")).unwrap();
    let Ok(Lock::Held(other)) = FolderStore::new(&dir).lock(&area) else { panic!("the other app locks the area") };
    cmd::recovery::heartbeat(&mut a);
    drop(other);
    assert!(offered(&mut a).is_empty());
    let r = a.execute("file.recovery.discard", &json!({})).unwrap();
    assert!(r["discarded"].as_array().unwrap().is_empty(), "{r}");
    assert!(a.execute("file.recovery.discard", &json!({"file": format!("{area}/Untitled-1-1")})).is_err());
    assert!(dir.join(&area).join("Untitled-1-1.vectorcraft").is_file());
    drop(a);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A copy left in an area the session had to leave is not another app's to offer, restore or
/// discard while the session runs, even after the app that locked that area let it go: an entry in
/// the session's new area says it keeps it. Once the copy is written again in the new area, the
/// entry goes; after a crash before that, the copy is offered.
#[cfg(unix)]
#[test]
fn a_copy_left_behind_is_not_offered_by_another_app_while_its_app_runs() {
    use cmd::recovery::Lock;
    let dir = std::env::temp_dir().join(format!("vc-recovery-leftother-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let left_behind = |area: &str| dir.join(area).join("Untitled-1-1.vectorcraft");
    let leave = |a: &mut Session, area: &str| {
        std::fs::remove_file(dir.join(area).join(".lock")).unwrap();
        let Ok(Lock::Held(other)) = FolderStore::new(&dir).lock(area) else { panic!("the other app locks the area") };
        cmd::recovery::heartbeat(a);
        drop(other);
        a.recovery.own_area().unwrap().to_string()
    };
    let (mut a, area) = saved_in(&dir);
    let mine = leave(&mut a, &area);
    assert_ne!(mine, area);
    assert!(dir.join(&mine).join(format!("keeps-{area}")).is_file());
    // Removed meanwhile: the next heartbeat writes it again.
    std::fs::remove_file(dir.join(&mine).join(format!("keeps-{area}"))).unwrap();
    cmd::recovery::heartbeat(&mut a);
    assert!(dir.join(&mine).join(format!("keeps-{area}")).is_file());
    let mut b = other_app(&dir);
    assert!(offered(&mut b).is_empty());
    assert_eq!(restored(b.execute("file.recovery.restore", &json!({})).unwrap()), 0);
    assert!(b.execute("file.recovery.discard", &json!({})).unwrap()["discarded"].as_array().unwrap().is_empty());
    assert!(b.execute("file.recovery.discard", &json!({"file": format!("{area}/Untitled-1-1")})).is_err());
    assert!(left_behind(&area).is_file());
    // Written again in the new area: the copy left behind and the entry go.
    a.execute("file.recovery.save", &json!({})).unwrap();
    assert!(!left_behind(&area).exists());
    assert!(!dir.join(&mine).join(format!("keeps-{area}")).exists());
    assert!(offered(&mut b).is_empty());
    drop(a);
    let _ = std::fs::remove_dir_all(&dir);
    // A crash before the copy is written again: the copy left behind is offered.
    let (mut a, area) = saved_in(&dir);
    leave(&mut a, &area);
    drop(a);
    assert_eq!(offered(&mut other_app(&dir)).len(), 1);
    assert!(left_behind(&area).is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A store in memory whose areas named `foreign-…` can't be locked by this account (as another
/// account's folder in a shared recovery folder).
#[derive(Default)]
struct ForeignAreas(MemoryStore);

impl RecoveryStore for ForeignAreas {
    fn list(&self) -> std::result::Result<Vec<String>, String> {
        self.0.list()
    }
    fn read(&self, name: &str) -> std::result::Result<Vec<u8>, String> {
        self.0.read(name)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> std::result::Result<(), String> {
        self.0.write(name, bytes)
    }
    fn remove(&self, name: &str) -> std::result::Result<(), String> {
        self.0.remove(name)
    }
    fn location(&self) -> String {
        self.0.location()
    }
    fn lock(&self, area: &str) -> std::result::Result<cmd::recovery::Lock, String> {
        if area.starts_with("foreign-") {
            return Err(format!("{area}: belongs to another account"));
        }
        self.0.lock(area)
    }
    fn now(&self) -> Option<i64> {
        self.0.now()
    }
}

/// An entry `<area>/keeps-<left area>` in an area this account can't lock keeps nothing: a crashed
/// app's copies in the left area are still offered.
#[test]
fn a_keeps_entry_in_an_area_that_cannot_be_locked_keeps_nothing() {
    let store = Arc::new(ForeignAreas::default());
    let app = || {
        let mut s = Session::new();
        s.recovery.set_store(store.clone());
        s
    };
    let mut a = app();
    a.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
    a.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    a.execute("file.recovery.save", &json!({})).unwrap();
    let area = a.recovery.own_area().unwrap().to_string();
    drop(a);
    store.write(&format!("foreign-1/keeps-{area}"), b"").unwrap();
    let mut b = app();
    assert_eq!(offered(&mut b).len(), 1);
    assert_eq!(restored(b.execute("file.recovery.restore", &json!({})).unwrap()), 1);
}

/// An entry `<area>/keeps-<left area>` in a running app's area keeps a crashed app's copies in the
/// left area until that app is gone too.
#[test]
fn a_keeps_entry_in_a_running_apps_area_keeps_the_copies() {
    let store = Arc::new(MemoryStore::default());
    let mut a = session_in(&store);
    a.execute("file.recovery.save", &json!({})).unwrap();
    let area = a.recovery.own_area().unwrap().to_string();
    drop(a);
    let mut c = session_in(&store);
    c.execute("file.recovery.save", &json!({})).unwrap();
    let keeper = c.recovery.own_area().unwrap().to_string();
    store.write(&format!("{keeper}/keeps-{area}"), b"").unwrap();
    let mut b = relaunch(&store);
    assert!(offered(&mut b).is_empty());
    assert_eq!(restored(b.execute("file.recovery.restore", &json!({})).unwrap()), 0);
    drop(c);
    assert_eq!(offered(&mut b).len(), 2);
}

/// An entry `<area>/keeps-<left area>` in a crashed app's area keeps nothing while restore or
/// discard holds that area: both crashed apps' copies are restored, and discarded.
#[test]
fn a_keeps_entry_in_a_crashed_apps_area_held_by_the_same_command_keeps_nothing() {
    let crashed = |store: &Arc<MemoryStore>| {
        let mut s = session_in(store);
        s.execute("file.recovery.save", &json!({})).unwrap();
        s.recovery.own_area().unwrap().to_string()
    };
    for cmd in ["file.recovery.restore", "file.recovery.discard"] {
        let store = Arc::new(MemoryStore::default());
        let a = crashed(&store);
        let c = crashed(&store);
        assert_ne!(a, c);
        // The area that sorts first, which the command holds first, keeps the other one's copies.
        let (first, second) = if a < c { (a, c) } else { (c, a) };
        store.write(&format!("{first}/keeps-{second}"), b"").unwrap();
        let mut b = relaunch(&store);
        assert_eq!(offered(&mut b).len(), 2);
        let r = b.execute(cmd, &json!({})).unwrap();
        let done = if cmd == "file.recovery.restore" { restored(r) } else { r["discarded"].as_array().unwrap().len() };
        assert_eq!(done, 2, "{cmd}");
    }
}

/// An entry `<area>/keeps-<left area>` in a folder whose lock file can't be opened keeps nothing.
#[cfg(unix)]
#[test]
fn a_keeps_entry_in_a_folder_whose_lock_cannot_be_checked_keeps_nothing() {
    let dir = std::env::temp_dir().join(format!("vc-recovery-keepsunlocked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (a, area) = saved_in(&dir);
    drop(a);
    std::fs::create_dir_all(dir.join("keeper").join(".lock")).unwrap();
    std::fs::write(dir.join("keeper").join(format!("keeps-{area}")), b"").unwrap();
    assert_eq!(offered(&mut other_app(&dir)).len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A complex document (Data Recovery off for those) gets no new copy after the session left its
/// area: it keeps the copy it left there, and the heartbeat asks for it only once.
#[cfg(unix)]
#[test]
fn a_complex_documents_copy_left_behind_is_asked_for_once() {
    use cmd::recovery::Lock;
    let dir = std::env::temp_dir().join(format!("vc-recovery-leftcomplex-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut a = other_app(&dir);
    let mut d = vectorcraft_doc::Document::new(1000.0, 1000.0);
    let layer = d.layers[0].id;
    for i in 0..cmd::recovery::COMPLEX_OBJECTS {
        let id = d.alloc_id();
        let r = craft_geom::Rect::new((i % 200) as f64, (i / 200) as f64, (i % 200) as f64 + 1.0, (i / 200) as f64 + 1.0);
        let n = vectorcraft_doc::Node::path(id, craft_geom::shapes::rectangle(r), vectorcraft_doc::Appearance::default_art());
        d.insert(Some(layer), i, n).unwrap();
    }
    a.add_document(d, None);
    a.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    let r = a.execute("file.recovery.save", &json!({})).unwrap();
    let copy = r["saved"][0]["file"].as_str().unwrap().to_string();
    let area = a.recovery.own_area().unwrap().to_string();
    a.prefs.recovery_off_for_complex = true;
    std::fs::remove_file(dir.join(&area).join(".lock")).unwrap();
    let Ok(Lock::Held(other)) = FolderStore::new(&dir).lock(&area) else { panic!("the other app locks the area") };
    let uid = a.doc().unwrap().uid;
    assert_eq!(cmd::recovery::heartbeat(&mut a), [uid]);
    let r = a.execute("file.recovery.save", &json!({})).unwrap();
    assert!(r["saved"].as_array().unwrap().is_empty(), "{r}");
    assert!(cmd::recovery::heartbeat(&mut a).is_empty(), "asked for once");
    assert!(dir.join(format!("{copy}.vectorcraft")).is_file(), "its copy stays");
    drop(other);
    drop(a);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Switching folders keeps the valid old draft, including a write completed before the switch.
/// A stale job that has not written yet is refused, and a late completion changes neither copy.
#[test]
fn switching_folders_preserves_valid_drafts_but_refuses_a_stale_writer() {
    let base = std::env::temp_dir().join(format!("vc-recovery-refolder-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (old, new) = (base.join("old"), base.join("new"));
    let (mut a, area) = saved_in(&old);
    a.execute("shape.ellipse", &json!({"x": 10, "y": 10, "width": 5, "height": 5})).unwrap();
    let store: Arc<dyn RecoveryStore> = Arc::new(FolderStore::new(&old));
    let (jobs, _) = cmd::recovery::jobs(&mut a, &store).unwrap();
    let completed = jobs[0].clone();
    completed.write().unwrap();
    let old_doc = old.join(&area).join("Untitled-1-1.vectorcraft");
    let old_bytes = std::fs::read(&old_doc).unwrap();
    a.prefs.recovery_folder = new.to_string_lossy().to_string();
    a.execute("file.recovery.save", &json!({})).unwrap();
    let mine = a.doc().unwrap().recovery.as_ref().unwrap().file.clone();
    for j in jobs {
        assert!(j.write().unwrap_err().contains("owned and held"));
    }
    completed.finish(&mut a);
    assert_eq!(std::fs::read(&old_doc).unwrap(), old_bytes, "late completion cannot remove an old-root draft");
    assert_eq!(a.doc().unwrap().recovery.as_ref().unwrap().file, mine);
    assert!(new.join(format!("{mine}.vectorcraft")).is_file());
    let mut previous = Session::new();
    previous.prefs.recovery_folder = old.to_string_lossy().into_owned();
    assert_eq!(offered(&mut previous), ["Untitled-1"]);
    assert_eq!(restored(previous.execute("file.recovery.restore", &json!({"file": format!("{area}/Untitled-1-1")})).unwrap()), 1);
    assert_eq!(previous.doc().unwrap().doc.node_count(), a.doc().unwrap().doc.node_count());
    drop(a);
    let _ = std::fs::remove_dir_all(&base);
}

/// A copy that waits for its turn on another thread is not written over a copy the app made of the
/// same document since, and its completion leaves the document with the newer one.
#[test]
fn a_late_copy_does_not_replace_a_newer_one() {
    let (mut s, memory) = session();
    let store: Arc<dyn RecoveryStore> = memory.clone();
    let (late, _) = cmd::recovery::jobs(&mut s, &store).unwrap();
    s.execute("shape.ellipse", &json!({"x": 10, "y": 10, "width": 5, "height": 5})).unwrap();
    s.execute("file.recovery.save", &json!({})).unwrap();
    for job in late {
        assert_eq!(job.write().unwrap()["superseded"], true);
        job.finish(&mut s);
    }
    assert_eq!(copies(memory.as_ref()).len(), 1);
    let st = s.doc().unwrap();
    let copy = st.recovery.as_ref().unwrap();
    assert!(st.same_content(&copy.doc));
    let stored = memory.read(&format!("{}.vectorcraft", copy.file)).unwrap();
    assert_eq!(vectorcraft_format::load(&stored).unwrap().node_count(), st.doc.node_count());
}

/// The name of a copy that is not written yet is taken: another document of the same title gets a
/// name of its own.
#[test]
fn a_copy_that_waits_keeps_its_name() {
    let (mut s, memory) = session();
    s.doc_mut().unwrap().path = Some("/a/poster.vectorcraft".into());
    let store: Arc<dyn RecoveryStore> = memory.clone();
    let (late, _) = cmd::recovery::jobs(&mut s, &store).unwrap();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    s.doc_mut().unwrap().path = Some("/b/poster.vectorcraft".into());
    let (own, _) = cmd::recovery::jobs(&mut s, &store).unwrap();
    let second = own.iter().find(|job| job.uid != late[0].uid).unwrap();
    assert_ne!(second.file, late[0].file);
}

/// A store in memory that can't write the copies of `bad` drawings.
#[derive(Default)]
struct RefusesBad(MemoryStore);

impl RecoveryStore for RefusesBad {
    fn list(&self) -> std::result::Result<Vec<String>, String> {
        self.0.list()
    }
    fn read(&self, name: &str) -> std::result::Result<Vec<u8>, String> {
        self.0.read(name)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> std::result::Result<(), String> {
        if name.contains("/bad") {
            return Err("disk error".into());
        }
        self.0.write(name, bytes)
    }
    fn remove(&self, name: &str) -> std::result::Result<(), String> {
        self.0.remove(name)
    }
    fn location(&self) -> String {
        self.0.location()
    }
    fn lock(&self, area: &str) -> std::result::Result<cmd::recovery::Lock, String> {
        self.0.lock(area)
    }
}

/// The copies made before the app closes: one that can't be written is reported, and the documents
/// after it get theirs.
#[test]
fn a_copy_that_fails_before_closing_leaves_the_others_theirs() {
    let store = Arc::new(RefusesBad::default());
    let mut s = Session::new();
    s.recovery.set_store(store.clone());
    for path in ["/a/bad.vectorcraft", "/a/good.vectorcraft"] {
        s.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        s.doc_mut().unwrap().path = Some(path.into());
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    }
    let failed = cmd::recovery::save_within(&mut s, std::time::Duration::from_secs(60)).unwrap_err();
    assert!(failed.contains("disk error"), "{failed}");
    let copies = copies(store.as_ref());
    assert!(copies.len() == 1 && copies[0].starts_with("good"), "{copies:?}");
}

/// A pending save writes an older snapshot. Its completion must keep the newer recovery copy,
/// including when the next save (such as Save in the close prompt) fails.
#[test]
fn overlapping_saves_keep_recovery_until_the_current_edits_are_written() {
    use crate::cmd::fileio::{SaveMode, save_job, save_plan, save_with};

    let dir = crate::tests_links::Folder::new("overlap-recovery");
    for modified in [json!(null), json!(123)] {
        let (mut s, store) = session();
        let uid = s.doc().unwrap().uid;
        let params = json!({"path": dir.file("overlap.vectorcraft"), "pdfCompatible": false, "modified": modified});
        let plan = save_plan(&s, SaveMode::Save, &params).unwrap();
        let earlier = save_job(&mut s, plan).unwrap();
        let mut written = Vec::new();
        earlier
            .write(|_, bytes| {
                written = bytes.to_vec();
                Ok(())
            })
            .unwrap();
        s.execute("shape.ellipse", &json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap();
        s.execute("file.recovery.save", &json!({})).unwrap();
        let before = store.list().unwrap();
        let nodes = s.doc().unwrap().doc.node_count();
        assert!(nodes > vectorcraft_format::load(&written).unwrap().node_count());
        // A clean tab in front must not make this document's unsaved edits count as saved.
        s.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        earlier.complete(&mut s, uid);
        assert!(s.documents()[0].is_dirty());
        assert!(s.documents()[0].recovery.is_some());
        assert_eq!(store.list().unwrap(), before, "the older save must leave the newer copy intact");

        s.execute("document.activate", &json!({"index": 0})).unwrap();
        let plan = save_plan(&s, SaveMode::Save, &params).unwrap();
        let error = save_with(&mut s, plan, |_, _| Err(EngineError::Other("disk full".into()))).unwrap_err();
        assert_eq!(error.to_string(), "disk full");
        assert!(s.doc().unwrap().is_dirty());
        assert_eq!(store.list().unwrap(), before, "a failed later save must keep the copy too");
        drop(s);

        let mut recovered = relaunch(&store);
        assert_eq!(restored(recovered.execute("file.recovery.restore", &json!({})).unwrap()), 1);
        assert_eq!(recovered.doc().unwrap().doc.node_count(), nodes, "recovery includes the edits after the earlier snapshot");
        let plan = save_plan(&recovered, SaveMode::Save, &params).unwrap();
        let current = save_job(&mut recovered, plan).unwrap();
        current.write(|_, _| Ok(())).unwrap();
        let uid = recovered.doc().unwrap().uid;
        // An unsaved tab in front must not prevent cleanup of the document that was saved.
        recovered.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        recovered.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        current.complete(&mut recovered, uid);
        assert!(!recovered.documents()[0].is_dirty());
        assert!(recovered.documents()[0].recovery.is_none());
        assert!(recovered.doc().unwrap().is_dirty());
        assert!(copies(store.as_ref()).is_empty(), "writing the current edits removes the copy");
    }
}

#[test]
fn saving_reverting_or_closing_removes_the_copy() {
    let dir = std::env::temp_dir().join(format!("vc-recovery-save-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("doc.vectorcraft").to_string_lossy().to_string();
    // Save to a file.
    let (mut s, store) = session();
    s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(copies(store.as_ref()).len(), 1);
    s.execute("document.save", &json!({"path": path})).unwrap();
    assert!(copies(store.as_ref()).is_empty(), "saved: the copy goes");
    assert!(s.doc().unwrap().recovery.is_none());
    // Revert.
    s.execute("shape.ellipse", &json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap();
    s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(copies(store.as_ref()).len(), 1);
    s.execute("file.revert", &json!({})).unwrap();
    assert!(copies(store.as_ref()).is_empty(), "reverted: the copy goes");
    // Close (discarding the changes).
    s.execute("shape.ellipse", &json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap();
    s.execute("file.recovery.save", &json!({})).unwrap();
    s.execute("file.close", &json!({})).unwrap();
    assert!(copies(store.as_ref()).is_empty(), "closed: the copy goes");
    // A restored document's copy goes once it is saved.
    let (mut s, store) = session();
    s.execute("file.recovery.save", &json!({})).unwrap();
    drop(s);
    let mut s2 = relaunch(&store);
    assert_eq!(restored(s2.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    s2.execute("document.save", &json!({"path": path})).unwrap();
    assert!(copies(store.as_ref()).is_empty());
    let st = s2.doc().unwrap();
    assert!(!st.recovered && !st.is_dirty());
    assert_eq!(st.title(), "doc.vectorcraft");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn undoing_back_to_the_saved_state_drops_the_copy() {
    let (mut s, store) = session();
    s.execute("file.recovery.save", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!s.doc().unwrap().is_dirty());
    let r = s.execute("file.recovery.save", &json!({})).unwrap();
    assert!(r["saved"].as_array().unwrap().is_empty() && r["skipped"].as_array().unwrap().is_empty(), "{r}");
    assert!(copies(store.as_ref()).is_empty());
}

/// Puts the live preview of a dialog on show that adds a copy of the selected objects.
fn preview_a_copy(s: &mut Session) {
    let before = s.doc().unwrap().doc.node_count();
    s.begin_interaction("Move").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("object.move", &json!({"dx": 30, "dy": 0, "copy": true})).unwrap();
    assert!(s.doc().unwrap().doc.node_count() > before, "the preview is on show");
}

/// A crash while a dialog previews its values restores the document without them. The preview is
/// not a change to copy either, until OK keeps it.
#[test]
fn a_copy_written_during_a_dialog_preview_leaves_the_preview_out() {
    let (mut s, store) = session();
    let confirmed = s.doc().unwrap().doc.clone();
    preview_a_copy(&mut s);
    let shown = s.doc().unwrap().doc.node_count();
    let r = s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(r["saved"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(s.doc().unwrap().doc.node_count(), shown, "the preview stays on show");
    let copy = store.read(&format!("{}.vectorcraft", r["saved"][0]["file"].as_str().unwrap())).unwrap();
    assert_eq!(vectorcraft_format::load(&copy).unwrap().node_count(), confirmed.node_count());

    let again = s.execute("file.recovery.save", &json!({})).unwrap();
    assert!(again["saved"].as_array().unwrap().is_empty(), "{again}");
    assert_eq!(again["skipped"][0]["reason"], "unchanged since its last recovery copy");
    s.commit_interaction().unwrap();
    let kept = s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(kept["saved"].as_array().unwrap().len(), 1, "OK makes the preview a change: {kept}");

    // The same crash, after Cancel in a second dialog: the copy from before it is still current.
    preview_a_copy(&mut s);
    s.cancel_interaction().unwrap();
    let canceled = s.execute("file.recovery.save", &json!({})).unwrap();
    assert!(canceled["saved"].as_array().unwrap().is_empty(), "{canceled}");
    drop(s);
    let mut recovered = relaunch(&store);
    assert_eq!(restored(recovered.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    assert_eq!(recovered.doc().unwrap().doc.node_count(), shown);
}

/// A document with no unsaved changes gets no copy for what a dialog previews on it, and a copy
/// from before the changes were undone goes.
#[test]
fn a_dialog_preview_on_a_saved_document_writes_no_copy() {
    let (mut s, store) = session();
    s.doc_mut().unwrap().mark_saved();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(copies(store.as_ref()).len(), 1);
    s.execute("edit.undo", &json!({})).unwrap();
    preview_a_copy(&mut s);
    assert!(s.doc().unwrap().is_dirty() && !s.doc().unwrap().has_unsaved_work());
    let r = s.execute("file.recovery.save", &json!({})).unwrap();
    assert!(r["saved"].as_array().unwrap().is_empty() && r["skipped"].as_array().unwrap().is_empty(), "{r}");
    assert!(copies(store.as_ref()).is_empty());
}

/// A title that a dialog previews is not the document's yet: no copy is written for it, and one that other
/// changes need has the title from before.
#[test]
fn a_recovery_copy_has_no_title_that_a_dialog_previews() {
    fn preview_a_title(s: &mut Session) {
        s.begin_interaction("File Info").unwrap();
        s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
        s.preview("file.info", &json!({"title": "Previewed"})).unwrap();
        assert_eq!(s.doc().unwrap().title(), "Previewed", "the preview is on show");
    }

    let (mut s, store) = session();
    let title = s.doc().unwrap().title();
    s.execute("file.recovery.save", &json!({})).unwrap();
    preview_a_title(&mut s);
    let unchanged = s.execute("file.recovery.save", &json!({})).unwrap();
    assert!(unchanged["saved"].as_array().unwrap().is_empty(), "{unchanged}");
    s.cancel_interaction().unwrap();

    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    preview_a_title(&mut s);
    let moved = s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(moved["saved"].as_array().unwrap().len(), 1, "{moved}");
    drop(s);
    assert_eq!(offered(&mut relaunch(&store)), [title]);
}

/// A save written in the background, or a recovery copy, that finishes while a dialog previews its
/// values on the saved document leaves no copy behind.
#[test]
fn a_save_during_a_dialog_preview_removes_the_copy() {
    use crate::cmd::fileio::{SaveMode, save_job, save_plan};

    let dir = crate::tests_links::Folder::new("preview-recovery");
    let (mut s, store) = session();
    let uid = s.doc().unwrap().uid;
    s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(copies(store.as_ref()).len(), 1);
    let plan = save_plan(&s, SaveMode::Save, &json!({"path": dir.file("preview.vectorcraft"), "pdfCompatible": false})).unwrap();
    let saving = save_job(&mut s, plan).unwrap();
    saving.write(|_, _| Ok(())).unwrap();
    preview_a_copy(&mut s);
    saving.complete(&mut s, uid);
    assert!(s.doc().unwrap().recovery.is_none());
    assert!(copies(store.as_ref()).is_empty(), "the file holds everything confirmed");
    s.cancel_interaction().unwrap();
    assert!(!s.doc().unwrap().is_dirty());

    // A copy still being written when the document was saved.
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    let shared: Arc<dyn RecoveryStore> = store.clone();
    let (mut jobs, _) = cmd::recovery::jobs(&mut s, &shared).unwrap();
    let job = jobs.pop().unwrap();
    job.write().unwrap();
    s.doc_mut().unwrap().mark_saved();
    preview_a_copy(&mut s);
    job.finish(&mut s);
    assert!(s.doc().unwrap().recovery.is_none());
    assert!(copies(store.as_ref()).is_empty());
}

/// A copy that finishes after its changes were undone goes, with the earlier copy it was written
/// over. The document keeps no record of that copy, so redone changes do not count as copied.
#[test]
fn a_copy_finished_after_undo_leaves_no_record_of_the_earlier_one() {
    for preview in [false, true] {
        let (mut s, store) = session();
        s.doc_mut().unwrap().mark_saved();
        s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        s.execute("file.recovery.save", &json!({})).unwrap();
        let earlier = s.doc().unwrap().recovery.as_ref().unwrap().file.clone();
        s.execute("object.move", &json!({"dx": 0, "dy": 5})).unwrap();
        let shared: Arc<dyn RecoveryStore> = store.clone();
        let (mut jobs, _) = cmd::recovery::jobs(&mut s, &shared).unwrap();
        let job = jobs.pop().unwrap();
        assert_eq!(job.file, earlier, "written over the earlier copy");
        job.write().unwrap();
        while s.doc().unwrap().has_unsaved_work() {
            s.execute("edit.undo", &json!({})).unwrap();
        }
        if preview {
            preview_a_copy(&mut s);
        }
        job.finish(&mut s);
        assert!(copies(store.as_ref()).is_empty());
        assert!(s.doc().unwrap().recovery.is_none(), "preview: {preview}");
        if !preview {
            s.execute("edit.redo", &json!({})).unwrap();
            assert!(!cmd::recovery::nothing_to_lose(s.doc().unwrap()), "the redone change has no copy");
        }
    }
}

/// The artboard an SVG save remembers is named by its place in the document the copy holds, not by
/// its place in the order a dialog previews.
#[test]
fn a_copy_written_during_an_artboard_preview_keeps_the_svg_artboard() {
    let dir = crate::tests_links::Folder::new("preview-recovery-artboard");
    let (mut s, store) = session();
    s.execute("artboard.new", &json!({"x": 300, "y": 0, "width": 150, "height": 100, "name": "B"})).unwrap();
    s.execute("file.saveAs", &json!({"path": dir.file("boards.svg"), "artboard": 1})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 310, "y": 10, "width": 20, "height": 20})).unwrap();
    s.begin_interaction("Reorder Artboards").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("artboard.reorder", &json!({"index": 1, "to": 0})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards[0].name, "B", "the preview is on show");
    s.execute("file.recovery.save", &json!({})).unwrap();
    drop(s);

    let mut recovered = relaunch(&store);
    assert_eq!(restored(recovered.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    let st = recovered.doc().unwrap();
    let artboard = st.save_options["artboard"].as_u64().unwrap() as usize;
    assert_eq!(st.doc.artboards[artboard].name, "B");
}

/// A copy left under another instance's lock goes once its document is saved, also while a dialog
/// previews its values.
#[cfg(unix)]
#[test]
fn a_copy_left_behind_goes_after_a_save_during_a_dialog_preview() {
    use cmd::recovery::Lock;
    let base = crate::tests_links::Folder::new("preview-recovery-left");
    let dir = std::path::PathBuf::from(base.file("recovery"));
    let (mut s, area) = saved_in(&dir);
    let left = dir.join(&area).join("Untitled-1-1.vectorcraft");
    std::fs::remove_file(dir.join(&area).join(".lock")).unwrap();
    let Ok(Lock::Held(other)) = FolderStore::new(&dir).lock(&area) else { panic!("the other app locks the area") };
    cmd::recovery::heartbeat(&mut s);
    s.doc_mut().unwrap().mark_saved();
    preview_a_copy(&mut s);
    assert!(left.is_file());
    drop(other);
    cmd::recovery::heartbeat(&mut s);
    assert!(!left.exists());
}

/// Data Recovery off for complex documents counts the objects a copy would hold, without those a
/// dialog previews.
#[test]
fn a_dialog_preview_does_not_make_a_document_complex() {
    let (mut s, _) = session();
    s.prefs.recovery_off_for_complex = true;
    s.begin_interaction("Move").unwrap();
    let st = s.doc_mut().unwrap();
    st.interaction.as_mut().unwrap().dialog_preview = true;
    let doc = Arc::make_mut(&mut st.doc);
    let layer = doc.layers[0].id;
    for i in 0..=cmd::recovery::COMPLEX_OBJECTS {
        let id = doc.alloc_id();
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 1.0, 1.0));
        doc.insert(Some(layer), i, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    }
    let r = s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(r["saved"].as_array().unwrap().len(), 1, "{r}");
}

#[test]
fn complex_documents_are_skipped_when_the_preference_says() {
    let store = Arc::new(MemoryStore::default());
    let mut s = Session::new();
    s.recovery.set_store(store.clone());
    let mut d = vectorcraft_doc::Document::new(1000.0, 1000.0);
    let layer = d.layers[0].id;
    for i in 0..cmd::recovery::COMPLEX_OBJECTS {
        let id = d.alloc_id();
        let r = craft_geom::Rect::new((i % 200) as f64, (i / 200) as f64, (i % 200) as f64 + 1.0, (i / 200) as f64 + 1.0);
        let n = vectorcraft_doc::Node::path(id, craft_geom::shapes::rectangle(r), vectorcraft_doc::Appearance::default_art());
        d.insert(Some(layer), i, n).unwrap();
    }
    s.add_document(d, None);
    // One more object makes it complex (and modified).
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    s.prefs.recovery_off_for_complex = true;
    let r = s.execute("file.recovery.save", &json!({})).unwrap();
    assert!(r["saved"].as_array().unwrap().is_empty());
    assert!(r["skipped"][0]["reason"].as_str().unwrap().starts_with("complex document"), "{r}");
    assert!(store.list().unwrap().is_empty(), "no copy, no area");
    s.prefs.recovery_off_for_complex = false;
    assert_eq!(s.execute("file.recovery.save", &json!({})).unwrap()["saved"].as_array().unwrap().len(), 1);
}

#[test]
fn discard_deletes_copies_left_behind_only() {
    let (mut s, store) = session();
    s.execute("file.recovery.save", &json!({})).unwrap();
    let crashed = s.recovery.own_area().unwrap().to_string();
    drop(s);
    let mut s = relaunch(&store);
    s.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(copies(store.as_ref()).len(), 2);
    assert!(s.execute("file.recovery.discard", &json!({"file": "nope"})).is_err());
    // The open document's copy stays.
    let r = s.execute("file.recovery.discard", &json!({})).unwrap();
    assert_eq!(r["discarded"], json!([format!("{crashed}/Untitled-1-1")]));
    let mine = s.recovery.own_area().unwrap();
    assert_eq!(store.list().unwrap(), [format!("{mine}/Untitled-1-1.json"), format!("{mine}/Untitled-1-1.vectorcraft")]);
}

/// Outside a saved step, only a `file` that is left out means every copy: a null or a number is refused, and the copies stay.
#[test]
fn a_file_that_is_not_a_string_restores_and_discards_nothing() {
    let (mut s, store) = session();
    s.execute("file.recovery.save", &json!({})).unwrap();
    drop(s);
    let mut s = relaunch(&store);
    let before = store.list().unwrap();
    assert_eq!(copies(store.as_ref()).len(), 1);
    let open = s.documents().len();
    for cmd in ["file.recovery.restore", "file.recovery.discard"] {
        for file in [json!(null), json!(5)] {
            let e = s.execute(cmd, &json!({ "file": file })).unwrap_err().to_string();
            assert!(e.contains(cmd) && e.contains("`file` must be a string"), "{cmd} {file}: {e}");
            assert_eq!(store.list().unwrap(), before, "{cmd} {file}");
            assert_eq!(s.documents().len(), open, "{cmd} {file}");
        }
    }
    assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
}

/// A saved step reads a null `file` as left out, as it did when it was recorded, and refuses a number.
#[test]
fn a_saved_step_with_a_null_file_acts_on_every_copy() {
    for cmd in ["file.recovery.restore", "file.recovery.discard"] {
        let (mut s, store) = session();
        s.execute("file.recovery.save", &json!({})).unwrap();
        drop(s);
        let mut s = relaunch(&store);
        let before = store.list().unwrap();
        let e = s.replay(cmd, &json!({"file": 5})).unwrap_err().to_string();
        assert!(e.contains("`file` must be a string"), "{cmd}: {e}");
        assert_eq!(store.list().unwrap(), before, "{cmd}");
        let r = s.replay(cmd, &json!({"file": null})).unwrap();
        let key = if cmd == "file.recovery.restore" { "restored" } else { "discarded" };
        assert_eq!(r[key].as_array().unwrap().len(), 1, "{cmd}: {r}");
    }
}

#[test]
fn without_a_store_the_commands_say_where_to_set_one() {
    let mut s = Session::new();
    let e = s.execute("file.recovery.list", &json!({})).unwrap_err().to_string();
    assert!(e.contains("recoveryFolder"), "{e}");
    // The preference names a folder: copies go there.
    let dir = std::env::temp_dir().join(format!("vc-recovery-folder-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    s.prefs.recovery_folder = dir.to_string_lossy().to_string();
    assert!(s.execute("file.recovery.list", &json!({})).unwrap()["copies"].as_array().unwrap().is_empty(), "no folder yet: no copies");
    s.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    s.execute("file.recovery.save", &json!({})).unwrap();
    let area = dir.join(s.recovery.own_area().unwrap());
    assert!(area.join("Untitled-1-1.vectorcraft").is_file() && area.join("Untitled-1-1.json").is_file());
    s.execute("file.close", &json!({})).unwrap();
    assert!(!area.join("Untitled-1-1.vectorcraft").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A store in memory that notes the entries written to it.
#[derive(Default)]
struct Counting {
    inner: MemoryStore,
    written: std::sync::Mutex<Vec<(String, usize)>>,
}

impl Counting {
    /// The image entries written since the last call, with their sizes.
    fn images_written(&self) -> Vec<(String, usize)> {
        std::mem::take(&mut *self.written.lock().unwrap()).into_iter().filter(|(n, _)| n.ends_with(".blob")).collect()
    }

    fn images(&self) -> Vec<String> {
        self.inner.list().unwrap().into_iter().filter(|n| n.ends_with(".blob")).collect()
    }
}

impl RecoveryStore for Counting {
    fn list(&self) -> std::result::Result<Vec<String>, String> {
        self.inner.list()
    }
    fn read(&self, name: &str) -> std::result::Result<Vec<u8>, String> {
        self.inner.read(name)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> std::result::Result<(), String> {
        self.written.lock().unwrap().push((name.to_string(), bytes.len()));
        self.inner.write(name, bytes)
    }
    fn remove(&self, name: &str) -> std::result::Result<(), String> {
        self.inner.remove(name)
    }
    fn location(&self) -> String {
        self.inner.location()
    }
    fn lock(&self, area: &str) -> std::result::Result<crate::cmd::recovery::Lock, String> {
        self.inner.lock(area)
    }
    fn now(&self) -> Option<i64> {
        self.inner.now()
    }
}

fn place_png(s: &mut Session, name: &str, rgb: [u8; 3]) -> Vec<u8> {
    let png = crate::tests_links::png(64, 48, rgb);
    s.execute("file.place", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
    png
}

/// The document's images: their bytes by key.
fn images_of(s: &Session) -> std::collections::BTreeMap<String, Vec<u8>> {
    s.doc().unwrap().doc.images.iter().map(|(k, b)| (k.clone(), b.bytes.to_vec())).collect()
}

#[test]
fn images_are_kept_apart_and_written_again_only_when_they_change() {
    let store = Arc::new(Counting::default());
    let mut s = Session::new();
    s.recovery.set_store(store.clone());
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let red = place_png(&mut s, "red.png", crate::tests_links::RED);
    let r = s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(r["saved"][0]["imageBytes"], red.len(), "{r}");
    assert_eq!(store.images_written().len(), 1);
    let area = s.recovery.own_area().unwrap().to_string();
    // The document entry doesn't hold the image.
    let doc = store.read(&format!("{area}/Untitled-1-1.vectorcraft")).unwrap();
    assert!(vectorcraft_format::load(&doc).unwrap().images.is_empty());
    // An edit that leaves the image alone: the copy is written again, its image isn't.
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    let r = s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!((r["saved"].as_array().unwrap().len(), r["saved"][0]["imageBytes"].as_u64()), (1, Some(0)), "{r}");
    assert!(store.images_written().is_empty(), "the image isn't written again");
    // A new image: only it is written.
    let blue = place_png(&mut s, "blue.png", crate::tests_links::BLUE);
    let r = s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(r["saved"][0]["imageBytes"], blue.len());
    assert_eq!(store.images_written().iter().map(|(_, n)| *n).collect::<Vec<_>>(), [blue.len()]);
    assert_eq!(store.images().len(), 2);
    let images = images_of(&s);
    assert_eq!(images.len(), 2);

    // A crash: the copy restores with its images.
    drop(s);
    let mut s = Session::new();
    s.recovery.set_store(store.clone());
    assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    assert_eq!(images_of(&s), images);
    let mine = s.recovery.own_area().unwrap().to_string();
    assert!(store.images().iter().all(|n| n.starts_with(&format!("{mine}/"))), "the images moved with the copy, the old area went");
    assert_eq!(store.images().len(), 2);
    // Its copy and another document's: once the first is closed, the next copy sweeps its images.
    s.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
    s.execute("file.close", &json!({"index": 0})).unwrap();
    s.execute("file.recovery.save", &json!({})).unwrap();
    assert!(store.images().is_empty(), "{:?}", store.list());
}

/// Image keys sharing their bytes share one entry: it is written once when saved, and read and
/// written once when restored.
#[test]
fn images_sharing_an_entry_are_written_once() {
    let store = Arc::new(Counting::default());
    let mut s = Session::new();
    s.recovery.set_store(store.clone());
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    place_png(&mut s, "red.png", crate::tests_links::RED);
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let blob = doc.images.values().next().unwrap().clone();
    for i in 0..50 {
        doc.images.insert(format!("copy-{i}"), blob.clone());
    }
    s.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(store.images_written().len(), 1);
    let images = images_of(&s);
    drop(s);
    let mut s = Session::new();
    s.recovery.set_store(store.clone());
    assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    assert_eq!(images_of(&s), images);
    assert_eq!(store.images_written().len(), 1, "restored into this session's area once");
}

/// A linked image shown only in a stored brush's art is kept as its preview, as a save writes it;
/// an image key that a brush's art embeds keeps its full bytes though the layers show it linked.
#[test]
fn recovery_brush_links_keep_proxy_and_embedded_full_bytes() {
    let (full, proxy) = (vec![1u8; 40], vec![2u8; 10]);
    for brush_linked in [true, false] {
        let store = Arc::new(MemoryStore::default());
        let mut s = session_in(&store);
        {
            let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let blob =
                vectorcraft_doc::ImageBlob { proxy: Some(Arc::new(proxy.clone())), ..vectorcraft_doc::ImageBlob::new("image/jpeg", full.clone()) };
            d.images.insert("k".into(), blob);
            let image = |link: Option<vectorcraft_doc::LinkInfo>| {
                let im = vectorcraft_doc::ImageObject {
                    key: "k".into(),
                    width: 4,
                    height: 4,
                    xf: craft_geom::Affine::IDENTITY,
                    link,
                    placement: Default::default(),
                    pixels: None,
                };
                vectorcraft_doc::Node::new(NodeId(0), vectorcraft_doc::NodeKind::Image(Box::new(im)))
            };
            let link = Some(vectorcraft_doc::LinkInfo::new("/work/k.jpg"));
            if !brush_linked {
                let (mut n, layer) = (image(link.clone()), d.layers[0].id);
                n.id = d.alloc_id();
                d.insert(Some(layer), 0, n).unwrap();
            }
            let art = image(if brush_linked { link } else { None });
            let scatter = vectorcraft_brush::Scatter { art, ..Default::default() };
            vectorcraft_brush::store(d, &[vectorcraft_brush::Brush { name: "Dots".into(), kind: vectorcraft_brush::BrushKind::Scatter(scatter) }]);
        }
        let r = s.execute("file.recovery.save", &json!({})).unwrap();
        let want = if brush_linked { proxy.len() } else { full.len() };
        assert_eq!(r["saved"][0]["imageBytes"], want, "linked in the brush: {brush_linked}: {r}");
    }
}

#[test]
fn copies_from_before_images_were_kept_apart_still_restore() {
    let store = Arc::new(MemoryStore::default());
    // The document entry is a whole native file, images inside; the details say nothing of them.
    let mut s = session_in(&store);
    place_png(&mut s, "red.png", crate::tests_links::RED);
    let d = vectorcraft_doc::Document::clone(&s.doc().unwrap().doc);
    let images = images_of(&s);
    drop(s);
    store.write("1-1/Old-1.vectorcraft", &vectorcraft_format::save_file(&d)).unwrap();
    store.write("1-1/Old-1.json", br#"{"title": "Old", "format": "vectorcraft", "saved": 5}"#).unwrap();
    let mut s = relaunch(&store);
    assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    assert_eq!(images_of(&s), images);
    // Named as the recovery prompt names it, from the details, not after the document's own title.
    assert_eq!(s.doc().unwrap().title(), "Old [Recovered]");
}

/// Under automation read roots, `file.recovery.save`, `file.recovery.list` and
/// `file.recovery.restore` name a document's file and the recovery folder only inside them.
#[test]
fn recovery_replies_leave_out_paths_outside_the_read_root() {
    use crate::file_access::{AutomationRoots, confine};
    use serde_json::Value;
    let base = crate::tests_links::Folder::new("recovery-read-root");
    let (inside, outside) = (base.0.join("in"), base.0.join("out"));
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let store: Arc<dyn RecoveryStore> = Arc::new(FolderStore::new(outside.join("recovery")));
    let location = outside.join("recovery").to_string_lossy().to_string();
    let kept = inside.join("kept.vectorcraft").to_string_lossy().to_string();
    let hidden = outside.join("hidden.vectorcraft").to_string_lossy().to_string();
    let mut s = Session::new();
    s.recovery.set_store(store.clone());
    for path in [&kept, &hidden] {
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        s.execute("file.saveAs", &json!({"path": path})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    }
    let roots = AutomationRoots::new(&[&inside], &[]).unwrap();
    let saved = confine(roots.as_ref(), || s.execute("file.recovery.save", &json!({}))).unwrap();
    assert_eq!(saved["location"], Value::Null, "{saved}");
    s.execute("shape.ellipse", &json!({"x": 80, "y": 20, "width": 20, "height": 20})).unwrap();
    assert_eq!(s.execute("file.recovery.save", &json!({})).unwrap()["location"], json!(location), "the person sees the folder");

    let sorted = |v: &Value, key: &str| -> Vec<String> {
        let mut out: Vec<String> = v[key].as_array().unwrap().iter().map(|c| c["path"].to_string()).collect();
        out.sort();
        out
    };
    let both = |first: Value| {
        let mut out = vec![first.to_string(), json!(kept).to_string()];
        out.sort();
        out
    };
    assert_eq!(sorted(&s.execute("file.recovery.list", &json!({})).unwrap(), "copies"), both(json!(hidden)));
    let listed = confine(roots.as_ref(), || s.execute("file.recovery.list", &json!({}))).unwrap();
    assert_eq!((sorted(&listed, "copies"), &listed["location"]), (both(Value::Null), &Value::Null), "{listed}");
    let outside_text = json!(outside.to_string_lossy()).to_string();
    assert!(!listed.to_string().contains(outside_text.trim_matches('"')), "no path outside the root: {listed}");
    // A relative recovery folder is checked as the file system reads it; a store that is no folder
    // keeps its name.
    let mut relative = Session::new();
    relative.recovery.set_store(Arc::new(FolderStore::new("vc-recovery-relative-folder")));
    let l = confine(roots.as_ref(), || relative.execute("file.recovery.list", &json!({}))).unwrap();
    assert_eq!(l["location"], Value::Null, "{l}");
    let (mut memory, _) = session();
    let l = confine(roots.as_ref(), || memory.execute("file.recovery.list", &json!({}))).unwrap();
    assert_eq!(l["location"], "memory", "{l}");

    // After a crash, the copies restored.
    drop(s);
    let mut s = Session::new();
    s.recovery.set_store(store.clone());
    let r = confine(roots.as_ref(), || s.execute("file.recovery.restore", &json!({}))).unwrap();
    assert_eq!(sorted(&r, "restored"), both(Value::Null), "{r}");
    let mut opened: Vec<Option<String>> = s.documents().iter().map(|d| d.path.clone()).collect();
    opened.sort();
    let mut files = vec![Some(hidden), Some(kept)];
    files.sort();
    assert_eq!(opened, files, "the documents keep their files");
}

/// A crash between writing a copy's document and its details restores the new document with
/// every image, the one placed since the last copy too (and the first copy likewise).
#[test]
fn a_crash_between_a_copys_document_and_its_details_keeps_every_image() {
    for first in [true, false] {
        let store = Arc::new(MemoryStore::default());
        let mut s = session_in(&store);
        if !first {
            place_png(&mut s, "red.png", crate::tests_links::RED);
            s.execute("file.recovery.save", &json!({})).unwrap();
        }
        place_png(&mut s, "blue.png", crate::tests_links::BLUE);
        let images = images_of(&s);
        s.recovery.set_store(Arc::new(DiesAfterDocument { inner: store.clone(), dead: Default::default() }));
        assert!(s.execute("file.recovery.save", &json!({})).is_err(), "the details weren't written");
        drop(s);
        let mut s = relaunch(&store);
        assert_eq!(restored(s.execute("file.recovery.restore", &json!({})).unwrap()), 1, "first copy: {first}");
        assert_eq!(images_of(&s), images, "first copy: {first}");
    }
}

/// Startup lists the configured folder even with timed saves off. Ordinary sibling folders stay intact.
#[test]
fn shared_root_startup_preserves_exports() {
    let scratch = crate::tests_links::Folder::new("recovery-startup-shared");
    let root = scratch.0.join("デスクトップ");
    let folder = root.join("data-tracking");
    std::fs::create_dir_all(&folder).unwrap();
    let note = folder.join("data-tracking.txt");
    std::fs::write(&note, b"user data").unwrap();
    let mut launch = Session::new();
    launch.prefs.recovery_folder = root.to_string_lossy().into_owned();
    launch.execute("file.recovery.list", &json!({})).unwrap();
    assert_eq!(std::fs::read(note).unwrap(), b"user data");
    assert!(!folder.join(".lock").exists());
}

/// Even an exact match to the store's naming scheme is not proof the store wrote a file.
#[test]
fn shared_root_exact_names_are_not_ownership() {
    let scratch = crate::tests_links::Folder::new("recovery-exact-names");
    let root = &scratch.0;
    let (mut current, area) = saved_in(root);
    let dir = root.join(&area);
    let foreign = ["budget-2.json", "budget-2.vectorcraft", "img-0123456789abcdef0123456789abcdef-3.blob", "keeps-2024-1", "heartbeat"];
    for name in foreign {
        std::fs::write(dir.join(name), b"own").unwrap();
    }
    cmd::recovery::forget_all(&mut current);
    let mut launch = Session::new();
    launch.prefs.recovery_folder = root.to_string_lossy().into_owned();
    launch.execute("file.recovery.list", &json!({})).unwrap();
    launch.execute("file.recovery.discard", &json!({})).unwrap();
    for name in foreign {
        assert_eq!(std::fs::read(dir.join(name)).unwrap(), b"own", "{name}");
    }
    assert!(!dir.join("Untitled-1-1.vectorcraft").exists());
}

#[test]
fn shared_root_replaced_payload_is_not_discarded() {
    let scratch = crate::tests_links::Folder::new("recovery-replaced-payload");
    let root = &scratch.0;
    let (old, area) = saved_in(root);
    drop(old);
    let doc = root.join(&area).join("Untitled-1-1.vectorcraft");
    // Size and timestamp alone cannot authorize deletion. Keep them unchanged here.
    let replacement = replace_document(&doc);
    let mut launch = Session::new();
    launch.prefs.recovery_folder = root.to_string_lossy().into_owned();
    assert!(launch.execute("file.recovery.discard", &json!({"file":format!("{area}/Untitled-1-1")})).is_err());
    launch.execute("file.recovery.discard", &json!({})).unwrap();
    assert_eq!(std::fs::read(doc).unwrap(), replacement);
}

#[test]
fn shared_root_restore_skips_a_foreign_sidecar() {
    let scratch = crate::tests_links::Folder::new("recovery-sidecar-collision");
    let root = &scratch.0;
    let (old, _) = saved_in(root);
    let (mut next, area) = saved_in(root);
    drop(old);
    let sidecar = root.join(&area).join("Untitled-1-1-1.json");
    let mixed = root.join(&area).join("uNTITLed-1-1-2.JsOn");
    std::fs::write(&mixed, b"case alias").unwrap();
    std::fs::write(&sidecar, b"unrelated").unwrap();
    assert_eq!(restored(next.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    assert_eq!(std::fs::read(&sidecar).unwrap(), b"unrelated");
    cmd::recovery::forget_all(&mut next);
    assert_eq!(std::fs::read(sidecar).unwrap(), b"unrelated");
    assert_eq!(std::fs::read(mixed).unwrap(), b"case alias");
}

/// A crash after a payload write but before its receipt must not break recovery, grant permission
/// to delete the payload, or let a new write overwrite it and its resources.
#[test]
fn shared_root_incomplete_receipts_leave_a_restorable_copy() {
    for damaged in [false, true] {
        let scratch = crate::tests_links::Folder::new("recovery-incomplete-receipts");
        let root = &scratch.0;
        let (mut current, area) = saved_in(root);
        let png = crate::tests_links::png(1, 1, [20, 40, 60]);
        Arc::make_mut(&mut current.doc_mut().unwrap().doc).images.insert("carried".into(), vectorcraft_doc::ImageBlob::new("image/png", png.clone()));
        current.execute("file.recovery.save", &json!({})).unwrap();
        let dir = root.join(&area);
        let doc = dir.join("Untitled-1-1.vectorcraft");
        let bytes = std::fs::read(&doc).unwrap();
        let receipt = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .find(|e| {
                use sha2::Digest as _;
                e.file_name().to_string_lossy().starts_with(".vc-") && std::fs::read(e.path()).unwrap().ends_with(&sha2::Sha256::digest(&bytes))
            })
            .unwrap()
            .path();
        if damaged {
            std::fs::OpenOptions::new().write(true).open(&receipt).unwrap().set_len(1 << 30).unwrap();
        } else {
            std::fs::remove_file(&receipt).unwrap();
        }
        current.execute("shape.ellipse", &json!({"x":12,"y":12,"width":4,"height":4})).unwrap();
        let saved = current.execute("file.recovery.save", &json!({})).unwrap();
        assert_eq!(saved["saved"].as_array().unwrap().len(), 1);
        assert_ne!(saved["saved"][0]["file"], format!("{area}/Untitled-1-1"));
        cmd::recovery::forget_all(&mut current);
        let mut next = other_app(root);
        let list = next.execute("file.recovery.list", &json!({})).unwrap();
        assert_eq!(list["copies"][0]["copyOnly"], true);
        assert_eq!(next.execute("file.recovery.discard", &json!({})).unwrap()["discarded"], json!([]));
        assert_eq!(restored(next.execute("file.recovery.restore", &json!({})).unwrap()), 1);
        assert_eq!(next.doc().unwrap().doc.images["carried"].bytes.as_slice(), png.as_slice());
        assert_eq!(std::fs::read(&doc).unwrap(), bytes);
        assert_eq!(receipt.exists(), damaged);
    }
}

/// Even the matching marker and receipts of a complete backup don't authorize deleting that backup.
#[test]
fn shared_root_copied_area_and_foreign_lock_are_read_only() {
    let scratch = crate::tests_links::Folder::new("recovery-cloned-area");
    let root = &scratch.0;
    let (old, area) = saved_in(root);
    drop(old);
    let original = root.join(&area);
    let backup = root.join("123-1");
    std::fs::create_dir(&backup).unwrap();
    for e in std::fs::read_dir(&original).unwrap().flatten() {
        std::fs::copy(e.path(), backup.join(e.file_name())).unwrap();
    }
    std::fs::write(original.join(".lock"), b"foreign").unwrap();
    let mut launch = other_app(root);
    assert_eq!(launch.execute("file.recovery.discard", &json!({})).unwrap()["discarded"], json!([]));
    assert_eq!(restored(launch.execute("file.recovery.restore", &json!({})).unwrap()), 2);
    cmd::recovery::forget_all(&mut launch);
    assert_eq!(std::fs::read(original.join(".lock")).unwrap(), b"foreign");
    for dir in [original, backup] {
        assert!(dir.join("Untitled-1-1.vectorcraft").is_file());
        assert!(dir.join("Untitled-1-1.json").is_file());
    }
}

/// A sidecar may appear after we picked a name, while the background job was encoding. The
/// write must fail rather than replace it. The next interval can still save the changed drawing.
#[test]
fn shared_root_late_collision_fails_without_overwriting() {
    let scratch = crate::tests_links::Folder::new("recovery-late-collision");
    let root = &scratch.0;
    let (mut current, area) = saved_in(root);
    current.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
    current.execute("shape.ellipse", &json!({"x":12,"y":12,"width":4,"height":4})).unwrap();
    let store: Arc<dyn RecoveryStore> = Arc::new(FolderStore::new(root));
    let (jobs, _) = cmd::recovery::jobs(&mut current, &store).unwrap();
    assert_eq!(jobs.len(), 1);
    let file = &jobs[0].file;
    let collision = root.join(format!("{file}.json"));
    std::fs::write(&collision, b"user note").unwrap();
    assert!(jobs[0].write().is_err());
    let saved = current.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(saved["saved"].as_array().unwrap().len(), 1);
    assert_ne!(saved["saved"][0]["file"], *file);
    assert!(root.join(area).join("Untitled-1-1.vectorcraft").is_file());
    cmd::recovery::forget_all(&mut current);
    assert_eq!(std::fs::read(collision).unwrap(), b"user note");
}

#[cfg(unix)]
#[test]
fn shared_root_an_unrelated_tidy_failure_must_not_hide_the_live_draft() {
    use std::os::unix::fs::PermissionsExt as _;
    if rustix::process::geteuid().is_root() {
        return;
    }
    for stale_id in ["100-1", "9999999999-1"] {
        let scratch = crate::tests_links::Folder::new("recovery-independent-offer");
        let root = &scratch.0;
        let (mut current, area) = saved_in(root);
        let png = crate::tests_links::png(1, 1, [20, 40, 60]);
        Arc::make_mut(&mut current.doc_mut().unwrap().doc).images.insert("carried".into(), vectorcraft_doc::ImageBlob::new("image/png", png.clone()));
        current.execute("file.recovery.save", &json!({})).unwrap();
        drop(current);
        let store = FolderStore::new(root);
        let stale = root.join(stale_id);
        let cmd::recovery::Lock::Held(held) = store.lock(stale_id).unwrap() else { panic!("expected a held area") };
        store.write(&format!("{stale_id}/stale-1.json"), b"{}").unwrap();
        drop(held);
        let inventory = |p: &std::path::Path| {
            std::fs::read_dir(p)
                .unwrap()
                .map(|e| {
                    let e = e.unwrap();
                    (e.file_name(), std::fs::read(e.path()).unwrap())
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let order = store.areas().unwrap();
        assert_eq!(order[0] == stale_id, stale_id == "100-1");
        let original = inventory(&stale);
        let good = root.join(&area);
        let before = inventory(&good);
        assert!(before.keys().any(|k| k.to_string_lossy().ends_with(".blob")));
        std::fs::set_permissions(&stale, std::fs::Permissions::from_mode(0o500)).unwrap();
        assert!(store.owns(&format!("{stale_id}/stale-1.json")));
        assert!(store.list().unwrap().contains(&format!("{stale_id}/stale-1.json")));
        assert!(matches!(store.lock(stale_id), Ok(cmd::recovery::Lock::Held(_))));
        let mut launch = other_app(root);
        let result = launch.execute("file.recovery.list", &json!({}));
        std::fs::set_permissions(&stale, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(inventory(&stale), original);
        assert_eq!(inventory(&good), before);
        let mut retry = other_app(root);
        assert_eq!(offered(&mut retry), ["Untitled-1"]);
        assert_eq!(restored(retry.execute("file.recovery.restore", &json!({})).unwrap()), 1);
        assert_eq!(retry.doc().unwrap().doc.images["carried"].bytes.as_slice(), png.as_slice());
        let rows = result.expect("a cleanup failure elsewhere cannot hide a valid recovery copy");
        assert_eq!(rows["warnings"].as_array().unwrap().len(), 1);
        assert!(rows["copies"].as_array().unwrap().iter().any(|c| c["file"] == format!("{area}/Untitled-1-1") && c["running"] == false));
    }
}

#[cfg(unix)]
#[test]
fn shared_root_restore_committed_before_cleanup_failure_still_opens() {
    use std::os::unix::fs::PermissionsExt as _;
    if rustix::process::geteuid().is_root() {
        return;
    }
    for single in [true, false] {
        let scratch = crate::tests_links::Folder::new("recovery-cleanup-after-commit");
        let root = &scratch.0;
        let (old, area) = saved_in(root);
        drop(old);
        let dir = root.join(&area);
        let source = dir.join("Untitled-1-1.vectorcraft");
        let bytes = std::fs::read(&source).unwrap();
        if !single {
            drop(saved_in(root));
        }
        let mut next = other_app(root);
        let args = if single { json!({"file":format!("{area}/Untitled-1-1")}) } else { json!({}) };
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let r = next.execute("file.recovery.restore", &args);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(std::fs::read(source).unwrap(), bytes);
        let r = r.unwrap();
        assert_eq!(r["failed"], json!([]));
        let rows = r["restored"].as_array().unwrap();
        assert_eq!(rows.len(), if single { 1 } else { 2 });
        assert_eq!(next.documents().len(), rows.len());
        assert!(rows.iter().any(|row| row["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("clean up"))));
        assert!(rows.iter().all(|row| root.join(format!("{}.vectorcraft", row["file"].as_str().unwrap())).is_file()));
    }
}

#[test]
fn shared_root_an_interrupted_image_receipt_does_not_block_the_next_save() {
    let scratch = crate::tests_links::Folder::new("recovery-image-retry");
    let root = &scratch.0;
    let (mut current, area) = saved_in(root);
    let png = crate::tests_links::png(1, 1, [20, 40, 60]);
    Arc::make_mut(&mut current.doc_mut().unwrap().doc).images.insert("art".into(), vectorcraft_doc::ImageBlob::new("image/png", png.clone()));
    current.execute("file.recovery.save", &json!({})).unwrap();
    let dir = root.join(&area);
    let meta = dir.join("Untitled-1-1.json");
    let read = || {
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&meta).unwrap()).unwrap()["images"]["art"]["blob"].as_str().unwrap().to_string()
    };
    let old = read();
    let proof = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .find(|e| {
            use sha2::Digest as _;
            e.file_name().to_string_lossy().starts_with(".vc-") && std::fs::read(e.path()).unwrap().ends_with(&sha2::Sha256::digest(&png))
        })
        .unwrap()
        .path();
    std::fs::remove_file(&proof).unwrap();
    current.execute("shape.ellipse", &json!({"x":12,"y":12,"width":4,"height":4})).unwrap();
    let count = current.doc().unwrap().doc.node_count();
    let result = current.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(result["saved"].as_array().unwrap().len(), 1);
    let new = read();
    assert_ne!(new, old);
    assert!(FolderStore::new(root).owns(&format!("{area}/{new}")));
    assert!(!proof.exists());
    drop(current);
    // The destination may itself contain a colliding unverified image during Restore.
    let (mut next, dest) = saved_in(root);
    let collision = root.join(&dest).join(&new);
    std::fs::write(&collision, b"not an image").unwrap();
    assert_eq!(restored(next.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    assert_eq!(next.doc().unwrap().doc.images["art"].bytes.as_slice(), png.as_slice());
    assert_eq!(next.doc().unwrap().doc.node_count(), count);
    assert_eq!(std::fs::read(dir.join(old)).unwrap(), png);
    assert_eq!(std::fs::read(collision).unwrap(), b"not an image");
    drop(next);
    let mut again = other_app(root);
    assert_eq!(restored(again.execute("file.recovery.restore", &json!({})).unwrap()), 2);
    assert!(again.documents().iter().any(|d| d.doc.images.get("art").is_some_and(|b| b.bytes.as_slice() == png.as_slice())));
}

/// Change the bytes of `path` in place with `edit`, keeping its size and time, so only its bytes
/// tell. → the bytes it has now.
fn edit_in_place(path: &std::path::Path, edit: impl FnOnce(&mut [u8])) -> Vec<u8> {
    let mut bytes = std::fs::read(path).unwrap();
    edit(&mut bytes);
    let modified = std::fs::metadata(path).unwrap().modified().unwrap();
    std::fs::write(path, &bytes).unwrap();
    std::fs::OpenOptions::new().write(true).open(path).unwrap().set_modified(modified).unwrap();
    bytes
}

/// [`edit_in_place`] of the first byte, which damages a document.
fn replace_in_place(path: &std::path::Path) -> Vec<u8> {
    edit_in_place(path, |bytes| bytes[0] ^= 1)
}

/// [`edit_in_place`] of the program's name in the document at `path`, which leaves a document that opens.
fn replace_document(path: &std::path::Path) -> Vec<u8> {
    let bytes = edit_in_place(path, |bytes| {
        let name = bytes.windows(11).position(|w| w == b"VectorCraft").unwrap();
        bytes[name] = b'W';
    });
    vectorcraft_format::load_file(&bytes).unwrap();
    bytes
}

/// A draft replaced with its size and time kept is not written over, and the next save of its
/// document takes another name instead of failing on the old one again.
#[test]
fn shared_root_a_replaced_draft_gets_a_fresh_name_at_the_next_save() {
    let scratch = crate::tests_links::Folder::new("recovery-replaced-draft");
    let root = &scratch.0;
    let (mut current, area) = saved_in(root);
    let doc = root.join(&area).join("Untitled-1-1.vectorcraft");
    let replaced = replace_in_place(&doc);
    let mut files = vec![];
    for x in [12, 24] {
        current.execute("shape.ellipse", &json!({"x": x, "y": 12, "width": 4, "height": 4})).unwrap();
        let r = current.execute("file.recovery.save", &json!({})).unwrap();
        files.push(r["saved"][0]["file"].as_str().unwrap().to_string());
    }
    assert_ne!(files[0], format!("{area}/Untitled-1-1"));
    assert_eq!(files[0], files[1], "the new copy keeps its name");
    assert!(root.join(format!("{}.vectorcraft", files[0])).is_file());
    assert_eq!(std::fs::read(doc).unwrap(), replaced);
}

/// An image replaced with its size and time kept is not taken for the one it was: the next save
/// writes the image again under another name, and the copy restores with it.
#[test]
fn shared_root_a_replaced_image_is_written_again_at_the_next_save() {
    let scratch = crate::tests_links::Folder::new("recovery-replaced-image");
    let root = &scratch.0;
    let (mut current, area) = saved_in(root);
    let png = crate::tests_links::png(1, 1, [20, 40, 60]);
    Arc::make_mut(&mut current.doc_mut().unwrap().doc).images.insert("art".into(), vectorcraft_doc::ImageBlob::new("image/png", png.clone()));
    current.execute("file.recovery.save", &json!({})).unwrap();
    let names = FolderStore::new(root).list_area(&area).unwrap();
    let image = root.join(names.iter().find(|n| n.ends_with(".blob")).unwrap());
    let replaced = replace_in_place(&image);
    current.execute("shape.ellipse", &json!({"x": 12, "y": 12, "width": 4, "height": 4})).unwrap();
    let r = current.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(r["saved"][0]["imageBytes"], png.len(), "{r}");
    drop(current);
    let mut next = other_app(root);
    assert_eq!(restored(next.execute("file.recovery.restore", &json!({})).unwrap()), 1);
    assert_eq!(next.doc().unwrap().doc.images["art"].bytes.as_slice(), png.as_slice());
    assert_eq!(std::fs::read(image).unwrap(), replaced);
}

/// An older version's draft whose lock file was removed is still offered, as a copy only: nothing
/// in its folder changes. A drawing without recovery details in a folder named like an area is no
/// draft.
#[test]
fn an_old_draft_without_its_lock_file_is_copy_only() {
    let scratch = crate::tests_links::Folder::new("recovery-legacy-no-lock");
    let root = &scratch.0;
    let (old, area) = saved_in(root);
    drop(old);
    let dir = root.join(&area);
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        if e.file_name().to_string_lossy().starts_with('.') {
            std::fs::remove_file(e.path()).unwrap();
        }
    }
    let own = root.join("2024-1");
    std::fs::create_dir(&own).unwrap();
    std::fs::copy(dir.join("Untitled-1-1.vectorcraft"), own.join("drawing-1.vectorcraft")).unwrap();
    let names = |dir: &std::path::Path| {
        let mut v: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        v.sort();
        v
    };
    let before = names(&dir);
    assert_eq!(before, ["Untitled-1-1.json", "Untitled-1-1.vectorcraft"]);
    let file = format!("{area}/Untitled-1-1");
    let mut next = other_app(root);
    let listed = next.execute("file.recovery.list", &json!({})).unwrap();
    let rows = listed["copies"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{listed}");
    assert_eq!((&rows[0]["file"], &rows[0]["copyOnly"], &rows[0]["running"]), (&json!(file), &json!(true), &json!(false)));
    assert!(next.execute("file.recovery.discard", &json!({ "file": file })).is_err());
    assert_eq!(next.execute("file.recovery.discard", &json!({})).unwrap()["discarded"], json!([]));
    for params in [json!({ "file": file }), json!({})] {
        assert_eq!(restored(next.execute("file.recovery.restore", &params).unwrap()), 1);
    }
    cmd::recovery::forget_all(&mut next);
    assert_eq!(names(&dir), before);
    assert_eq!(names(&own), ["drawing-1.vectorcraft"]);
}

/// An area whose folder can be listed but not looked into is reported, not taken for an empty one.
#[cfg(unix)]
#[test]
fn an_area_that_cannot_be_checked_is_reported() {
    use std::os::unix::fs::PermissionsExt as _;
    if rustix::process::geteuid().is_root() {
        return;
    }
    let scratch = crate::tests_links::Folder::new("recovery-unchecked-area");
    let root = &scratch.0;
    drop(saved_in(root));
    let mode = |m| std::fs::set_permissions(root, std::fs::Permissions::from_mode(m)).unwrap();
    let mut next = other_app(root);
    mode(0o400);
    let listed = next.execute("file.recovery.list", &json!({}));
    mode(0o700);
    let listed = listed.unwrap();
    assert_eq!(listed["copies"], json!([]));
    assert_eq!(listed["warnings"].as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(offered(&mut next), ["Untitled-1"]);
}

/// A lock file or marker that can't be read for the moment leaves the session in its area. One that
/// is gone, or another one in its place, moves it to a new area.
#[cfg(unix)]
#[test]
fn an_area_that_cannot_be_checked_now_stays_held() {
    use std::os::unix::fs::PermissionsExt as _;
    if rustix::process::geteuid().is_root() {
        return;
    }
    let scratch = crate::tests_links::Folder::new("recovery-unread-lock");
    let root = &scratch.0;
    let (mut current, area) = saved_in(root);
    let dir = root.join(&area);
    let mark = dir.join(".vectorcraft-recovery-area");
    let mode = |p: &std::path::Path, m| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
    for (path, readable) in [(&dir, 0o700), (&mark, 0o600)] {
        mode(path, 0o000);
        let lost = cmd::recovery::heartbeat(&mut current);
        mode(path, readable);
        assert!(lost.is_empty(), "{}", path.display());
        assert_eq!(current.recovery.own_area(), Some(area.as_str()), "{}", path.display());
    }
    current.execute("shape.ellipse", &json!({"x": 12, "y": 12, "width": 4, "height": 4})).unwrap();
    let r = current.execute("file.recovery.save", &json!({})).unwrap();
    assert_eq!(r["saved"][0]["file"], format!("{area}/Untitled-1-1"));
    // The same lock file with other content, then a marker that is gone.
    std::fs::write(dir.join(".lock"), b"another lock").unwrap();
    cmd::recovery::heartbeat(&mut current);
    let second = current.recovery.own_area().unwrap().to_string();
    assert_ne!(second, area);
    std::fs::remove_file(root.join(&second).join(".vectorcraft-recovery-area")).unwrap();
    cmd::recovery::heartbeat(&mut current);
    assert!(current.recovery.own_area().is_some_and(|now| now != second && now != area));
}

/// A draft replaced by another document that opens is listed as `copyOnly`, and a discard that names it is refused.
#[test]
fn a_replaced_draft_is_listed_as_copy_only() {
    let scratch = crate::tests_links::Folder::new("recovery-replaced-listed");
    let root = &scratch.0;
    let (old, area) = saved_in(root);
    drop(old);
    let mut next = other_app(root);
    let copy_only = |s: &mut Session| s.execute("file.recovery.list", &json!({})).unwrap()["copies"][0]["copyOnly"].clone();
    assert_eq!(copy_only(&mut next), false);
    replace_document(&root.join(&area).join("Untitled-1-1.vectorcraft"));
    assert_eq!(copy_only(&mut next), true);
    assert!(next.execute("file.recovery.discard", &json!({"file": format!("{area}/Untitled-1-1")})).is_err());
}

const DOCUMENT: &str = "Untitled-1-1.vectorcraft";
const DETAILS: &str = "Untitled-1-1.json";
const CLEANUP_WARNING: &str = "Could not clean up some recovery data. Older copies may be offered again.";

/// Cut the file at `path` in half.
fn cut_short(path: &std::path::Path) {
    let bytes = std::fs::read(path).unwrap();
    std::fs::write(path, &bytes[..bytes.len() / 2]).unwrap();
}

/// Lists the receipt paths in `dir` in sorted order.
fn receipts(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(".vc-"))
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    paths
}

/// A copy with a damaged file is deleted when a discard names it, and not by a discard of every copy.
#[test]
fn a_damaged_copy_is_discarded_by_name() {
    type Harm = fn(&std::path::Path);
    // What happened to the files in the area's folder, whether the document can't be opened any more, and the file that stays.
    let cases: [(&str, Harm, bool, Option<&str>); _] = [
        ("the document cut short", |dir| cut_short(&dir.join(DOCUMENT)), true, None),
        ("an empty document", |dir| std::fs::write(dir.join(DOCUMENT), b"").unwrap(), true, None),
        ("the document filled with zeros", |dir| drop(edit_in_place(&dir.join(DOCUMENT), |bytes| bytes.fill(0))), true, None),
        ("the document and its details cut short", |dir| [DOCUMENT, DETAILS].iter().for_each(|f| cut_short(&dir.join(f))), true, None),
        (
            "the color profile of the document cut short",
            |dir| {
                let profiles = [("Press".to_string(), vec![7; vectorcraft_format::INLINE_MAX + 1])].into();
                let options = vectorcraft_format::SaveOptions { profiles, ..Default::default() };
                let bytes = vectorcraft_format::save_with(&Document::new(50.0, 50.0), &options).unwrap();
                std::fs::write(dir.join(DOCUMENT), &bytes[..bytes.len() - 1]).unwrap();
            },
            false,
            None,
        ),
        ("the details cut short", |dir| cut_short(&dir.join(DETAILS)), false, None),
        ("the details removed", |dir| std::fs::remove_file(dir.join(DETAILS)).unwrap(), false, None),
        (
            "the details never written",
            |dir| {
                use sha2::Digest as _;
                let path = dir.join(DETAILS);
                let digest = sha2::Sha256::digest(std::fs::read(&path).unwrap());
                let receipt = receipts(dir).into_iter().find(|p| std::fs::read(p).unwrap().ends_with(&digest)).unwrap();
                std::fs::remove_file(receipt).unwrap();
                std::fs::remove_file(path).unwrap();
            },
            false,
            None,
        ),
        ("whole details of another program", |dir| std::fs::write(dir.join(DETAILS), br#"{"plan": 1}"#).unwrap(), false, Some(DETAILS)),
        ("another kind of file in the place of the details", |dir| std::fs::write(dir.join(DETAILS), b"%PDF-1.7\n").unwrap(), false, Some(DETAILS)),
    ];
    for (what, harm, damaged, stays) in cases {
        let scratch = crate::tests_links::Folder::new("recovery-damaged");
        let root = &scratch.0;
        let (old, area) = saved_in(root);
        drop(old);
        let dir = root.join(&area);
        harm(&dir);
        let file = format!("{area}/Untitled-1-1");
        let mut next = other_app(root);
        let list = next.execute("file.recovery.list", &json!({})).unwrap();
        let row = &list["copies"][0];
        assert_eq!(row["file"], file, "{what}");
        assert_eq!(json!([row["copyOnly"], row["damaged"], row["discardable"]]), json!([true, damaged, true]), "{what}");
        assert!(row["saved"].is_i64(), "{what}: {row}");
        assert_eq!(list["warnings"], json!([]), "{what}");
        assert_eq!(next.execute("file.recovery.discard", &json!({})).unwrap()["discarded"], json!([]), "{what}");
        assert!(dir.join(DOCUMENT).exists(), "{what}");
        let discarded = next.execute("file.recovery.discard", &json!({"file": file})).unwrap();
        let warnings: Vec<_> = stays.map(|_| CLEANUP_WARNING).into_iter().collect();
        assert_eq!(discarded, json!({"discarded": [file], "warnings": warnings}), "{what}");
        assert_eq!(dir.exists(), stays.is_some(), "{what}");
        assert!(!dir.join(DOCUMENT).exists() && stays.is_none_or(|f| dir.join(f).exists()), "{what}");
        assert_eq!(next.execute("file.recovery.list", &json!({})).unwrap()["copies"], json!([]), "{what}");
    }
}

/// A store that takes every entry as its own, as the browser's does, lists a copy whose document was cut short as damaged
/// too, and a discard of every copy deletes it.
#[test]
fn a_damaged_copy_in_a_store_without_records_is_listed_as_damaged() {
    let (mut crashed, store) = session();
    crashed.execute("file.recovery.save", &json!({})).unwrap();
    drop(crashed);
    let document = store.list().unwrap().into_iter().find(|name| name.ends_with(".vectorcraft")).unwrap();
    let bytes = store.read(&document).unwrap();
    let mut next = relaunch(&store);
    for (kept, damaged) in [(bytes.len(), false), (bytes.len() / 2, true)] {
        store.write(&document, &bytes[..kept]).unwrap();
        let list = next.execute("file.recovery.list", &json!({})).unwrap();
        let row = &list["copies"][0];
        assert_eq!(json!([row["copyOnly"], row["damaged"], row["discardable"]]), json!([false, damaged, true]));
    }
    let discarded = next.execute("file.recovery.discard", &json!({})).unwrap();
    assert_eq!(discarded["discarded"], json!([document.trim_end_matches(".vectorcraft")]));
    assert_eq!(next.execute("file.recovery.list", &json!({})).unwrap()["copies"], json!([]));
}

/// A copy in an area of `root` whose document holds an image → the file it is discarded by, the area's folder and the
/// image's file.
fn saved_with_an_image(root: &std::path::Path) -> (String, std::path::PathBuf, std::path::PathBuf) {
    let (mut old, area) = saved_in(root);
    let art = vectorcraft_doc::ImageBlob::new("image/png", crate::tests_links::png(1, 1, [20, 40, 60]));
    Arc::make_mut(&mut old.doc_mut().unwrap().doc).images.insert("art".into(), art);
    old.execute("file.recovery.save", &json!({})).unwrap();
    drop(old);
    let dir = root.join(&area);
    let image = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "blob")).unwrap();
    (format!("{area}/Untitled-1-1"), dir, image)
}

/// A discard that names a copy whose image was cut short deletes the document and the details. The image stays, with a
/// warning, also when the details were cut short and don't say that there is one.
#[test]
fn a_copy_with_a_damaged_image_is_discarded_by_name() {
    for details_too in [false, true] {
        let scratch = crate::tests_links::Folder::new("recovery-damaged-image");
        let root = &scratch.0;
        let (file, dir, image) = saved_with_an_image(root);
        cut_short(&image);
        if details_too {
            cut_short(&dir.join(DETAILS));
        }
        let mut next = other_app(root);
        let list = next.execute("file.recovery.list", &json!({})).unwrap();
        let row = &list["copies"][0];
        assert_eq!(json!([row["copyOnly"], row["damaged"], row["discardable"]]), json!([true, false, true]), "{details_too}");
        assert_eq!(next.execute("file.recovery.discard", &json!({})).unwrap()["discarded"], json!([]), "{details_too}");
        let discarded = next.execute("file.recovery.discard", &json!({"file": file})).unwrap();
        assert_eq!(discarded, json!({"discarded": [file], "warnings": [CLEANUP_WARNING]}), "{details_too}");
        assert_eq!([DOCUMENT, DETAILS].map(|f| dir.join(f).exists()), [false; 2], "{details_too}");
        assert!(image.exists(), "{details_too}");
        assert_eq!(next.execute("file.recovery.list", &json!({})).unwrap()["copies"], json!([]), "{details_too}");
    }
}

/// An image whose file is gone leaves its receipt. A discard by name deletes that as well when the details name the image,
/// and the folder with it. Otherwise the receipt stays, and the discard warns about it.
#[test]
fn a_discard_by_name_removes_or_reports_the_receipt_of_a_missing_image() {
    for details_too in [false, true] {
        let scratch = crate::tests_links::Folder::new("recovery-missing-image");
        let root = &scratch.0;
        let (file, dir, image) = saved_with_an_image(root);
        std::fs::remove_file(image).unwrap();
        if details_too {
            cut_short(&dir.join(DETAILS));
        }
        let discarded = other_app(root).execute("file.recovery.discard", &json!({"file": file})).unwrap();
        let warnings = if details_too { json!([CLEANUP_WARNING]) } else { json!([]) };
        assert_eq!(discarded, json!({"discarded": [file], "warnings": warnings}), "{details_too}");
        let receipts = std::fs::read_dir(&dir)
            .map_or(0, |entries| entries.filter(|e| e.as_ref().is_ok_and(|e| e.file_name().to_string_lossy().starts_with(".vc-"))).count());
        assert_eq!((dir.exists(), receipts), (details_too, usize::from(details_too)), "{details_too}");
    }
}

/// An image whose bytes were replaced with its size and time kept stays as well. Only its bytes tell, so the copy is
/// discarded with the others, and the discard warns about the image.
#[test]
fn a_discard_of_every_copy_warns_about_a_replaced_image() {
    let scratch = crate::tests_links::Folder::new("recovery-replaced-image-discard");
    let root = &scratch.0;
    let (file, dir, image) = saved_with_an_image(root);
    let replaced = replace_in_place(&image);
    let discarded = other_app(root).execute("file.recovery.discard", &json!({})).unwrap();
    assert_eq!(discarded, json!({"discarded": [file], "warnings": [CLEANUP_WARNING]}));
    assert_eq!([DOCUMENT, DETAILS].map(|f| dir.join(f).exists()), [false; 2]);
    assert_eq!(std::fs::read(image).unwrap(), replaced);
}

/// A discard deletes a copy whose details can't be deleted, and warns about them.
#[test]
fn a_discard_warns_about_details_that_stay() {
    let scratch = crate::tests_links::Folder::new("recovery-details-folder");
    let root = &scratch.0;
    let (old, area) = saved_in(root);
    drop(old);
    let [document, details] = [DOCUMENT, DETAILS].map(|f| root.join(&area).join(f));
    std::fs::remove_file(&details).unwrap();
    std::fs::create_dir(&details).unwrap();
    let file = format!("{area}/Untitled-1-1");
    let discarded = other_app(root).execute("file.recovery.discard", &json!({"file": file})).unwrap();
    assert_eq!(discarded, json!({"discarded": [file], "warnings": [CLEANUP_WARNING]}));
    assert!(!document.exists() && details.is_dir());
}

/// What a [`DiscardStore`] does otherwise than the store in it.
enum DiscardBehavior {
    /// Deleting a document works and returns an error.
    FailAfterRemovingDocument,
    /// It owns no document, and a check of one for damage panics.
    LeaveUnownedDocument,
}

/// A store in memory for discards.
struct DiscardStore {
    inner: Arc<MemoryStore>,
    behavior: DiscardBehavior,
}

impl RecoveryStore for DiscardStore {
    fn list(&self) -> std::result::Result<Vec<String>, String> {
        self.inner.list()
    }
    fn read(&self, name: &str) -> std::result::Result<Vec<u8>, String> {
        self.inner.read(name)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> std::result::Result<(), String> {
        self.inner.write(name, bytes)
    }
    fn remove(&self, name: &str) -> std::result::Result<(), String> {
        self.inner.remove(name)?;
        if name.ends_with(".vectorcraft") && matches!(self.behavior, DiscardBehavior::FailAfterRemovingDocument) {
            return Err("could not remove the receipt".into());
        }
        Ok(())
    }
    fn location(&self) -> String {
        self.inner.location()
    }
    fn lock(&self, area: &str) -> std::result::Result<cmd::recovery::Lock, String> {
        self.inner.lock(area)
    }
    fn owns(&self, name: &str) -> bool {
        !name.ends_with(".vectorcraft") || matches!(self.behavior, DiscardBehavior::FailAfterRemovingDocument)
    }
    fn damage(&self, name: &str) -> Option<vectorcraft_format::Damage> {
        assert!(matches!(self.behavior, DiscardBehavior::FailAfterRemovingDocument), "discard checked damage for {name}");
        self.inner.damage(name)
    }
    fn now(&self) -> Option<i64> {
        self.inner.now()
    }
}

/// A discard reports the copy as gone when deleting its document succeeds and cleaning up its receipt fails.
#[test]
fn a_discard_warns_when_document_cleanup_fails_after_deletion() {
    for named in [true, false] {
        let (mut old, memory) = session();
        let saved = old.execute("file.recovery.save", &json!({})).unwrap();
        let file = saved["saved"][0]["file"].as_str().unwrap();
        drop(old);
        let mut next = relaunch(&memory);
        next.recovery.set_store(Arc::new(DiscardStore { inner: memory, behavior: DiscardBehavior::FailAfterRemovingDocument }));
        let params = if named { json!({"file": file}) } else { json!({}) };
        let discarded = next.execute("file.recovery.discard", &params).unwrap();
        assert_eq!(discarded, json!({"discarded": [file], "warnings": [CLEANUP_WARNING]}), "named: {named}");
        assert_eq!(next.execute("file.recovery.list", &json!({})).unwrap()["copies"], json!([]));
    }
}

/// A discard of every copy leaves an unowned document without checking it for damage.
#[test]
fn a_discard_of_every_copy_skips_damage_checks_for_an_unowned_document() {
    let (mut old, memory) = session();
    let saved = old.execute("file.recovery.save", &json!({})).unwrap();
    let file = saved["saved"][0]["file"].as_str().unwrap();
    let document = format!("{file}.vectorcraft");
    let bytes = memory.read(&document).unwrap();
    drop(old);
    let mut next = relaunch(&memory);
    next.recovery.set_store(Arc::new(DiscardStore { inner: memory.clone(), behavior: DiscardBehavior::LeaveUnownedDocument }));
    let discarded = next.execute("file.recovery.discard", &json!({})).unwrap();
    assert_eq!(discarded, json!({"discarded": [], "warnings": []}));
    assert_eq!(memory.read(&document).unwrap(), bytes);
}

/// A discard that names a file which can be someone else's is refused: one that is whole, one of another kind, one that the
/// app has no record of, whatever its name is, and one in a folder that the app did not make. The list warns about those
/// that can't be opened.
#[test]
fn a_discard_by_name_leaves_a_file_that_may_not_be_the_apps() {
    type Change = fn(&std::path::Path) -> &'static str;
    let cases: [(&str, Change, bool); _] = [
        (
            "a later version's document",
            |dir| {
                let later = json!({"format": "vectorcraft", "version": vectorcraft_format::VERSION + 1, "document": {}});
                std::fs::write(dir.join(DOCUMENT), later.to_string()).unwrap();
                "Untitled-1-1"
            },
            false,
        ),
        (
            "another kind of file in the document's place",
            |dir| {
                std::fs::write(dir.join(DOCUMENT), b"%PDF-1.7\n").unwrap();
                "Untitled-1-1"
            },
            true,
        ),
        (
            "a damaged document with a name of its own",
            |dir| {
                std::fs::write(dir.join("Plan.vectorcraft"), b"{").unwrap();
                "Plan"
            },
            true,
        ),
        (
            "a damaged document with the name of a copy and no record",
            |dir| {
                std::fs::write(dir.join("Plan-1.vectorcraft"), b"{").unwrap();
                "Plan-1"
            },
            true,
        ),
        (
            "a damaged document in a folder without the app's mark",
            |dir| {
                cut_short(&dir.join(DOCUMENT));
                std::fs::remove_file(dir.join(".vectorcraft-recovery-area")).unwrap();
                "Untitled-1-1"
            },
            true,
        ),
        (
            "a damaged document with empty receipts",
            |dir| {
                cut_short(&dir.join(DOCUMENT));
                let paths = receipts(dir);
                assert!(!paths.is_empty());
                for path in paths {
                    std::fs::write(path, b"").unwrap();
                }
                "Untitled-1-1"
            },
            true,
        ),
        (
            "a damaged document with receipts from other entries",
            |dir| {
                cut_short(&dir.join(DOCUMENT));
                let paths = receipts(dir);
                assert!(paths.len() >= 2);
                let mut contents: Vec<_> = paths.iter().map(|path| std::fs::read(path).unwrap()).collect();
                contents.rotate_left(1);
                for (path, bytes) in paths.into_iter().zip(contents) {
                    std::fs::write(path, bytes).unwrap();
                }
                "Untitled-1-1"
            },
            true,
        ),
    ];
    for (what, change, damaged) in cases {
        let scratch = crate::tests_links::Folder::new("recovery-not-the-apps");
        let root = &scratch.0;
        let (old, area) = saved_in(root);
        drop(old);
        let name = change(&root.join(&area));
        let (file, path) = (format!("{area}/{name}"), root.join(&area).join(format!("{name}.vectorcraft")));
        let bytes = std::fs::read(&path).unwrap();
        let mut next = other_app(root);
        let list = next.execute("file.recovery.list", &json!({})).unwrap();
        let row = list["copies"].as_array().unwrap().iter().find(|c| c["file"] == file).unwrap();
        assert_eq!(json!([row["copyOnly"], row["damaged"], row["discardable"]]), json!([true, damaged, false]), "{what}");
        let warning = format!(
            "The file {file}.vectorcraft in the Data Recovery folder can't be opened. Move it to another folder, or delete it if you don't need it."
        );
        assert_eq!(list["warnings"], if damaged { json!([warning]) } else { json!([]) }, "{what}");
        let refusal = next.execute("file.recovery.discard", &json!({"file": file})).unwrap_err().to_string();
        let why = if damaged { "is damaged but cannot be discarded" } else { "can be recovered as a copy but cannot be discarded" };
        assert!(refusal.contains(why), "{what}: {refusal}");
        next.execute("file.recovery.discard", &json!({})).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "{what}");
    }
}

/// A document of more than 256 MiB that does not fit the free memory is not read to look for damage. It is listed as one
/// that can be opened, and a discard that names it is refused.
#[test]
fn a_document_too_large_for_the_free_memory_is_not_checked_for_damage() {
    let scratch = crate::tests_links::Folder::new("recovery-too-large");
    let root = &scratch.0;
    let (old, area) = saved_in(root);
    drop(old);
    let document = root.join(&area).join(DOCUMENT);
    std::fs::OpenOptions::new().write(true).open(&document).unwrap().set_len((256 << 20) + 1).unwrap();
    let mut next = other_app(root);
    let mut run = |command, params: serde_json::Value| vectorcraft_doc::source::with_free(Some(0), None, || next.execute(command, &params));
    let list = run("file.recovery.list", json!({})).unwrap();
    let row = &list["copies"][0];
    assert_eq!(json!([row["copyOnly"], row["damaged"], row["discardable"]]), json!([true, false, false]));
    assert_eq!(list["warnings"], json!([]));
    assert!(run("file.recovery.discard", json!({"file": format!("{area}/Untitled-1-1")})).is_err());
    assert!(document.exists());
}

/// No read permission on one directory, but its lock can still be checked. Never assume a
/// running instance has no keeps- marker there. As soon as it exits the good draft is usable.
#[cfg(unix)]
#[test]
fn shared_root_unlistable_sibling_does_not_hide_unrelated_drafts() {
    use std::os::unix::fs::PermissionsExt as _;
    if rustix::process::geteuid().is_root() {
        return;
    }
    let scratch = crate::tests_links::Folder::new("recovery-inaccessible-sibling");
    let root = &scratch.0;
    let (a, area) = saved_in(root);
    drop(a);
    let (b, hidden) = saved_in(root);
    let hidden = root.join(hidden);
    let path = hidden.join("Untitled-1-1.vectorcraft");
    let bytes = std::fs::read(&path).unwrap();
    std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o300)).unwrap();
    let mut c = other_app(root);
    let list = c.execute("file.recovery.list", &json!({})).unwrap();
    assert_eq!(list["copies"][0]["running"], true);
    drop(b);
    let list = c.execute("file.recovery.list", &json!({})).unwrap();
    assert_eq!(list["copies"][0]["file"], format!("{area}/Untitled-1-1"));
    assert_eq!(list["copies"][0]["running"], false);
    assert_eq!(list["warnings"].as_array().unwrap().len(), 1);
    let r = c.execute("file.recovery.restore", &json!({})).unwrap();
    std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(r["warnings"].as_array().unwrap().len(), 1);
    assert_eq!(restored(r), 1);
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}

/// A copy that opens without its file is named as the recovery prompt names it (the document's
/// tab when the copy was written), not after a title stored inside the document, such as the name
/// of the file it was imported from. A copy of that recovered document opens under the same name.
#[test]
fn a_copy_opened_without_its_file_is_named_as_the_prompt_names_it() {
    let scratch = crate::tests_links::Folder::new("recovery-copy-title");
    let root = &scratch.0;
    let mut first = other_app(root);
    first.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
    Arc::make_mut(&mut first.doc_mut().unwrap().doc).title = "input".into();
    first.execute("file.saveAs", &json!({"path": root.join("sample.vectorcraft")})).unwrap();
    first.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    first.execute("file.recovery.save", &json!({})).unwrap();
    let area = root.join(first.recovery.own_area().unwrap());
    drop(first);
    // An older version's folder: no marker, lock or records, so the draft opens only as a copy.
    for entry in std::fs::read_dir(&area).unwrap().flatten() {
        if entry.file_name().to_string_lossy().starts_with('.') {
            std::fs::remove_file(entry.path()).unwrap();
        }
    }
    let mut next = other_app(root);
    let list = next.execute("file.recovery.list", &json!({})).unwrap();
    assert_eq!((&list["copies"][0]["title"], &list["copies"][0]["copyOnly"]), (&json!("sample.vectorcraft"), &json!(true)));
    let r = next.execute("file.recovery.restore", &json!({})).unwrap();
    assert_eq!(r["restored"][0]["title"], "sample [Recovered]");
    assert_eq!(next.doc().unwrap().title(), "sample [Recovered]");
    assert_eq!(next.doc().unwrap().doc.info_title(), "input", "File Info and exports keep the document's title");
    // That document's own copy, after another crash.
    next.execute("shape.ellipse", &json!({"x": 12, "y": 12, "width": 4, "height": 4})).unwrap();
    let saved = next.execute("file.recovery.save", &json!({})).unwrap();
    let file = saved["saved"][0]["file"].as_str().unwrap().to_string();
    drop(next);
    let mut third = other_app(root);
    let r = third.execute("file.recovery.restore", &json!({"file": file})).unwrap();
    assert_eq!(r["restored"][0]["title"], "sample [Recovered]");
    assert_eq!(third.doc().unwrap().doc.info_title(), "input");
}

#[test]
fn restoring_a_draft_keeps_its_file_info_title() {
    let (mut s, store) = session();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.title = "input".into();
    doc.metadata.title = Some("File Info title".into());
    let saved = s.execute("file.recovery.save", &json!({})).unwrap();
    let entry = format!("{}.json", saved["saved"][0]["file"].as_str().unwrap());
    drop(s);
    let details = json!({"title": "sample.vectorcraft", "name": "sample", "format": "vectorcraft"});
    store.write(&entry, details.to_string().as_bytes()).unwrap();

    let mut s = relaunch(&store);
    assert_eq!(offered(&mut s), ["sample.vectorcraft"]);
    let r = s.execute("file.recovery.restore", &json!({})).unwrap();
    assert_eq!(r["restored"][0]["title"], "sample [Recovered]");
    assert_eq!(s.doc().unwrap().doc.metadata.title.as_deref(), Some("File Info title"));
}

/// Older details give only the tab title. Without details, the copy uses its stored title or, if
/// that is empty, its file name in the store.
#[test]
fn older_or_missing_details_still_name_the_recovered_copy() {
    let details = [
        ("input.v3", Some("sample.vectorcraft"), Some("sample")),
        ("input.v3", Some("sample.v2 [Recovered]"), Some("sample.v2")),
        ("input.v3", Some("sample.v2 [Converted]"), Some("sample.v2")),
        ("draft [Converted]", Some("draft [Converted]"), Some("draft [Converted]")),
        ("input.v3", None, Some("input.v3")),
        ("", None, None),
    ];
    for (own, title, want) in details {
        let (mut s, store) = session();
        Arc::make_mut(&mut s.doc_mut().unwrap().doc).title = own.into();
        let saved = s.execute("file.recovery.save", &json!({})).unwrap();
        let file = saved["saved"][0]["file"].as_str().unwrap();
        let entry = format!("{file}.json");
        drop(s);
        match title {
            Some(title) => store.write(&entry, json!({"title": title, "format": "vectorcraft"}).to_string().as_bytes()).unwrap(),
            None => store.remove(&entry).unwrap(),
        }
        let mut s = relaunch(&store);
        let r = s.execute("file.recovery.restore", &json!({})).unwrap();
        let name = want.unwrap_or_else(|| file.split_once('/').unwrap().1);
        assert_eq!(r["restored"][0]["title"], format!("{name} [Recovered]"), "{own:?}, {title:?}");
    }
}

#[test]
fn restoring_an_empty_title_keeps_the_original_path() {
    let dir = vectorcraft_testkit::TempDir::new("recovery-empty-title");
    let path = dir.join("sample.vectorcraft");
    let (mut s, store) = session();
    s.execute("file.saveAs", &json!({"path": path})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 12, "y": 12, "width": 4, "height": 4})).unwrap();
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).title.clear();
    s.execute("file.recovery.save", &json!({})).unwrap();
    drop(s);

    let mut s = relaunch(&store);
    let r = s.execute("file.recovery.restore", &json!({})).unwrap();
    assert_eq!(restored(r), 1);
    let st = s.doc().unwrap();
    assert_eq!(st.doc.title, "sample");
    assert_eq!(st.path.as_deref(), Some(path.to_str().unwrap()));
}

/// The copy in the store is named after the document: every part of a title without a file, less a file
/// extension the app knows, or the stem of its file. What a file name can't have becomes `-`.
#[test]
fn a_recovery_copy_has_the_whole_name_of_its_document() {
    let rows = [
        ("sample.v2", None, "sample-v2-1"),
        ("logo.svg", None, "logo-1"),
        ("Untitled-1", Some("/art/Poster: final.v3.vectorcraft"), "Poster- final-v3-1"),
    ];
    for (title, path, copy) in rows {
        let (mut s, store) = session();
        let st = s.doc_mut().unwrap();
        Arc::make_mut(&mut st.doc).title = title.into();
        st.path = path.map(Into::into);
        s.execute("file.recovery.save", &json!({})).unwrap();
        assert_eq!(copies(store.as_ref()), [copy], "{title} at {path:?}");
    }
}

/// A document without a file keeps every part of its name through one recovery after another,
/// whether or not a new copy was written in between. Only a file extension the app knows goes.
#[test]
fn a_name_with_a_dot_survives_repeated_recoveries() {
    let names = [
        ("sample.v2", "sample.v2"),
        ("logo.svg.vectorcraft", "logo.svg"),
        ("art.png", "art"),
        ("notes.template", "notes.template"),
        ("draft [Converted]", "draft [Converted]"),
    ];
    for (title, name) in names {
        let (mut s, store) = session();
        Arc::make_mut(&mut s.doc_mut().unwrap().doc).title = title.into();
        s.execute("file.recovery.save", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().title(), title);
        drop(s);
        let mut prompt = title.to_string();
        let shown = format!("{name} [Recovered]");
        for new_copy in [false, true, false] {
            let mut s = relaunch(&store);
            assert_eq!(offered(&mut s), [prompt.as_str()], "{title}");
            let r = s.execute("file.recovery.restore", &json!({})).unwrap();
            assert_eq!(r["restored"][0]["title"], shown.as_str(), "{title}");
            let unsaved = s.execute("document.save", &json!({})).unwrap();
            assert_eq!(unsaved["name"], format!("{name}.vectorcraft"), "{title}");
            if new_copy {
                s.execute("shape.ellipse", &json!({"x": 12, "y": 12, "width": 4, "height": 4})).unwrap();
                let saved = s.execute("file.recovery.save", &json!({})).unwrap();
                assert_eq!(saved["saved"][0]["title"], shown.as_str(), "{title}");
            }
            prompt.clone_from(&shown);
        }
    }
}
