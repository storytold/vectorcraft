//! Saving, exporting and opening documents from a script: `Document.saveAs`, `Document.exportFile`,
//! `app.open`, their option classes and `app.userInteractionLevel`, and the file grants each path
//! goes through.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::*;

include!("support/script_save_open.rs");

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
    let make_read_only = |paths: &[&str], _: &[usize]| {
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
