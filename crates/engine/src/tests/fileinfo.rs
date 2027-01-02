//! File → File Info (`file.info`): editing as one undo step, the native round trip, and the PDF,
//! PNG and SVG metadata it writes.

use serde_json::{Value, json};
use vectorcraft_doc::DocMetadata;

use crate::*;

include!("support/fileinfo.rs");

#[test]
fn a_file_with_a_title_opened_from_a_path_is_named_after_the_file() {
    let dir = std::env::temp_dir().join(format!("vc-infotitle-open-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("box.svg");
    std::fs::write(&path, svg_titled("<title>Access paths</title>")).unwrap();
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"path": path.to_str().unwrap()})).unwrap();
    assert_eq!((r["title"].as_str(), r["fileInfoTitle"].as_str()), (Some("box.svg"), Some("Access paths")));
    let r = s.execute("document.inspect", &json!({"depth": 0})).unwrap();
    assert_eq!((r["title"].as_str(), r["fileInfoTitle"].as_str()), (Some("box.svg"), Some("Access paths")));
    // The default names of what the document exports are made from the file's name, not its title.
    assert_eq!(s.doc().unwrap().doc.title, "box.svg");
    assert_eq!(crate::cmd::fileio::default_name(&s.doc().unwrap().title_file_stem(), "png"), "box.png");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_files_own_title_is_kept_by_saves_and_written_by_exports() {
    let mut s = Session::new();
    open_named(&mut s, "box.svg", svg_titled("<title>Access paths</title>").as_bytes());
    // The native file: its own title is the document's name, the File Info title survives.
    let native = b64(&s.execute("document.export", &json!({"format": "vectorcraft"})).unwrap());
    let mut t = Session::new();
    open_named(&mut t, "other.vectorcraft", &native);
    assert_eq!(titles(&mut t), ["box.svg", "Access paths"]);
    // An SVG with the editing data it carries, reopened under another name.
    let svg = s.execute("document.serialize", &json!({"format": "svg", "preserveEditing": true, "metadata": true})).unwrap()["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(svg.contains("<title>Access paths</title>") && svg.contains("<dc:title>Access paths</dc:title>"), "{svg}");
    let mut u = Session::new();
    let r = open_named(&mut u, "again.svg", svg.as_bytes());
    assert_eq!(r["restored"], true);
    assert_eq!(titles(&mut u), ["again.svg", "Access paths"]);
    // PDF: the Info `Title` and the XMP `dc:title`, shown by the viewer.
    for pdf in pdf_texts(&mut s) {
        assert!(pdf.contains("/Title(Access paths)") && xmp_title(&pdf).contains("Access paths"), "{}", xmp_title(&pdf));
        assert!(pdf.contains("/ViewerPreferences<</DisplayDocTitle true>>"), "{pdf}");
    }
    // PNG text.
    let png = b64(&s.execute("document.export", &json!({"format": "png"})).unwrap());
    assert!(crate::cmd::fileio::pngtext::text(&png).iter().any(|(k, v)| k == "Title" && v == "Access paths"));
    // The default file names are made from the document's name.
    assert_eq!(crate::cmd::fileio::default_name(&s.doc().unwrap().title_file_stem(), "pdf"), "box.pdf");
}

#[test]
fn a_default_name_without_a_letter_is_untitled() {
    for (stem, name) in [("project.v2", "project.v2.png"), ("..", "Untitled.png"), ("", "Untitled.png")] {
        assert_eq!(crate::cmd::fileio::default_name(stem, "png"), name, "{stem}");
    }
}

/// The name a document's title gives a file loses a known extension, and any extension when it is
/// the name of the document's file. Data Recovery names a document without its file, and that name
/// has no extension; one that keeps its file keeps its stored title.
#[test]
fn the_title_of_a_document_loses_the_extension_of_its_file() {
    let rows = [
        ("project.v2", None, false, "project.v2"),
        ("Poster.backup", Some("/art/Poster.backup"), false, "Poster"),
        ("project.v2", Some("/art/other.vectorcraft"), false, "project.v2"),
        ("logo.svg", None, true, "logo.svg"),
        ("logo.svg", Some("/art/other.svg"), true, "logo"),
    ];
    for (title, path, recovered, stem) in rows {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100, "name": title})).unwrap();
        let st = s.doc_mut().unwrap();
        st.path = path.map(Into::into);
        if recovered {
            st.mark_recovered();
        }
        assert_eq!(st.title_file_stem(), stem, "{title} of {path:?}, recovered: {recovered}");
    }
}

/// A title entered after Data Recovery named the document loses a known extension as any title does,
/// and an undo brings back the recovered name, whole.
#[test]
fn a_new_title_of_a_recovered_document_loses_its_extension() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "name": "logo.svg", "artboards": 2})).unwrap();
    s.doc_mut().unwrap().mark_recovered();
    let names = |s: &Session| {
        let st = s.doc().unwrap();
        (st.name_stem(), st.title_file_stem(), st.title())
    };
    let recovered = ("logo.svg".to_string(), "logo.svg".to_string(), "logo.svg [Recovered]".to_string());
    assert_eq!(names(&s), recovered);
    s.execute("file.info", &json!({"title": "Poster.svg"})).unwrap();
    assert!(s.doc().unwrap().recovered, "Save still asks where to save it");
    assert_eq!(names(&s), ("Poster".to_string(), "Poster".to_string(), "Poster [Recovered]".to_string()));
    // Without a path, an export of several artboards returns the name of each file.
    let r = s.execute("document.export", &json!({"format": "png", "useArtboards": true})).unwrap();
    let files: Vec<&str> = r["files"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(files, ["Poster-Artboard-1.png", "Poster-Artboard-2.png"]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(names(&s), recovered);
}

#[test]
fn a_pdf_opens_with_the_rating_and_author_title_its_packet_gives() {
    let mut m = DocMetadata::default();
    let f = vectorcraft_pdf::FileInfo { author_title: Some("Editor".into()), rating: Some(3), ..Default::default() };
    crate::cmd::fileinfo::read_pdf(&mut m, f);
    assert_eq!((m.author_title.as_str(), m.rating), ("Editor", 3));
}
