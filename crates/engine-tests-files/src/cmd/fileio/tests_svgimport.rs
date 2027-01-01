//! `document.open` of an SVG whose images link to files: relative links are found in the SVG's
//! folder and stay linked (Links reports them), missing ones warn and are listed in
//! `missingLinks` with a placeholder; File → Place reads them the same way.

use std::path::PathBuf;

use serde_json::json;
use vectorcraft_doc::{ImageObject, NodeKind};

use super::*;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_svgimport.rs");

#[test]
fn standard_svg_open_keeps_preserved_editing_document_size() {
    let folder = Folder::new("native-sizing");
    let path = folder.file("native.svg");
    let mut source = Session::new();
    source.execute("file.new", &json!({"width": 96, "height": 48})).unwrap();
    source.execute("document.save", &json!({"path": path, "svg": {"preserveEditing": true}})).unwrap();
    let mut opened = Session::new();
    let result = opened.execute("document.open", &json!({"path": path, "svgSizing": "standard"})).unwrap();
    assert_eq!(result["restored"], true, "{result}");
    assert_eq!(opened.doc().unwrap().doc.artboards[0].rect.width(), 96.0);
    // Turning Preserve Editing off must use physical dimensions despite the old saved true.
    let rect = opened.doc().unwrap().doc.artboards[0].rect;
    opened.execute("document.save", &json!({"svg": {"preserveEditing": false}})).unwrap();
    let mut reopened = Session::new();
    let result = reopened.execute("document.open", &json!({"path": path, "svgSizing": "standard"})).unwrap();
    assert_eq!(result["restored"], false, "{result}");
    assert_eq!(reopened.doc().unwrap().doc.artboards[0].rect, rect);
}

#[test]
fn pathless_standard_svg_save_as_keeps_geometry_on_reopen() {
    let folder = Folder::new("pathless-save-sizing");
    let source = r#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#;
    let mut session = Session::new();
    session
        .execute(
            "document.open",
            &json!({"name": "source.svg", "dataBase64": vectorcraft_format::base64_encode(source.as_bytes()), "svgSizing": "standard"}),
        )
        .unwrap();
    let state = session.doc().unwrap();
    let rect = state.doc.artboards[0].rect;
    assert_eq!(rect.width(), 72.0);
    assert!(state.path.is_none() && state.save_options.is_empty(), "Open leaves the untitled document's native Save options alone");
    let native = session.execute("document.save", &json!({})).unwrap();
    assert_eq!(native["format"], "vectorcraft", "{native}");
    let path = folder.file("saved.svg");
    session.execute("file.saveAs", &json!({"path": path, "svg": {"decimals": 2}})).unwrap();
    let mut reopened = Session::new();
    let result = reopened.execute("document.open", &json!({"path": path, "svgSizing": "standard"})).unwrap();
    assert_eq!(result["restored"], false, "{result}");
    assert_eq!(reopened.doc().unwrap().doc.artboards[0].rect, rect);
}

/// Ordinary Save writes Standard's converted size in points; repeated opens and Reverts
/// keep that physical size. Legacy continues to save and reopen bare numbers unchanged.
#[test]
fn svg_open_revert_and_ordinary_save_keep_the_chosen_sizing() {
    let folder = Folder::new("save-sizing");
    let source = r#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#;
    for extension in ["svg", "svgz"] {
        for (mode, width, saved_width) in [("standard", 72.0, "72pt"), ("legacy", 96.0, "96")] {
            let path = folder.file(&format!("{mode}.{extension}"));
            let bytes = if extension == "svgz" { vectorcraft_svg::compress(source) } else { source.as_bytes().to_vec() };
            std::fs::write(&path, bytes).unwrap();
            for params in [json!({"svg": {"decimals": 2}}), json!({}), json!({"svg": {"decimals": 3}})] {
                let mut session = Session::new();
                let result = session.execute("document.open", &json!({"path": path, "svgSizing": mode})).unwrap();
                assert_eq!(result["restored"], false, "{result}");
                assert_eq!(session.doc().unwrap().doc.artboards[0].rect.width(), width);
                // Changing the global choice must not change this tab's Revert sizing.
                session.execute("prefs.set", &json!({"key": "svgImportStandardSizing", "value": mode == "legacy"})).unwrap();
                // Revert twice before Save also checks that replacement retains the tab's choice.
                for _ in 0..2 {
                    session.execute("shape.ellipse", &json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
                    assert!(session.doc().unwrap().is_dirty());
                    session.execute("file.revert", &json!({})).unwrap();
                    assert!(!session.doc().unwrap().is_dirty());
                    assert_eq!(session.doc().unwrap().doc.artboards[0].rect.width(), width);
                }
                session.execute("shape.ellipse", &json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
                session.execute("document.save", &params).unwrap();
                let bytes = std::fs::read(&path).unwrap();
                assert_eq!(vectorcraft_svg::is_svgz(&bytes), extension == "svgz");
                let text = vectorcraft_svg::text_of(&bytes).unwrap();
                assert!(text.contains(&format!("width=\"{saved_width}\"")), "{text}");
            }
            // An explicit px request still writes bare numbers, including after Standard Open.
            let mut session = Session::new();
            session.execute("document.open", &json!({"path": path, "svgSizing": mode})).unwrap();
            session.execute("document.save", &json!({"svg": {"decimals": 2, "units": "px"}})).unwrap();
            let bytes = std::fs::read(&path).unwrap();
            assert_eq!(vectorcraft_svg::is_svgz(&bytes), extension == "svgz");
            let text = vectorcraft_svg::text_of(&bytes).unwrap();
            assert!(text.contains(&format!("width=\"{width}\"")), "{text}");
        }
    }
}

#[test]
fn standard_svg_save_copy_and_save_as_keep_geometry_on_reopen() {
    let folder = Folder::new("save-variants-sizing");
    let source = folder.file("source.svg");
    std::fs::write(&source, r#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#).unwrap();
    let mut session = Session::new();
    let result = session.execute("document.open", &json!({"path": source, "svgSizing": "standard"})).unwrap();
    assert_eq!(result["restored"], false, "{result}");
    let rect = session.doc().unwrap().doc.artboards[0].rect;
    assert_eq!(rect.width(), 72.0);
    for (command, name) in [("file.saveCopy", "copy.svgz"), ("file.saveAs", "renamed.svg")] {
        let path = folder.file(name);
        session.execute(command, &json!({"path": path, "svg": {"decimals": 2}, "useRememberedOptions": false})).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(vectorcraft_svg::is_svgz(&bytes), name.ends_with(".svgz"));
        let mut reopened = Session::new();
        let result = reopened.execute("document.open", &json!({"path": path, "svgSizing": "standard"})).unwrap();
        assert_eq!(result["restored"], false, "{result}");
        assert_eq!(reopened.doc().unwrap().doc.artboards[0].rect, rect);
    }
}

#[test]
fn standard_svg_preserve_editing_saves_keep_external_size() {
    let folder = Folder::new("preserve-editing-sizing");
    let source = br#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#;
    for extension in ["svg", "svgz"] {
        for command in ["document.save", "file.saveAs", "file.saveCopy"] {
            for pathless in [false, true] {
                let input = folder.file(&format!("source-{command}.{extension}"));
                let bytes = if extension == "svgz" { vectorcraft_svg::compress(std::str::from_utf8(source).unwrap()) } else { source.to_vec() };
                std::fs::write(&input, &bytes).unwrap();
                let mut session = Session::new();
                let open = if pathless {
                    json!({"name": input, "dataBase64": vectorcraft_format::base64_encode(&bytes), "svgSizing": "standard"})
                } else {
                    json!({"path": input, "svgSizing": "standard"})
                };
                session.execute("document.open", &open).unwrap();
                let rect = session.doc().unwrap().doc.artboards[0].rect;
                let path = folder.file(&format!("saved-{command}.{extension}"));
                for options in [json!({"preserveEditing": true}), json!({}), json!({"preserveEditing": true})] {
                    session.execute(command, &json!({"path": path, "svg": options})).unwrap();
                    let bytes = std::fs::read(&path).unwrap();
                    let text = vectorcraft_svg::text_of(&bytes).unwrap();
                    let (external, _, _) = vectorcraft_svg::import_finding_with_sizing(
                        &text,
                        &Default::default(),
                        &Default::default(),
                        vectorcraft_svg::ImportSizing::Standard,
                    )
                    .unwrap();
                    assert_eq!(external.artboards[0].rect, rect, "{command}, pathless={pathless}: {text}");
                }
                let mut replay = Session::new();
                for (recorded, params) in &session.journal {
                    replay.execute(recorded, params).unwrap();
                }
                assert_eq!(replay.doc().unwrap().doc.artboards[0].rect, rect);
            }
        }
    }
}

#[test]
fn restored_svg_preserve_editing_keeps_external_size_without_a_source_path() {
    let folder = Folder::new("restored-pathless-sizing");
    let mut source = Session::new();
    source.execute("file.new", &json!({"width": 96, "height": 48})).unwrap();
    source.execute("document.setUnits", &json!({"units": "pixels"})).unwrap();
    let saved = source.execute("document.save", &json!({"format": "svg", "svg": {"preserveEditing": true}})).unwrap();
    for command in ["document.save", "file.saveAs", "file.saveCopy"] {
        let mut session = Session::new();
        let opened =
            session.execute("document.open", &json!({"name": "source.svg", "dataBase64": saved["dataBase64"], "svgSizing": "standard"})).unwrap();
        assert_eq!(opened["restored"], true);
        let rect = session.doc().unwrap().doc.artboards[0].rect;
        let path = folder.file(&format!("{command}.svg"));
        session.execute(command, &json!({"path": path, "svg": {"preserveEditing": true}})).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let external = vectorcraft_svg::import(&text).unwrap();
        assert_eq!(external.artboards[0].rect, rect, "{command}: {text}");
    }
}

/// Closing and reopening editing data must retain the external root size, even when
/// the native ruler units are pixels or the file has no source path.
#[test]
fn restored_svg_root_sizing_survives_reopen_save_and_revert() {
    let folder = Folder::new("restored-root-sizing");
    for physical in [false, true] {
        for extension in ["svg", "svgz"] {
            let input = folder.file(&format!("source-{physical}.{extension}"));
            let mut source = Session::new();
            if physical {
                let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#;
                source
                    .execute(
                        "document.open",
                        &json!({"name": "plain.svg", "dataBase64": vectorcraft_format::base64_encode(svg), "svgSizing": "standard"}),
                    )
                    .unwrap();
            } else {
                source.execute("file.new", &json!({"width": 96, "height": 48})).unwrap();
                source.execute("document.setUnits", &json!({"units": "pixels"})).unwrap();
            }
            source.execute("document.save", &json!({"path": input, "svg": {"preserveEditing": true}})).unwrap();
            let bytes = std::fs::read(&input).unwrap();
            for sizing in ["legacy", "standard"] {
                for pathless in [false, true] {
                    for command in ["document.save", "file.saveAs", "file.saveCopy"] {
                        let mut session = Session::new();
                        let params = if pathless {
                            json!({"name": input, "dataBase64": vectorcraft_format::base64_encode(&bytes), "svgSizing": sizing})
                        } else {
                            json!({"path": input, "svgSizing": sizing})
                        };
                        let result = session.execute("document.open", &params).unwrap();
                        assert_eq!(result["restored"], true);
                        let rect = session.doc().unwrap().doc.artboards[0].rect;
                        let path = folder.file(&format!("saved.{extension}"));
                        let save = json!({"path": path, "svg": {"preserveEditing": true}});
                        // Invalid output settings must not discard the source sizing.
                        assert!(session.execute(command, &json!({"path": path, "svg": {"units": "invalid"}})).is_err());
                        for _ in 0..2 {
                            session.execute(command, &save).unwrap();
                            let output = std::fs::read(&path).unwrap();
                            let text = vectorcraft_svg::text_of(&output).unwrap();
                            let (external, _, _) = vectorcraft_svg::import_finding_with_sizing(
                                &text,
                                &Default::default(),
                                &Default::default(),
                                if physical { vectorcraft_svg::ImportSizing::Standard } else { vectorcraft_svg::ImportSizing::Legacy },
                            )
                            .unwrap();
                            assert_eq!(external.artboards[0].rect, rect, "physical={physical}, {command}, pathless={pathless}");
                            if !pathless && command != "file.saveCopy" {
                                session.execute("shape.ellipse", &json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
                                session.execute("file.revert", &json!({})).unwrap();
                            }
                        }
                        // Explicit sizing choices still win over the retained root size.
                        session.execute(command, &json!({"path": path, "svg": {"units": "px"}})).unwrap();
                        let output = std::fs::read(&path).unwrap();
                        assert!(vectorcraft_svg::text_of(&output).unwrap().contains(&format!("width=\"{}\"", rect.width())));
                        session.execute(command, &json!({"path": path, "svg": {"responsive": true}})).unwrap();
                        let output = std::fs::read(&path).unwrap();
                        let text = vectorcraft_svg::text_of(&output).unwrap();
                        let root = text.split_once("<svg ").unwrap().1.split_once('>').unwrap().0;
                        assert!(!root.contains("width="), "{root}");
                    }
                }
            }
        }
    }
}

#[test]
fn damaged_svg_editing_data_does_not_set_restored_root_sizing() {
    let text = br#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48pt">
        <metadata><vc:document xmlns:vc="urn:vectorcraft:editing">YnJva2Vu</vc:document></metadata>
        <rect width="96" height="48"/></svg>"#;
    let mut session = Session::new();
    let result = session.execute("document.open", &json!({"name": "damaged.svg", "dataBase64": vectorcraft_format::base64_encode(text)})).unwrap();
    assert_eq!(result["restored"], false);
    let st = session.doc().unwrap();
    assert!(!st.svg_open_restored && !st.svg_open_physical);
    assert_eq!(st.doc.units, vectorcraft_doc::Unit::Pixels);
    assert!(result["warnings"].as_array().unwrap().iter().any(|w| w.as_str().is_some_and(|w| w.contains("editing"))));
}

/// Explicit Document sizing must survive remembered point defaults and all option forms.
#[test]
fn standard_svg_explicit_document_units_override_physical_defaults() {
    let folder = Folder::new("explicit-document-sizing");
    let source = br#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#;
    for command in ["document.save", "file.saveAs", "file.saveCopy"] {
        for option_form in ["svg", "options", "flat"] {
            let mut session = Session::new();
            session
                .execute(
                    "document.open",
                    &json!({"name": "source.svg", "dataBase64": vectorcraft_format::base64_encode(source), "svgSizing": "standard"}),
                )
                .unwrap();
            let rect = session.doc().unwrap().doc.artboards[0].rect;
            let path = folder.file("saved.svg");
            // Seed physical output so Document must override both the default and memory.
            session.execute(command, &json!({"path": path, "svg": {"units": "pt"}})).unwrap();
            for units in ["invalid", "document", "pt"] {
                let opts = json!({"units": units, "preserveEditing": true});
                let mut params = json!({"path": path});
                if option_form == "flat" {
                    params.as_object_mut().unwrap().extend(opts.as_object().unwrap().clone());
                } else {
                    params[option_form] = opts;
                }
                if units == "invalid" {
                    let previous = std::fs::read(&path).unwrap();
                    assert!(session.execute(command, &params).is_err());
                    assert_eq!(std::fs::read(&path).unwrap(), previous);
                } else {
                    session.execute(command, &params).unwrap();
                    let svg = std::fs::read_to_string(&path).unwrap();
                    let external = vectorcraft_svg::import(&svg).unwrap();
                    assert_eq!(external.artboards[0].rect, rect, "{command}, {option_form}: {svg}");
                    assert_eq!(vectorcraft_svg::editing(&svg).unwrap().physical_size, units == "pt");
                }
            }
        }
    }
}

/// An SVG linking to `img/photo.png` (here) and `img/gone.png` (missing).
fn write_svg(dir: &Folder) -> String {
    std::fs::write(dir.file("img/photo.png"), png(300, 200)).unwrap();
    // A time the link keeps: older than the file system's time step.
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    std::fs::File::options().write(true).open(dir.file("img/photo.png")).unwrap().set_modified(old).unwrap();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="400" height="300">
        <image xlink:href="img/photo.png" x="10" y="10" width="150" height="100"/>
        <image href="img/gone.png" x="200" y="10" width="100" height="100"/></svg>"#;
    let path = dir.file("art.svg");
    std::fs::write(&path, svg).unwrap();
    path
}

fn images(s: &Session) -> Vec<ImageObject> {
    let mut out = vec![];
    s.documents()[s.active_index().unwrap()].doc.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            out.push((**im).clone());
        }
    });
    out
}

#[test]
fn opening_an_svg_links_its_images_from_its_folder() {
    let dir = Folder::new("open");
    let path = write_svg(&dir);
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"path": path})).unwrap();
    assert!(r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("gone.png")), "{r}");
    let missing = r["missingLinks"].as_array().unwrap();
    assert_eq!(missing.len(), 1, "{r}");
    assert_eq!(missing[0]["name"], "gone.png");
    assert_eq!(r["modifiedLinks"], json!([]));
    let ims = images(&s);
    assert_eq!(ims.len(), 2);
    let photo = ims[0].link.as_ref().unwrap();
    assert_eq!(PathBuf::from(&photo.path), PathBuf::from(dir.file("img/photo.png")));
    assert!(photo.modified.is_some() && photo.hash.is_some(), "{photo:?}");
    assert_eq!((ims[0].width, ims[0].height), (300, 200));
    // Links reports the found file as it is, the missing one as missing.
    let c = s.execute("links.check", &json!({})).unwrap();
    assert_eq!((c["missing"].as_u64(), c["modified"].as_u64()), (Some(1), Some(0)), "{c}");
    // Once the file is there, Update Links reads it into the placeholder's box.
    std::fs::write(dir.file("img/gone.png"), png(50, 50)).unwrap();
    let r = s.execute("links.update", &json!({})).unwrap();
    assert_eq!(r["updated"].as_array().unwrap().len(), 1, "{r}");
    let gone = &images(&s)[1];
    assert_eq!((gone.width, gone.height), (50, 50));
    let b = gone.xf.transform_rect_bbox(craft_geom::Rect::new(0.0, 0.0, 50.0, 50.0));
    assert!((b.x0 - 200.0).abs() < 1e-6 && (b.width() - 100.0).abs() < 1e-6, "{b:?}");
}

/// An SVG of 96 × 48 holding `body`.
fn svg_of(body: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48">{body}</svg>"#)
}

/// Writes `text` as the SVG or, by the name's extension, SVGZ file `path`.
fn write_as(path: &str, text: &str) {
    let bytes = if path.ends_with(".svgz") { vectorcraft_svg::compress(text) } else { text.as_bytes().to_vec() };
    std::fs::write(path, bytes).unwrap();
}

fn add_ellipse(s: &mut Session) {
    s.execute("shape.ellipse", &json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
}

/// Does `command` with `params` refuse to write because the file holds what the open left out? It
/// must not fail for another reason.
fn refuses(s: &mut Session, command: &str, params: &serde_json::Value) -> bool {
    let Err(e) = s.execute(command, params) else { return false };
    assert!(e.to_string().contains("acknowledgeLoss"), "{command}: {e}");
    true
}

/// An SVG is not written over with what reading it left out gone for good until the write says
/// `acknowledgeLoss`. Another file is written without it, and once the file is replaced it holds
/// what the document has, so the next save asks nothing.
#[test]
fn an_svg_the_open_left_things_out_of_is_not_written_over_unasked() {
    let dir = Folder::new("lossy");
    let levels = vectorcraft_svg::MAX_ELEMENT_DEPTH;
    let deep = svg_of(&format!(r#"{}<rect width="9" height="9"/>{}"#, "<g>".repeat(levels), "</g>".repeat(levels)));
    let deep = format!(r#"<image href="data:image/svg+xml;base64,{}" width="9" height="9"/>"#, vectorcraft_svg::base64_encode(deep.as_bytes()));
    let cases = [
        (deep.as_str(), "SVG images were left out"),
        (r#"<rect width="9" height="9" fill="lab(1 2 3)"/>"#, "lab(1 2 3)"),
        (r#"<image href="gone.png" width="9" height="9"/>"#, "gone.png"),
        (r#"<metadata><vc:document xmlns:vc="urn:vectorcraft:editing">YnJva2Vu</vc:document></metadata>"#, "editing data can't be read"),
    ];
    for extension in ["svg", "svgz"] {
        for (body, says) in cases {
            let (path, other) = (dir.file(&format!("art.{extension}")), dir.file(&format!("other.{extension}")));
            write_as(&path, &svg_of(body));
            let original = std::fs::read(&path).unwrap();
            let mut s = Session::new();
            let r = s.execute("document.open", &json!({"path": path})).unwrap();
            assert!(r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains(says)), "{r}");
            add_ellipse(&mut s);
            assert!(refuses(&mut s, "document.save", &json!({})), "{extension}: {says}");
            for command in ["file.saveAs", "file.saveCopy", "document.export"] {
                assert!(refuses(&mut s, command, &json!({"path": path})), "{extension}: {command}: {says}");
            }
            assert_eq!(std::fs::read(&path).unwrap(), original, "{extension}: {says}");
            s.execute("file.saveCopy", &json!({"path": other})).unwrap();
            assert!(refuses(&mut s, "document.save", &json!({})), "a copy leaves the file as it was: {extension}: {says}");
            s.execute("document.save", &json!({"acknowledgeLoss": true})).unwrap();
            assert_ne!(std::fs::read(&path).unwrap(), original, "{extension}: {says}");
            add_ellipse(&mut s);
            s.execute("document.save", &json!({})).unwrap();
        }
    }
}

#[test]
fn saving_only_artboard_files_keeps_the_source_protected() {
    let dir = Folder::new("lossy-artboards");
    let path = dir.file("art.svg");
    let original = svg_of(r#"<rect width="9" height="9" fill="lab(1 2 3)"/>"#);
    write_as(&path, &original);
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": path})).unwrap();
    s.execute("artboard.new", &json!({"x": 120, "y": 0, "width": 96, "height": 48})).unwrap();
    let copy = s.execute("file.saveCopy", &json!({"path": path, "format": "ai", "aiVersion": "7", "acknowledgeLoss": true})).unwrap();
    let files = copy["files"].as_array().unwrap();
    assert_eq!(copy["path"].as_str(), Some(path.as_str()));
    assert_eq!(files.len(), 2, "{copy}");
    for file in files {
        let file = file.as_str().unwrap();
        assert_ne!(file, path.as_str());
        assert!(std::path::Path::new(file).is_file(), "{file}");
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    assert!(refuses(&mut s, "document.save", &json!({})));
}

/// An SVG whose warnings name nothing the document lacks is saved without a question.
#[test]
fn an_svg_read_whole_is_written_over_unasked() {
    let dir = Folder::new("whole");
    // The second one's text comes in as several objects, with a warning about that.
    let bodies = [
        r##"<linearGradient id="g"><stop stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient>
            <rect width="40" height="20" fill="url(#g)"/><text y="40" font-family="No Such Family">a</text>"##,
        r#"<text x="10 40 70" y="30" direction="rtl" font-size="20">אbג</text>"#,
    ];
    for extension in ["svg", "svgz"] {
        for body in bodies {
            let path = dir.file(&format!("art.{extension}"));
            write_as(&path, &svg_of(body));
            let original = std::fs::read(&path).unwrap();
            let mut s = Session::new();
            s.execute("document.open", &json!({"path": path})).unwrap();
            assert_eq!(s.doc().unwrap().import_losses, Vec::<String>::new());
            add_ellipse(&mut s);
            s.execute("document.save", &json!({})).unwrap();
            assert_ne!(std::fs::read(&path).unwrap(), original, "{extension}: {body}");
        }
    }
}

/// Revert reads the file as it is now, and a save over it asks about what that reading left out.
#[test]
fn reverting_to_an_svg_asks_about_what_the_file_holds_now() {
    let dir = Folder::new("revert-lossy");
    let (whole, lossy) = (svg_of(r#"<rect width="9" height="9"/>"#), svg_of(r#"<rect width="9" height="9" fill="lab(1 2 3)"/>"#));
    for (opened, now, asks) in [(&whole, &lossy, true), (&lossy, &lossy, true), (&lossy, &whole, false)] {
        let path = dir.file("art.svg");
        write_as(&path, opened);
        let mut s = Session::new();
        s.execute("document.open", &json!({"path": path})).unwrap();
        add_ellipse(&mut s);
        write_as(&path, now);
        s.execute("file.revert", &json!({})).unwrap();
        add_ellipse(&mut s);
        assert_eq!(refuses(&mut s, "document.save", &json!({})), asks, "{opened} then {now}");
    }
    // After Save As to another file, a revert to that one leaves the first file guarded.
    let (first, second) = (dir.file("first.svg"), dir.file("second.svg"));
    write_as(&first, &lossy);
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": first})).unwrap();
    s.execute("file.saveAs", &json!({"path": second})).unwrap();
    add_ellipse(&mut s);
    s.execute("file.revert", &json!({})).unwrap();
    assert!(refuses(&mut s, "file.saveAs", &json!({"path": first})));
    assert_eq!(std::fs::read_to_string(&first).unwrap(), lossy);
}

/// Each file the document was read from is asked about until a save replaces that one, or a revert
/// reads it whole.
#[test]
fn each_file_the_document_was_read_from_asks_until_it_is_replaced() {
    let dir = Folder::new("two-lossy");
    let (whole, lossy) = (svg_of(r#"<rect width="9" height="9"/>"#), svg_of(r#"<rect width="9" height="9" fill="lab(1 2 3)"/>"#));
    let (first, second) = (dir.file("first.svg"), dir.file("second.svg"));
    write_as(&first, &lossy);
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": first})).unwrap();
    s.execute("file.saveAs", &json!({"path": second})).unwrap();
    for (now, asks) in [(&lossy, true), (&whole, false), (&lossy, true)] {
        add_ellipse(&mut s);
        write_as(&second, now);
        s.execute("file.revert", &json!({})).unwrap();
        add_ellipse(&mut s);
        assert_eq!(refuses(&mut s, "document.save", &json!({})), asks, "{now}");
        assert!(refuses(&mut s, "file.saveAs", &json!({"path": first})), "{now}");
    }
    assert_eq!(std::fs::read_to_string(&second).unwrap(), lossy);
    // Replacing the second file answers for that file alone.
    s.execute("document.save", &json!({"acknowledgeLoss": true})).unwrap();
    add_ellipse(&mut s);
    s.execute("document.save", &json!({})).unwrap();
    assert!(refuses(&mut s, "file.saveAs", &json!({"path": first})));
    assert_eq!(std::fs::read_to_string(&first).unwrap(), lossy);
    s.execute("file.saveAs", &json!({"path": first, "acknowledgeLoss": true})).unwrap();
    add_ellipse(&mut s);
    s.execute("document.save", &json!({})).unwrap();
    s.execute("file.saveAs", &json!({"path": second})).unwrap();
}

/// The files of one import are each asked about until a save replaces that one, also after a revert
/// of the document's own file, whichever of them is replaced first.
#[test]
fn the_other_files_of_one_import_ask_until_each_is_replaced() {
    let dir = Folder::new("import-of-several");
    let (own, first, second) = (dir.file("own.svg"), dir.file("first.svg"), dir.file("second.svg"));
    let copy = "file.saveCopy";
    for (reverts, replaced, left) in [(false, &first, &second), (false, &second, &first), (true, &first, &second), (true, &second, &first)] {
        write_as(&first, "the first original");
        write_as(&second, "the second original");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        s.execute("file.saveAs", &json!({"path": own})).unwrap();
        let st = s.doc_mut().unwrap();
        st.imported_from = Some(first.clone());
        st.also_imported_from = vec![second.clone()];
        st.import_losses = vec!["layout rules".into()];
        if reverts {
            add_ellipse(&mut s);
            s.execute("file.revert", &json!({})).unwrap();
        }
        s.execute(copy, &json!({"path": replaced, "acknowledgeLoss": true})).unwrap();
        s.execute(copy, &json!({"path": replaced})).unwrap();
        assert!(refuses(&mut s, copy, &json!({"path": left})), "reverts: {reverts}, {left}");
        s.execute(copy, &json!({"path": left, "acknowledgeLoss": true})).unwrap();
        s.execute(copy, &json!({"path": left})).unwrap();
    }
}

/// Writes the files of `job`, as a background save does before it finishes.
fn write_job(job: &SaveJob) {
    job.write(|path, bytes| {
        std::fs::write(path, bytes).unwrap();
        Ok(())
    })
    .unwrap();
}

/// A save that finishes after a revert doesn't take back what the revert left out of the document,
/// also when the document was opened from another file that still asks.
#[test]
fn a_revert_while_a_save_runs_keeps_what_it_left_out() {
    let dir = Folder::new("revert-while-saving");
    let (path, opened) = (dir.file("art.svg"), dir.file("opened.svg"));
    let lossy = svg_of(r#"<rect width="9" height="9" fill="lab(1 2 3)"/>"#);
    for (reverts, saved_as) in [(false, false), (true, false), (false, true), (true, true)] {
        write_as(&path, &lossy);
        write_as(&opened, &lossy);
        let mut s = Session::new();
        s.execute("document.open", &json!({"path": if saved_as { &opened } else { &path }})).unwrap();
        if saved_as {
            s.execute("file.saveAs", &json!({"path": path})).unwrap();
            add_ellipse(&mut s);
            write_as(&path, &lossy);
            s.execute("file.revert", &json!({})).unwrap();
        }
        add_ellipse(&mut s);
        let plan = save_plan(&s, SaveMode::Save, &json!({"acknowledgeLoss": true})).unwrap();
        let job = save_job(&mut s, plan).unwrap();
        let began = vectorcraft_engine::cmd::fileio::FileMoment::now();
        write_job(&job);
        // The window records the version that its background save wrote.
        let uid = s.doc().unwrap().uid;
        s.note_own_file(uid, &path, vectorcraft_engine::cmd::fileio::OwnFile::now(&path).unwrap(), began);
        if reverts {
            write_as(&path, &lossy);
            s.execute("file.revert", &json!({})).unwrap();
        }
        job.finish(s.doc_mut().unwrap());
        add_ellipse(&mut s);
        assert_eq!(refuses(&mut s, "document.save", &json!({})), reverts, "saved as another file: {saved_as}");
    }
}

/// A file that takes the place of the one a save wrote, before the save finishes, isn't the one it
/// wrote: what reading that file left out is still asked about.
#[test]
fn a_file_put_over_a_saved_one_keeps_what_reading_it_left_out() {
    let dir = Folder::new("replaced-after-saving");
    let (first, second) = (dir.file("first.svg"), dir.file("second.svg"));
    let lossy = svg_of(r#"<rect width="9" height="9" fill="lab(1 2 3)"/>"#);
    write_as(&first, &lossy);
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": first})).unwrap();
    let plan = save_plan(&s, SaveMode::SaveAs, &json!({"path": second})).unwrap();
    let job = save_job(&mut s, plan).unwrap();
    write_job(&job);
    std::fs::remove_file(&second).unwrap();
    std::fs::hard_link(&first, &second).unwrap();
    job.finish(s.doc_mut().unwrap());
    add_ellipse(&mut s);
    assert!(refuses(&mut s, "file.saveAs", &json!({"path": first})));
    assert_eq!(std::fs::read_to_string(&first).unwrap(), lossy);
}

#[test]
fn placing_an_svg_reads_its_linked_images() {
    let dir = Folder::new("place");
    let path = write_svg(&dir);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("file.place", &json!({"path": path})).unwrap();
    let ims = images(&s);
    assert_eq!(ims.len(), 2);
    assert!(ims.iter().all(|im| im.link.is_some()));
    let doc = &s.documents()[s.active_index().unwrap()].doc;
    assert!(!doc.images[&ims[0].key].is_proxy(), "the file's pixels");
}

/// Open, Revert, New from Template and Place show the art of a file beside the SVG that has the same text. The
/// link in that file leads back to itself and is left out.
#[test]
fn a_file_with_the_same_text_beside_the_svg_shows_its_art() {
    let dir = Folder::new("same-text");
    let path = dir.file("main.svg");
    let text = r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20">
        <g id="a"><rect width="8" height="8"/><use href="copy.svg#a" x="20"/></g></svg>"##;
    for name in ["main.svg", "copy.svg"] {
        std::fs::write(dir.file(name), text).unwrap();
    }
    let paths = |s: &Session| {
        let mut count = 0;
        s.doc().unwrap().doc.walk(|n| count += usize::from(n.path_data().is_some()));
        count
    };
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": path})).unwrap();
    assert_eq!(paths(&s), 2, "opened");
    s.execute("shape.ellipse", &json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
    assert_eq!(paths(&s), 3, "changed");
    s.execute("file.revert", &json!({})).unwrap();
    assert_eq!(paths(&s), 2, "reverted");
    s.execute("file.newFromTemplate", &json!({"path": path})).unwrap();
    assert_eq!(paths(&s), 2, "opened as a template");
    // The name of SVG data is no path to its file: the first file with its text is taken for it.
    s.execute("document.open", &json!({"name": path, "dataBase64": vectorcraft_format::base64_encode(text.as_bytes())})).unwrap();
    assert_eq!(paths(&s), 1, "opened from data");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("file.place", &json!({"path": path})).unwrap();
    assert_eq!(paths(&s), 2, "placed");
}
