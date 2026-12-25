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
}

#[test]
fn file_wrappers_report_encoder_warnings_without_changing_their_return_values() {
    for method in ["exportFile", "saveAs", "exportForScreens"] {
        let base = folder(&format!("encoder-warnings-{method}"));
        let mut s = session(&base);
        s.execute("file.new", &json!({"width": 80, "height": 40})).unwrap();
        crate::tests_menucmds::place_undecodable_png(&mut s);
        let format = if method == "saveAs" { "pdf" } else { "png" };
        let expected = s.execute("document.export", &json!({"format": format})).unwrap()["warnings"].clone();
        let warnings = expected.as_array().unwrap();
        assert!(!warnings.is_empty(), "the fixture must produce an encoder warning");
        let dir = data_folder(&mut s, &base);
        let path = quoted(&dir.join("output.png"));
        let call = match method {
            "exportFile" => format!("d.exportFile(new File({path}), ExportType.PNG24)"),
            "saveAs" => format!("d.saveAs(new File({}))", quoted(&dir.join("output.pdf"))),
            _ => format!("d.exportForScreens(new Folder({}), ExportForScreensType.SE_PNG24)", quoted(&dir.join("screens"))),
        };
        let report =
            run(&mut s, &base, &format!("Folder.userData; var d = app.activeDocument; var answer = {call}; vc.log(answer === undefined);")).unwrap();
        assert_eq!(report["log"], json!([true]), "{method}: {report}");
        let lines = report["console"]["lines"].as_array().unwrap();
        for warning in warnings.iter().filter_map(Value::as_str) {
            assert!(lines.iter().filter_map(Value::as_str).any(|line| line.contains(warning)), "{method}: {warning}: {lines:?}");
        }
    }
}

#[cfg(unix)]
#[test]
fn save_as_uses_the_scripts_extension_before_following_a_link() {
    let base = folder("save-link-format");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let target = dir.join("target.vectorcraft");
    let alias = dir.join("alias.svg");
    std::fs::write(&target, b"keep").unwrap();
    std::os::unix::fs::symlink(&target, &alias).unwrap();
    logged(&mut s, &base, &format!("Folder.userData; app.activeDocument.saveAs(new File({}));", quoted(&alias)));
    assert!(std::fs::read_to_string(&target).unwrap().contains("<svg"));
    assert_eq!(s.active().unwrap().format, "svg");
    let extensionless = dir.join("no-extension");
    std::os::unix::fs::symlink(&target, &extensionless).unwrap();
    logged(&mut s, &base, &format!("Folder.userData; app.activeDocument.saveAs(new File({}));", quoted(&extensionless)));
    assert!(std::fs::read_to_string(&target).unwrap().contains("<svg"));
    assert_eq!(s.active().unwrap().format, "svg");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_save_rejects_directory_sidecars_before_replacing_the_main_file() {
    for (format, options) in [("vectorcraft", json!({"separateArtboards": true})), ("eps", json!({"useArtboards": true}))] {
        let base = folder(&format!("save-directory-{format}"));
        let mut s = session(&base);
        let dir = data_folder(&mut s, &base);
        s.execute("file.new", &json!({"width": 100, "height": 100, "artboards": 2})).unwrap();
        let path = dir.join(format!("art.{format}"));
        let mut params = options;
        params["path"] = json!(path.to_string_lossy());
        params["format"] = json!(format);
        let saved = s.execute("file.saveAs", &params).unwrap();
        let sidecar = PathBuf::from(saved["files"].as_array().unwrap().last().unwrap().as_str().unwrap());
        std::fs::remove_file(&sidecar).unwrap();
        std::fs::create_dir(&sidecar).unwrap();
        let marker = sidecar.join("keep");
        std::fs::write(&marker, b"sidecar").unwrap();
        std::fs::write(&path, b"main").unwrap();
        let e = s.execute("file.saveAs", &params).unwrap_err().to_string();
        assert!(e.contains("not a file"), "{e}");
        assert_eq!(std::fs::read(&path).unwrap(), b"main");
        assert_eq!(std::fs::read(&marker).unwrap(), b"sidecar");
        let _ = std::fs::remove_dir_all(base);
    }
}

/// A test's folder, removed when the test ends, a failed assertion included. A read-only file in
/// it, which Windows does not delete, is made writable first when the first removal fails.
struct Workspace(PathBuf);

impl std::ops::Deref for Workspace {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Workspace {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        if std::fs::remove_dir_all(&self.0).is_err() {
            make_writable(&self.0);
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

/// Clears the read-only flag of every file and folder in `path`, `path` included. Links are not
/// followed.
fn make_writable(path: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return };
    if meta.file_type().is_symlink() {
        return;
    }
    let mut perms = meta.permissions();
    if perms.readonly() {
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        let _ = std::fs::set_permissions(path, perms);
    }
    if meta.is_dir() {
        for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
            make_writable(&entry.path());
        }
    }
}

/// A fresh folder for test `name`, by its real path, with `main` for the script.
fn folder(name: &str) -> Workspace {
    let base = std::env::temp_dir().join(format!("vc-script-save-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("main")).unwrap();
    std::fs::create_dir_all(base.join("outside")).unwrap();
    Workspace(crate::cmd::findfiles::plain(std::fs::canonicalize(&base).unwrap()))
}

/// A test that fails leaves no folder behind, also when it made a file in it read-only.
#[test]
fn a_failed_test_leaves_no_folder() {
    let base = folder("failed");
    let path = base.to_path_buf();
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let locked = base.join("main/locked.txt");
        std::fs::write(&locked, b"x").unwrap();
        let mut perms = std::fs::metadata(&locked).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&locked, perms).unwrap();
        panic!("a failed assertion");
    }));
    assert!(failed.is_err());
    assert!(!path.exists(), "{} is left", path.display());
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

#[cfg(unix)]
#[test]
fn save_as_uses_the_supplied_alias_extension() {
    let base = folder("save-alias-format");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let target = dir.join("output.vectorcraft");
    let alias = dir.join("output.svg");
    std::fs::write(&target, "before").unwrap();
    std::os::unix::fs::symlink(&target, &alias).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    logged(&mut s, &base, &format!("Folder.userData; app.activeDocument.saveAs(new File({}));", quoted(&alias)));
    let svg = std::fs::read_to_string(&target).unwrap();
    assert!(svg.contains("<svg"), "{svg}");
    assert!(std::fs::symlink_metadata(&alias).unwrap().file_type().is_symlink());
    let _ = std::fs::remove_dir_all(base);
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
    for call in [export.clone(), format!("app.activeDocument.saveAs(new File({}));", quoted(&svg))] {
        std::fs::write(&svg, "original").unwrap();
        let error = failure(&mut s, &base, &format!("Folder.userData; {call}"));
        assert!(error.contains("resolve to the same file"), "{error}");
        assert_eq!(std::fs::read(&svg).unwrap(), b"original");
        assert!(std::fs::symlink_metadata(&images[0]).unwrap().file_type().is_symlink());
    }
    // With no primary file yet, the image's link leads nowhere but still names the primary.
    std::fs::remove_file(&svg).unwrap();
    let error = s.execute("file.saveAs", &json!({"path": svg.to_string_lossy(), "format": "svg", "images": "link"})).unwrap_err().to_string();
    assert!(error.contains("resolve to the same file"), "{error}");
    assert!(!svg.exists());
    // A script may not write through a link that leads nowhere at all.
    let error = failure(&mut s, &base, &format!("Folder.userData; {export}"));
    assert!(error.contains("resolve to the same file") || error.contains("access denied"), "{error}");
    assert!(!svg.exists());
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
             o.compatibility = PDFCompatibility.ACROBAT7; o.viewAfterSaving = false; o.pDFXStandardDescription = undefined;\n\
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
}

#[cfg(unix)]
#[test]
fn save_as_selects_the_format_before_resolving_a_link() {
    let base = folder("save-link-format-select");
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
fn scripted_file_writes_log_command_warnings() {
    for (method, extension, call) in [("saveAs", "pdf", "d.saveAs(file)"), ("exportFile", "png", "d.exportFile(file, ExportType.PNG24)")] {
        let base = folder(&format!("warning-{method}"));
        let mut s = session(&base);
        let dir = data_folder(&mut s, &base);
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        super::menucmds::place_undecodable_png(&mut s);
        let path = dir.join(format!("output.{extension}"));
        let out = run(&mut s, &base, &format!("Folder.userData; var d = app.activeDocument, file = new File({}); {call};", quoted(&path))).unwrap();
        assert!(path.is_file(), "{method}");
        let prefix = format!("Document.{method}: ");
        let lines = out["console"]["lines"].as_array().unwrap();
        assert!(lines.iter().filter_map(Value::as_str).any(|s| s.starts_with(&prefix) && s.contains("couldn't be decoded")), "{method}: {out}");
        let _ = std::fs::remove_dir_all(base);
    }
}

#[test]
fn open_does_not_inherit_an_existing_documents_link_permission() {
    let base = folder("inherited-link");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let linked = base.join("outside/linked.png");
    std::fs::write(&linked, super::links::png(2, 2, [255, 0, 0])).unwrap();
    s.execute("file.new", &json!({"width": 20, "height": 20})).unwrap();
    s.execute("file.place", &json!({"path": linked.to_string_lossy(), "link": true})).unwrap();
    let href = linked.to_string_lossy().replace('\\', "/").replace('&', "&amp;").replace('<', "&lt;").replace('\'', "&apos;");
    let page = dir.join("page.svg");
    std::fs::write(
        &page,
        format!("<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink' width='20' height='20'><image width='10' height='10' xlink:href='{href}'/></svg>"),
    )
    .unwrap();
    let capture = dir.join("existing.png");
    logged(
        &mut s,
        &base,
        &format!("Folder.userData; app.activeDocument.imageCapture(new File({})); app.open(new File({}));", quoted(&capture), quoted(&page)),
    );
    // The capture has the bounds of the art, which is the placed image alone.
    let pixels = image::open(&capture).unwrap().to_rgb8();
    let center = pixels.get_pixel(pixels.width() / 2, pixels.height() / 2);
    assert_eq!(center.0, [255, 0, 0], "existing art can still read its linked image");
    let mut images = vec![];
    s.active().unwrap().doc.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            images.push((im.width, im.height, im.link.as_ref().is_some_and(|l| l.hash.is_some())));
        }
    });
    assert_eq!(images, [(64, 64, false)], "the new document cannot read the inherited link");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn export_file_logs_encoder_warnings() {
    let base = folder("export-warnings");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let text = format!(
        "Folder.userData; var d = app.documents.add(DocumentColorSpace.RGB, 200, 100);\
         vc.run('shape.rectangle', {{x: 10, y: 10, width: 50, height: 20}});\
         d.pathItems[0].name = 'invalid\\u0001name';\
         vc.log(String(d.exportFile(new File({}), ExportType.SVG)));",
        quoted(&dir.join("warnings.svg"))
    );
    let r = run(&mut s, &base, &text).unwrap();
    assert_eq!(r["log"], json!(["undefined"]));
    assert!(dir.join("warnings.svg").is_file());
    let lines = r["console"]["lines"].as_array().unwrap();
    let warning = "Document.exportFile: Object names containing invalid XML characters were left out of SVG name attributes";
    assert!(lines.iter().any(|line| line.as_str() == Some(warning)), "{lines:?}");
    let _ = std::fs::remove_dir_all(base);
}

/// The warnings of the save go to the console, and `saveAs` still returns nothing.
#[test]
fn save_as_logs_the_saves_warnings() {
    let base = folder("warnings");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let d = quoted(&dir);
    let text = format!(
        "Folder.userData; var d = app.documents.add(DocumentColorSpace.RGB, 200, 100);\n\
         vc.log(String(d.saveAs(new File({d} + '/a.svg'))));"
    );
    let r = run(&mut s, &base, &text).unwrap_or_else(|e| panic!("{text}: {e}"));
    assert_eq!(r["log"], json!(["undefined"]));
    let lines = r["console"]["lines"].as_array().cloned().unwrap_or_default();
    let warned = lines.iter().filter_map(Value::as_str).any(|l| l.starts_with("Document.saveAs: ") && l.contains("keeps the artwork"));
    assert!(warned, "{lines:?}");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn open_logs_warnings_for_an_unreadable_linked_image() {
    let base = folder("open-warnings");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let svg = dir.join("missing-image.svg");
    std::fs::write(
        &svg,
        "<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink' width='50' height='50'>\
         <image width='10' height='10' xlink:href='missing.png'/></svg>",
    )
    .unwrap();
    let text = format!("Folder.userData; var d = app.open(new File({})); vc.log(d.typename);", quoted(&svg));
    let r = run(&mut s, &base, &text).unwrap();
    assert_eq!(r["log"], json!(["Document"]));
    let lines = r["console"]["lines"].as_array().unwrap();
    assert!(lines.iter().filter_map(Value::as_str).any(|l| l.starts_with("app.open: ") && l.contains("missing.png")), "{lines:?}");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn relative_saved_paths_use_the_process_working_directory() {
    let cwd = crate::cmd::findfiles::plain(std::fs::canonicalize(std::env::current_dir().unwrap()).unwrap());
    let relative_base = PathBuf::from(format!("vc-script-relative-save-{}", std::process::id()));
    let base = cwd.join(&relative_base);
    std::fs::create_dir_all(base.join("main")).unwrap();
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let file = dir.join("relative.svg");
    let relative = file.strip_prefix(&cwd).unwrap();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("file.saveAs", &json!({"path": relative.to_string_lossy()})).unwrap();
    let before = std::fs::read(&file).unwrap();
    let out = logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; Folder.current = new Folder({main}); var d = app.activeDocument;\n\
             vc.log([d.fullName.fsName === new File({file}).fsName, d.path.fsName === new Folder({dir}).fsName]);\n\
             vc.run('shape.rectangle', {{x: 10, y: 10, width: 50, height: 20}});\n\
             d.close(SaveOptions.SAVECHANGES); vc.log(app.documents.length);",
            main = quoted(&base.join("main")),
            file = quoted(&file),
            dir = quoted(&dir),
        ),
    );
    assert_eq!(out, json!([[true, true], 0]));
    assert_ne!(std::fs::read(&file).unwrap(), before);
    let _ = std::fs::remove_dir_all(base);
}

#[cfg(unix)]
#[test]
fn save_as_uses_the_link_name_extension_for_the_encoder() {
    let base = folder("linkformat");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let target = dir.join("drawing.vectorcraft");
    std::fs::write(&target, b"").unwrap();
    std::os::unix::fs::symlink(&target, dir.join("drawing.svg")).unwrap();
    s.execute("file.new", &json!({})).unwrap();
    logged(&mut s, &base, &format!("Folder.userData; app.activeDocument.saveAs(new File({}));", quoted(&dir.join("drawing.svg"))));
    assert!(std::fs::read_to_string(&target).unwrap().contains("<svg"));
    assert_eq!(s.active().unwrap().format, "svg");
    drop(base);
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

#[test]
fn save_as_template_preserves_the_document_file_and_saved_state() {
    let base = folder("templatecopy");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let out = logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var d = app.documents.add(); d.saveAs(new File({dir} + '/drawing.svg'));\n\
             var original = d.fullName.fsName;\n\
             d.saveAs(new File({dir} + '/clean.vctemplate')); vc.log([d.fullName.fsName === original, d.saved]);\n\
             vc.run('shape.rectangle', {{x: 10, y: 10, width: 50, height: 20}});\n\
             d.saveAs(new File({dir} + '/dirty.vctemplate')); vc.log([d.fullName.fsName === original, d.saved]);",
            dir = quoted(&dir),
        ),
    );
    assert_eq!(out, json!([[true, true], [true, false]]));
    assert!(dir.join("clean.vctemplate").is_file());
    assert!(dir.join("dirty.vctemplate").is_file());
    drop(base);
}

#[cfg(unix)]
#[test]
fn open_uses_the_requested_symlink_filename() {
    let base = folder("openlinkname");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let target = dir.join("drawing.vectorcraft");
    let link = dir.join("drawing.svg");
    std::fs::write(&target, b"<svg xmlns='http://www.w3.org/2000/svg' width='100' height='50'/>").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let out = logged(&mut s, &base, &format!("Folder.userData; var d = app.open(new File({})); vc.log([d.name, d.fullName.name]);", quoted(&link)));
    assert_eq!(out, json!([["drawing.svg", "drawing.svg"]]));
    assert_eq!(s.active().unwrap().format, "svg");
    drop(base);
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
             var j3 = new ExportOptionsJPEG(); j3.matteColor = {{red: 255, green: 255, blue: 255}};\n\
             d.exportFile(new File(dir + '/j3'), ExportType.JPEG, j3);\n\
             var p3 = new ExportOptionsPNG24(); p3.matteColor = {{typename: 'RGBColor', red: 255, green: 255, blue: 255}};\n\
             d.exportFile(new File(dir + '/p3'), ExportType.PNG24, p3);\n\
             d.exportFile(new File(dir + '/s1'), ExportType.SVG);\n\
             d.exportFile(new File(dir + '/s2'), ExportType.SVG, new ExportOptionsSVG());\n\
             d.saveAs(new File(dir + '/a1.pdf'));\n\
             d.saveAs(new File(dir + '/a2.pdf'), new PDFSaveOptions());"
        ),
    );
    for (one, two) in [("j1.jpg", "j2.jpg"), ("j1.jpg", "j3.jpg"), ("p1.png", "p2.png"), ("p1.png", "p3.png"), ("s1.svg", "s2.svg")] {
        assert!(std::fs::read(dir.join(one)).unwrap() == std::fs::read(dir.join(two)).unwrap(), "{one} and {two} differ");
    }
    for name in ["a1.pdf", "a2.pdf"] {
        let pdf = std::fs::read(dir.join(name)).unwrap();
        assert!(pdf.starts_with(b"%PDF-1.4"), "{name}: PDFCompatibility.ACROBAT5 is PDF 1.4, {:?}", String::from_utf8_lossy(&pdf[..8]));
    }
}

/// White, the default `matteColor` of `ExportOptionsPNG24` and `ExportOptionsJPEG`, is accepted, and
/// another color is refused.
#[test]
fn a_white_matte_color_is_the_default() {
    let base = folder("matte");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let d = quoted(&dir);
    logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var dir = {d}, d = app.documents.add(DocumentColorSpace.RGB, 200, 100), c = new RGBColor();\n\
             vc.run('shape.rectangle', {{x: 10, y: 10, width: 50, height: 20}}); c.red = 255; c.green = 255; c.blue = 255;\n\
             var p = new ExportOptionsPNG24(); p.matteColor = c; d.exportFile(new File(dir + '/p'), ExportType.PNG24, p);\n\
             var j = new ExportOptionsJPEG(); j.matteColor = c; d.exportFile(new File(dir + '/j'), ExportType.JPEG, j);"
        ),
    );
    assert!(dir.join("p.png").exists() && dir.join("j.jpg").exists());
    for (class, kind) in [("ExportOptionsPNG24", "PNG24"), ("ExportOptionsJPEG", "JPEG")] {
        let e = failure(
            &mut s,
            &base,
            &format!(
                "Folder.userData; var c = new RGBColor(); c.red = 255; c.green = 0; c.blue = 255; var o = new {class}(); o.matteColor = c;\
                 app.activeDocument.exportFile(new File({d} + '/x'), ExportType.{kind}, o);"
            ),
        );
        assert!(e.contains("matteColor"), "{class}: {e}");
    }
    let _ = std::fs::remove_dir_all(base);
}

/// A new `IllustratorSaveOptions` reads `compatibility` as its default, ILLUSTRATOR19, and saves
/// with it untouched.
#[test]
fn illustrator_save_options_start_at_illustrator19_compatibility() {
    let base = folder("aicompat");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let out = logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var o = new IllustratorSaveOptions(); vc.log(o.compatibility);\
             app.activeDocument.saveAs(new File({}), o);",
            quoted(&dir.join("a.ai"))
        ),
    );
    assert_eq!(out[0], json!("Compatibility.ILLUSTRATOR19"));
    assert!(dir.join("a.ai").is_file());
    let _ = std::fs::remove_dir_all(base);
}

/// `ILLUSTRATOR14`, `ILLUSTRATOR15` and `ILLUSTRATOR16` save the form of that version of a `.ai`
/// file, and the default the newest one after them; an EPS has no such version.
#[test]
fn older_compatibility_saves_that_version() {
    let base = folder("aicompat14");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let path = dir.join("a.ai");
    let mut save = |set: &str| {
        let script =
            format!("Folder.userData; var o = new IllustratorSaveOptions(); {set}app.activeDocument.saveAs(new File({}), o);", quoted(&path));
        logged(&mut s, &base, &script);
        let data = vectorcraft_pdf::illustrator_data(&std::fs::read(&path).unwrap(), None).unwrap();
        let program = vectorcraft_eps::decode_ai_private(data.as_slice()).unwrap();
        let program = String::from_utf8_lossy(&program).into_owned();
        program.lines().find_map(|l| l.strip_prefix("%%AI8_CreatorVersion: ")).unwrap().to_string()
    };
    assert_eq!(save("o.compatibility = Compatibility.ILLUSTRATOR14;"), "14.0.0");
    assert_eq!(save("o.compatibility = Compatibility.ILLUSTRATOR15;"), "15.0.0");
    assert_eq!(save("o.compatibility = Compatibility.ILLUSTRATOR16;"), "16.0.0");
    assert_eq!(save(""), vectorcraft_eps::CREATOR_VERSION);
    let eps = format!(
        "Folder.userData; var o = new EPSSaveOptions(); o.compatibility = Compatibility.ILLUSTRATOR16; app.activeDocument.saveAs(new File({}), o);",
        quoted(&dir.join("a.eps"))
    );
    let e = failure(&mut s, &base, &eps);
    assert!(e.contains("is not available yet"), "{e}");
    let _ = std::fs::remove_dir_all(base);
}

/// A path that resolves to a name that is not valid UTF-8 is refused before anything is written or
/// opened, so no file with a lossy copy of the name is touched.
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
    // A file system that refuses such a name has nothing to refuse.
    if std::fs::write(&target, &bytes).is_err() {
        drop(base);
        return;
    }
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
    drop(base);
}

/// Every enumeration an option keeps its default in is defined: the default member is accepted, and
/// another member of the same enumeration is refused as not available yet.
#[test]
fn kept_enum_options_accept_their_default_member() {
    let base = folder("keptenums");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let file = |n: &str| format!("new File({})", quoted(&dir.join(n)));
    let cases: &[(&str, &str, &str, &str)] = &[
        ("IllustratorSaveOptions", "flattenOutput", "OutputFlattening.PRESERVEAPPEARANCE", "OutputFlattening.PRESERVEPATHS"),
        ("PDFSaveOptions", "colorCompression", "CompressionQuality.None", "CompressionQuality.ZIP8BIT"),
        ("PDFSaveOptions", "colorConversionID", "ColorConversion.None", "ColorConversion.COLORCONVERSIONTODEST"),
        ("PDFSaveOptions", "colorDestinationID", "ColorDestination.None", "ColorDestination.COLORDESTINATIONPROFILE"),
        ("PDFSaveOptions", "colorDownsamplingMethod", "DownsampleMethod.NODOWNSAMPLE", "DownsampleMethod.SUBSAMPLE"),
        ("PDFSaveOptions", "colorProfileID", "ColorProfile.None", "ColorProfile.INCLUDEALLPROFILE"),
        ("PDFSaveOptions", "monochromeCompression", "MonochromeCompression.None", "MonochromeCompression.CCIT4"),
        ("PDFSaveOptions", "pageMarksType", "PageMarksTypes.Roman", "PageMarksTypes.Japanese"),
        ("PDFSaveOptions", "pDFAllowPrinting", "PDFPrintAllowedEnum.PRINT128HIGHRESOLUTION", "PDFPrintAllowedEnum.PRINT40NONE"),
        ("PDFSaveOptions", "pDFChangesAllowed", "PDFChangesAllowedEnum.CHANGE128ANYCHANGES", "PDFChangesAllowedEnum.CHANGE40NONE"),
        ("PDFSaveOptions", "pDFXStandard", "PDFXStandard.PDFXNONE", "PDFXStandard.PDFX42007"),
        ("PDFSaveOptions", "trimMarkWeight", "PDFTrimMarkWeight.TRIMMARKWEIGHT0125", "PDFTrimMarkWeight.TRIMMARKWEIGHT05"),
        ("ExportOptionsSVG", "documentEncoding", "SVGDocumentEncoding.ASCII", "SVGDocumentEncoding.UTF8"),
        ("ExportOptionsSVG", "DTD", "SVGDTDVersion.SVG1_1", "SVGDTDVersion.SVGTINY1_2"),
        ("ExportOptionsSVG", "fontSubsetting", "SVGFontSubsetting.ALLGLYPHS", "SVGFontSubsetting.GLYPHSUSED"),
        ("ExportOptionsSVG", "fontType", "SVGFontType.CEFFONT", "SVGFontType.OUTLINEFONT"),
    ];
    for (i, (class, key, default, other)) in cases.iter().enumerate() {
        let call = |value: &str, n: String| {
            let set = format!("var o = new {class}(); o.{key} = {value};");
            match *class {
                "ExportOptionsSVG" => format!("{set} app.activeDocument.exportFile({}, ExportType.SVG, o);", file(&format!("{n}.svg"))),
                "PDFSaveOptions" => format!("{set} app.activeDocument.saveAs({}, o);", file(&format!("{n}.pdf"))),
                _ => format!("{set} app.activeDocument.saveAs({}, o);", file(&format!("{n}.ai"))),
            }
        };
        logged(&mut s, &base, &format!("Folder.userData; {}", call(default, format!("ok{i}"))));
        let e = failure(&mut s, &base, &format!("Folder.userData; {}", call(other, format!("no{i}"))));
        assert!(e.contains("is not available yet"), "{class}.{key} = {other}: {e}");
    }
    drop(base);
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
}

/// The value of the DXF header variable `name` (the group after its name).
fn dxf_header(dxf: &str, name: &str) -> Option<String> {
    let lines: Vec<&str> = dxf.lines().map(str::trim).collect();
    lines.iter().position(|l| *l == name).and_then(|i| lines.get(i + 2)).map(|v| v.to_string())
}

/// The largest x coordinate (group code 10) in the entities of a DXF.
fn dxf_widest(dxf: &str) -> f64 {
    dxf_xs(dxf).into_iter().reduce(f64::max).expect("DXF contains polyline vertices")
}

/// The smallest x coordinate (group code 10) in the entities of a DXF.
fn dxf_leftmost(dxf: &str) -> f64 {
    dxf_xs(dxf).into_iter().reduce(f64::min).expect("DXF contains polyline vertices")
}

/// The x coordinates (group code 10) of the polyline vertices in a DXF. A hatch's code 10 is its
/// elevation point, so hatches are left out.
fn dxf_xs(dxf: &str) -> Vec<f64> {
    let lines: Vec<&str> = dxf.lines().map(str::trim).collect();
    // The section's name is a value; the group codes start on the line after it.
    let start = lines.iter().position(|l| *l == "ENTITIES").map_or(0, |i| i + 1);
    let mut entity = "";
    let mut xs = Vec::new();
    for p in lines[start..].chunks(2).filter(|p| p.len() == 2) {
        match p[0] {
            "0" => entity = p[1],
            "10" if entity == "LWPOLYLINE" => xs.extend(p[1].parse::<f64>().ok()),
            _ => {}
        }
    }
    xs
}

/// `exportFile` with `ExportType.AutoCAD` writes a DWG, the help page's default format, or a DXF
/// with the `ExportOptionsAutoCAD` options; a DWG of a release before 2000 throws without writing a
/// file. craft-dwg writes DWG everywhere but wasm32 and FreeBSD on aarch64.
#[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
#[test]
fn an_autocad_export_writes_a_dwg_or_a_dxf_with_its_options() {
    vectorcraft_cad::dwg::allow_in_process();
    let base = folder("autocad");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let d = quoted(&dir);
    let out = logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var dir = {d}, d = app.documents.add(DocumentColorSpace.RGB, 200, 100);\n\
             vc.run('shape.rectangle', {{x: 10, y: 10, width: 50, height: 20}});\n\
             var o = new ExportOptionsAutoCAD(); vc.log([o.typename, o.exportFileFormat, o.version, ExportType.AUTOCAD === ExportType.AutoCAD]);\n\
             d.exportFile(new File(dir + '/w'), ExportType.AutoCAD, o);\n\
             o.version = AutoCADCompatibility.AutoCADRelease14;\n\
             try {{ d.exportFile(new File(dir + '/old'), ExportType.AutoCAD, o); }} catch (e) {{ vc.log(String(e)); }}\n\
             o.exportFileFormat = AutoCADExportFileFormat.DXF; o.version = AutoCADCompatibility.AutoCADRelease15;\n\
             o.unit = AutoCADUnit.Inches; o.unitScaleRatio = 1000; o.colors = AutoCADColors.Max256Colors; o.rasterFormat = AutoCADRasterFormat.JPEG;\n\
             d.exportFile(new File(dir + '/a'), ExportType.AutoCAD, o);\n\
             o.unitScaleRatio = 100; d.exportFile(new File(dir + '/b.DXF'), ExportType.AUTOCAD, o);\n\
             o.unit = AutoCADUnit.Picas; d.exportFile(new File(dir + '/p'), ExportType.AutoCAD, o);\n\
             var u = new ExportOptionsAutoCAD(); u.exportFileFormat = AutoCADExportFileFormat.DXF; u.version = undefined; d.exportFile(new File(dir + '/u'), ExportType.AutoCAD, u);\n\
             d.exportFile(new File(dir + '/c'), ExportType.AutoCAD, {{typename: 'ExportOptionsAutoCAD', exportFileFormat: AutoCADExportFileFormat.DXF, version: undefined}});"
        ),
    );
    assert_eq!(out[0], json!(["ExportOptionsAutoCAD", "AutoCADExportFileFormat.DWG", "AutoCADCompatibility.AutoCADRelease24", true]));
    let w = std::fs::read(dir.join("w.dwg")).unwrap();
    assert_eq!(&w[..6], b"AC1024", "the default AutoCADRelease24 is the 2010 format");
    assert!(!dir.join("w.dxf").exists());
    assert!(out[1].as_str().is_some_and(|e| e.contains("DWG needs AutoCADRelease15")), "{}", out[1]);
    assert!(!dir.join("old.dwg").exists() && !dir.join("old").exists(), "a refused DWG writes nothing");
    let a = std::fs::read_to_string(dir.join("a.dxf")).unwrap();
    let b = std::fs::read_to_string(dir.join("b.DXF")).unwrap();
    assert!(!dir.join("b.DXF.dxf").exists(), "a name that ends with the extension keeps it");
    assert_eq!(dxf_header(&a, "$ACADVER").as_deref(), Some("AC1015"), "AutoCADRelease15 is the 2000 format");
    assert_eq!(dxf_header(&b, "$INSUNITS").as_deref(), Some("1"), "inches, one drawing unit each");
    // The DXF writes six decimals.
    assert!((dxf_widest(&a) - dxf_widest(&b) * 10.0).abs() < 1e-4, "unitScaleRatio scales the drawing: {} and {}", dxf_widest(&a), dxf_widest(&b));
    for name in ["c.dxf", "u.dxf"] {
        let dxf = std::fs::read_to_string(dir.join(name)).unwrap();
        assert_eq!(dxf_header(&dxf, "$ACADVER").as_deref(), Some("AC1024"), "{name}: an option left out or undefined is AutoCADRelease24");
        // The rectangle is 10 pt (3.5 mm) from the artboard's left edge.
        assert!(dxf_leftmost(&dxf).abs() < 1.0, "{name}: the origin is at the visible art's bounds: {}", dxf_leftmost(&dxf));
    }
    let p = std::fs::read_to_string(dir.join("p.dxf")).unwrap();
    assert!(dxf_widest(&p) > dxf_widest(&b) * 5.0, "a pica is a sixth of an inch: {} and {}", dxf_widest(&p), dxf_widest(&b));
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn autocad_open_applies_the_scale_mode_and_unit_mapping() {
    let base = folder("autocad-open");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let input = dir.join("plan.dxf");
    std::fs::write(
        &input,
        b"0\nSECTION\n2\nENTITIES\n0\nLINE\n8\nWalls\n10\n0\n20\n0\n11\n200\n21\n100\n0\nLINE\n8\nNotes\n10\n0\n20\n0\n11\n50\n21\n25\n0\nENDSEC\n0\nEOF\n",
    )
    .unwrap();
    let f = format!("new File({})", quoted(&input));
    let defaults = logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var o = new OpenOptionsAutoCAD(); vc.log([o.typename, o.globalScaleOption, o.unitScaleRatio]); app.open({f}, undefined, o);"
        ),
    );
    assert_eq!(defaults, json!([["OpenOptionsAutoCAD", "AutoCADGlobalScaleOption.FitArtboard", 1]]));
    let board = s.doc().unwrap().doc.artboards[0].rect;
    assert_eq!((board.width(), board.height()), (792.0, 612.0), "the default fits a landscape page");

    let width = |s: &mut Session, mode: &str| {
        logged(
            s,
            &base,
            &format!(
                "Folder.userData; var o = new OpenOptionsAutoCAD(); o.globalScaleOption = AutoCADGlobalScaleOption.{mode};\n\
                 o.unit = AutoCADUnit.Points; o.unitScaleRatio = 2; o.globalScalePercent = 25; o.mergeLayers = true; app.open({f}, undefined, o);"
            ),
        );
        let doc = &s.doc().unwrap().doc;
        assert_eq!(doc.layers.len(), 1, "the drawing's two layers are merged");
        doc.artboards[0].rect.width()
    };
    assert!((width(&mut s, "OriginalSize") - 100.0).abs() < 1e-6);
    assert!((width(&mut s, "ScaleByValue") - 25.0).abs() < 1e-6);

    // Fit ignores the ratio. Scale by Value checks the combined scale, so a raw
    // ratio below the lower bound can still produce a supported drawing scale.
    for options in [
        "o.unitScaleRatio = 0;",
        "o.globalScaleOption = AutoCADGlobalScaleOption.ScaleByValue; o.unitScaleRatio = 1e-7; o.globalScalePercent = 0.01;",
    ] {
        assert_eq!(
            logged(&mut s, &base, &format!("Folder.userData; var o = new OpenOptionsAutoCAD(); {options} app.open({f}, undefined, o); vc.log(1);"),),
            json!([1]),
        );
    }
}

#[test]
fn autocad_open_rejects_wrong_input_and_unusable_scale() {
    let base = folder("autocad-open-invalid");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let input = dir.join("drawing.svg");
    std::fs::write(&input, b"<svg xmlns='http://www.w3.org/2000/svg' width='12' height='12'/>").unwrap();
    assert!(s.documents().is_empty());
    let f = format!("new File({})", quoted(&input));
    let script = |options: &str| format!("Folder.userData; var o = new OpenOptionsAutoCAD(); {options} app.open({f}, undefined, o);");
    let error = failure(&mut s, &base, &script(""));
    assert!(error.contains("AutoCAD open options require a DXF or DWG file"), "{error}");
    let error = failure(&mut s, &base, &script("o.globalScaleOption = AutoCADGlobalScaleOption.ScaleByValue; o.globalScalePercent = 0;"));
    assert!(error.contains("positive range"), "{error}");
    assert!(s.documents().is_empty(), "a rejected AutoCAD open adds no document");
}

/// `unitScaleRatio` is a percentage: 100 writes the drawing at the size an option left out gives,
/// and 200 writes it twice as wide.
#[test]
fn an_autocad_unit_scale_ratio_is_a_percentage() {
    let base = folder("autocad-ratio");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let d = quoted(&dir);
    logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var dir = {d}, d = app.documents.add(DocumentColorSpace.RGB, 200, 100);\n\
             vc.run('shape.rectangle', {{x: 10, y: 10, width: 50, height: 20}});\n\
             var o = new ExportOptionsAutoCAD(); o.exportFileFormat = AutoCADExportFileFormat.DXF;\n\
             d.exportFile(new File(dir + '/n'), ExportType.AutoCAD, o);\n\
             o.unitScaleRatio = 100; d.exportFile(new File(dir + '/h'), ExportType.AutoCAD, o);\n\
             o.unitScaleRatio = 200; d.exportFile(new File(dir + '/t'), ExportType.AutoCAD, o);\n\
             vc.log(1);"
        ),
    );
    let width = |name: &str| dxf_widest(&std::fs::read_to_string(dir.join(name)).unwrap());
    let (n, h, t) = (width("n.dxf"), width("h.dxf"), width("t.dxf"));
    assert!((h - n).abs() < 1e-6, "100 is full size: {h} and {n}");
    assert!((t - 2.0 * n).abs() < 1e-5, "200 is twice the size: {t} and {n}");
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
    // A folder where an artboard's file goes writes none of them either.
    std::fs::remove_file(&board).unwrap();
    std::fs::create_dir(&board).unwrap();
    let e = failure(&mut s, &base, &save);
    assert!(e.contains("not a file"), "{e}");
    assert!(!central.exists(), "the central file is not written when a folder is where an artboard's file goes");
}

/// An export that writes several files writes none of them when a folder is where one of them goes.
#[test]
fn an_export_writes_nothing_when_a_folder_is_where_one_of_its_files_goes() {
    let dir = vectorcraft_testkit::TempDir::new("export-folder-target");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    let path = dir.join("a.eps").to_string_lossy().into_owned();
    let export = json!({"path": path, "format": "eps", "useArtboards": true});
    let r = s.execute("document.export", &export).unwrap();
    let files: Vec<PathBuf> =
        r["files"].as_array().unwrap_or_else(|| panic!("several files: {r}")).iter().map(|f| PathBuf::from(f.as_str().unwrap())).collect();
    assert!(files.len() > 1, "{r}");
    for f in &files {
        std::fs::remove_file(f).unwrap();
    }
    std::fs::create_dir(files.last().unwrap()).unwrap();
    let e = s.execute("document.export", &export).unwrap_err().to_string();
    assert!(e.contains("not a file"), "{e}");
    assert!(files[..files.len() - 1].iter().all(|f| !f.exists()), "no file is written when a folder is where one goes");
}

/// When the writer a save is given does not check the file access itself, a save of several files
/// whose last file is refused hands none of them to the writer, the refused one included.
#[test]
fn a_refused_file_stops_a_save_whose_writer_does_not_check() {
    use crate::cmd::fileio::{SaveMode, save_job, save_plan};
    use crate::file_access::{ScriptGate, ScriptScope, with_script_gate};
    let base = folder("unchecked");
    let dir = base.join("outside");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    let params = json!({"path": dir.join("a.eps").to_string_lossy(), "format": "eps", "useArtboards": true});
    let plan = save_plan(&s, SaveMode::SaveAs, &params).unwrap();
    let job = save_job(&mut s, plan).unwrap();
    let gate = ScriptGate {
        read: ScriptScope::default(),
        write: ScriptScope::of_folder(&dir),
        documents: vec![],
        held: vec![],
        linked: Default::default(),
        also: None,
    };
    let (mut refused, mut written) = (None, vec![]);
    let make_read_only = |paths: &[&str]| {
        let last = paths.last().map(|p| p.to_string()).unwrap();
        std::fs::write(&last, b"").unwrap();
        let mut perms = std::fs::metadata(&last).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&last, perms).unwrap();
        refused = Some(last);
        None
    };
    let r = with_script_gate(gate, || {
        job.write_unless(make_read_only, |p, _| {
            written.push(p.to_string());
            Ok(())
        })
    });
    let e = r.unwrap_err().to_string();
    let refused = refused.unwrap();
    assert!(e.contains(DENIED) && e.contains(&refused), "{e}");
    assert!(written.is_empty(), "no file went to the writer: {written:?}");
    let mut perms = std::fs::metadata(&refused).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(&refused, perms).unwrap();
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
    let e = failure(&mut s, &base, &format!("Folder.userData; app.activeDocument.saveAs(new File({}));", quoted(&dir)));
    assert!(e.contains("Script file is not a regular file"), "a folder is not saved over: {e}");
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
}

/// A file an open document links to is read by `open` only where the script may read, too.
#[test]
fn open_reads_files_open_documents_link_to_only_where_the_script_may() {
    let base = folder("linked-by-open");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let pic = base.join("outside/linked.png");
    std::fs::write(&pic, super::links::png(2, 2, [10, 200, 30])).unwrap();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("file.place", &json!({"path": pic.to_string_lossy(), "link": true})).unwrap();
    let href = pic.to_string_lossy().replace('\\', "/").replace('&', "&amp;").replace('<', "&lt;").replace('\'', "&apos;");
    std::fs::write(
        dir.join("page.svg"),
        format!("<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink' width='50' height='50'><image x='0' y='0' width='10' height='10' xlink:href='{href}'/></svg>"),
    )
    .unwrap();
    logged(&mut s, &base, &format!("Folder.userData; app.open(new File({}));", quoted(&dir.join("page.svg"))));
    let mut sizes = vec![];
    s.active().unwrap().doc.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            sizes.push((im.width, im.height));
        }
    });
    assert_eq!(sizes.len(), 1, "{sizes:?}");
    assert_ne!(sizes[0], (2, 2), "the linked file outside the script's folders is not read");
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
}

/// Without options, `saveAs` takes the format from the path the script names, not from the file a
/// link at that path leads to.
#[cfg(unix)]
#[test]
fn save_as_takes_the_format_of_the_named_path_through_a_link() {
    let base = folder("link-format");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    std::fs::write(dir.join("target.pdf"), "old").unwrap();
    std::os::unix::fs::symlink(dir.join("target.pdf"), dir.join("drawing.svg")).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    logged(&mut s, &base, &format!("Folder.userData; app.activeDocument.saveAs(new File({}));", quoted(&dir.join("drawing.svg"))));
    let written = std::fs::read(dir.join("target.pdf")).unwrap();
    assert!(!written.starts_with(b"%PDF"), "the named .svg path writes SVG, not PDF");
    assert!(String::from_utf8_lossy(&written).contains("<svg"), "an SVG file");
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
        (format!("app.activeDocument.saveAs({{'\\u0000folderRef': {}}});", quoted(&dir)), "is not plain data"),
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
        (
            format!(
                "var p = new ExportOptionsPNG24(); p.matteColor = {{red: 255, green: 0, blue: 255}}; app.activeDocument.exportFile({f}, ExportType.PNG24, p);"
            ),
            "ExportOptionsPNG24.matteColor is not available yet",
        ),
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
        (
            format!(
                "var o = new ExportOptionsAutoCAD(); o.exportFileFormat = undefined; o.version = AutoCADCompatibility.AutoCADRelease13; app.activeDocument.exportFile({f}, ExportType.AUTOCAD, o);"
            ),
            "DWG needs AutoCADRelease15",
        ),
        (
            format!(
                "var o = new ExportOptionsAutoCAD(); o.exportFileFormat = AutoCADExportFileFormat.DXF; o.unitScaleRatio = 2000; app.activeDocument.exportFile({f}, ExportType.AutoCAD, o);"
            ),
            "at most 1000",
        ),
        (
            format!(
                "var o = new ExportOptionsAutoCAD(); o.exportFileFormat = AutoCADExportFileFormat.DXF; o.unitScaleRatio = 0.00001; app.activeDocument.exportFile({f}, ExportType.AutoCAD, o);"
            ),
            "ExportOptionsAutoCAD.unitScaleRatio must be at least 0.0001",
        ),
        (
            format!(
                "var o = new ExportOptionsAutoCAD(); o.exportFileFormat = AutoCADExportFileFormat.DXF; o.version = 'AutoCADCompatibility.AutoCADRelease99'; app.activeDocument.exportFile({f}, ExportType.AutoCAD, o);"
            ),
            "AutoCADCompatibility",
        ),
        (
            format!(
                "var o = new ExportOptionsAutoCAD(); o.exportFileFormat = AutoCADExportFileFormat.DXF; o.colors = 256; app.activeDocument.exportFile({f}, ExportType.AutoCAD, o);"
            ),
            "AutoCADColors",
        ),
        (
            format!(
                "var o = new ExportOptionsAutoCAD(); o.exportFileFormat = AutoCADExportFileFormat.DXF; o.unitScale = 2; app.activeDocument.exportFile({f}, ExportType.AutoCAD, o);"
            ),
            "ExportOptionsAutoCAD has no option unitScale",
        ),
        (
            format!(
                "var o = new ExportOptionsAutoCAD(); o.exportFileFormat = AutoCADExportFileFormat.DXF; o.version = AutoCADCompatibility.AutoCADRelease14; o.colors = AutoCADColors.TrueColors; app.activeDocument.exportFile({f}, ExportType.AutoCAD, o);"
            ),
            "TrueColors needs AutoCADRelease18",
        ),
        (format!("app.open({f}, 'RGB');"), "DocumentColorSpace"),
        (format!("app.open({f}, undefined, {{pageToOpen: 0}});"), "from 1"),
        (format!("app.open({f}, undefined, {{pDFCropToBox: 'art'}});"), "PDFBoxType"),
        (format!("app.open({f}, undefined, 5);"), "PDFFileOptions"),
        (format!("var o = new PDFSaveOptions(); o.trimMark = true; app.activeDocument.saveAs({f}, o);"), "PDFSaveOptions has no option trimMark"),
        (
            format!("var p = new ExportOptionsPNG24(); p.transparancy = false; app.activeDocument.exportFile({f}, ExportType.PNG24, p);"),
            "ExportOptionsPNG24 has no option transparancy",
        ),
        (format!("app.open({f}, undefined, {{pageToOpne: 2}});"), "PDFFileOptions has no option pageToOpne"),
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
}

/// `open` applies the page and crop box of its options to a PDF.
#[test]
fn open_takes_the_page_and_crop_box_of_its_options() {
    let base = folder("pdf");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    // Page 2 is 200 × 400 pt with a 180 × 380 pt crop box, unlike page 1's 100 × 100 pt.
    let mut second = vectorcraft_testkit::pdf::PdfPage::new(200.0, 400.0, "0 0 1 rg 20 30 40 50 re f");
    second.crop = Some([10.0, 10.0, 190.0, 390.0]);
    let pages = [vectorcraft_testkit::pdf::PdfPage::new(100.0, 100.0, "0 g 0 0 10 10 re f"), second];
    let pdf = dir.join("two.pdf");
    std::fs::write(&pdf, vectorcraft_testkit::pdf::pdf(&pages, None)).unwrap();
    let size = |s: &Session| s.active().map(|st| st.doc.artboards.iter().map(|a| (a.rect.width(), a.rect.height())).collect::<Vec<_>>());
    let out = logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var g = app.open(new File({}), DocumentColorSpace.CMYK, {{pageToOpen: 2, pDFCropToBox: PDFBoxType.PDFMEDIABOX, typename: 'PDFFileOptions', later: undefined}});\n\
             vc.log(g.documentColorSpace);",
            quoted(&pdf)
        ),
    );
    assert_eq!(out, json!(["DocumentColorSpace.CMYK"]));
    assert_eq!(size(&s), Some(vec![(200.0, 400.0)]), "page 2 on its media box");
    logged(&mut s, &base, &format!("Folder.userData; app.open(new File({}), undefined, {{pageToOpen: 2}});", quoted(&pdf)));
    assert_eq!(size(&s), Some(vec![(180.0, 380.0)]), "page 2 on its crop box, the default");
    let e = failure(&mut s, &base, &format!("Folder.userData; app.open(new File({}), undefined, {{pageToOpen: 3}});", quoted(&pdf)));
    assert!(!e.is_empty(), "a page the file does not have");
    assert_eq!(s.documents().len(), 2);
    assert_eq!(s.active().unwrap().doc.artboards.len(), 1, "one page");
    // Options left undefined are left out: the file opens as it does without options.
    let undefined = format!("Folder.userData; app.open(new File({}), undefined, {{pageToOpen: undefined, pDFCropToBox: undefined}});", quoted(&pdf));
    logged(&mut s, &base, &undefined);
    assert_eq!(s.documents().len(), 3);
    assert_eq!(s.active().unwrap().doc.artboards.len(), 2, "both pages");
}

/// An SVG export to a name that ends with `.svgz` writes a compressed file at that name, without
/// options and with `compressed` false; a name without the suffix stays a plain SVG. `cssProperties`
/// picks how the style properties are written.
#[test]
fn export_file_keeps_an_svgz_name_compressed_and_applies_css_properties() {
    let base = folder("svgz");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let d = quoted(&dir);
    logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var dir = {d}, d = app.documents.add(DocumentColorSpace.RGB, 20, 20);\n\
             vc.run('shape.rectangle', {{x: 2, y: 2, width: 10, height: 10}});\n\
             d.exportFile(new File(dir + '/logo.svgz'), ExportType.SVG);\n\
             var o = new ExportOptionsSVG(); o.compressed = false;\n\
             d.exportFile(new File(dir + '/plain.SVGZ'), ExportType.SVG, o);\n\
             d.exportFile(new File(dir + '/page'), ExportType.SVG);\n\
             var a = new ExportOptionsSVG(); a.cssProperties = SVGCSSPropertyLocation.PRESENTATIONATTRIBUTES;\n\
             d.exportFile(new File(dir + '/attributes'), ExportType.SVG, a);"
        ),
    );
    for name in ["logo.svgz", "plain.SVGZ"] {
        assert!(std::fs::read(dir.join(name)).unwrap().starts_with(&[0x1f, 0x8b]), "{name}");
        assert!(!dir.join(format!("{name}.svg")).exists(), "{name}");
    }
    let page = std::fs::read_to_string(dir.join("page.svg")).unwrap();
    assert!(page.contains("style=\"fill:"), "a new options object's cssProperties is STYLEATTRIBUTES: {page}");
    let attributes = std::fs::read_to_string(dir.join("attributes.svg")).unwrap();
    assert!(attributes.contains(" fill=\"") && !attributes.contains("style=\"fill:"), "{attributes}");
}

/// A path whose real path has no UTF-8 form, through a link to a folder of such a name, is refused
/// before anything is written there.
#[cfg(target_os = "linux")]
#[test]
fn a_real_path_that_is_not_unicode_is_refused() {
    use std::os::unix::ffi::OsStrExt;
    let base = folder("not-unicode");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let odd = dir.join(std::ffi::OsStr::from_bytes(b"odd-\xff"));
    std::fs::create_dir_all(&odd).unwrap();
    std::os::unix::fs::symlink(&odd, dir.join("link")).unwrap();
    let link = quoted(&dir.join("link"));
    s.execute("file.new", &json!({"width": 20, "height": 20})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 10, "height": 10})).unwrap();
    for call in [
        format!("app.activeDocument.exportFile(new File({link} + '/out.png'), ExportType.PNG24)"),
        format!("app.activeDocument.saveAs(new File({link} + '/out.svg'))"),
        format!("app.activeDocument.exportForScreens(new Folder({link}), ExportForScreensType.SE_PNG24)"),
    ] {
        let e = failure(&mut s, &base, &format!("Folder.userData; {call};"));
        assert!(e.contains("Script file path is not valid UTF-8"), "{call}: {e}");
    }
    assert_eq!(std::fs::read_dir(&odd).unwrap().count(), 0, "nothing is written in the folder");
}

#[test]
fn crop_only_options_apply_to_an_editable_pdf() {
    let base = folder("pdfcroponly");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let pdf = dir.join("editable.pdf");
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    s.execute(
        "file.saveAs",
        &json!({"path": pdf.to_string_lossy(), "preserveEditing": true,
            "bleed": {"useDocument": false, "top": 10, "bottom": 10, "left": 10, "right": 10}}),
    )
    .unwrap();
    assert!(vectorcraft_pdf::editing(&std::fs::read(&pdf).unwrap()).is_some_and(|e| e.intact));
    logged(&mut s, &base, &format!("Folder.userData; app.open(new File({}));", quoted(&pdf)));
    let original = s.active().unwrap().doc.artboards[0].rect;
    logged(&mut s, &base, &format!("Folder.userData; app.open(new File({}), undefined, {{pDFCropToBox: PDFBoxType.PDFMEDIABOX}});", quoted(&pdf)));
    let cropped = s.active().unwrap().doc.artboards[0].rect;
    assert!(cropped.width() > original.width() && cropped.height() > original.height());
    drop(base);
}

#[test]
fn explicit_crop_box_opens_the_bleed_outside_an_editable_files_trim_box() {
    let base = folder("explicitcropbox");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    for extension in ["ai", "pdf"] {
        let file = dir.join(format!("editable.{extension}"));
        s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
        s.execute(
            "file.saveAs",
            &json!({"path": file.to_string_lossy(), "format": "ai", "preserveEditing": true,
                "bleed": {"useDocument": false, "top": 10, "bottom": 10, "left": 10, "right": 10}}),
        )
        .unwrap();
        assert!(vectorcraft_pdf::has_illustrator_data(&std::fs::read(&file).unwrap(), None));
        let path = quoted(&file);
        logged(&mut s, &base, &format!("Folder.userData; app.open(new File({path}));"));
        let default = s.active().unwrap().doc.artboards[0].rect;
        logged(&mut s, &base, &format!("Folder.userData; app.open(new File({path}), undefined, {{pDFCropToBox: PDFBoxType.PDFTRIMBOX}});"));
        let trim = s.active().unwrap().doc.artboards[0].rect;
        logged(&mut s, &base, &format!("Folder.userData; app.open(new File({path}), undefined, {{pDFCropToBox: PDFBoxType.PDFCROPBOX}});"));
        let crop = s.active().unwrap().doc.artboards[0].rect;
        // Without the embedded document and without a crop box, the file opens at its trim box too.
        s.execute("document.open", &json!({"path": file.to_string_lossy(), "editingData": false})).unwrap();
        let implicit = s.active().unwrap().doc.artboards[0].rect;
        assert_eq!((implicit.width(), implicit.height()), (trim.width(), trim.height()), "{extension}");
        assert_eq!((default.width(), default.height()), (trim.width(), trim.height()), "{extension}");
        assert!(crop.width() > trim.width() && crop.height() > trim.height(), "{extension}");
    }
    drop(base);
}

#[test]
fn script_document_open_rejects_files_over_the_read_limit() {
    let base = folder("openreadlimit");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let file = dir.join("large.svg");
    std::fs::write(&file, b"<svg xmlns='http://www.w3.org/2000/svg' width='100' height='50'/>").unwrap();
    logged(&mut s, &base, &format!("Folder.userData; app.open(new File({}));", quoted(&file)));
    let count = s.documents().len();
    std::fs::OpenOptions::new().write(true).open(&file).unwrap().set_len(crate::cmd::fileio::SCRIPT_OPEN_MAX_BYTES as u64 + 1).unwrap();
    let e = failure(&mut s, &base, &format!("Folder.userData; app.open(new File({}));", quoted(&file)));
    assert!(e.contains(crate::cmd::fileio::SCRIPT_OPEN_TOO_LARGE), "{e}");
    assert_eq!(s.documents().len(), count);
    drop(base);
}

#[test]
fn pdf_open_options_reject_other_detected_formats() {
    let base = folder("pdfoptionsformat");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    let native = dir.join("native.pdf");
    s.execute("file.saveAs", &json!({"path": native.to_string_lossy(), "format": "vectorcraft"})).unwrap();
    let svg = dir.join("drawing.pdf");
    std::fs::write(&svg, b"<svg xmlns='http://www.w3.org/2000/svg' width='100' height='50'/>").unwrap();
    let count = s.documents().len();
    let uid = s.active().unwrap().uid;
    for file in [&native, &svg] {
        for options in ["{pageToOpen: 2}", "{pDFCropToBox: PDFBoxType.PDFMEDIABOX}"] {
            let script = format!("Folder.userData; app.open(new File({}), undefined, {options});", quoted(file));
            let e = failure(&mut s, &base, &script);
            assert!(e.contains("PDF open options require a PDF file"), "{e}");
            assert_eq!(s.documents().len(), count);
            assert_eq!(s.active().unwrap().uid, uid);
        }
    }
    let pdf = dir.join("actual.svg");
    s.execute("file.saveCopy", &json!({"path": pdf.to_string_lossy(), "format": "pdf"})).unwrap();
    logged(&mut s, &base, &format!("Folder.userData; app.open(new File({}), undefined, {{pageToOpen: 1}});", quoted(&pdf)));
    assert_eq!(s.documents().len(), count + 1);
    drop(base);
}

#[test]
fn script_document_open_treats_undefined_pdf_options_as_omitted() {
    let base = folder("undefinedpdfdefaults");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({})).unwrap();
    for extension in ["svg", "vectorcraft"] {
        let file = dir.join(format!("drawing.{extension}"));
        s.execute("file.saveAs", &json!({"path": file.to_string_lossy()})).unwrap();
        for options in ["page: undefined", "cropTo: undefined", "page: undefined, cropTo: undefined"] {
            let count = s.documents().len();
            logged(&mut s, &base, &format!("Folder.userData; vc.run('document.open', {{path: {}, {options}}});", quoted(&file)));
            assert_eq!(s.documents().len(), count + 1, "{extension}: {options}");
            assert_eq!(s.active().unwrap().doc.artboards.len(), 1);
        }
    }
    drop(base);
}

#[test]
fn explicit_null_options_do_not_save_export_open_or_close() {
    let base = folder("nulloptions");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    let file = dir.join("existing.svg");
    let original = b"<svg xmlns='http://www.w3.org/2000/svg' width='20' height='10'/>";
    std::fs::write(&file, original).unwrap();
    let f = format!("new File({})", quoted(&file));
    for call in [
        format!("app.activeDocument.saveAs({f}, null);"),
        format!("app.activeDocument.exportFile({f}, ExportType.SVG, null);"),
        format!("app.activeDocument.exportFile({f}, ExportType.GIF, null);"),
        format!("app.activeDocument.exportFile({f}, ExportType.PNG8, null);"),
        format!("app.activeDocument.exportFile({f}, ExportType.TIFF, null);"),
        format!("app.open({f}, null);"),
        format!("app.open({f}, undefined, null);"),
        "app.activeDocument.close(null);".into(),
    ] {
        let e = failure(&mut s, &base, &format!("Folder.userData; {call}"));
        assert!(e.contains("TypeError"), "{call}: {e}");
        assert_eq!(std::fs::read(&file).unwrap(), original, "{call}");
        assert_eq!(s.documents().len(), 1, "{call}");
        assert!(!s.active().unwrap().is_dirty(), "{call}");
    }
    logged(&mut s, &base, &format!("Folder.userData; app.activeDocument.saveAs({f}, undefined);"));
    assert_ne!(std::fs::read(&file).unwrap(), original);
    logged(&mut s, &base, "Folder.userData; app.activeDocument.close(undefined);");
    assert!(s.documents().is_empty());
    drop(base);
}

/// `fullName` and `path` name the document's file and folder once it has one, `saved` follows its
/// changes, and `close` with `SaveOptions.DONOTSAVECHANGES` closes it.
#[test]
fn full_name_path_saved_and_close_follow_the_documents_file() {
    let base = folder("fullname");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let d = quoted(&dir);
    let out = logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var dir = {d}, d = app.documents.add(DocumentColorSpace.RGB, 200, 100);\n\
             vc.log([d.fullName instanceof File, d.fullName.name === d.name, d.fullName.fsName === new File(d.name).fsName, d.path === '', d.saved]);\n\
             vc.run('shape.rectangle', {{x: 10, y: 10, width: 50, height: 20}}); vc.log(d.saved);\n\
             d.saveAs(new File(dir + '/a.svg'));\n\
             vc.log([d.fullName instanceof File, d.fullName.fsName, d.fullName.name, d.path instanceof Folder, d.path.fsName, d.saved]);\n\
             vc.run('shape.rectangle', {{x: 20, y: 20, width: 5, height: 5}}); vc.log(d.saved);\n\
             var e = ''; try {{ d.close(); }} catch (x) {{ e = String(x); }} vc.log([e, app.documents.length]);\n\
             var before = new File(dir + '/a.svg').length; d.close(SaveOptions.SAVECHANGES);\n\
             vc.log([app.documents.length, new File(dir + '/a.svg').length > before]);\n\
             var n = app.documents.add(DocumentColorSpace.RGB, 200, 100); vc.run('shape.rectangle', {{x: 10, y: 10, width: 5, height: 5}});\n\
             e = ''; try {{ n.close(SaveOptions.SAVECHANGES); }} catch (x) {{ e = String(x); }} vc.log([e, app.documents.length]);\n\
             n.close(SaveOptions.DONOTSAVECHANGES); vc.log(app.documents.length);"
        ),
    );
    assert_eq!(out[0], json!([true, true, true, true, true]), "an untouched document that has no file");
    assert_eq!(out[1], json!(false), "an edit leaves changes to save");
    let file = dir.join("a.svg");
    assert_eq!(
        out[2],
        json!([true, file.to_string_lossy(), "a.svg", true, dir.to_string_lossy(), true]),
        "after saveAs the document's file and folder"
    );
    assert_eq!(out[3], json!(false));
    assert!(out[4][0].as_str().unwrap().contains("unsaved changes"), "{}", out[4]);
    assert_eq!(out[4][1], json!(1), "without SaveOptions the document stays open");
    assert_eq!(out[5], json!([0, true]), "SAVECHANGES saves the edit to the document's file and closes it");
    assert!(out[6][0].as_str().unwrap().contains("no file to save"), "{}", out[6]);
    assert_eq!(out[6][1], json!(1), "SAVECHANGES without a file leaves the document open");
    assert_eq!(out[7], json!(0));
    assert!(s.documents().is_empty());
    let e = failure(&mut s, &base, "app.documents.add(); app.activeDocument.close('DONOTSAVECHANGES');");
    assert!(e.contains("SaveOptions"), "{e}");
}

/// A document whose file was saved under a relative name is in the working folder the file was
/// written in.
#[test]
fn path_of_a_file_saved_under_a_relative_name_is_the_working_folder() {
    let base = folder("relative");
    let mut s = session(&base);
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.active_mut().unwrap().path = Some("drawing.svg".into());
    let out = logged(
        &mut s,
        &base,
        "var d = app.activeDocument; vc.log([d.path instanceof Folder, d.path === '' ? '' : d.path.fsName, d.fullName.fsName]);",
    );
    let cwd = std::env::current_dir().unwrap();
    assert_eq!(out[0][0], json!(true), "{out}");
    let same = |shown: &str, want: &Path| {
        let shown = PathBuf::from(shown);
        shown == want || std::fs::canonicalize(&shown).ok().zip(std::fs::canonicalize(want).ok()).is_some_and(|(a, b)| a == b)
    };
    assert!(same(out[0][1].as_str().unwrap(), &cwd), "{out} is not in {cwd:?}");
    let file = out[0][2].as_str().unwrap();
    assert!(Path::new(file).is_absolute() && Path::new(file).file_name() == Some("drawing.svg".as_ref()), "{file}");
    assert!(same(&Path::new(file).parent().unwrap().to_string_lossy(), &cwd), "{file} is not in {cwd:?}");
    let _ = std::fs::remove_dir_all(base);
}

/// The warnings a save gives, such as editing data left out of a PDF of one artboard of several, go
/// to the Script Console.
#[test]
fn a_saves_warnings_go_to_the_console() {
    let base = folder("pdf-warnings");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    let save = format!(
        "Folder.userData; var o = new PDFSaveOptions(); o.preserveEditability = true; o.artboardRange = '1';\n\
         app.activeDocument.saveAs(new File({}), o);",
        quoted(&dir.join("one.pdf"))
    );
    let r = run(&mut s, &base, &save).unwrap();
    let lines = r["console"]["lines"].as_array().unwrap();
    assert!(lines.iter().any(|l| l.as_str().is_some_and(|l| l.starts_with("Document.saveAs: "))), "{lines:?}");
    let _ = std::fs::remove_dir_all(base);
}

/// A document without unsaved changes closes with `SaveOptions.SAVECHANGES` and with no argument.
#[test]
fn a_document_without_unsaved_changes_closes_with_any_save_options() {
    let base = folder("closeclean");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let d = quoted(&dir);
    let out = logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var dir = {d}, d = app.documents.add(DocumentColorSpace.RGB, 200, 100);\n\
             vc.run('shape.rectangle', {{x: 10, y: 10, width: 50, height: 20}}); d.saveAs(new File(dir + '/a.svg'));\n\
             var e = app.documents.add(DocumentColorSpace.RGB, 200, 100);\n\
             vc.log([d.saved, e.saved, app.documents.length]);\n\
             d.close(SaveOptions.SAVECHANGES); vc.log(app.documents.length);\n\
             e.close(); vc.log(app.documents.length);"
        ),
    );
    assert_eq!(out, json!([[true, true, 2], 1, 0]));
}

/// `close(SaveOptions.SAVECHANGES)` saves in the format the document was last saved in, not the
/// one its file's extension names.
#[test]
fn closing_with_save_changes_keeps_the_documents_format() {
    let base = folder("closeformat");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let d = quoted(&dir);
    logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var d = app.documents.add(DocumentColorSpace.RGB, 200, 100);\n\
             vc.run('shape.rectangle', {{x: 10, y: 10, width: 50, height: 20}}); d.saveAs(new File({d} + '/p.svg'), new PDFSaveOptions());"
        ),
    );
    logged(
        &mut s,
        &base,
        "Folder.userData; var d = app.activeDocument; vc.run('shape.rectangle', {x: 20, y: 20, width: 5, height: 5}); d.close(SaveOptions.SAVECHANGES);",
    );
    let bytes = std::fs::read(dir.join("p.svg")).unwrap_or_default();
    assert!(bytes.starts_with(b"%PDF"), "the save on close keeps the PDF format");
    let pdf = vectorcraft_pdf::import(&bytes).unwrap();
    let mut sizes = vec![];
    for l in &pdf.layers {
        l.walk(&mut |n| sizes.extend(n.geometric_bounds().map(|b| (b.width(), b.height()))));
    }
    let near = |(w, h): (f64, f64), (x, y): (f64, f64)| (w - x).abs() < 0.01 && (h - y).abs() < 0.01;
    assert!(sizes.iter().any(|&s| near(s, (5.0, 5.0))), "the file holds the rectangle drawn after the first save: {sizes:?}");
    assert!(sizes.iter().any(|&s| near(s, (50.0, 20.0))), "and the first one: {sizes:?}");
    assert!(s.documents().is_empty());
}

/// `close(SaveOptions.SAVECHANGES)` on a document whose last save named some of its artboards
/// throws before writing and leaves the document open, so no change is left out of its file.
#[test]
fn closing_with_save_changes_refuses_a_save_of_some_artboards() {
    let base = folder("closerange");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let d = quoted(&dir);
    let out = logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var d = app.documents.add(DocumentColorSpace.RGB, 200, 100);\n\
             vc.run('artboard.new', {{x: 300, y: 0, width: 60, height: 80}});\n\
             var o = new PDFSaveOptions(); o.artboardRange = '2'; d.saveAs(new File({d} + '/r.pdf'), o);\n\
             vc.run('shape.rectangle', {{x: 20, y: 20, width: 5, height: 5}});\n\
             var e = ''; try {{ d.close(SaveOptions.SAVECHANGES); }} catch (x) {{ e = String(x); }} vc.log([e, app.documents.length]);"
        ),
    );
    assert!(out[0][0].as_str().unwrap().contains("some of its artboards"), "{}", out[0]);
    assert_eq!(out[0][1], json!(1), "the document stays open");
    let pdf = vectorcraft_pdf::import(&std::fs::read(dir.join("r.pdf")).unwrap()).unwrap();
    let mut drawn = 0;
    for l in &pdf.layers {
        l.walk(&mut |n| drawn += usize::from(n.geometric_bounds().is_some_and(|b| (b.width() - 5.0).abs() < 0.01)));
    }
    assert_eq!(drawn, 0, "the file is left as the first save wrote it");
    assert!(s.active().unwrap().is_dirty(), "the change is still unsaved");
    drop(base);
}

#[test]
fn closing_with_save_changes_accepts_a_range_covering_all_current_artboards() {
    let base = folder("closefullrange");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    for (name, range, boards) in [("one", "1", 1), ("two", "1-2", 2)] {
        let file = dir.join(format!("{name}.pdf"));
        s.execute("file.new", &json!({"width": 100, "height": 50, "artboards": boards})).unwrap();
        logged(
            &mut s,
            &base,
            &format!(
                "Folder.userData; var d = app.activeDocument, o = new PDFSaveOptions(); o.artboardRange = '{range}';\n\
                 d.saveAs(new File({}), o);",
                quoted(&file),
            ),
        );
        let before = std::fs::read(&file).unwrap();
        logged(
            &mut s,
            &base,
            "Folder.userData; vc.run('shape.rectangle', {x: 10, y: 10, width: 5, height: 5}); app.activeDocument.close(SaveOptions.SAVECHANGES);",
        );
        assert!(s.documents().is_empty());
        assert_ne!(std::fs::read(&file).unwrap(), before);
    }
    s.execute("file.new", &json!({})).unwrap();
    logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var o = new PDFSaveOptions(); o.artboardRange = '1'; app.activeDocument.saveAs(new File({}), o);\n\
             vc.run('artboard.new', {{x: 300, y: 0, width: 60, height: 80}});",
            quoted(&dir.join("grown.pdf")),
        ),
    );
    let before = std::fs::read(dir.join("grown.pdf")).unwrap();
    let e = failure(&mut s, &base, "Folder.userData; app.activeDocument.close(SaveOptions.SAVECHANGES);");
    assert!(e.contains("some of its artboards"), "{e}");
    assert_eq!(s.documents().len(), 1);
    assert_eq!(std::fs::read(dir.join("grown.pdf")).unwrap(), before);
    drop(base);
}

/// The artboard check of `close(SaveOptions.SAVECHANGES)` follows the file the save writes: a PDF
/// last saved without its artboards (`useArtboards: false`) is refused, and a `.ai` file whose
/// `range` names only the separate artboard files keeps every artboard and is saved.
#[test]
fn closing_with_save_changes_checks_the_artboards_the_file_keeps() {
    let base = folder("closeencoder");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let pdf = dir.join("art.pdf");
    s.execute("file.new", &json!({"width": 100, "height": 50, "artboards": 2})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    s.execute("document.save", &json!({"path": pdf.to_string_lossy(), "useArtboards": false})).unwrap();
    let before = std::fs::read(&pdf).unwrap();
    let e = failure(
        &mut s,
        &base,
        "Folder.userData; vc.run('shape.rectangle', {x: 10, y: 10, width: 5, height: 5}); app.activeDocument.close(SaveOptions.SAVECHANGES);",
    );
    assert!(e.contains("some of its artboards"), "{e}");
    assert_eq!(std::fs::read(&pdf).unwrap(), before, "the PDF is left as it was");
    let mut s = session(&base);
    data_folder(&mut s, &base);
    let ai = dir.join("all.ai");
    s.execute("file.new", &json!({"width": 100, "height": 50, "artboards": 2})).unwrap();
    s.execute("document.save", &json!({"path": ai.to_string_lossy(), "separateArtboards": true, "range": "2"})).unwrap();
    let before = std::fs::read(&ai).unwrap();
    logged(
        &mut s,
        &base,
        "Folder.userData; vc.run('shape.rectangle', {x: 10, y: 10, width: 5, height: 5}); app.activeDocument.close(SaveOptions.SAVECHANGES);",
    );
    assert!(s.documents().is_empty(), "the .ai file keeps every artboard, so it closes");
    assert_ne!(std::fs::read(&ai).unwrap(), before, "and the change is saved");
    drop(base);
}

/// A native file and a `.ai` file saved without separate artboard files, and an SVG file that
/// carries the native document, keep every artboard whatever `range` names, so
/// `close(SaveOptions.SAVECHANGES)` saves them; a `range` the save refuses still refuses.
#[test]
fn closing_with_save_changes_saves_files_that_keep_every_artboard() {
    let base = folder("closekeepall");
    let dir = {
        let mut s = session(&base);
        data_folder(&mut s, &base)
    };
    for (name, options) in [
        ("whole.vectorcraft", json!({"range": "2"})),
        ("whole.ai", json!({"range": "2"})),
        ("native.svg", json!({"preserveEditing": true, "range": "1"})),
    ] {
        let mut s = session(&base);
        data_folder(&mut s, &base);
        let file = dir.join(name);
        s.execute("file.new", &json!({"width": 100, "height": 50, "artboards": 2})).unwrap();
        let mut save = options.clone();
        save["path"] = json!(file.to_string_lossy());
        s.execute("document.save", &save).unwrap();
        let before = std::fs::read(&file).unwrap();
        logged(
            &mut s,
            &base,
            "Folder.userData; vc.run('shape.rectangle', {x: 10, y: 10, width: 5, height: 5}); app.activeDocument.close(SaveOptions.SAVECHANGES);",
        );
        assert!(s.documents().is_empty(), "{name}");
        assert_ne!(std::fs::read(&file).unwrap(), before, "{name}");
        s.execute("document.open", &json!({"path": file.to_string_lossy()})).unwrap();
        assert_eq!(s.active().unwrap().doc.artboards.len(), 2, "{name} keeps both artboards");
    }
    drop(base);
}

#[test]
fn closing_with_save_changes_keeps_all_eps_artboards_for_subset_ranges() {
    let base = folder("closeepsboards");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    for (name, range) in [("single", "2"), ("several", "1-2")] {
        let file = dir.join(format!("{name}.eps"));
        let path = quoted(&file);
        logged(
            &mut s,
            &base,
            &format!(
                "Folder.userData; var d = app.documents.add(DocumentColorSpace.RGB, 100, 50);\n\
                 vc.run('artboard.new', {{x: 150, y: 0, width: 100, height: 50}});\n\
                 vc.run('artboard.new', {{x: 300, y: 0, width: 100, height: 50}});\n\
                 vc.run('shape.rectangle', {{x: 10, y: 10, width: 20, height: 20}});\n\
                 var o = new EPSSaveOptions(); o.saveMultipleArtboards = true; o.artboardRange = '{range}';\n\
                 d.saveAs(new File({path}), o);"
            ),
        );
        let before = std::fs::read(&file).unwrap();
        let nodes = s.active().unwrap().doc.node_count();
        logged(
            &mut s,
            &base,
            "Folder.userData; vc.run('shape.rectangle', {x: 40, y: 10, width: 5, height: 5}); app.activeDocument.close(SaveOptions.SAVECHANGES);",
        );
        assert!(s.documents().is_empty(), "{range}");
        assert_ne!(std::fs::read(&file).unwrap(), before, "{range}");
        logged(&mut s, &base, &format!("Folder.userData; app.open(new File({path}));"));
        assert_eq!(s.active().unwrap().doc.artboards.len(), 3, "{range}");
        assert!(s.active().unwrap().doc.node_count() > nodes, "{range}");
        logged(&mut s, &base, "app.activeDocument.close(SaveOptions.DONOTSAVECHANGES);");
    }
    drop(base);
}

#[test]
fn closing_with_save_changes_refuses_svg_artboard_loss_before_writing() {
    let base = folder("closesvgboards");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    for extension in ["svg", "svgz"] {
        for preserve in [false, true] {
            let file = dir.join(format!("drawing-{preserve}.{extension}"));
            let path = quoted(&file);
            let save = if preserve {
                format!("vc.run('file.saveAs', {{path: {path}, preserveEditing: true}});")
            } else {
                format!("d.saveAs(new File({path}));")
            };
            logged(&mut s, &base, &format!("Folder.userData; var d = app.documents.add(DocumentColorSpace.RGB, 100, 50); {save}"));
            let before = std::fs::read(&file).unwrap();
            logged(&mut s, &base, "Folder.userData; vc.run('artboard.new', {x: 300, y: 0, width: 60, height: 80});");
            let uid = s.active().unwrap().uid;
            if preserve {
                logged(&mut s, &base, "Folder.userData; app.activeDocument.close(SaveOptions.SAVECHANGES);");
                assert!(s.documents().is_empty());
                assert_ne!(std::fs::read(&file).unwrap(), before);
                logged(&mut s, &base, &format!("Folder.userData; app.open(new File({path}));"));
                assert_eq!(s.active().unwrap().doc.artboards.len(), 2);
            } else {
                let e = failure(&mut s, &base, "Folder.userData; app.activeDocument.close(SaveOptions.SAVECHANGES);");
                assert!(e.contains("some of its artboards"), "{extension}: {e}");
                assert_eq!(s.documents().len(), 1);
                assert_eq!(s.active().unwrap().uid, uid);
                assert_eq!(s.active().unwrap().doc.artboards.len(), 2);
                assert!(s.active().unwrap().is_dirty());
                assert_eq!(std::fs::read(&file).unwrap(), before);
            }
            logged(&mut s, &base, "Folder.userData; app.activeDocument.close(SaveOptions.DONOTSAVECHANGES);");
        }
    }
    drop(base);
}

#[test]
fn document_path_reflection_describes_folders_and_unsaved_strings() {
    let base = folder("pathreflection");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let out = logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var d = app.documents.add();\n\
             vc.log([d.reflect.find('path').dataType, d.path === '']);\n\
             d.saveAs(new File({})); vc.log([d.reflect.find('path').dataType, d.path instanceof Folder ? 'Folder' : typeof d.path]);\n\
             vc.log([d.path instanceof Folder, d.path.fsName]);",
            quoted(&dir.join("saved.svg")),
        ),
    );
    assert_eq!(out, json!([["Folder|string", true], ["Folder|string", "Folder"], [true, dir.to_string_lossy()]]));
    drop(base);
}

/// Setting `Document.saved` records the document's saved state without saving it: `true` lets
/// `close()` close a document with edits, and `false` makes an untouched one ask.
#[test]
fn setting_saved_records_the_saved_state() {
    let base = folder("setsaved");
    let mut s = session(&base);
    data_folder(&mut s, &base);
    let out = logged(
        &mut s,
        &base,
        "var d = app.documents.add(DocumentColorSpace.RGB, 200, 100);\n\
         vc.run('shape.rectangle', {x: 10, y: 10, width: 50, height: 20});\n\
         vc.log(d.saved); d.saved = true; vc.log(d.saved); d.close(); vc.log(app.documents.length);\n\
         var e = app.documents.add(DocumentColorSpace.RGB, 200, 100); vc.log(e.saved); e.saved = false; vc.log(e.saved);\n\
         var m = ''; try { e.close(); } catch (x) { m = String(x); } vc.log([m, app.documents.length]);\n\
         m = ''; try { e.saved = 'yes'; } catch (x) { m = String(x); } vc.log(m);",
    );
    assert_eq!(out[0], json!(false), "an edit leaves changes to save");
    assert_eq!(out[1], json!(true));
    assert_eq!(out[2], json!(0), "close() closes a document set as saved");
    assert_eq!(out[3], json!(true));
    assert_eq!(out[4], json!(false));
    assert!(out[5][0].as_str().unwrap().contains("unsaved changes"), "{}", out[5]);
    assert_eq!(out[5][1], json!(1), "a document set as unsaved stays open");
    assert!(out[6].as_str().unwrap().contains("true or false"), "{}", out[6]);
    assert!(s.active().unwrap().is_dirty(), "the state stays after the run");
}

/// The warnings of a save go to the console after the method's name.
#[test]
fn save_as_writes_its_warnings_to_the_console() {
    let base = folder("warnings-console");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    s.execute("file.new", &json!({"width": 100, "height": 50, "artboards": 2})).unwrap();
    let r = run(&mut s, &base, &format!("Folder.userData; app.activeDocument.saveAs(new File({}));", quoted(&dir.join("two.svg")))).unwrap();
    let lines = r["console"]["lines"].as_array().cloned().unwrap_or_default();
    assert!(lines.iter().filter_map(Value::as_str).any(|l| l.starts_with("Document.saveAs: ")), "{lines:?}");
    drop(base);
}

/// A point change that waits to be written counts as an unsaved change for `saved` and `close`.
#[test]
fn waiting_point_changes_count_as_unsaved_changes() {
    let base = folder("pendingpoints");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let d = quoted(&dir);
    let out = logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var d = app.documents.add(DocumentColorSpace.RGB, 200, 100);\n\
             vc.run('shape.rectangle', {{x: 10, y: 10, width: 50, height: 20}}); d.saveAs(new File({d} + '/a.svg'));\n\
             d.pathItems[0].pathPoints[0].anchor = [1, 2]; vc.log(d.saved);\n\
             d.saved = true; d.pathItems[0].pathPoints[0].anchor = [3, 4];\n\
             var e = ''; try {{ d.close(); }} catch (x) {{ e = String(x); }} vc.log([e, app.documents.length]);"
        ),
    );
    assert_eq!(out[0], json!(false), "a waiting point change is unsaved");
    assert!(out[1][0].as_str().unwrap().contains("unsaved changes"), "{}", out[1]);
    assert_eq!(out[1][1], json!(1), "close() keeps the document open");
    drop(base);
}

#[test]
fn unchanged_saved_assignments_do_not_record_commands() {
    let base = folder("savednoop");
    let mut s = session(&base);
    let out = logged(
        &mut s,
        &base,
        "var d = app.documents.add(DocumentColorSpace.RGB, 200, 100);\n\
         d.saved = d.saved; d.saved = true; vc.log(d.saved);\n\
         d.saved = false; d.saved = d.saved; d.saved = false; vc.log(d.saved);\n\
         d.saved = true; d.saved = d.saved; vc.log(d.saved);",
    );
    assert_eq!(out, json!([true, false, true]));
    let changes: Vec<_> = s.journal.iter().filter(|(id, _)| id == "document.setSaved").map(|(_, p)| p["saved"].clone()).collect();
    assert_eq!(changes, [json!(false), json!(true)]);
    drop(base);
}

/// With automation read roots that leave out the document's file, `fullName` and `path` throw
/// instead of naming another file.
#[test]
fn full_name_and_path_leave_out_a_file_outside_the_read_roots() {
    let base = folder("fullnameroots");
    let mut s = session(&base);
    data_folder(&mut s, &base);
    // `fsName` uses the system's own separators, so each name is joined separately.
    let file = base.join("outside").join("hidden.svg");
    s.execute("file.new", &json!({})).unwrap();
    s.execute("document.save", &json!({"path": file.to_string_lossy()})).unwrap();
    let query = "var d = app.activeDocument; vc.log([d.fullName.name, d.fullName.fsName, d.path === '' ? '' : d.path.fsName]);";
    let out = logged(&mut s, &base, query);
    let outside = base.join("outside");
    assert_eq!(out[0], json!(["hidden.svg", file.to_string_lossy(), outside.to_string_lossy()]), "no read roots: the whole path");
    let roots = crate::file_access::AutomationRoots::new(&[&base.join("main"), &base.join("settings")], &[&base.join("settings")]).unwrap().unwrap();
    let hidden = "var d = app.activeDocument, r = [];\n\
                  try { r.push(d.fullName.fsName); } catch (e) { r.push(e.message); }\n\
                  try { r.push(String(d.path)); } catch (e) { r.push(e.message); }\n\
                  vc.log(r);";
    let out = crate::file_access::confine(Some(&roots), || logged(&mut s, &base, hidden));
    for m in out[0].as_array().unwrap() {
        let m = m.as_str().unwrap();
        assert!(m.starts_with(DENIED) && m.ends_with("hidden.svg"), "{m}");
        assert!(!m.contains("outside"), "the folder outside the read roots is not named: {m}");
    }
    let before = std::fs::read(&file).unwrap();
    let e = failure(
        &mut s,
        &base,
        "vc.run('shape.rectangle', {x: 10, y: 10, width: 50, height: 20}); app.activeDocument.close(SaveOptions.SAVECHANGES);",
    );
    assert!(e.contains(DENIED) && !e.contains("outside"), "SAVECHANGES does not write a file the script may not: {e}");
    assert_eq!(std::fs::read(&file).unwrap(), before, "the file is left as it was");
    assert_eq!(s.documents().len(), 1, "the document stays open");
}

#[test]
fn implicit_multifile_save_redacts_preflight_refusals_before_writing() {
    let base = folder("savepreflight");
    let mut s = session(&base);
    let hidden = base.join("private-save-directory");
    std::fs::create_dir_all(&hidden).unwrap();
    let path = hidden.join("drawing.vectorcraft");
    s.execute("file.new", &json!({"artboards": 2})).unwrap();
    let saved = s.execute("document.save", &json!({"path": path.to_string_lossy(), "separateArtboards": true})).unwrap();
    let files: Vec<_> = saved["files"].as_array().unwrap().iter().map(|p| PathBuf::from(p.as_str().unwrap())).collect();
    assert!(files.len() > 1);
    let before: Vec<_> = files.iter().map(|p| std::fs::read(p).unwrap()).collect();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 5, "height": 5})).unwrap();
    let main = base.join("main");
    let roots = crate::file_access::AutomationRoots::new(&[&main], &[&main]).unwrap().unwrap();
    let e = crate::file_access::confine(Some(&roots), || s.execute("document.save", &json!({}))).unwrap_err().to_string();
    assert!(e.contains("automation path rejected"), "{e}");
    assert!(!e.contains("private-save-directory"), "{e}");
    assert!(!e.contains(path.to_string_lossy().as_ref()), "{e}");
    assert!(s.active().unwrap().is_dirty());
    for (file, bytes) in files.iter().zip(before) {
        assert_eq!(std::fs::read(file).unwrap(), bytes);
    }
    let explicit =
        crate::file_access::confine(Some(&roots), || s.execute("document.save", &json!({"path": path.to_string_lossy()}))).unwrap_err().to_string();
    assert!(explicit.contains(path.to_string_lossy().as_ref()), "{explicit}");
    drop(base);
}

/// A `pDFPreset` in square brackets names the built-in preset of the name inside them, and a name
/// that is not a preset either way is refused.
#[test]
fn a_bracketed_pdf_preset_names_the_built_in_preset() {
    let base = folder("brackets");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let d = quoted(&dir);
    logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var dir = {d}, d = app.documents.add(DocumentColorSpace.RGB, 200, 100);\n\
             vc.run('shape.rectangle', {{x: 10, y: 10, width: 50, height: 20}});\n\
             var o = new PDFSaveOptions(); o.pDFPreset = '[Smallest File Size]'; d.saveAs(new File(dir + '/small.pdf'), o);\n\
             o.pDFPreset = '[Illustrator Default]'; d.saveAs(new File(dir + '/default.pdf'), o);\n\
             o.pDFPreset = '[PDF/X-4:2008]'; d.saveAs(new File(dir + '/x4.pdf'), o);"
        ),
    );
    let small = std::fs::read(dir.join("small.pdf")).unwrap();
    assert!(String::from_utf8_lossy(&small[..200.min(small.len())]).contains("/Linearized 1"), "Smallest File Size writes a linearized file");
    assert!(dir.join("default.pdf").is_file());
    let x4 = String::from_utf8_lossy(&std::fs::read(dir.join("x4.pdf")).unwrap()).into_owned();
    assert!(x4.contains("PDF/X-4"), "the PDF/X-4 preset writes a PDF/X-4 file");
    for bad in ["[Nope]", "[Basic Default]", "[Ilustrator Default]"] {
        let e = failure(
            &mut s,
            &base,
            &format!("Folder.userData; var o = new PDFSaveOptions(); o.pDFPreset = '{bad}'; app.activeDocument.saveAs(new File({d} + '/n.pdf'), o);"),
        );
        assert!(e.contains("unknown PDF preset"), "{bad}: {e}");
    }
}

/// A number given as `artboardRange` is read as `String(number)` reads it.
#[test]
fn a_number_artboard_range_names_that_artboard() {
    let base = folder("rangenumber");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let d = quoted(&dir);
    logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var dir = {d}, d = app.documents.add(DocumentColorSpace.RGB, 200, 100);\n\
             vc.run('artboard.new', {{x: 300, y: 0, width: 60, height: 80}});\n\
             var o = new PDFSaveOptions(); o.artboardRange = 2; d.saveAs(new File(dir + '/two.pdf'), o);"
        ),
    );
    let pdf = vectorcraft_pdf::import(&std::fs::read(dir.join("two.pdf")).unwrap()).unwrap();
    assert_eq!(pdf.artboards.len(), 1, "one page");
    let r = pdf.artboards[0].rect;
    assert!((r.width() - 60.0).abs() < 0.01 && (r.height() - 80.0).abs() < 0.01, "the second artboard: {r:?}");
}

/// With `saveMultipleArtboards`, a `.ai` or EPS save also writes a file for each artboard of
/// `artboardRange`; without it the range is not used, and only a value that is not written as a
/// range throws.
#[test]
fn save_multiple_artboards_writes_a_file_per_artboard() {
    let base = folder("multiple");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let d = quoted(&dir);
    let names = |sub: &str| {
        let mut v: Vec<String> = std::fs::read_dir(dir.join(sub)).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    };
    logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var dir = {d}, d = app.documents.add(DocumentColorSpace.RGB, 200, 100);\n\
             vc.run('artboard.new', {{x: 300, y: 0, width: 60, height: 80}});\n\
             vc.run('shape.rectangle', {{x: 10, y: 10, width: 50, height: 20}});\n\
             var names = ['ai', 'eps', 'aione', 'epsone', 'aioff'];\n\
             for (var i = 0; i < names.length; i++) new Folder(dir + '/' + names[i]).create();\n\
             var a = new IllustratorSaveOptions(); a.saveMultipleArtboards = true; d.saveAs(new File(dir + '/ai/a.ai'), a);\n\
             var e = new EPSSaveOptions(); e.saveMultipleArtboards = true; d.saveAs(new File(dir + '/eps/a.eps'), e);\n\
             a.artboardRange = '2'; d.saveAs(new File(dir + '/aione/a.ai'), a);\n\
             e.artboardRange = 2; d.saveAs(new File(dir + '/epsone/a.eps'), e);\n\
             a.saveMultipleArtboards = false; d.saveAs(new File(dir + '/aioff/a.ai'), a);"
        ),
    );
    assert_eq!(names("ai"), ["a-Artboard-1.ai", "a-Artboard-2.ai", "a.ai"], "the file and one for each of the two artboards");
    assert_eq!(names("eps"), ["a.eps", "a_Artboard-1.eps", "a_Artboard-2.eps"], "the central file and one for each of the two artboards");
    assert_eq!(names("aione"), ["a-Artboard-2.ai", "a.ai"], "the file and one for artboard 2");
    assert_eq!(names("epsone"), ["a.eps"], "one artboard: its file alone");
    let eps = String::from_utf8_lossy(&std::fs::read(dir.join("epsone/a.eps")).unwrap()).into_owned();
    let bbox = eps.lines().find(|l| l.starts_with("%%BoundingBox:")).unwrap_or_default();
    assert_eq!(bbox.split_whitespace().skip(1).collect::<Vec<_>>(), ["0", "0", "60", "80"], "the file holds artboard 2: {bbox}");
    assert_eq!(names("aioff"), ["a.ai"], "without saveMultipleArtboards the range is not used");
    logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var a = new IllustratorSaveOptions(); a.artboardRange = 3; \
             app.activeDocument.saveAs(new File({d} + '/aioff/c.ai'), a);"
        ),
    );
    assert!(dir.join("aioff/c.ai").is_file(), "a range past the document's artboards is not used and does not stop the save");
    for bad in ["'abc'", "'0-'", "'3-1'", "'-'", "','", "' , '", "-1", "2.5", "0"] {
        let e = failure(
            &mut s,
            &base,
            &format!(
                "Folder.userData; var a = new IllustratorSaveOptions(); a.artboardRange = {bad}; \
                 app.activeDocument.saveAs(new File({d} + '/aioff/b.ai'), a);"
            ),
        );
        assert!(e.contains("range"), "{bad}: {e}");
    }
    assert!(!dir.join("aioff/b.ai").exists(), "a bad range writes nothing");
}
