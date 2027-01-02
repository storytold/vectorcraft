//! Missing fonts: listed (`text.missingFonts`), their files found in a folder on threads of their
//! own (`text.findFontFiles`), and copied into a folder without replacing a file there. These tests
//! never set VectorCraft's Fonts folder and never add a font to the process's font database:
//! `tests/it/font_folder.rs` does both, in a process of its own.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::cmd::findfiles::{self, Rules};
use crate::cmd::fontfiles::{self};
use crate::{EngineError, Session};

include!("../../../engine/src/tests/support/fontfiles.rs");

/// New point type in `font` and `style` → its id.
fn text(s: &mut Session, y: f64, font: &str, style: &str) -> u64 {
    s.execute("text.create", &json!({"x": 10, "y": y, "text": "Ab", "font": font, "style": style})).unwrap()["id"].as_u64().unwrap()
}

fn bundled(file: &str) -> Vec<u8> {
    std::fs::read(vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts").join(file)).unwrap()
}

#[test]
fn missing_fonts_are_listed_symbols_included() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    text(&mut s, 20.0, "No Such Font Family", "Regular");
    // Type naming another version of a missing font is listed with it.
    let other = vectorcraft_doc::NodeId(text(&mut s, 40.0, "No Such Font Family", "Regular"));
    s.edit("version", |d, _| {
        if let vectorcraft_doc::NodeKind::Text(t) = &mut d.node_mut(other).unwrap().kind {
            t.runs.iter_mut().for_each(|r| r.style.font_version = Some("Version 2.000".into()));
        }
        Ok(())
    })
    .unwrap();
    // A style no Source Sans 3 has, bundled or installed.
    text(&mut s, 60.0, "Source Sans 3", "Black Wide");
    text(&mut s, 100.0, "Source Sans 3", "Semibold");
    let id = text(&mut s, 140.0, "Symbol Only Family", "Bold");
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("symbol.new", &json!({})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    // CSS generic families, which no font file provides, are left out.
    text(&mut s, 180.0, "sans-serif", "Regular");
    text(&mut s, 220.0, "SERIF", "Bold");
    let r = s.execute("text.missingFonts", &json!({})).unwrap();
    let rows: Vec<(&str, &str, &str)> = r["fonts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["family"].as_str().unwrap(), f["style"].as_str().unwrap(), f["status"].as_str().unwrap()))
        .collect();
    assert_eq!(
        rows,
        [("No Such Font Family", "Regular", "missing"), ("Source Sans 3", "Black Wide", "substitute"), ("Symbol Only Family", "Bold", "missing")]
    );
    assert_eq!((r["count"].as_u64(), r["fonts"][1]["resolved"]["family"].as_str()), (Some(3), Some("Source Sans 3")));
    assert!(r.get("fontsNextToDocument").is_none(), "an unsaved document has no folder");
    let listed = s.execute("text.fonts", &json!({})).unwrap();
    assert!(listed.as_array().unwrap().iter().any(|f| f["family"] == "Symbol Only Family" && f["status"] == "missing"), "{listed}");
    assert!(listed.as_array().unwrap().iter().any(|f| f["family"] == "sans-serif" && f["status"] == "missing"), "{listed}");
    assert!(matches!(Session::new().execute("text.missingFonts", &json!({})), Err(EngineError::Disabled(..))));
}

/// A document uses a font that its type names, also in the art of a symbol, by family and style in any letter case.
#[test]
fn a_document_uses_the_fonts_its_type_names() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    text(&mut s, 20.0, "No Such Font Family", "Bold");
    let id = text(&mut s, 60.0, "Symbol Only Family", "Regular");
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("symbol.new", &json!({})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let uses = |family, styles: &[&str]| fontfiles::uses_font(&s.doc().unwrap().doc, family, styles);
    assert!(uses("No Such Font Family", &["Bold"]) && uses(" no such font family", &["Regular", "bold"]));
    assert!(uses("Symbol Only Family", &["Regular"]));
    assert!(!uses("No Such Font Family", &["Regular"]) && !uses("No Such Font", &["Bold"]) && !uses("No Such Font Family", &[]));
}

/// A font whose name is longer than 256 bytes is left out of the list, and a search for the fonts
/// listed finds the other fonts' files.
#[test]
fn an_overlong_font_name_leaves_the_other_fonts_searchable() {
    let (_dir, root) = folder("long-name");
    std::fs::write(root.join("Findme.otf"), vectorcraft_testkit::fonts::renamed("Findme Sans 3")).unwrap();
    let mut s = session_for(&root);
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    text(&mut s, 20.0, &"L".repeat(300), "Regular");
    text(&mut s, 60.0, "Findme Sans 3", "Regular");
    let listed = s.execute("text.missingFonts", &json!({})).unwrap();
    let fonts: Vec<Value> = listed["fonts"].as_array().unwrap().iter().map(|f| json!({"family": f["family"], "style": f["style"]})).collect();
    assert_eq!(fonts, [json!({"family": "Findme Sans 3", "style": "Regular"})]);
    s.execute("text.findFontFiles", &json!({"folder": root, "fonts": fonts})).unwrap();
    assert_eq!(finished(&mut s)["fonts"][0]["files"], json!([root.join("Findme.otf")]));
}

/// The Fonts folder next to a document is offered only where a search may start: not inside other
/// apps' folders, such as the attachments a mail app keeps in the home folder's Library.
#[test]
fn the_fonts_folder_next_to_a_document_in_another_apps_folder_isnt_offered() {
    let (_dir, root) = folder("next-to");
    let home = root.join("Users/me");
    let mut s = Session::new();
    s.search_rules = Some(Rules { home: Some(home.clone()), ..Rules::default() });
    for (dir, offered) in [("Library/Mail Downloads/pkg", false), ("Documents/pkg", true)] {
        std::fs::create_dir_all(home.join(dir).join("Fonts")).unwrap();
        for imported in [false, true] {
            let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
            doc.title = "doc".into();
            let source = home.join(dir).join("doc.ai").to_string_lossy().into_owned();
            s.add_document(doc, (!imported).then_some(source.clone()));
            if imported {
                s.doc_mut().unwrap().links_from = Some(source);
            }
            text(&mut s, 20.0, "No Such Font Family", "Regular");
            let r = s.execute("text.missingFonts", &json!({})).unwrap();
            assert_eq!(r.get("fontsNextToDocument").is_some(), offered, "{dir}, imported={imported}: {r}");
        }
    }
}

/// A document read from a file of another app (a `.ai`) has no path of its own: the Fonts folder
/// is looked for beside the file it was read from, as its links are.
#[test]
fn the_fonts_folder_next_to_the_file_a_document_was_read_from_is_offered() {
    let (_dir, root) = folder("read-from");
    std::fs::create_dir_all(root.join("pkg/Fonts")).unwrap();
    let mut s = session_for(&root);
    let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
    doc.title = "doc".into();
    s.add_document(doc, None);
    s.doc_mut().unwrap().links_from = Some(root.join("pkg/art.ai").to_string_lossy().into_owned());
    text(&mut s, 20.0, "No Such Font Family", "Regular");
    let r = s.execute("text.missingFonts", &json!({})).unwrap();
    assert_eq!(
        r["fontsNextToDocument"].as_str().map(std::fs::canonicalize).transpose().unwrap(),
        Some(std::fs::canonicalize(root.join("pkg/Fonts")).unwrap()),
        "{r}"
    );
}

/// A caller confined to some folders is offered the Fonts folder beside the file a document was
/// read from only when it may read that folder.
#[test]
fn the_fonts_folder_beside_the_source_file_is_not_offered_outside_the_read_roots() {
    let (_dir, root) = folder("read-roots");
    std::fs::create_dir_all(root.join("pkg/Fonts")).unwrap();
    std::fs::create_dir_all(root.join("other")).unwrap();
    let mut s = session_for(&root);
    let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
    doc.title = "doc".into();
    s.add_document(doc, None);
    s.doc_mut().unwrap().links_from = Some(root.join("pkg/art.ai").to_string_lossy().into_owned());
    text(&mut s, 20.0, "No Such Font Family", "Regular");
    let roots = |folder: &str| crate::file_access::AutomationRoots::new(&[&root.join(folder)], &[]).unwrap().unwrap();
    let (outside, inside) = (roots("other"), roots("pkg"));
    let r = crate::file_access::confine(Some(&outside), || s.execute("text.missingFonts", &json!({}))).unwrap();
    assert!(r.get("fontsNextToDocument").is_none(), "{r}");
    let r = crate::file_access::confine(Some(&inside), || s.execute("text.missingFonts", &json!({}))).unwrap();
    assert!(r.get("fontsNextToDocument").is_some(), "{r}");
}

/// Once saved elsewhere, the document searches beside its own file, not its old import source.
#[test]
fn the_saved_document_font_folder_takes_precedence_over_its_import_source() {
    let (_dir, root) = folder("saved-before-source");
    std::fs::create_dir_all(root.join("saved/Fonts")).unwrap();
    std::fs::create_dir_all(root.join("source/Fonts")).unwrap();
    let mut s = session_for(&root);
    let doc = vectorcraft_doc::Document::new(100.0, 100.0);
    s.add_document(doc, Some(root.join("saved/art.vectorcraft").to_string_lossy().into_owned()));
    s.doc_mut().unwrap().links_from = Some(root.join("source/art.ai").to_string_lossy().into_owned());
    text(&mut s, 20.0, "No Such Font Family", "Regular");
    let r = s.execute("text.missingFonts", &json!({})).unwrap();
    assert_eq!(
        r["fontsNextToDocument"].as_str().map(std::fs::canonicalize).transpose().unwrap(),
        Some(std::fs::canonicalize(root.join("saved/Fonts")).unwrap()),
        "{r}"
    );
    std::fs::remove_dir(root.join("saved/Fonts")).unwrap();
    let r = s.execute("text.missingFonts", &json!({})).unwrap();
    assert!(r.get("fontsNextToDocument").is_none(), "a saved document must not offer fonts from its old import source: {r}");
}

/// A document opened by a relative path gives the Fonts folder next to it as an absolute path,
/// which `text.findFontFiles` takes.
#[cfg(unix)]
#[test]
fn the_fonts_folder_next_to_a_document_is_an_absolute_path() {
    let (_dir, root) = folder("relative");
    std::fs::create_dir_all(root.join("pkg/Fonts")).unwrap();
    let cwd = std::env::current_dir().unwrap();
    let up: PathBuf = cwd.components().skip(1).map(|_| std::path::Component::ParentDir).collect();
    let relative = up.join(root.join("pkg/doc.vectorcraft").strip_prefix("/").unwrap()).display().to_string();
    assert!(Path::new(&relative).is_relative());
    let mut s = session_for(&root);
    let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
    doc.title = "doc".into();
    s.add_document(doc, Some(relative));
    text(&mut s, 20.0, "No Such Font Family", "Regular");
    let next = s.execute("text.missingFonts", &json!({})).unwrap()["fontsNextToDocument"].as_str().unwrap().to_string();
    assert!(Path::new(&next).is_absolute(), "{next}");
    assert_eq!(std::fs::canonicalize(&next).unwrap(), root.join("pkg/Fonts"));
    assert!(s.execute("text.findFontFiles", &json!({"folder": next})).is_ok());
    assert_ne!(finished(&mut s)["state"], "failed");
}

#[test]
fn a_search_finds_a_missing_fonts_file_by_its_names() {
    let (_dir, root) = folder("find");
    std::fs::create_dir_all(root.join("x/y")).unwrap();
    std::fs::write(root.join("x/y/Findme.otf"), vectorcraft_testkit::fonts::renamed("Findme Sans 3")).unwrap();
    std::fs::write(root.join("other.ttf"), bundled("SourceSerif4-Regular.ttf")).unwrap();
    std::fs::write(root.join("readme.txt"), "Findme Sans 3").unwrap();
    let mut s = session_for(&root);
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    text(&mut s, 20.0, "Findme Sans 3", "Regular");
    // Never found: the search reads the whole folder.
    text(&mut s, 60.0, "No Such Font Family", "Regular");
    let r = s.execute("text.findFontFiles", &json!({"folder": root})).unwrap();
    assert!(matches!(r["state"].as_str(), Some("searching" | "done")), "{r}");
    let id = r["id"].clone();
    let r = finished(&mut s);
    assert_eq!((&r["state"], &r["id"], r.get("stopped")), (&json!("done"), &id, None), "{r}");
    let found = root.join("x").join("y").join("Findme.otf").to_string_lossy().into_owned();
    let findme = r["fonts"].as_array().unwrap().iter().find(|f| f["family"] == "Findme Sans 3").cloned().unwrap();
    assert_eq!((findme["status"].as_str(), findme["files"].clone()), (Some("missing"), json!([found])));
    assert_eq!(r["searched"]["fontFiles"], 2, "the font files are read, not the text file: {r}");
    assert_eq!(r["folder"], json!(root));
    // Fonts given by name: the search ends once each has a file.
    let r = s.execute("text.findFontFiles", &json!({"folder": root, "fonts": [{"family": "Findme Sans 3"}]})).unwrap();
    assert_ne!(r["id"], id, "a new search");
    let r = finished(&mut s);
    assert_eq!((&r["state"], &r["fonts"][0]["files"]), (&json!("done"), &json!([found])), "{r}");
    // Fonts that are available aren't looked for.
    let r = s.execute("text.findFontFiles", &json!({"folder": root, "fonts": [{"family": "Source Sans 3"}]}));
    assert!(matches!(r, Err(EngineError::BadParams { .. })), "{r:?}");
    // Stopped by a new search, or by `stop`.
    s.execute("text.findFontFiles", &json!({"folder": root})).unwrap();
    let r = s.execute("text.findFontFiles", &json!({"stop": true})).unwrap();
    assert!(matches!(r["state"].as_str(), Some("stopped" | "done")), "{r}");
}

/// A caller confined by read roots sees, in the replies to a search another caller started, only
/// the files found inside its read roots, and the folder searched and a failed search's path only
/// when they are inside them.
#[test]
fn a_search_shows_a_confined_caller_only_paths_inside_its_read_roots() {
    let (_dir, root) = folder("read-roots");
    let font = vectorcraft_testkit::fonts::renamed("Findme Sans 3");
    let (home, wide) = (root.join("home"), root.join("lrf-wide"));
    for dir in [&home, &wide] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("Findme.otf"), &font).unwrap();
    }
    let mut s = session_for(&root);
    let roots = |read: &[&Path]| crate::file_access::AutomationRoots::new(read, &[]).unwrap().unwrap();
    let (narrow, broad) = (roots(&[&home]), roots(&[&root]));
    let ask = |s: &mut Session, r: &Arc<crate::file_access::AutomationRoots>, p: Value| {
        crate::file_access::confine(Some(r), || s.execute("text.findFontFiles", &p).unwrap())
    };
    // A font no file has keeps the search going through every folder.
    let fonts = json!([{"family": "Findme Sans 3"}, {"family": "No Such Sans"}]);
    ask(&mut s, &broad, json!({"folder": root, "fonts": fonts}));
    finished(&mut s);
    let all = ask(&mut s, &broad, json!({}));
    assert_eq!((&all["fonts"][0]["files"], &all["folder"]), (&json!([home.join("Findme.otf"), wide.join("Findme.otf")]), &json!(root)), "{all}");
    for r in [ask(&mut s, &narrow, json!({})), ask(&mut s, &narrow, json!({"stop": true}))] {
        assert!(!r.to_string().contains("lrf-wide") && r.get("folder").is_none(), "{r}");
        assert_eq!((&r["fonts"][0]["files"], &r["fonts"][0]["family"]), (&json!([home.join("Findme.otf")]), &json!("Findme Sans 3")), "{r}");
        assert_eq!((&r["state"], &r["searched"], &r["id"]), (&all["state"], &all["searched"], &all["id"]), "{r}");
    }
    // A search that failed: the reason shows without the path to a caller outside its folder.
    ask(&mut s, &broad, json!({"folder": wide.join("gone"), "fonts": fonts}));
    assert!(finished(&mut s)["error"].as_str().is_some_and(|e| e.contains("lrf-wide")));
    let r = ask(&mut s, &narrow, json!({}));
    assert_eq!((r["state"].as_str(), r["error"].as_str(), r.get("folder")), (Some("failed"), Some("the folder can't be read"), None), "{r}");
}

#[test]
fn junk_search_params_never_fail_internally() {
    let (_dir, root) = folder("junk");
    let mut s = session_for(&root);
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    text(&mut s, 20.0, "No Such Font Family", "Regular");
    let internal = |r: &crate::Result<Value>| matches!(r, Err(EngineError::Internal { .. }));
    let mut cases = vec![];
    for v in vectorcraft_testkit::strategies::junk_values() {
        cases.extend([
            json!({"folder": root, "maxSeconds": v}),
            json!({"folder": root, "fonts": v}),
            json!({"folder": root, "stop": v}),
            json!({"folder": v}),
            json!({"folder": root, "fonts": [v]}),
            json!({"folder": root, "fonts": [{"family": v}]}),
            json!({"folder": root, "fonts": [{"family": "No Such Font Family", "style": v}]}),
        ]);
        assert!(s.execute("text.addFontFiles", &json!({"files": v})).is_err());
        assert!(s.execute("text.addFontFiles", &json!({"files": [v]})).is_err());
    }
    let long = "x".repeat(257);
    let many: Vec<Value> = (0..1001).map(|i| json!({"family": format!("No Such Family {i}")})).collect();
    cases.extend([
        json!({"folder": root, "fonts": [{"family": long}]}),
        json!({"folder": root, "fonts": [{"family": "x", "style": long}]}),
        json!({"folder": root, "fonts": [{"family": "a\u{0}b"}]}),
        json!({"folder": root, "fonts": many}),
        json!({"folder": root, "fonts": many[..1000]}),
        json!({"folder": "/a\u{0}b"}),
        json!({"folder": "relative/folder"}),
        json!({"folder": "/\u{FFFD}"}),
        json!({"folder": format!("/{}", "x".repeat(4096))}),
        json!({"folder": root.join("No Such Folder")}),
    ]);
    for p in &cases {
        let r = s.execute("text.findFontFiles", p);
        assert!(!internal(&r), "{p}: {r:?}");
        // None of the junk values is a time from 1 to 600 seconds, and only `true` is a switch.
        let junk = p.get("maxSeconds").is_some() || p.get("stop").is_some_and(|stop| !stop.is_boolean());
        assert!(!junk || matches!(r, Err(EngineError::BadParams { .. })), "{p}: {r:?}");
        if r.is_ok() && p.get("folder").is_some_and(|f| f.is_string()) {
            assert_ne!(finished(&mut s)["state"], "searching", "{p}");
        }
    }
    for seconds in [0.5, 601.0] {
        let e = s.execute("text.findFontFiles", &json!({"folder": root, "maxSeconds": seconds})).unwrap_err().to_string();
        assert!(e.contains(&format!("`maxSeconds` must be from 1 to 600, not {seconds}")), "{e}");
    }
    // The same keys with good values start a search after all of those.
    for p in [
        json!({"folder": root}),
        json!({"folder": root, "maxSeconds": 1}),
        json!({"folder": root, "maxSeconds": 600}),
        json!({"folder": root, "stop": false}),
        json!({"folder": root, "fonts": [{"family": "No Such Font Family", "style": "Regular"}]}),
    ] {
        let before = s.execute("text.findFontFiles", &json!({})).unwrap()["id"].clone();
        let r = s.execute("text.findFontFiles", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
        assert!(r["id"].is_u64() && r["id"] != before, "{p}: a search of its own: {r}");
        assert_ne!(finished(&mut s)["state"], "searching", "{p}");
    }
    // After a finished search, files it didn't find aren't copied.
    for v in [json!(["/no/such.ttf"]), json!([root.join("readme.ttf")])] {
        assert!(s.execute("text.addFontFiles", &json!({"files": v})).is_err());
    }
}

#[test]
fn adding_fonts_needs_vectorcraft_s_fonts_folder() {
    let mut s = Session::new();
    let e = s.execute("text.addFontFiles", &json!({"files": ["/fonts/a.ttf"]})).unwrap_err();
    assert!(matches!(&e, EngineError::Other(m) if m.contains("isn't set here")), "{e:?}");
    // As many files as a search keeps (one for each of 1000 fonts) can be added at once.
    let files = |n: usize| json!({"files": (0..n).map(|i| format!("/fonts/{i}.ttf")).collect::<Vec<_>>()});
    let e = s.execute("text.addFontFiles", &files(1000)).unwrap_err();
    assert!(matches!(&e, EngineError::Other(m) if m.contains("isn't set here")), "{e:?}");
    assert!(matches!(s.execute("text.addFontFiles", &files(1001)).unwrap_err(), EngineError::BadParams { .. }));
}
