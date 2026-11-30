//! Saving, exporting and opening documents from a script: `Document.saveAs`, `Document.exportFile`,
//! `app.open`, their option classes and `app.userInteractionLevel`, and the file grants each path
//! goes through.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::*;

const DENIED: &str = "Script file access denied";

#[test]
fn export_extension_recognizes_windows_filename_aliases() {
    use crate::script::dom::with_extension;

    for extension in ["svg", "svgz", "jpg", "jpeg", "png"] {
        for suffix in [".", " ", ". .  ", "..."] {
            for prefix in ["", "/exports/", "C:\\exports\\"] {
                let name = format!("{prefix}drawing.{}{suffix}", extension.to_ascii_uppercase());
                assert_eq!(with_extension(&name, &[extension], true), name);
                assert_eq!(with_extension(&name, &[extension], false), format!("{name}.{extension}"));
            }
        }
    }
    assert_eq!(with_extension("drawing.JPEG ", &["jpg", "jpeg"], true), "drawing.JPEG ");
    assert_eq!(with_extension("drawing.svg ", &["svgz"], true), "drawing.svg .svgz");
    for name in ["drawing", "drawing.png\t", "drawing.png\u{a0}", "folder.png/drawing", "folder.png\\drawing"] {
        assert_eq!(with_extension(name, &["png"], true), format!("{name}.png"));
    }
}

#[test]
fn app_open_refuses_an_oversized_document() {
    let base = folder("oversized-open");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let input = dir.join("huge.svg");
    std::fs::File::create(&input).unwrap().set_len(crate::script::files::MAX_OPEN_BYTES + 1).unwrap();
    let before = s.documents().len();
    let error = failure(&mut s, &base, &format!("Folder.userData; app.open(new File({}));", quoted(&input)));
    assert!(error.contains(crate::script::files::OPEN_TOO_LARGE), "{error}");
    assert_eq!(s.documents().len(), before);
    let out = logged(&mut s, &base, &format!("Folder.userData; var f = new File({}); vc.log([f.open('r'), f.error]);", quoted(&input)));
    assert_eq!(out, json!([[false, crate::script::files::TOO_LARGE]]));
    let _ = std::fs::remove_dir_all(base);
}

/// A fresh folder for test `name`, by its real path, with `main` for the script.
fn folder(name: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("vc-script-save-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("main")).unwrap();
    std::fs::create_dir_all(base.join("outside")).unwrap();
    std::fs::canonicalize(&base).unwrap()
}

/// A session whose scripts keep their data folders in `base/settings/Script Data`.
fn session(base: &Path) -> Session {
    let mut s = Session::new();
    s.attach_script_data(base.join("settings/Script Data"));
    s
}

/// Runs `main/main.jsx` in `base` with the text `text` in `s`.
fn run(s: &mut Session, base: &Path, text: &str) -> Result<Value> {
    let main = base.join("main/main.jsx");
    std::fs::write(&main, text.as_bytes()).unwrap();
    s.execute("script.run", &json!({"path": main.to_string_lossy()}))
}

fn logged(s: &mut Session, base: &Path, text: &str) -> Value {
    run(s, base, text).unwrap_or_else(|e| panic!("{text}: {e}"))["log"].clone()
}

fn failure(s: &mut Session, base: &Path, text: &str) -> String {
    run(s, base, text).map(|r| panic!("{text} ran: {r}")).unwrap_err().to_string()
}

/// The script's data folder, where it may write.
fn data_folder(s: &mut Session, base: &Path) -> PathBuf {
    PathBuf::from(logged(s, base, "vc.log(Folder.userData.fsName);")[0].as_str().unwrap())
}

fn quoted(p: &Path) -> String {
    serde_json::to_string(&p.to_string_lossy()).unwrap()
}

#[test]
fn save_description_limits_the_preflight_guarantee() {
    let params = crate::cmd::find_command("document.save").unwrap().params;
    assert!(params.contains("failure found before writing leaves every file unchanged"));
    assert!(params.contains("a later write failure can leave earlier files written"));
}

#[cfg(unix)]
#[test]
fn svg_save_and_export_refuse_resolved_destination_collisions() {
    let base = folder("svg-collision");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let pic = base.join("outside/pic.png");
    std::fs::write(&pic, super::links::png(2, 2, [10, 200, 30])).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("file.place", &json!({"path": pic.to_string_lossy(), "link": false})).unwrap();
    let svg = dir.join("a.svg");
    let export = format!("app.activeDocument.exportFile(new File({}), ExportType.SVG);", quoted(&svg));
    logged(&mut s, &base, &format!("Folder.userData; {export}"));
    s.execute("file.saveAs", &json!({"path": svg.to_string_lossy(), "format": "svg", "images": "link"})).unwrap();
    let images: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(|p| *p != svg).collect();
    assert_eq!(images.len(), 1);
    std::fs::remove_file(&images[0]).unwrap();
    std::os::unix::fs::symlink(&svg, &images[0]).unwrap();
    for call in [export, format!("app.activeDocument.saveAs(new File({}));", quoted(&svg))] {
        std::fs::write(&svg, "original").unwrap();
        let error = failure(&mut s, &base, &format!("Folder.userData; {call}"));
        assert!(error.contains("resolve to the same file"), "{error}");
        assert_eq!(std::fs::read(&svg).unwrap(), b"original");
        assert!(std::fs::symlink_metadata(&images[0]).unwrap().file_type().is_symlink());
    }
    let _ = std::fs::remove_dir_all(base);
}

#[cfg(unix)]
#[test]
fn script_file_commands_refuse_non_utf8_resolved_paths() {
    use std::os::unix::ffi::OsStringExt;

    let base = folder("non-utf8-target");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let original = dir.join("original.vectorcraft");
    s.execute("file.saveAs", &json!({"path": original.to_string_lossy()})).unwrap();
    let bytes = std::fs::read(&original).unwrap();
    let target = dir.join(std::ffi::OsString::from_vec(b"target-\xff.vectorcraft".to_vec()));
    std::fs::write(&target, &bytes).unwrap();
    let link = dir.join("alias.vectorcraft");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let lossy = PathBuf::from(target.to_string_lossy().into_owned());
    std::fs::write(&lossy, &bytes).unwrap();
    for call in ["app.activeDocument.saveAs(f);", "app.activeDocument.exportFile(f, ExportType.SVG);", "app.open(f);"] {
        let alias = if call.contains("exportFile") {
            let alias = dir.join("alias.svg");
            std::os::unix::fs::symlink(&target, &alias).unwrap();
            alias
        } else {
            link.clone()
        };
        let count = s.documents().len();
        let error = failure(&mut s, &base, &format!("Folder.userData; var f = new File({}); {call}", quoted(&alias)));
        assert!(error.contains("Script file path is not valid UTF-8"), "{call}: {error}");
        assert_eq!(s.documents().len(), count);
        assert_eq!(std::fs::read(&target).unwrap(), bytes);
        assert_eq!(std::fs::read(&lossy).unwrap(), bytes);
    }
    let _ = std::fs::remove_dir_all(base);
}

#[cfg(unix)]
#[test]
fn open_template_link_creates_an_untitled_copy() {
    let base = folder("template-link");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let target = dir.join("drawing.vectorcraft");
    s.execute("file.saveAs", &json!({"path": target.to_string_lossy()})).unwrap();
    let link = dir.join("drawing.vctemplate");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let count = s.documents().len();
    logged(&mut s, &base, &format!("Folder.userData; app.open(new File({}));", quoted(&link)));
    assert_eq!(s.documents().len(), count + 1);
    assert!(s.active().unwrap().path.is_none());
    assert_ne!(s.active().unwrap().title(), "drawing.vectorcraft");
    assert!(!s.active().unwrap().doc.template);
    let template = dir.join("source.vctemplate");
    std::fs::write(&template, std::fs::read(&target).unwrap()).unwrap();
    let document = dir.join("alias.vectorcraft");
    std::os::unix::fs::symlink(&template, &document).unwrap();
    logged(&mut s, &base, &format!("Folder.userData; app.open(new File({}));", quoted(&document)));
    assert!(s.active().unwrap().path.is_some());
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn save_as_export_file_and_open_write_and_read_where_the_script_may() {
    let base = folder("happy");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let d = quoted(&dir);
    let out = logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var dir = {d}, d = app.documents.add(DocumentColorSpace.RGB, 200, 100);\n\
             vc.run('shape.rectangle', {{x: 10, y: 10, width: 50, height: 20}});\n\
             d.saveAs(new File(dir + '/a.svg'));\n\
             var o = new PDFSaveOptions(); vc.log([o.typename, o.compatibility, o.preserveEditability]);\n\
             o.compatibility = PDFCompatibility.ACROBAT7; o.viewAfterSaving = false; o.someOtherName = 3;\n\
             o.colorCompression = 'CompressionQuality.None';\n\
             d.saveAs(new File(dir + '/b.pdf'), o); vc.log(d.name);\n\
             var p = new ExportOptionsPNG24(); p.horizontalScale = p.verticalScale = 200; p.artBoardClipping = true;\n\
             d.exportFile(new File(dir + '/c'), ExportType.PNG24, p);\n\
             d.exportFile(new File(dir + '/e.JPG'), ExportType.JPEG);\n\
             var v = new ExportOptionsSVG(); v.compressed = true; v.coordinatePrecision = 2;\n\
             d.exportFile(new File(dir + '/f'), ExportType.SVG, v); vc.log(d.name);\n\
             var g = app.open(new File(dir + '/a.svg'));\n\
             vc.log([g.typename, app.documents.length, app.activeDocument.name === g.name, g.name]);\n\
             var u = [app.userInteractionLevel]; app.userInteractionLevel = UserInteractionLevel.DONTDISPLAYALERTS; u.push(app.userInteractionLevel); vc.log(u);"
        ),
    );
    assert_eq!(out[0], json!(["PDFSaveOptions", "PDFCompatibility.ACROBAT5", true]));
    assert_eq!(out[1], json!("b.pdf"), "saveAs gives the document the new file");
    assert_eq!(out[2], json!("b.pdf"), "exportFile leaves the document's file as it is");
    assert_eq!(out[3], json!(["Document", 2, true, "a.svg"]));
    assert_eq!(out[4], json!(["UserInteractionLevel.DISPLAYALERTS", "UserInteractionLevel.DONTDISPLAYALERTS"]));
    assert!(std::fs::read_to_string(dir.join("a.svg")).unwrap().contains("<svg"));
    let pdf = std::fs::read(dir.join("b.pdf")).unwrap();
    assert!(pdf.starts_with(b"%PDF-1.6"), "{:?}", String::from_utf8_lossy(&pdf[..8]));
    let png = image::open(dir.join("c.png")).unwrap();
    assert_eq!((png.width(), png.height()), (400, 200), "the artboard at 200%");
    assert!(dir.join("e.JPG").is_file() && !dir.join("e.JPG.jpg").exists(), "a name that ends with the extension keeps it");
    assert!(std::fs::read(dir.join("f.svgz")).unwrap().starts_with(&[0x1f, 0x8b]));
    assert_eq!(s.documents().len(), 2);
    let _ = std::fs::remove_dir_all(base);
}

#[cfg(unix)]
#[test]
fn save_as_selects_the_format_before_resolving_a_link() {
    let base = folder("save-link-format");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    for extension in ["svg", "svgz"] {
        let target = dir.join(format!("{extension}.vectorcraft"));
        let link = dir.join(format!("drawing.{extension}"));
        std::fs::write(&target, "original").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        logged(&mut s, &base, &format!("Folder.userData; app.activeDocument.saveAs(new File({}));", quoted(&link)));
        let bytes = std::fs::read(&target).unwrap();
        if extension == "svgz" {
            assert!(bytes.starts_with(&[0x1f, 0x8b]));
        } else {
            assert!(String::from_utf8(bytes).unwrap().contains("<svg"));
        }
    }
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let link = dir.join("drawing");
    std::fs::write(dir.join("target.svg"), "original").unwrap();
    std::os::unix::fs::symlink(dir.join("target.svg"), &link).unwrap();
    logged(&mut s, &base, &format!("Folder.userData; app.activeDocument.saveAs(new File({}));", quoted(&link)));
    assert_eq!(s.active().unwrap().format, "vectorcraft");
    assert!(dir.join("target.svg").is_file());
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn svg_sidecar_directories_are_refused_before_any_output_changes() {
    let base = folder("svg-directory");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let pic = base.join("outside/pic.png");
    std::fs::write(&pic, super::links::png(2, 2, [10, 200, 30])).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("file.place", &json!({"path": pic.to_string_lossy(), "link": false})).unwrap();
    let svg = dir.join("a.svg");
    let export = format!("app.activeDocument.exportFile(new File({}), ExportType.SVG);", quoted(&svg));
    logged(&mut s, &base, &format!("Folder.userData; {export}"));
    s.execute("file.saveAs", &json!({"path": svg.to_string_lossy(), "format": "svg", "images": "link"})).unwrap();
    let images: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(|p| *p != svg).collect();
    assert_eq!(images.len(), 1);
    let image = &images[0];
    std::fs::remove_file(image).unwrap();
    std::fs::create_dir(image).unwrap();
    for save in [false, true] {
        std::fs::write(&svg, "original SVG").unwrap();
        let call = if save { format!("app.activeDocument.saveAs(new File({}));", quoted(&svg)) } else { export.clone() };
        let error = failure(&mut s, &base, &format!("Folder.userData; {call}"));
        assert!(error.contains("not a file"), "{call}: {error}");
        assert_eq!(std::fs::read_to_string(&svg).unwrap(), "original SVG");
        assert!(image.is_dir());
    }
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn save_export_and_open_report_command_warnings_in_the_console() {
    let base = folder("command-warnings");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    logged(
        &mut s,
        &base,
        "app.documents.add(DocumentColorSpace.RGB, 100, 100);
         vc.run('shape.rectangle', {x: 10, y: 10, width: 50, height: 50});
         vc.run('transparency.set', {opacity: 0.5}); app.activeDocument.pageItems[0].name = 'bad\\u0001name';",
    );
    for (command, format, method, call) in [
        ("file.saveAs", "eps", "Document.saveAs", "app.activeDocument.saveAs(f);"),
        ("document.export", "svg", "Document.exportFile", "app.activeDocument.exportFile(f, ExportType.SVG);"),
    ] {
        let path = dir.join(format!("warnings.{format}"));
        let want = s.execute(command, &json!({"path": path.to_string_lossy(), "format": format})).unwrap();
        let warnings: Vec<String> = want["warnings"].as_array().unwrap().iter().map(|w| format!("{method}: {}", w.as_str().unwrap())).collect();
        assert!(!warnings.is_empty(), "{command}: {want}");
        let report = run(&mut s, &base, &format!("Folder.userData; var f = new File({}); {call}", quoted(&path))).unwrap();
        assert_eq!(report["console"]["lines"], json!(warnings));
    }
    let svg = dir.join("missing-image.svg");
    std::fs::write(&svg, "<svg xmlns='http://www.w3.org/2000/svg' width='100' height='100'><image href='missing.png' width='50' height='50'/></svg>")
        .unwrap();
    let want = s.execute("document.open", &json!({"path": svg.to_string_lossy()})).unwrap();
    let warnings: Vec<String> = want["warnings"].as_array().unwrap().iter().map(|w| format!("app.open: {}", w.as_str().unwrap())).collect();
    assert!(!warnings.is_empty(), "{want}");
    let report = run(&mut s, &base, &format!("Folder.userData; app.open(new File({}));", quoted(&svg))).unwrap();
    assert_eq!(report["console"]["lines"], json!(warnings));
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_multi_file_save_refuses_a_directory_before_replacing_the_primary_file() {
    let base = folder("save-directory");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({"width": 100, "height": 100, "artboards": 2})).unwrap();
    let path = dir.join("drawing.vectorcraft");
    let saved = s.execute("file.saveAs", &json!({"path": path.to_string_lossy(), "format": "vectorcraft", "separateArtboards": true})).unwrap();
    let files = saved["files"].as_array().unwrap();
    assert!(files.len() > 1, "{saved}");
    let primary = std::fs::read(&path).unwrap();
    let sidecar = files.iter().map(|v| PathBuf::from(v.as_str().unwrap())).find(|p| *p != path).unwrap();
    std::fs::remove_file(&sidecar).unwrap();
    std::fs::create_dir(&sidecar).unwrap();
    let error = failure(&mut s, &base, &format!("Folder.userData; app.activeDocument.saveAs(new File({}));", quoted(&path)));
    assert!(error.contains("not a file"), "{error}");
    assert_eq!(std::fs::read(&path).unwrap(), primary);
    assert!(sidecar.is_dir());
    let _ = std::fs::remove_dir_all(base);
}

/// Without options, a save or export writes what an untouched new options object of its class gives.
#[test]
fn omitted_options_are_a_new_options_objects_defaults() {
    let base = folder("defaults");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let d = quoted(&dir);
    logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var dir = {d}, d = app.documents.add(DocumentColorSpace.RGB, 200, 100);\n\
             vc.run('shape.rectangle', {{x: 10, y: 10, width: 50, height: 20}});\n\
             d.exportFile(new File(dir + '/j1'), ExportType.JPEG);\n\
             d.exportFile(new File(dir + '/j2'), ExportType.JPEG, new ExportOptionsJPEG());\n\
             d.exportFile(new File(dir + '/p1'), ExportType.PNG24);\n\
             d.exportFile(new File(dir + '/p2'), ExportType.PNG24, new ExportOptionsPNG24());\n\
             d.exportFile(new File(dir + '/s1'), ExportType.SVG);\n\
             d.exportFile(new File(dir + '/s2'), ExportType.SVG, new ExportOptionsSVG());\n\
             d.saveAs(new File(dir + '/a1.pdf'));\n\
             d.saveAs(new File(dir + '/a2.pdf'), new PDFSaveOptions());"
        ),
    );
    for (one, two) in [("j1.jpg", "j2.jpg"), ("p1.png", "p2.png"), ("s1.svg", "s2.svg")] {
        assert!(std::fs::read(dir.join(one)).unwrap() == std::fs::read(dir.join(two)).unwrap(), "{one} and {two} differ");
    }
    for name in ["a1.pdf", "a2.pdf"] {
        let pdf = std::fs::read(dir.join(name)).unwrap();
        assert!(pdf.starts_with(b"%PDF-1.4"), "{name}: PDFCompatibility.ACROBAT5 is PDF 1.4, {:?}", String::from_utf8_lossy(&pdf[..8]));
    }
    let _ = std::fs::remove_dir_all(base);
}

/// A raster export at 100% has one pixel per point, whatever the document's raster effects
/// resolution.
#[test]
fn a_raster_export_at_100_percent_has_a_pixel_per_point() {
    let base = folder("rasterscale");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("document.rasterEffectsSettings", &json!({"resolution": 300})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    let d = quoted(&dir);
    logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var dir = {d}, d = app.activeDocument, o = new ExportOptionsPNG24(); o.artBoardClipping = true;\n\
             d.exportFile(new File(dir + '/a'), ExportType.PNG24, o);\n\
             var j = new ExportOptionsJPEG(); j.artBoardClipping = true; d.exportFile(new File(dir + '/b'), ExportType.JPEG, j);"
        ),
    );
    for name in ["a.png", "b.jpg"] {
        let image = image::open(dir.join(name)).unwrap();
        assert_eq!((image.width(), image.height()), (200, 100), "{name}");
    }
    let _ = std::fs::remove_dir_all(base);
}

/// With `pDFPreset` named, the options left at a new object's defaults keep the preset's values, and
/// an option the script changes applies over the preset.
#[test]
fn a_pdf_preset_keeps_its_settings_unless_an_option_changes() {
    let base = folder("preset");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let d = quoted(&dir);
    logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var dir = {d}, d = app.documents.add(DocumentColorSpace.RGB, 200, 100);\n\
             vc.run('shape.rectangle', {{x: 10, y: 10, width: 50, height: 20}});\n\
             var o = new PDFSaveOptions(); o.pDFPreset = 'High Quality Print'; d.saveAs(new File(dir + '/a.pdf'), o);\n\
             o.compatibility = PDFCompatibility.ACROBAT8; d.saveAs(new File(dir + '/b.pdf'), o);"
        ),
    );
    for (name, version) in [("a.pdf", b"%PDF-1.6"), ("b.pdf", b"%PDF-1.7")] {
        let pdf = std::fs::read(dir.join(name)).unwrap();
        assert!(pdf.starts_with(version), "{name}: {:?}", String::from_utf8_lossy(&pdf[..8]));
    }
    let _ = std::fs::remove_dir_all(base);
}

/// A save that writes several files, such as an EPS with a file per artboard, writes none of them
/// when one may not be written.
#[test]
fn a_save_writes_nothing_when_one_of_its_files_is_refused() {
    let base = folder("saveboards");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    let save = format!("Folder.userData; vc.run('file.saveAs', {{path: {}, format: 'eps', useArtboards: true}});", quoted(&dir.join("a.eps")));
    logged(&mut s, &base, &save);
    let central = dir.join("a.eps");
    let mut boards: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(|p| *p != central).collect();
    boards.sort();
    assert!(central.is_file() && boards.len() == 2, "the central file and a file per artboard: {boards:?}");
    let board = boards.pop().unwrap();
    std::fs::remove_file(&central).unwrap();
    let mut perms = std::fs::metadata(&board).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&board, perms.clone()).unwrap();
    let e = failure(&mut s, &base, &save);
    assert!(e.contains(DENIED), "{e}");
    assert!(!central.exists(), "the central file is not written when an artboard's file may not be");
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(&board, perms).unwrap();
    let _ = std::fs::remove_dir_all(base);
}

/// Every path goes through the script's file grants, as a `File` opened for reading or writing.
#[test]
fn save_as_export_file_and_open_refuse_paths_outside_the_grants() {
    let base = folder("refused");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    std::fs::write(base.join("outside/secret.svg"), "<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
    std::fs::write(base.join("settings/Script Grants.json"), "{}").unwrap();
    std::fs::write(dir.join("kept.svg"), "kept").unwrap();
    let mut perms = std::fs::metadata(dir.join("kept.svg")).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(dir.join("kept.svg"), perms).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let undo = s.active().unwrap().history.undo.len();
    let outside = quoted(&base.join("outside/x.svg"));
    let grants = quoted(&base.join("settings/Script Grants.json"));
    let kept = quoted(&dir.join("kept.svg"));
    let secret = quoted(&base.join("outside/secret.svg"));
    let cases = [
        format!("app.activeDocument.saveAs(new File({outside}));"),
        format!("app.activeDocument.exportFile(new File({outside}), ExportType.PNG24);"),
        format!("app.activeDocument.saveAs(new File({grants}));"),
        format!("app.open(new File({secret}));"),
        format!("app.userInteractionLevel = UserInteractionLevel.DONTDISPLAYALERTS; app.activeDocument.saveAs(new File({outside}));"),
    ];
    for case in &cases {
        let e = failure(&mut s, &base, &format!("Folder.userData; {case}"));
        assert!(e.contains(DENIED), "{case}: {e}");
    }
    let e = failure(&mut s, &base, &format!("Folder.userData; app.activeDocument.saveAs(new File({kept}));"));
    assert!(e.contains("Script file is read-only"), "{e}");
    let e = failure(&mut s, &base, &format!("app.activeDocument.saveAs(new File({}));", quoted(&dir)));
    assert!(e.contains("Script file") && !e.contains("ran"), "a folder is not saved over: {e}");
    assert_eq!(std::fs::read_to_string(dir.join("kept.svg")).unwrap(), "kept");
    assert_eq!(std::fs::read_to_string(base.join("settings/Script Grants.json")).unwrap(), "{}");
    assert!(!base.join("outside/x.svg").exists() && !base.join("outside/x.svg.png").exists());
    assert_eq!(s.documents().len(), 1);
    assert_eq!(s.active().unwrap().path, None, "a refused save leaves the document's file as it is");
    assert_eq!(s.active().unwrap().history.undo.len(), undo, "and adds no undo step");
    let mut perms = std::fs::metadata(dir.join("kept.svg")).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(dir.join("kept.svg"), perms).unwrap();
    let _ = std::fs::remove_dir_all(base);
}

/// The file of an open document is not written or read through a script method unless the
/// script's grants take it, though `vc.run`'s commands may use it.
#[test]
fn an_open_documents_file_is_not_saved_over_without_a_grant() {
    let base = folder("opendoc");
    let mut s = session(&base);
    let path = base.join("outside/open.svg");
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("file.saveAs", &json!({"path": path.to_string_lossy()})).unwrap();
    let before = std::fs::read(&path).unwrap();
    let e = failure(&mut s, &base, &format!("app.activeDocument.saveAs(new File({}));", quoted(&path)));
    assert!(e.contains(DENIED), "{e}");
    let e = failure(&mut s, &base, &format!("app.activeDocument.exportFile(new File({}), ExportType.SVG);", quoted(&path)));
    assert!(e.contains(DENIED), "{e}");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let _ = std::fs::remove_dir_all(base);
}

/// A save or export to a file a `File` object holds open for writing throws, so the object's bytes
/// written at the end of the run do not replace the saved document.
#[test]
fn a_file_open_for_writing_is_not_saved_over() {
    let base = folder("openhandle");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    for (name, call) in
        [("a.svg", "app.activeDocument.saveAs(new File(p));"), ("b.png", "app.activeDocument.exportFile(new File(p), ExportType.PNG24);")]
    {
        let p = quoted(&dir.join(name));
        let log = logged(
            &mut s,
            &base,
            &format!(
                "Folder.userData; var p = {p}, w = new File(p); w.open('w'); w.write('pending');\ntry {{ {call} vc.log('ran'); }} catch (e) {{ vc.log(e.message); }}"
            ),
        );
        assert!(log[0].as_str().unwrap().contains(crate::script::files::OPEN_FOR_WRITING), "{name}: {log}");
        assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), "pending", "{name}: the File's own bytes");
        assert_eq!(s.active().unwrap().path, None, "{name}: the document's file is unchanged");
    }
    let _ = std::fs::remove_dir_all(base);
}

/// A file `open` reads besides the one it names, here an SVG's linked image, is read only where
/// the script's grants allow, though it is an open document's file.
#[test]
fn open_reads_linked_files_only_where_the_script_may() {
    let base = folder("linked");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let linked = base.join("outside/linked.svg");
    std::fs::write(&linked, "<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'><rect width='4' height='4'/></svg>").unwrap();
    s.execute("document.open", &json!({"path": linked.to_string_lossy()})).unwrap();
    assert!(s.active().unwrap().path.is_some(), "the linked file is an open document's file");
    let href = linked.to_string_lossy().replace('\\', "/").replace('&', "&amp;").replace('<', "&lt;").replace('\'', "&apos;");
    std::fs::write(
        dir.join("page.svg"),
        format!("<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink' width='50' height='50'><image x='0' y='0' width='10' height='10' xlink:href='{href}'/></svg>"),
    )
    .unwrap();
    logged(&mut s, &base, &format!("Folder.userData; app.open(new File({}));", quoted(&dir.join("page.svg"))));
    assert_eq!(s.documents().len(), 2);
    let ims = |s: &Session| {
        let mut out = vec![];
        s.active().unwrap().doc.walk(|n| {
            if let NodeKind::Image(im) = &n.kind {
                out.push((im.width, im.height, im.link.as_ref().map(|l| (l.modified.is_some(), l.hash.is_some()))));
            }
        });
        out
    };
    let kinds = |s: &Session| {
        let mut out = vec![];
        s.active().unwrap().doc.walk(|n| out.push(format!("{:?}", n.kind).chars().take(12).collect::<String>()));
        out
    };
    assert_eq!(ims(&s), vec![(64, 64, Some((false, false)))], "the linked file is a placeholder: {:?}", kinds(&s));
    // Opened by the app, a copy of the file reads its image.
    std::fs::copy(dir.join("page.svg"), dir.join("copy.svg")).unwrap();
    s.execute("document.open", &json!({"path": dir.join("copy.svg").to_string_lossy()})).unwrap();
    assert!(ims(&s).is_empty() && kinds(&s).iter().any(|k| k.starts_with("Path")), "{:?}", kinds(&s));
    let _ = std::fs::remove_dir_all(base);
}

/// An SVG export with `embedRasterImages` false writes the document's embedded image beside the
/// SVG, and when that file may not be written, the SVG is not written either.
#[test]
fn an_svg_export_writes_nothing_when_one_of_its_files_is_refused() {
    let base = folder("svgimages");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let pic = base.join("outside/pic.png");
    std::fs::write(&pic, super::links::png(2, 2, [10, 200, 30])).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("file.place", &json!({"path": pic.to_string_lossy(), "link": false})).unwrap();
    let export =
        format!("Folder.userData; app.activeDocument.exportFile(new File({}), ExportType.SVG, new ExportOptionsSVG());", quoted(&dir.join("a.svg")));
    logged(&mut s, &base, &export);
    let svg = dir.join("a.svg");
    let mut images: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(|p| *p != svg).collect();
    assert_eq!(images.len(), 1, "the embedded image is written beside the SVG: {images:?}");
    let image = images.remove(0);
    std::fs::remove_file(&svg).unwrap();
    let mut perms = std::fs::metadata(&image).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&image, perms.clone()).unwrap();
    let e = failure(&mut s, &base, &export);
    assert!(e.contains(DENIED), "{e}");
    assert!(!svg.exists(), "the SVG is not written when its image may not be");
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(&image, perms).unwrap();
    let _ = std::fs::remove_dir_all(base);
}

/// An export does not write a file it writes besides the one named, here an SVG's image, while a
/// `File` object holds it open for writing, and so writes nothing.
#[test]
fn an_svg_export_does_not_write_an_image_a_file_holds_open() {
    let base = folder("svgheld");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let pic = base.join("outside/pic.png");
    std::fs::write(&pic, super::links::png(2, 2, [10, 200, 30])).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("file.place", &json!({"path": pic.to_string_lossy(), "link": false})).unwrap();
    let svg = dir.join("a.svg");
    let export = format!("app.activeDocument.exportFile(new File({}), ExportType.SVG, new ExportOptionsSVG());", quoted(&svg));
    logged(&mut s, &base, &format!("Folder.userData; {export}"));
    let mut images: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(|p| *p != svg).collect();
    assert_eq!(images.len(), 1, "the embedded image is written beside the SVG: {images:?}");
    let image = images.remove(0);
    std::fs::remove_file(&svg).unwrap();
    let log = logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var w = new File({}); w.open('w'); w.write('pending');\ntry {{ {export} vc.log('ran'); }} catch (e) {{ vc.log(e.message); }}",
            quoted(&image)
        ),
    );
    assert!(log[0].as_str().unwrap().contains(DENIED), "{log}");
    assert!(!svg.exists(), "the SVG is not written when its image may not be");
    assert_eq!(std::fs::read_to_string(&image).unwrap(), "pending", "the File's own bytes");
    let _ = std::fs::remove_dir_all(base);
}

/// A link inside a granted folder that leads out of it is followed and refused.
#[cfg(unix)]
#[test]
fn a_link_out_of_the_granted_folder_is_refused() {
    let base = folder("link");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    std::os::unix::fs::symlink(base.join("outside"), dir.join("away")).unwrap();
    std::os::unix::fs::symlink(base.join("outside/target.svg"), dir.join("file.svg")).unwrap();
    std::fs::write(base.join("outside/read.svg"), "<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
    std::os::unix::fs::symlink(base.join("outside/read.svg"), dir.join("read.svg")).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    for name in ["away/x.svg", "file.svg"] {
        let e = failure(&mut s, &base, &format!("app.activeDocument.saveAs(new File({}));", quoted(&dir.join(name))));
        assert!(e.contains(DENIED), "{name}: {e}");
    }
    let e = failure(&mut s, &base, &format!("app.open(new File({}));", quoted(&dir.join("read.svg"))));
    assert!(e.contains(DENIED), "{e}");
    assert!(std::fs::read_dir(base.join("outside")).unwrap().count() == 1, "nothing is written outside");
    assert_eq!(s.documents().len(), 1);
    let _ = std::fs::remove_dir_all(base);
}

/// Bad arguments throw before anything is written or opened.
#[test]
fn bad_arguments_are_refused_with_an_error() {
    let base = folder("bad");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let f = format!("new File({})", quoted(&dir.join("x.svg")));
    let huge = "a".repeat(5000);
    let cases: Vec<(String, &str)> = vec![
        ("app.activeDocument.saveAs('x.svg');".into(), "saveAs needs a File"),
        (format!("app.activeDocument.saveAs({{'\\u0000fileRef': {}}});", quoted(&dir.join("x.svg"))), "is not plain data"),
        (format!("app.activeDocument.saveAs({f}, {{typename: 'Nope'}});"), "saveAs options must be"),
        (format!("app.activeDocument.saveAs({f}, new ExportOptionsSVG());"), "saveAs options must be"),
        (format!("var o = new IllustratorSaveOptions(); o.compressed = 'yes'; app.activeDocument.saveAs({f}, o);"), "must be true or false"),
        (
            format!("var o = new IllustratorSaveOptions(); o.compatibility = Compatibility.ILLUSTRATOR8; app.activeDocument.saveAs({f}, o);"),
            "is not available yet",
        ),
        (
            format!("var o = new PDFSaveOptions(); o.trimMarks = true; app.activeDocument.saveAs({f}, o);"),
            "PDFSaveOptions.trimMarks is not available yet",
        ),
        (
            format!("var o = new PDFSaveOptions(); o.colorCompression = 'Unrelated.None'; app.activeDocument.saveAs({f}, o);"),
            "PDFSaveOptions.colorCompression is not available yet",
        ),
        (format!("var o = new PDFSaveOptions(); o.pDFPreset = '{huge}'; app.activeDocument.saveAs({f}, o);"), "too long"),
        (format!("var o = new EPSSaveOptions(); o.postScript = 'LEVEL2'; app.activeDocument.saveAs({f}, o);"), "EPSPostScriptLevelEnum"),
        (format!("app.activeDocument.exportFile({f}, 'PNG24');"), "ExportType"),
        (format!("app.activeDocument.exportFile({f}, ExportType.FLASH);"), "is not available yet"),
        (format!("app.activeDocument.exportFile({f}, ExportType.PNG24, new ExportOptionsJPEG());"), "ExportOptionsPNG24"),
        (
            format!(
                "var p = new ExportOptionsPNG24(); p.horizontalScale = p.verticalScale = 1e9; app.activeDocument.exportFile({f}, ExportType.PNG24, p);"
            ),
            "at most",
        ),
        (
            format!(
                "var p = new ExportOptionsPNG24(); p.horizontalScale = p.verticalScale = 0.5; app.activeDocument.exportFile({f}, ExportType.PNG24, p);"
            ),
            "at least 1",
        ),
        (
            format!("var p = new ExportOptionsPNG24(); p.horizontalScale = 50; app.activeDocument.exportFile({f}, ExportType.PNG24, p);"),
            "not available yet",
        ),
        (
            format!("var p = new ExportOptionsJPEG(); p.qualitySetting = 101; app.activeDocument.exportFile({f}, ExportType.JPEG, p);"),
            "from 0 to 100",
        ),
        (format!("app.activeDocument.exportFile({f}, ExportType.GIF, {{}});"), "not available yet"),
        (format!("app.open({f}, 'RGB');"), "DocumentColorSpace"),
        (format!("app.open({f}, undefined, {{pageToOpen: 0}});"), "from 1"),
        (format!("app.open({f}, undefined, {{pDFCropToBox: 'art'}});"), "PDFBoxType"),
        (format!("app.open({f}, undefined, 5);"), "PDFFileOptions"),
        ("app.userInteractionLevel = 'quiet';".into(), "UserInteractionLevel"),
        (format!("app.open({});", quoted(&dir.join("x.svg"))), "open needs a File"),
    ];
    for (case, wanted) in &cases {
        let e = failure(&mut s, &base, &format!("Folder.userData; {case}"));
        assert!(e.contains(wanted), "{case}: {e}");
    }
    let e = failure(&mut s, &base, &format!("Folder.userData; app.open(new File({}));", quoted(&dir.join("missing.svg"))));
    assert!(e.contains(crate::script::files::NOT_FOUND), "{e}");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing was written");
    assert_eq!(s.documents().len(), 1);
    assert_eq!(s.active().unwrap().path, None);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn logging_files_and_folders_reads_only_enumerable_own_properties() {
    let base = folder("log-file-folder");
    let mut s = session(&base);
    let text = "var f = new File('kept.svg'), d = new Folder('kept');\n\
                vc.log(f); vc.log(d); vc.log([f, {folder: d}]);\n\
                File.prototype.inherited = 'omit'; Folder.prototype.inherited = 'omit';\n\
                Object.defineProperty(f, 'hidden', {value: 'omit', enumerable: false});\n\
                Object.defineProperty(d, 'hidden', {value: 'omit', enumerable: false});\n\
                f.label = 'drawing'; d.count = 2;\n\
                vc.log(f); vc.log(d); vc.log([f, {folder: d}]);";
    let log = logged(&mut s, &base, text);
    let nested = json!([{"label": "drawing"}, {"folder": {"count": 2}}]);
    assert_eq!(log, json!([{}, {}, [{}, {"folder": {}}], {"label": "drawing"}, {"count": 2}, nested]));
    let _ = std::fs::remove_dir_all(base);
}

/// Only a `File` the `File` class made names a file. An object made from `File.prototype` and a
/// plain object throw a `TypeError`, and a `File` whose hidden path property a script set keeps its
/// own path, so nothing is written or opened at the path the script put there.
#[test]
fn a_forged_file_is_refused() {
    let base = folder("forged");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    std::fs::write(dir.join("real.svg"), "<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
    std::fs::write(base.join("outside/secret.svg"), "<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let (x, real) = (quoted(&dir.join("x.svg")), quoted(&dir.join("real.svg")));
    let (out, secret) = (quoted(&base.join("outside/x.svg")), quoted(&base.join("outside/secret.svg")));
    let calls = |f: &str, read: &str| {
        [format!("app.activeDocument.saveAs({f});"), format!("app.activeDocument.exportFile({f}, ExportType.SVG);"), format!("app.open({read});")]
    };
    for made in ["Object.create(File.prototype)", "{}"] {
        let make = |p: &str| format!("(function () {{ var f = {made}; f.__vcPath = {p}; return f; }})()");
        for case in calls(&make(&x), &make(&real)) {
            let text = format!("Folder.userData; try {{ {case} vc.log('ran'); }} catch (e) {{ vc.log([e.name, e.message]); }}");
            let log = logged(&mut s, &base, &text);
            assert_eq!(log[0][0], json!("TypeError"), "{case}: {log}");
            assert!(log[0][1].as_str().unwrap().contains("needs a File"), "{case}: {log}");
        }
    }
    let moved = |from: &str, to: &str| format!("(function () {{ var f = new File({from}); f.__vcPath = {to}; return f; }})()");
    for case in calls(&moved(&out, &x), &moved(&secret, &real)) {
        let e = failure(&mut s, &base, &format!("Folder.userData; {case}"));
        assert!(e.contains(DENIED), "{case}: {e}");
    }
    assert!(!dir.join("x.svg").exists() && !dir.join("x.svg.svg").exists(), "nothing is written at the forged path");
    assert!(std::fs::read_dir(base.join("outside")).unwrap().count() == 1);
    assert_eq!(s.documents().len(), 1, "nothing is opened");
    assert_eq!(s.active().unwrap().path, None);
    let _ = std::fs::remove_dir_all(base);
}

/// A document from an earlier run is stale, and saving it throws.
#[test]
fn a_stale_document_is_not_saved() {
    let base = folder("stale");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    run(&mut s, &base, "#targetengine keep\nvar held = app.activeDocument;").unwrap();
    let e = failure(&mut s, &base, &format!("#targetengine keep\nFolder.userData; held.saveAs(new File({}));", quoted(&dir.join("x.svg"))));
    assert!(e.contains("Stale document"), "{e}");
    assert!(!dir.join("x.svg").exists());
    let _ = std::fs::remove_dir_all(base);
}

/// `open` applies the page and crop box of its options to a PDF.
#[test]
fn open_takes_the_page_and_crop_box_of_its_options() {
    let base = folder("pdf");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({"width": 100, "height": 50, "artboards": 2})).unwrap();
    let pdf = dir.join("two.pdf");
    s.execute("file.saveAs", &json!({"path": pdf.to_string_lossy(), "format": "pdf"})).unwrap();
    let out = logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var g = app.open(new File({}), DocumentColorSpace.CMYK, {{pageToOpen: 2, pDFCropToBox: PDFBoxType.PDFMEDIABOX}});\n\
             vc.log(g.documentColorSpace);",
            quoted(&pdf)
        ),
    );
    assert_eq!(out, json!(["DocumentColorSpace.CMYK"]));
    let e = failure(&mut s, &base, &format!("Folder.userData; app.open(new File({}), undefined, {{pageToOpen: 3}});", quoted(&pdf)));
    assert!(!e.is_empty(), "a page the file does not have");
    assert_eq!(s.documents().len(), 2);
    assert_eq!(s.active().unwrap().doc.artboards.len(), 1, "one page");
    let _ = std::fs::remove_dir_all(base);
}
