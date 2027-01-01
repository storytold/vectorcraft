//! Exports that name their files themselves (after an artboard, an asset, an image…) don't write
//! over the file the document was read from when reading it left things out, unless
//! `acknowledgeLoss` is given. No export writes over a read-only file.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use vectorcraft_testkit::TempDir;

use crate::*;

const SCREENS: &str = "document.exportForScreens";

fn run(s: &mut Session, id: &str, p: &Value) -> Value {
    s.execute(id, p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

/// A document with a star, collected as a picture asset, and an extruded box, collected as a 3D
/// asset of two files.
pub(super) fn session() -> Session {
    let mut s = Session::new();
    run(&mut s, "file.new", &json!({"width": 200, "height": 100}));
    let star = run(&mut s, "shape.star", &json!({"cx": 50, "cy": 50, "radius1": 30, "radius2": 15}))["id"].clone();
    run(&mut s, "assets.add", &json!({"ids": [star], "name": "Star"}));
    let solid = run(&mut s, "shape.rectangle", &json!({"x": 120, "y": 20, "width": 40, "height": 30}))["id"].clone();
    run(&mut s, "select.set", &json!({"ids": [solid]}));
    run(&mut s, "effect.apply", &json!({"effect": "threeD.extrude", "params": {"depth": 20}}));
    run(&mut s, "assets.add3D", &json!({"ids": [solid], "format": "obj"}));
    s
}

/// As if the document had been read from `source` without its hidden layers.
fn read_with_losses(s: &mut Session, source: &Path) {
    let st = s.doc_mut().unwrap();
    st.imported_from = Some(source.to_string_lossy().into_owned());
    st.import_losses = vec!["hidden layers".into()];
}

/// The files under `dir`.
pub(super) fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = vec![];
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() { found.extend(files_under(&path)) } else { found.push(path) }
    }
    found
}

/// The last file the reply `r` of an export says it wrote: the ZIP, or the last of its files.
pub(super) fn last_file(r: &Value) -> PathBuf {
    let last = |key: &str| r[key].as_array().and_then(|files| files.last()).and_then(Value::as_str);
    let zip = r["path"].as_str().filter(|path| path.ends_with(".zip"));
    zip.or_else(|| last("images")).or_else(|| last("files")).expect("the export wrote a file").into()
}

#[test]
fn an_export_that_names_its_files_does_not_replace_a_lossy_source_unacknowledged() {
    let rows = json!([{"format": "svg"}, {"format": "png", "suffix": ""}]);
    let cases = [
        (SCREENS, json!({"formats": rows})),
        (SCREENS, json!({"formats": rows, "folders": "format"})),
        (SCREENS, json!({"formats": rows, "zip": true})),
        ("assets.export", json!({"formats": rows})),
        ("assets.export3D", json!({})),
        ("assets.export3D", json!({"zip": true})),
        ("document.exportForWeb", json!({"format": "png24", "output": "html"})),
        // The last file is the copy of the page's background.
        ("document.exportForWeb", json!({"format": "png24", "output": "html", "outputSettings": {"imagesFolder": "art"}})),
        ("css.export", json!({"scope": "all", "rasterize": true})),
    ];
    for (id, mut p) in cases {
        let dir = TempDir::new("lossy-exports");
        let out = dir.join("out");
        std::fs::create_dir(&out).unwrap();
        if let Some(settings) = p.get_mut("outputSettings") {
            let background = dir.join("behind.gif");
            std::fs::write(&background, b"the background").unwrap();
            settings["backgroundImage"] = json!(background.to_string_lossy());
        }
        match id {
            "document.exportForWeb" => p["path"] = json!(out.join("page.html").to_string_lossy()),
            "css.export" => p["path"] = json!(out.join("page.css").to_string_lossy()),
            _ => p["folder"] = json!(out.to_string_lossy()),
        }
        let mut s = session();
        // A lossy source the export doesn't write doesn't stop it.
        let elsewhere = dir.join("elsewhere.eps");
        std::fs::write(&elsewhere, b"the original").unwrap();
        read_with_losses(&mut s, &elsewhere);
        let source = last_file(&run(&mut s, id, &p));
        assert!(source.starts_with(&out), "{id} {p}: {}", source.display());

        // The last file it writes is the source, and the only file there.
        std::fs::remove_dir_all(&out).unwrap();
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, b"the original").unwrap();
        read_with_losses(&mut s, &source);
        let e = s.execute(id, &p).unwrap_err().to_string();
        assert!(e.contains(id) && e.contains("left things out") && e.contains("acknowledgeLoss"), "{id} {p}: {e}");
        p["acknowledgeLoss"] = json!("yes");
        let e = s.execute(id, &p).unwrap_err().to_string();
        assert!(e.contains("`acknowledgeLoss` must be true or false"), "{id} {p}: {e}");
        assert_eq!(files_under(&out), [source.as_path()], "{id} {p}: nothing is written before the check");
        assert_eq!(std::fs::read(&source).unwrap(), b"the original", "{id} {p}");

        p["acknowledgeLoss"] = json!(true);
        run(&mut s, id, &p);
        assert_ne!(std::fs::read(&source).unwrap(), b"the original", "{id} {p}");
    }
}

/// A session whose document is saved as `dir/drawing.vectorcraft`, and that file.
fn saved_session(dir: &TempDir) -> (Session, PathBuf) {
    let drawing = dir.join("drawing.vectorcraft");
    let mut s = session();
    run(&mut s, "file.saveAs", &json!({"path": drawing.to_string_lossy(), "modified": null}));
    (s, drawing)
}

pub(super) const REPLACES_DRAWING: &str = "would replace the drawing with another format";

/// A writer that makes the target a link to the drawing as it receives the first bytes.
struct LinkOnWrite<'a> {
    inner: &'a mut dyn std::io::Write,
    drawing: &'a Path,
    target: &'a Path,
    wrote: &'a std::cell::Cell<bool>,
}

impl std::io::Write for LinkOnWrite<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if !self.target.exists() {
            std::fs::hard_link(self.drawing, self.target)?;
        }
        self.wrote.set(true);
        self.inner.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// A streamed native save refuses a link to the drawing at the start and during encoding, also when
/// reading the drawing left things out.
#[test]
fn a_streamed_save_refuses_a_late_link_to_the_drawing() {
    use crate::cmd::fileio::{SaveMode, save_job, save_plan, write_save_file_with};

    for (before_fill, lossy) in [(true, false), (false, false), (true, true), (false, true)] {
        let dir = TempDir::new("save-drawing-streamed");
        let (mut s, drawing) = saved_session(&dir);
        if lossy {
            read_with_losses(&mut s, &drawing);
        }
        let target = dir.join("Art.vctemplate");
        let p = json!({"path": target, "format": "template", "preview": false, "pdfCompatible": false, "compress": false});
        let plan = save_plan(&s, SaveMode::Template, &p).unwrap();
        let job = save_job(&mut s, plan).unwrap();
        let before = std::fs::read(&drawing).unwrap();
        let wrote = std::cell::Cell::new(false);
        let e = job
            .write_streamed(&mut |path, fill| {
                write_save_file_with(path, &mut |w| {
                    if before_fill {
                        std::fs::hard_link(&drawing, &target)?;
                    }
                    fill(&mut LinkOnWrite { inner: w, drawing: &drawing, target: &target, wrote: &wrote })
                })
            })
            .unwrap_err()
            .to_string();
        let refusal = if lossy { "left things out" } else { REPLACES_DRAWING };
        assert!(e.contains(refusal), "before fill: {before_fill}, lossy: {lossy}: {e}");
        assert_eq!(wrote.get(), !before_fill);
        assert_eq!(std::fs::read(&drawing).unwrap(), before);
        assert_eq!(std::fs::read(&target).unwrap(), before);
    }
}

/// A generated artboard destination is checked before any output and again before its write.
#[test]
fn a_save_per_artboard_refuses_a_link_to_the_drawing() {
    use crate::cmd::fileio::{SaveMode, save_job, save_plan, write_save_file};

    let dir = TempDir::new("save-artboards-drawing");
    let drawing = dir.join("drawing.svg");
    let out = dir.join("out");
    std::fs::create_dir(&out).unwrap();
    let mut s = session();
    run(&mut s, "file.saveAs", &json!({"path": drawing, "modified": null}));
    run(&mut s, "artboard.new", &json!({"x": 300, "y": 0, "width": 50, "height": 50}));
    let p = json!({"path": out.join("Art.vectorcraft"), "separateArtboards": true, "preview": false, "pdfCompatible": false});
    let written = run(&mut s, "file.saveCopy", &p);
    let files = written["files"].as_array().unwrap();
    let first = Path::new(files.first().unwrap().as_str().unwrap());
    let last = Path::new(files.last().unwrap().as_str().unwrap());
    assert_ne!(first, last);
    for file in files {
        std::fs::remove_file(file.as_str().unwrap()).unwrap();
    }
    let before = std::fs::read(&drawing).unwrap();

    std::fs::hard_link(&drawing, last).unwrap();
    let e = s.execute("file.saveCopy", &p).unwrap_err().to_string();
    assert!(e.contains(REPLACES_DRAWING), "{e}");
    assert_eq!(files_under(&out), [last]);
    assert_eq!(std::fs::read(&drawing).unwrap(), before);

    std::fs::remove_file(last).unwrap();
    let plan = save_plan(&s, SaveMode::Copy, &p).unwrap();
    let job = save_job(&mut s, plan).unwrap();
    let e = job
        .write(|path, bytes| {
            write_save_file(path, bytes)?;
            if Path::new(path) == first {
                std::fs::hard_link(&drawing, last).unwrap();
            }
            Ok(())
        })
        .unwrap_err()
        .to_string();
    assert!(e.contains(REPLACES_DRAWING), "{e}");
    assert!(first.is_file());
    assert_eq!(std::fs::read(&drawing).unwrap(), before);
}

/// A file access refusal takes precedence over a drawing refusal for the same destination.
#[test]
fn access_refusal_takes_precedence_over_the_drawing_check() {
    use crate::file_access::{AutomationRoots, check_write, confine};

    let dir = TempDir::new("export-drawing-access");
    let (mut s, drawing) = saved_session(&dir);
    let allowed = dir.join("allowed");
    std::fs::create_dir(&allowed).unwrap();
    let link = dir.join("Art.pdf");
    std::fs::hard_link(&drawing, &link).unwrap();
    let before = std::fs::read(&drawing).unwrap();
    let roots = AutomationRoots::new(&[dir.as_path()], &[allowed.as_path()]).unwrap();
    confine(roots.as_ref(), || {
        let expected = check_write(&link.to_string_lossy()).unwrap_err();
        for id in ["document.exportPdf", "prefs.export"] {
            let e = s.execute(id, &json!({"path": link})).unwrap_err().to_string();
            assert_eq!(e, expected, "{id}");
        }
    });
    assert_eq!(std::fs::read(&drawing).unwrap(), before);
}

/// Commands that write something else than the drawing refuse a link to it, also one with the
/// drawing's extension, and write any other file.
#[test]
fn a_data_file_does_not_replace_the_open_drawing_through_a_link() {
    let dir = TempDir::new("data-files-drawing");
    let (mut s, drawing) = saved_session(&dir);
    run(&mut s, "variable.define", &json!({"name": "Title", "kind": "text"}));
    run(&mut s, "flattener.presets.save", &json!({"name": "Press", "preset": "high"}));
    let before = std::fs::read(&drawing).unwrap();
    for (id, name, mut p) in [
        ("swatch.library.save", "Colors.gpl", json!({})),
        ("flattener.presets.export", "Flattening.json", json!({})),
        ("print.presets.export", "Print.json", json!({"names": ["[Default]"]})),
        ("prefs.export", "Settings.json", json!({})),
        ("prefs.export", "Settings.vectorcraft", json!({})),
        ("file.info.saveTemplate", "Info.xmp", json!({})),
        ("document.exportForWeb.saveColorTable", "Colors.act", json!({"format": "gif"})),
        ("dataset.export", "Data.csv", json!({})),
        ("variable.saveLibrary", "Data.xml", json!({})),
    ] {
        let link = dir.join(name);
        std::fs::hard_link(&drawing, &link).unwrap();
        p["path"] = json!(link.to_string_lossy());
        let e = s.execute(id, &p).unwrap_err().to_string();
        assert!(e.contains(id) && e.contains(name) && e.contains("the file of an open document"), "{id}: {e}");
        assert_eq!(std::fs::read(&drawing).unwrap(), before, "{id}");
        std::fs::remove_file(&link).unwrap();
        run(&mut s, id, &p);
        assert_ne!(std::fs::read(&link).unwrap(), before, "{id} writes the file that is no link");
    }
    // The drawing was read whole, so its own path is a file like any other.
    run(&mut s, "prefs.export", &json!({"path": drawing}));
    assert_ne!(std::fs::read(&drawing).unwrap(), before);
}

/// A template saved under a name in the app's own folder does not follow a hard link there.
#[test]
fn a_named_template_does_not_replace_the_open_drawing() {
    let dir = TempDir::new("data-files-named");
    let (mut s, drawing) = saved_session(&dir);
    let before = std::fs::read(&drawing).unwrap();
    s.attach_metadata_templates_dir(dir.join("Metadata Templates"));
    run(&mut s, "file.info.saveTemplate", &json!({"name": "Studio"}));
    let template = dir.join("Metadata Templates").join("Studio.xmp");
    std::fs::remove_file(&template).unwrap();
    std::fs::hard_link(&drawing, &template).unwrap();
    let e = s.execute("file.info.saveTemplate", &json!({"name": "Studio"})).unwrap_err().to_string();
    assert!(e.contains("the file of an open document"), "{e}");
    assert_eq!(std::fs::read(&drawing).unwrap(), before);
}

/// The documents that are not in front count too, and so does a file that reading left something out of.
#[test]
fn a_data_file_keeps_the_files_of_every_open_document() {
    let dir = TempDir::new("data-files-documents");
    let (mut s, drawing) = saved_session(&dir);
    run(&mut s, "file.new", &json!({"width": 10, "height": 10}));
    let source = dir.join("source.eps");
    std::fs::write(&source, b"the original").unwrap();
    read_with_losses(&mut s, &source);
    run(&mut s, "file.new", &json!({"width": 10, "height": 10}));
    for (file, reason) in [(&drawing, "the file of an open document"), (&source, "hidden layers")] {
        let before = std::fs::read(file).unwrap();
        let link = dir.join("Settings.json");
        std::fs::hard_link(file, &link).unwrap();
        let e = s.execute("prefs.export", &json!({"path": link})).unwrap_err().to_string();
        assert!(e.contains(reason) && !e.contains("acknowledgeLoss"), "{e}");
        assert_eq!(std::fs::read(file).unwrap(), before, "{reason}");
        std::fs::remove_file(&link).unwrap();
    }
}

/// PDF export can write an extensionless link to the open PDF because the written format matches.
#[test]
fn a_pdf_export_can_write_an_extensionless_link_to_the_drawing() {
    const PDF_HEADER: &[u8] = b"%PDF-";

    let dir = TempDir::new("export-drawing-extensionless");
    let (drawing, link) = (dir.join("drawing.pdf"), dir.join("Art"));
    let mut s = session();
    run(&mut s, "file.saveAs", &json!({"path": drawing, "modified": null}));
    std::fs::hard_link(&drawing, &link).unwrap();
    let before = std::fs::read(&link).unwrap();
    run(&mut s, "shape.rectangle", &json!({"x": 5, "y": 5, "width": 5, "height": 5}));
    run(&mut s, "document.exportPdf", &json!({"path": link}));
    let written = std::fs::read(&link).unwrap();
    assert!(written.starts_with(PDF_HEADER));
    assert_ne!(written, before);
}

/// A web export refuses a copied background linked to the drawing even if their extensions match.
#[test]
fn a_web_background_cannot_replace_the_drawing() {
    const BACKGROUND: &[u8] = b"unchecked background bytes";

    let dir = TempDir::new("web-background-drawing");
    let drawing = dir.join("drawing.svg");
    let mut s = session();
    run(&mut s, "file.saveAs", &json!({"path": drawing, "modified": null}));
    let background = dir.join("behind.svg");
    std::fs::write(&background, BACKGROUND).unwrap();
    let out = dir.join("out");
    let images = out.join("images");
    std::fs::create_dir_all(&images).unwrap();
    let link = images.join(background.file_name().unwrap());
    std::fs::hard_link(&drawing, &link).unwrap();
    let before = std::fs::read(&drawing).unwrap();
    let p = json!({
        "path": out.join("page.html"),
        "format": "png24",
        "output": "html",
        "outputSettings": {"backgroundImage": background, "imagesFolder": "images"},
    });
    let e = s.execute("document.exportForWeb", &p).unwrap_err().to_string();
    assert!(e.contains(REPLACES_DRAWING), "{e}");
    assert_eq!(files_under(&out), [link]);
    assert_eq!(std::fs::read(&drawing).unwrap(), before);
}

/// An export that would replace the document's own file through a link with a name of another format
/// is refused before it writes anything, also when it acknowledges losses.
#[test]
fn an_export_does_not_replace_the_open_drawing_through_a_link() {
    let rows = json!([{"format": "svg"}, {"format": "png", "suffix": ""}]);
    let cases = [
        ("document.export", "Art.svg", json!({"format": "svg"})),
        ("document.export", "Art.png", json!({"format": "png", "useArtboards": true})),
        ("document.exportSelection", "Art.svg", json!({})),
        ("document.exportPdf", "Art.pdf", json!({})),
        ("document.exportForOffice", "Art.png", json!({})),
        ("file.print", "Art.pdf", json!({})),
        ("file.saveCopy", "Art.svg", json!({})),
        ("file.saveAs", "Art.pdf", json!({})),
        ("css.export", "page.css", json!({"scope": "all", "rasterize": true})),
        ("document.exportForWeb", "page.html", json!({"format": "png24", "output": "html"})),
        (SCREENS, "", json!({"formats": rows})),
        ("assets.export", "", json!({"formats": rows})),
        ("assets.export3D", "", json!({})),
    ];
    for (id, name, mut p) in cases {
        let dir = TempDir::new("exports-drawing");
        let out = dir.join("out");
        std::fs::create_dir(&out).unwrap();
        p[if name.is_empty() { "folder" } else { "path" }] = json!(out.join(name).to_string_lossy());
        let (mut s, drawing) = saved_session(&dir);
        run(&mut s, "select.all", &json!({}));
        // The link is the last file that the export writes, and the only file there.
        let written = run(&mut session_like(&dir), id, &p);
        let listed = written["files"].is_array() || written["images"].is_array();
        let link = if listed { last_file(&written) } else { written["path"].as_str().expect("the export wrote a file").into() };
        assert!(link.is_file(), "{id}: {written}");
        std::fs::remove_dir_all(&out).unwrap();
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::fs::hard_link(&drawing, &link).unwrap();
        let before = std::fs::read(&drawing).unwrap();

        for acknowledged in [false, true] {
            p["acknowledgeLoss"] = json!(acknowledged);
            let e = s.execute(id, &p).unwrap_err().to_string();
            assert!(e.contains(REPLACES_DRAWING), "{id}, acknowledged: {acknowledged}: {e}");
            assert_eq!(files_under(&out), [link.as_path()], "{id}: nothing is written before the check");
            assert_eq!(std::fs::read(&link).unwrap(), before, "{id}, acknowledged: {acknowledged}");
            assert_eq!(std::fs::read(&drawing).unwrap(), before, "{id}, acknowledged: {acknowledged}");
        }
    }
}

/// An export of one file, and one of several files with a read-only file among them, is refused before it writes
/// anything. Without the read-only mark the same export replaces the file.
#[test]
fn an_export_does_not_replace_a_read_only_file() {
    let cases = [
        ("document.export", "Art.svg", json!({"format": "svg"})),
        ("document.export", "Art.vectorcraft", json!({"format": "vectorcraft"})),
        (SCREENS, "", json!({"formats": [{"format": "svg"}]})),
        (SCREENS, "", json!({"formats": [{"format": "svg"}, {"format": "png", "suffix": ""}]})),
        ("css.export", "page.css", json!({"scope": "all", "rasterize": true})),
        ("document.exportForWeb", "page.html", json!({"format": "png24", "output": "html"})),
        ("assets.export3D", "", json!({})),
        ("file.package", "", json!({})),
    ];
    for (id, name, mut p) in cases {
        let dir = TempDir::new("exports-read-only");
        let out = dir.join("out");
        std::fs::create_dir(&out).unwrap();
        p[if name.is_empty() { "folder" } else { "path" }] = json!(out.join(name).to_string_lossy());
        let (mut s, _) = saved_session(&dir);
        let written = run(&mut s, id, &p);
        let listed = written["files"].is_array() || written["images"].is_array();
        let file = if listed { last_file(&written) } else { written["path"].as_str().expect("the export wrote a file").into() };
        // A package lists its files by their paths in its folder.
        let file = Path::new(written["folder"].as_str().unwrap_or_default()).join(file);
        assert!(file.is_file(), "{id}: {written}");

        // The last file that the export writes is the only one there.
        std::fs::remove_dir_all(&out).unwrap();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"kept").unwrap();
        let writable = std::fs::metadata(&file).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        std::fs::set_permissions(&file, read_only).unwrap();
        let refused = s.execute(id, &p);
        let files = files_under(&out);
        std::fs::set_permissions(&file, writable).unwrap();
        let error = refused.expect_err(id);
        let name = file.file_name().unwrap().to_string_lossy();
        assert!(matches!(&error, EngineError::ReadOnlyLocation(why) if why.contains(&*name)), "{id} {p}: {error}");
        assert_eq!(files, [file.as_path()], "{id} {p}: nothing is written before the check");
        assert_eq!(std::fs::read(&file).unwrap(), b"kept", "{id} {p}");

        run(&mut s, id, &p);
        assert_ne!(std::fs::read(&file).unwrap(), b"kept", "{id} {p}");
    }
}

/// Another session with the document of [`saved_session`], everything selected, whose saves leave
/// that session's file alone.
fn session_like(dir: &TempDir) -> Session {
    let other = dir.join("other");
    std::fs::create_dir(&other).unwrap();
    let mut s = session();
    run(&mut s, "file.saveAs", &json!({"path": other.join("drawing.vectorcraft").to_string_lossy()}));
    run(&mut s, "select.all", &json!({}));
    s
}

/// The document's own file stays protected when the document was converted from another format and
/// has no file of its own. A name of the same format may be written, and so may the file's own name.
#[test]
fn an_export_protects_the_file_a_document_was_converted_from() {
    let dir = TempDir::new("exports-converted");
    let drawing = dir.join("drawing.svg");
    let art = r#"<svg xmlns="http://www.w3.org/2000/svg" width="90" height="60"><rect width="80" height="50"/></svg>"#;
    std::fs::write(&drawing, art).unwrap();
    let mut s = Session::new();
    run(&mut s, "document.open", &json!({"path": drawing.to_string_lossy()}));
    let (link, same) = (dir.join("Art.png"), dir.join("Art.svg"));
    std::fs::hard_link(&drawing, &link).unwrap();
    let e = s.execute("document.export", &json!({"path": link.to_string_lossy()})).unwrap_err().to_string();
    assert!(e.contains(REPLACES_DRAWING), "{e}");
    assert_eq!(std::fs::read_to_string(&drawing).unwrap(), art);

    // The link's name has the drawing's format, and the file written into it another one.
    std::fs::hard_link(&drawing, &same).unwrap();
    let e = s.execute("document.export", &json!({"format": "png", "path": same.to_string_lossy()})).unwrap_err().to_string();
    assert!(e.contains(REPLACES_DRAWING), "{e}");
    assert_eq!(std::fs::read_to_string(&drawing).unwrap(), art);

    for path in [&same, &drawing] {
        run(&mut s, "document.export", &json!({"path": path.to_string_lossy()}));
        assert!(std::fs::read_to_string(path).unwrap().contains("<svg"), "{}", path.display());
    }
}

/// Save a Copy can give the file a document was converted from another format. A link to that file is
/// then protected from the format it had before, and may get the new one.
#[test]
fn an_export_protects_the_format_a_save_a_copy_gave_the_converted_file() {
    let dir = TempDir::new("exports-converted-replaced");
    let (photo, link, plain) = (dir.join("photo.png"), dir.join("alias.png"), dir.join("alias"));
    image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 40, 40, 255])).save(&photo).unwrap();
    let mut s = Session::new();
    run(&mut s, "document.open", &json!({"path": photo}));
    assert_eq!(s.doc().unwrap().converted_from().map(|from| from.format.as_str()), Some("png"));
    run(&mut s, "file.saveCopy", &json!({"path": photo, "format": "pdf"}));
    let pdf = std::fs::read(&photo).unwrap();
    assert!(pdf.starts_with(b"%PDF-"), "the file has the new format");
    std::fs::hard_link(&photo, &link).unwrap();
    std::fs::hard_link(&photo, &plain).unwrap();

    let e = s.execute("document.export", &json!({"path": link})).unwrap_err().to_string();
    assert!(e.contains(REPLACES_DRAWING), "{e}");
    assert_eq!(std::fs::read(&link).unwrap(), pdf);

    run(&mut s, "document.export", &json!({"path": plain, "format": "pdf"}));
}

/// An export in a different format is refused even when the link has the drawing's extension.
#[test]
fn a_link_with_the_drawings_extension_does_not_hide_the_written_format() {
    let cases = [
        ("pdf", "file.print", json!({"format": "postscript"})),
        ("pdf", "cut.export", json!({})),
        ("svgz", "document.export", json!({"format": "svg"})),
        ("vectorcraft", "css.export", json!({"scope": "all", "rasterize": true})),
        ("vectorcraft", "document.exportForWeb", json!({"format": "png24"})),
    ];
    for (ext, id, mut p) in cases {
        let dir = TempDir::new("exports-drawing-extension");
        let (drawing, link) = (dir.join(format!("drawing.{ext}")), dir.join(format!("Art.{ext}")));
        let mut s = session();
        run(&mut s, "file.saveAs", &json!({"path": drawing.to_string_lossy()}));
        std::fs::hard_link(&drawing, &link).unwrap();
        let before = std::fs::read(&drawing).unwrap();
        p["path"] = json!(link.to_string_lossy());
        let e = s.execute(id, &p).unwrap_err().to_string();
        assert!(e.contains(REPLACES_DRAWING), "{id}: {e}");
        assert_eq!(std::fs::read(&drawing).unwrap(), before, "{id}");
        if id == "cut.export" {
            let e = super::cutjob::check_send(&s, &json!({}), &link).unwrap_err();
            assert!(e.contains(REPLACES_DRAWING), "{e}");
        }
    }
}

/// SVG export and Save a Copy use the PNG sidecar's own format when checking a linked destination.
#[test]
fn a_linked_image_uses_its_own_format_for_the_drawing_check() {
    let dir = TempDir::new("exports-linked-image-format");
    let drawing = dir.join("drawing.png");
    let picture = dir.join("picture.png");
    image::RgbaImage::from_pixel(40, 40, image::Rgba([200, 40, 40, 255])).save(&drawing).unwrap();
    image::RgbaImage::from_pixel(2, 2, image::Rgba([40, 200, 40, 255])).save(&picture).unwrap();
    let before = std::fs::read(&drawing).unwrap();
    let mut s = Session::new();
    run(&mut s, "document.open", &json!({"path": drawing}));
    run(&mut s, "file.place", &json!({"path": picture, "link": false}));

    for id in ["document.export", "file.saveCopy"] {
        let folder = dir.join(id);
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("Art.svg");
        let p = json!({"path": path, "images": "link"});
        let written = run(&mut s, id, &p);
        let sidecar = written["linked"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .find(|path| path.ends_with(".png") && std::fs::read(path).unwrap() != before)
            .expect("a PNG sidecar with different bytes");
        let expected = std::fs::read(sidecar).unwrap();
        std::fs::remove_file(sidecar).unwrap();
        std::fs::hard_link(&drawing, sidecar).unwrap();
        std::fs::remove_file(&path).unwrap();

        run(&mut s, id, &p);
        assert!(path.is_file(), "{id}");
        assert_eq!(std::fs::read(sidecar).unwrap(), expected, "{id}");
    }
}

/// An image opened with import options has no file of its own, and stays protected.
#[test]
fn an_export_protects_an_image_opened_with_options() {
    let dir = TempDir::new("exports-image");
    let (image, link) = (dir.join("photo.png"), dir.join("Art.svg"));
    image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 40, 40, 255])).save(&image).unwrap();
    let before = std::fs::read(&image).unwrap();
    std::fs::hard_link(&image, &link).unwrap();
    for options in [json!({}), json!({"colorMode": "rgb"})] {
        let mut s = Session::new();
        let mut p = options.clone();
        p["path"] = json!(image.to_string_lossy());
        run(&mut s, "document.open", &p);
        let e = s.execute("document.export", &json!({"path": link.to_string_lossy()})).unwrap_err().to_string();
        assert!(e.contains(REPLACES_DRAWING), "{options}: {e}");
        assert_eq!(std::fs::read(&image).unwrap(), before, "{options}");
    }

    // Options can leave out a part of a file, so a link that gets the image's own format is refused too.
    let same = dir.join("Art.png");
    std::fs::hard_link(&image, &same).unwrap();
    let mut s = Session::new();
    run(&mut s, "document.open", &json!({"path": image, "colorMode": "rgb"}));
    let e = s.execute("document.export", &json!({"path": same})).unwrap_err().to_string();
    assert!(e.contains(REPLACES_DRAWING), "{e}");
    assert_eq!(std::fs::read(&image).unwrap(), before);
}

/// An opened template has no file of its own. A link to its file may get a template, also from a new
/// document made from its state, and no other format.
#[test]
fn a_template_can_be_saved_through_a_link_to_the_opened_template() {
    for (open, from_state) in [("document.open", false), ("file.newFromTemplate", false), ("document.open", true)] {
        let dir = TempDir::new("exports-opened-template");
        let (drawing, link, picture) = (dir.join("drawing.vctemplate"), dir.join("alias.vctemplate"), dir.join("Art.png"));
        run(&mut session(), "file.saveAsTemplate", &json!({"path": drawing}));
        std::fs::hard_link(&drawing, &link).unwrap();
        std::fs::hard_link(&drawing, &picture).unwrap();
        let before = std::fs::read(&drawing).unwrap();
        let mut s = Session::new();
        run(&mut s, open, &json!({"path": drawing}));
        if from_state {
            run(&mut s, "edit.newDocumentFromState", &json!({}));
        }
        run(&mut s, "shape.rectangle", &json!({"x": 5, "y": 5, "width": 5, "height": 5}));

        let e = s.execute("document.export", &json!({"path": picture})).unwrap_err().to_string();
        assert!(e.contains(REPLACES_DRAWING), "{open}, from a state: {from_state}: {e}");
        assert_eq!(std::fs::read(&drawing).unwrap(), before, "{open}, from a state: {from_state}");

        let written = run(&mut s, "file.saveAsTemplate", &json!({"path": link}));
        assert_eq!(written["format"], "template", "{open}, from a state: {from_state}");
        assert_ne!(std::fs::read(&link).unwrap(), before, "{open}, from a state: {from_state}");
    }
}

/// A new document made from a state protects the format the source's file has now: a save under another
/// spelling of its path may have replaced the format it was opened in, also before a Save As to another
/// file.
#[test]
fn a_document_from_a_state_protects_the_format_last_saved() {
    for save_elsewhere in [false, true] {
        let dir = TempDir::new("exports-state-saved-format");
        let (drawing, link) = (dir.join("drawing.svg"), dir.join("alias.svg"));
        let art = r#"<svg xmlns="http://www.w3.org/2000/svg" width="90" height="60"><rect width="80" height="50"/></svg>"#;
        std::fs::write(&drawing, art).unwrap();
        let mut s = Session::new();
        run(&mut s, "document.open", &json!({"path": drawing}));
        std::fs::create_dir(dir.join("sub")).unwrap();
        let respelled = dir.join("sub").join("..").join("drawing.svg");
        run(&mut s, "file.saveAs", &json!({"path": respelled, "format": "pdf"}));
        if save_elsewhere {
            run(&mut s, "file.saveAs", &json!({"path": dir.join("other.vectorcraft")}));
        }
        std::fs::hard_link(&drawing, &link).unwrap();
        let before = std::fs::read(&drawing).unwrap();
        run(&mut s, "edit.newDocumentFromState", &json!({}));

        let e = s.execute("document.export", &json!({"path": link})).unwrap_err().to_string();
        assert!(e.contains(REPLACES_DRAWING), "saved elsewhere: {save_elsewhere}: {e}");
        assert_eq!(std::fs::read(&drawing).unwrap(), before, "saved elsewhere: {save_elsewhere}");
    }
}

/// PNG-8 and PNG-24 are PNG files, so either may be written through a link to an opened PNG. A JPEG
/// may not.
#[test]
fn a_png_encoding_can_be_written_through_a_link_to_an_opened_png() {
    /// Where a PNG file has its color type, and the type of an indexed image.
    const COLOR_TYPE: usize = 25;
    const INDEXED: u8 = 3;

    for (id, format, indexed) in
        [("document.export", "png8", true), ("document.exportForWeb", "png8", true), ("document.exportForWeb", "png24", false)]
    {
        let dir = TempDir::new("exports-png-encodings");
        let (drawing, link) = (dir.join("drawing.png"), dir.join("alias.png"));
        run(&mut session(), "document.export", &json!({"path": drawing, "format": "png8"}));
        std::fs::hard_link(&drawing, &link).unwrap();
        let before = std::fs::read(&drawing).unwrap();
        assert_eq!(before[COLOR_TYPE], INDEXED);
        let mut s = Session::new();
        run(&mut s, "document.open", &json!({"path": drawing}));
        run(&mut s, "shape.rectangle", &json!({"x": 5, "y": 5, "width": 50, "height": 50}));

        let e = s.execute(id, &json!({"path": link, "format": "jpg"})).unwrap_err().to_string();
        assert!(e.contains(REPLACES_DRAWING), "{id} {format}: {e}");
        assert_eq!(std::fs::read(&drawing).unwrap(), before, "{id} {format}");

        run(&mut s, id, &json!({"path": link, "format": format}));
        let written = std::fs::read(&link).unwrap();
        assert_ne!(written, before, "{id} {format}");
        assert_eq!(written[COLOR_TYPE] == INDEXED, indexed, "{id} {format}");
    }
}

/// An export with a file per artboard doesn't write the path it was given, so that path may be a
/// link to the drawing.
#[test]
fn an_artboard_export_ignores_a_link_it_does_not_write() {
    let dir = TempDir::new("exports-drawing-base");
    let (mut s, drawing) = saved_session(&dir);
    run(&mut s, "artboard.new", &json!({"x": 300, "y": 0, "width": 50, "height": 50}));
    let link = dir.join("Art.svg");
    std::fs::hard_link(&drawing, &link).unwrap();
    let before = std::fs::read(&drawing).unwrap();
    let written = run(&mut s, "document.export", &json!({"format": "svg", "range": "1-2", "path": link.to_string_lossy()}));
    assert_eq!(written["files"].as_array().map(Vec::len), Some(2), "{written}");
    assert_eq!(std::fs::read(&link).unwrap(), before);
}

/// A file that comes to lead to the document's own file while the earlier files are written is
/// refused when its turn comes, also for a caller that asks about lossy sources itself.
#[test]
fn a_late_link_does_not_replace_the_open_drawing() {
    for asks_itself in [false, true] {
        let dir = TempDir::new("exports-drawing-late");
        let out = dir.join("out");
        let (mut s, drawing) = saved_session(&dir);
        let p = json!({"folder": out.to_string_lossy(), "formats": [{"format": "svg"}, {"format": "png", "suffix": ""}]});
        let written = run(&mut s, SCREENS, &p)["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap().to_string()).collect::<Vec<_>>();
        let [first, second] = written.as_slice() else { panic!("a file per row: {written:?}") };
        std::fs::remove_file(second).unwrap();
        let mut prepared = s.prepare_screen_export(SCREENS, &p).unwrap();
        if asks_itself {
            prepared.keep_for_caller();
        }
        let mut given = vec![];
        let e = prepared
            .write(&mut |path, _| {
                if given.is_empty() {
                    std::fs::hard_link(&drawing, second).unwrap();
                }
                given.push(path.to_string());
                Ok(())
            })
            .unwrap_err()
            .to_string();
        assert!(e.contains(REPLACES_DRAWING) && e.contains(second.as_str()), "asks itself: {asks_itself}: {e}");
        assert_eq!(given, [first.as_str()], "asks itself: {asks_itself}");
    }
}

/// The refusals name three of the things left out, and say how many more there are.
#[test]
fn a_refusal_names_three_losses_and_counts_the_rest() {
    let dir = TempDir::new("lossy-exports-many");
    let source = dir.join("art.svg");
    std::fs::write(&source, b"the original").unwrap();
    let path = source.to_string_lossy().into_owned();
    let mut s = session();
    read_with_losses(&mut s, &source);
    for (losses, listed) in [(3, "(“a”; “b”; “c”)"), (5, "(“a”; “b”; “c”; 2 more)")] {
        s.doc_mut().unwrap().import_losses = ["a", "b", "c", "d", "e"].into_iter().take(losses).map(String::from).collect();
        let export = s.execute("document.export", &json!({"path": path})).unwrap_err().to_string();
        assert!(export.contains(listed) && export.contains("acknowledgeLoss"), "{export}");
        let job = super::cutjob::check_send(&s, &json!({}), &source).unwrap_err();
        assert!(job.contains(listed) && job.contains("sending the job there"), "{job}");
    }
}

/// The pictures a library material's maps are written to beside an OBJ or USDA are checked as the
/// mesh file is, before anything is written.
#[test]
fn a_library_materials_picture_does_not_replace_a_lossy_source_unacknowledged() {
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 40, 40, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let png = vectorcraft_format::base64_encode(&png.into_inner());
    for format in ["obj", "usda"] {
        let dir = TempDir::new("lossy-exports-material");
        let mut s = session();
        run(&mut s, "material.new", &json!({"name": "Brick"}));
        run(&mut s, "material.setMap", &json!({"name": "Brick", "role": "baseColor", "dataBase64": png}));
        let assets = run(&mut s, "assets.list", &json!({}))["assets"].clone();
        let solid = assets.as_array().unwrap().iter().find(|a| !a["format3D"].is_null()).unwrap();
        run(&mut s, "material.apply", &json!({"name": "Brick", "ids": solid["nodes"]}));
        run(&mut s, "assets.set3DFormat", &json!({"assets": [solid["id"]], "format": format}));
        let mut p = json!({"folder": dir.to_string_lossy()});
        let written = run(&mut s, "assets.export3D", &p)["files"].clone();
        let picture = written.as_array().unwrap().iter().filter_map(Value::as_str).find(|f| f.ends_with("-texture-1.png"));
        let source = PathBuf::from(picture.unwrap_or_else(|| panic!("{format} writes the material's picture: {written}")));
        for file in files_under(&dir) {
            std::fs::remove_file(file).unwrap();
        }
        std::fs::write(&source, b"the original").unwrap();
        read_with_losses(&mut s, &source);
        let e = s.execute("assets.export3D", &p).unwrap_err().to_string();
        assert!(e.contains("left things out") && e.contains("-texture-1.png"), "{format}: {e}");
        assert_eq!(files_under(&dir), [source.as_path()], "{format}: nothing is written before the check");
        assert_eq!(std::fs::read(&source).unwrap(), b"the original", "{format}");

        p["acknowledgeLoss"] = json!(true);
        run(&mut s, "assets.export3D", &p);
        assert_ne!(std::fs::read(&source).unwrap(), b"the original", "{format}");
    }
}

/// A folder that is not there yet, followed by `..`, does not hide the source file: the export
/// would make that folder, and its files would then land on the source.
#[test]
fn a_folder_still_to_be_made_does_not_hide_a_lossy_source() {
    let dir = TempDir::new("lossy-exports-through");
    let mut s = session();
    let mut p = json!({"folder": dir.to_string_lossy(), "formats": [{"format": "svg"}]});
    let source = last_file(&run(&mut s, SCREENS, &p));
    std::fs::write(&source, b"the original").unwrap();
    read_with_losses(&mut s, &source);
    p["folder"] = json!(dir.join("new").join("deeper").join("..").join("..").to_string_lossy());
    let e = s.execute(SCREENS, &p).unwrap_err().to_string();
    assert!(e.contains("left things out"), "{e}");
    assert_eq!(files_under(&dir), [source.as_path()]);
    assert_eq!(std::fs::read(&source).unwrap(), b"the original");
    assert!(!dir.join("new").exists(), "no folder is made before the check");
}

/// `acknowledgeLoss` holds for the export it is given to: the settings Export for Screens remembers
/// leave it out, and the next export is refused again.
#[test]
fn export_for_screens_does_not_remember_acknowledge_loss() {
    let dir = TempDir::new("lossy-exports-remembered");
    let mut s = session();
    let p = json!({"folder": dir.to_string_lossy(), "formats": [{"format": "svg"}]});
    let source = last_file(&run(&mut s, SCREENS, &p));
    read_with_losses(&mut s, &source);
    let mut acknowledged = p.clone();
    acknowledged["acknowledgeLoss"] = json!(true);
    run(&mut s, SCREENS, &acknowledged);
    let settings = run(&mut s, "document.exportSettings", &json!({}))["settings"].clone();
    assert_eq!((&settings["folder"], settings.get("acknowledgeLoss")), (&p["folder"], None));
    assert!(s.execute(SCREENS, &settings).unwrap_err().to_string().contains("left things out"));
}

/// An export prepared to be written later checks its files when it is written, unless its writer
/// keeps them for a caller that asks about the source itself.
#[test]
fn a_prepared_export_makes_a_lossy_source_only_for_a_caller_that_asks() {
    let dir = TempDir::new("lossy-exports-prepared");
    let out = dir.join("out");
    let mut s = session();
    let p = json!({"folder": out.to_string_lossy(), "formats": [{"format": "svg"}, {"format": "png", "suffix": ""}]});
    let written = run(&mut s, SCREENS, &p)["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap().to_string()).collect::<Vec<_>>();
    let [_, source] = written.as_slice() else { panic!("a file per row: {written:?}") };
    read_with_losses(&mut s, Path::new(source));
    for writes in [false, true] {
        let mut export = s.prepare_screen_export(SCREENS, &p).unwrap();
        if writes {
            export.keep_for_caller();
        }
        let mut given = vec![];
        let r = export.write(&mut |path, _| {
            given.push(path.to_string());
            Ok(())
        });
        assert_eq!(r.is_ok(), writes, "{r:?}");
        assert_eq!(given, if writes { written.clone() } else { vec![] });
    }
}

#[test]
fn a_prepared_export_protects_the_additional_sources() {
    let dir = TempDir::new("lossy-exports-multiple");
    let out = dir.join("out");
    let mut s = session();
    let p = json!({"folder": out.to_string_lossy(), "formats": [{"format": "svg"}, {"format": "png", "suffix": ""}]});
    let source = last_file(&run(&mut s, SCREENS, &p));
    std::fs::write(&source, b"the original").unwrap();
    read_with_losses(&mut s, &dir.join("first.ttf"));
    s.doc_mut().unwrap().also_imported_from.push(source.to_string_lossy().into_owned());

    let export = s.prepare_screen_export(SCREENS, &p).unwrap();
    s.doc_mut().unwrap().also_imported_from.clear();
    let mut written = vec![];
    let error = export
        .write(&mut |path, _| {
            written.push(path.to_string());
            Ok(())
        })
        .unwrap_err()
        .to_string();
    assert!(error.contains(source.to_str().unwrap()) && error.contains("acknowledgeLoss"), "{error}");
    assert!(written.is_empty(), "{written:?}");
    assert_eq!(std::fs::read(&source).unwrap(), b"the original");
}

/// Exports that write their files themselves check each one again too: the last file comes to lead
/// to the source while the first is written.
#[test]
fn a_web_or_3d_export_checks_each_file_right_before_writing_it() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    for (id, mut p) in [("document.exportForWeb", json!({"format": "png24", "output": "html"})), ("assets.export3D", json!({}))] {
        let dir = TempDir::new("lossy-exports-late-files");
        let out = dir.join("out");
        std::fs::create_dir(&out).unwrap();
        match id {
            "document.exportForWeb" => p["path"] = json!(out.join("page.html").to_string_lossy()),
            _ => p["folder"] = json!(out.to_string_lossy()),
        }
        let mut s = session();
        let written = run(&mut s, id, &p)["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap().to_string()).collect::<Vec<_>>();
        let [first, .., last] = written.as_slice() else { panic!("{id} writes several files: {written:?}") };
        let source = dir.join("source.eps");
        std::fs::write(&source, b"the original").unwrap();
        read_with_losses(&mut s, &source);
        // Asked about the first file before anything is written, then as it is written.
        let (first, link, original, asked) = (first.clone(), last.clone(), source.clone(), AtomicUsize::new(0));
        s.replace_check = Some(Arc::new(move |path| {
            if path == first && asked.fetch_add(1, Ordering::Relaxed) == 1 {
                std::fs::remove_file(&link).unwrap();
                std::fs::hard_link(&original, &link).unwrap();
            }
            false
        }));
        let e = s.execute(id, &p).unwrap_err().to_string();
        assert!(e.contains(id) && e.contains("left things out") && e.contains(last.as_str()), "{id}: {e}");
        assert_eq!(std::fs::read(last).unwrap(), b"the original", "{id}");
    }
}

/// A file that comes to lead to the source while the earlier files are encoded and written is
/// refused when its turn comes.
#[test]
fn a_prepared_export_checks_each_file_right_before_writing_it() {
    let dir = TempDir::new("lossy-exports-late");
    let out = dir.join("out");
    let mut s = session();
    let p = json!({"folder": out.to_string_lossy(), "formats": [{"format": "svg"}, {"format": "png", "suffix": ""}]});
    let written = run(&mut s, SCREENS, &p)["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap().to_string()).collect::<Vec<_>>();
    let [first, second] = written.as_slice() else { panic!("a file per row: {written:?}") };
    let source = dir.join("source.eps");
    std::fs::write(&source, b"the original").unwrap();
    read_with_losses(&mut s, &source);
    std::fs::remove_file(second).unwrap();
    let mut given = vec![];
    let e = s
        .prepare_screen_export(SCREENS, &p)
        .unwrap()
        .write(&mut |path, _| {
            if given.is_empty() {
                std::fs::hard_link(&source, second).unwrap();
            }
            given.push(path.to_string());
            Ok(())
        })
        .unwrap_err()
        .to_string();
    assert!(e.contains("left things out") && e.contains(second.as_str()), "{e}");
    assert_eq!(given, [first.as_str()]);
}
