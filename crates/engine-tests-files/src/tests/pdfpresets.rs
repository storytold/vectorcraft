//! Edit → PDF Presets: built-in presets are read-only, saved ones apply wherever a preset is named,
//! and presets files round-trip.

use serde_json::{Value, json};

use crate::Session;
use crate::cmd::fileio::pdf::{find_preset, listed_name};
use vectorcraft_pdf::{APP, default_preset_name};

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap();
    s
}

fn names(s: &mut Session) -> Vec<String> {
    let v = s.execute("pdf.preset.list", &json!({})).unwrap();
    v["presets"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect()
}

fn pdf(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()
}

fn is_bad_params(r: crate::Result<Value>) -> bool {
    matches!(r, Err(crate::EngineError::BadParams { .. }))
}

#[test]
fn built_in_presets_are_listed_and_read_only() {
    let mut s = session();
    let v = s.execute("pdf.preset.list", &json!({})).unwrap();
    let rows = v["presets"].as_array().unwrap();
    let default = default_preset_name(APP);
    assert_eq!(rows[0]["name"], default);
    assert!(rows.iter().all(|r| r["builtIn"] == true && !r["description"].as_str().unwrap().is_empty()));
    let row = |n: &str| rows.iter().find(|r| r["name"] == n).unwrap_or_else(|| panic!("{n}"));
    for n in ["High Quality Print", "Press Quality", "Smallest File Size", "PDF/X-1a:2001", "PDF/X-3:2002", "PDF/X-4:2010"] {
        assert_eq!(row(n)["builtIn"], true);
    }
    assert!(rows.iter().all(|r| r["supported"] == true), "every built-in standard is written");
    assert_eq!(row(&default)["settings"]["preserveEditing"], true);
    // Read-only: neither changed nor deleted, in any case.
    assert!(is_bad_params(s.execute("pdf.preset.save", &json!({"name": "press quality", "compatibility": "1.4"}))));
    assert!(is_bad_params(s.execute("pdf.preset.save", &json!({"name": "default"}))));
    assert!(is_bad_params(s.execute("pdf.preset.delete", &json!({"name": "Smallest File Size"}))));
    assert_eq!(names(&mut s).len(), 7);
    // Built-in presets apply as named.
    let v = s.execute("document.pdfSettings", &json!({"preset": "Smallest File Size"})).unwrap();
    assert_eq!((&v["settings"]["fastWebView"], &v["changed"]), (&json!(true), &json!([])), "{v}");
    let pdf = s.execute("document.exportPdf", &json!({"preset": "PDF/X-4:2010"})).unwrap();
    assert!(pdf["dataBase64"].is_string(), "PDF/X is written");
}

#[test]
fn saved_presets_apply_wherever_a_preset_is_named() {
    let mut s = session();
    let r = s
        .execute("pdf.preset.save", &json!({"name": "Web", "preset": "Smallest File Size", "compatibility": "1.5", "description": "For the site"}))
        .unwrap();
    assert_eq!((&r["name"], &r["created"]), (&json!("Web"), &json!(true)));
    assert_eq!(names(&mut s).last().map(String::as_str), Some("Web"));
    // document.exportPdf, document.export, serialize and pdfSettings take it.
    let v = s.execute("document.exportPdf", &json!({"preset": "web"})).unwrap();
    assert!(pdf(&v).starts_with(b"%PDF-1.5"), "the preset's compatibility");
    assert!(String::from_utf8_lossy(&pdf(&v)).contains("/Linearized 1"), "the preset's fast web view: {v}");
    let v = s.execute("document.export", &json!({"format": "pdf", "preset": "Web"})).unwrap();
    assert!(pdf(&v).starts_with(b"%PDF-1.5"));
    let v = s.execute("document.serialize", &json!({"format": "pdf", "preset": "Web", "compatibility": "1.6"})).unwrap();
    assert!(pdf(&v).starts_with(b"%PDF-1.6"), "options apply over it");
    let v = s.execute("document.pdfSettings", &json!({"preset": "Web", "thumbnails": true})).unwrap();
    assert_eq!(v["changed"], json!([{"option": "thumbnails", "value": true}]), "{v}");
    assert!(v["presets"].as_array().unwrap().contains(&json!("Web")));
    // Saving it again changes it from its own settings; it can be renamed but not to a taken name.
    let r = s.execute("pdf.preset.save", &json!({"name": "Web", "thumbnails": true})).unwrap();
    assert_eq!((&r["created"], &r["settings"]["compatibility"], &r["settings"]["thumbnails"]), (&json!(false), &json!("1.5"), &json!(true)));
    assert!(is_bad_params(s.execute("pdf.preset.save", &json!({"name": "Web", "newName": "Press Quality"}))));
    assert_eq!(s.execute("pdf.preset.save", &json!({"name": "Web", "newName": "Site"})).unwrap()["name"], "Site");
    assert_eq!(s.prefs.pdf_presets[0].description, "For the site", "kept");
    // Passwords are never stored; new presets get a free name.
    s.execute("pdf.preset.save", &json!({"name": "Locked", "security": {"openPassword": "x"}})).unwrap();
    assert!(s.prefs.pdf_presets[1].settings.security.open_password.is_empty());
    assert_eq!(s.execute("pdf.preset.save", &json!({})).unwrap()["name"], "PDF Preset 1");
    assert_eq!(s.execute("pdf.preset.delete", &json!({"name": "locked"})).unwrap()["deleted"], "Locked");
    assert!(is_bad_params(s.execute("document.exportPdf", &json!({"preset": "Locked"}))), "deleted");
}

/// A list of the presets finds the one that a name stands for as the export finds it: in any case, with spaces around the
/// name, and `default` for the app default.
#[test]
fn a_list_of_presets_finds_the_preset_the_export_finds() {
    let mut s = session();
    for name in ["Web", "Web 2", "Café Web"] {
        s.execute("pdf.preset.save", &json!({"name": name})).unwrap();
    }
    let default = default_preset_name(APP);
    let names = names(&mut s);
    for (given, listed) in [
        ("Press Quality", Some("Press Quality")),
        ("press quality", Some("Press Quality")),
        ("  PRESS QUALITY ", Some("Press Quality")),
        ("pdf/x-4:2010", Some("PDF/X-4:2010")),
        ("default", Some(default.as_str())),
        (" Default ", Some(default.as_str())),
        ("web", Some("Web")),
        ("WEB 2", Some("Web 2")),
        ("cafÉ web", None),
        ("café WEB", Some("Café Web")),
        ("We b", None),
        ("Web 3", None),
        ("", None),
        ("  ", None),
    ] {
        assert_eq!(listed_name(given, &names), listed, "{given:?}");
        assert_eq!(find_preset(given, &s.prefs.pdf_presets).map(|p| p.name).as_deref(), listed, "{given:?} in the export");
    }
    assert_eq!(listed_name("Web", &[]), None, "no presets");
}

#[test]
fn presets_export_and_import_round_trip() {
    let mut s = session();
    s.execute("pdf.preset.save", &json!({"name": "Proof", "preset": "High Quality Print", "marks": {"trim": true}})).unwrap();
    let saved = s.prefs.pdf_presets.clone();
    let data = s.execute("pdf.preset.export", &json!({"names": ["Proof", "Press Quality"]})).unwrap();
    assert_eq!(data["count"], 2);
    let text = data["data"].as_str().unwrap().to_string();
    s.execute("pdf.preset.delete", &json!({"name": "Proof"})).unwrap();
    let r = s.execute("pdf.preset.import", &json!({"data": text})).unwrap();
    assert_eq!(r["imported"], json!(["Proof", "Press Quality 2"]), "a built-in name gets a number");
    assert_eq!(s.prefs.pdf_presets[0], saved[0], "the same preset comes back");
    let press = vectorcraft_pdf::builtin_preset("Press Quality", APP).unwrap();
    assert_eq!(s.prefs.pdf_presets[1].settings, press.settings);
    // replace: saved presets of the same names are overwritten.
    let r = s.execute("pdf.preset.import", &json!({"data": text, "replace": true})).unwrap();
    assert_eq!(r["imported"], json!(["Proof", "Press Quality 3"]));
    assert_eq!(s.prefs.pdf_presets.len(), 3);
    // Through a file, and every saved preset by default.
    let path = std::env::temp_dir().join(format!("vc-pdfpresets-{}.vcpdfpresets", std::process::id())).to_string_lossy().to_string();
    assert_eq!(s.execute("pdf.preset.export", &json!({"path": path})).unwrap()["count"], 3);
    let mut t = session();
    assert_eq!(t.execute("pdf.preset.import", &json!({"path": path})).unwrap()["imported"].as_array().unwrap().len(), 3);
    assert_eq!(t.prefs.pdf_presets, s.prefs.pdf_presets);
    let _ = std::fs::remove_file(&path);
    // Not a presets file, or values out of range: refused, nothing added.
    for bad in [
        json!({"data": "{}"}),
        json!({"data": "{\"format\": \"vcflattener\", \"presets\": []}"}),
        json!({"data": "{\"format\": \"vcpdfpresets\", \"presets\": [{\"name\": \"X\", \"settings\": {\"marks\": {\"weight\": 99}}}]}"}),
        json!({"dataBase64": "!!"}),
        json!({}),
    ] {
        assert!(is_bad_params(t.execute("pdf.preset.import", &bad)), "{bad}");
    }
    assert_eq!(t.prefs.pdf_presets.len(), 3);
    assert!(is_bad_params(Session::new().execute("pdf.preset.export", &json!({}))), "nothing saved to export");
}

/// `longPagesInPoints` is on by default: a 10 m page exported without options is written in
/// points and reopens at 10 m. Turned off, it is saved with a preset, comes back through a presets
/// file and the preferences, shows in `document.pdfSettings`, and the page exported with it has a
/// `UserUnit` and reopens at 10 m. A value that isn't a boolean is refused.
#[test]
fn long_pages_in_points_round_trips_through_presets_and_reopens_at_full_size() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 28_346.456_692_913_386, "height": 2_834.645_669_291_338_5})).unwrap();
    let reopened = |bytes: &[u8]| {
        let mut o = Session::new();
        o.execute("document.open", &json!({"name": "banner.pdf", "dataBase64": vectorcraft_format::base64_encode(bytes)})).unwrap();
        let rect = o.doc().unwrap().doc.artboards[0].rect;
        assert!((rect.width() - 28_346.46).abs() < 0.01 && (rect.height() - 2_834.65).abs() < 0.01, "{rect:?}");
    };
    let warned = |v: &Value, end: &str| v["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().ends_with(end));
    // By default the page is written in points.
    assert_eq!(s.execute("document.pdfSettings", &json!({})).unwrap()["settings"]["longPagesInPoints"], json!(true));
    let v = s.execute("document.exportPdf", &json!({"preserveEditing": false})).unwrap();
    let bytes = pdf(&v);
    assert!(!String::from_utf8_lossy(&bytes).contains("/UserUnit"));
    assert!(warned(&v, "written without a UserUnit, in points, and apps that keep to the limit cut the page to 200 in"), "{v}");
    reopened(&bytes);
    // Off in a preset.
    s.execute("pdf.preset.save", &json!({"name": "Banner", "longPagesInPoints": false, "preserveEditing": false})).unwrap();
    assert!(!s.prefs.pdf_presets[0].settings.long_pages_in_points);
    let back: crate::Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
    assert_eq!(back.pdf_presets, s.prefs.pdf_presets);
    let text = s.execute("pdf.preset.export", &json!({"names": ["Banner"]})).unwrap()["data"].as_str().unwrap().to_string();
    let mut t = session();
    t.execute("pdf.preset.import", &json!({"data": text})).unwrap();
    assert_eq!(t.prefs.pdf_presets, s.prefs.pdf_presets);
    let v = s.execute("document.pdfSettings", &json!({"longPagesInPoints": false})).unwrap();
    assert_eq!(
        (&v["settings"]["longPagesInPoints"], &v["changed"]),
        (&json!(false), &json!([{"option": "longPagesInPoints", "value": false}])),
        "{v}"
    );
    // The preset writes the page with a `UserUnit`; the file reopens at 10 m.
    let v = s.execute("document.exportPdf", &json!({"preset": "Banner"})).unwrap();
    let bytes = pdf(&v);
    assert!(String::from_utf8_lossy(&bytes).contains("/UserUnit 1.969"));
    assert!(
        warned(
            &v,
            "it is written with a UserUnit of 1.969, so apps that ignore UserUnit show it that many times smaller: turn on Write pages longer than 200 in at full size in points"
        ),
        "{v}"
    );
    reopened(&bytes);
    for bad in [json!("yes"), json!(1)] {
        assert!(is_bad_params(s.execute("document.exportPdf", &json!({"longPagesInPoints": bad}))), "{bad}");
        assert!(is_bad_params(s.execute("pdf.preset.save", &json!({"name": "Bad", "longPagesInPoints": bad}))), "{bad}");
    }
}

#[test]
fn saved_presets_persist_with_the_preferences() {
    let mut s = session();
    s.execute("pdf.preset.save", &json!({"name": "Kept", "compatibility": "1.4"})).unwrap();
    let back: crate::Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
    assert_eq!(back.pdf_presets, s.prefs.pdf_presets);
    // Resetting the preferences keeps them (a library, not a preference).
    s.execute("prefs.reset", &json!({})).unwrap();
    assert_eq!(s.prefs.pdf_presets.len(), 1);
    // Preferences saved before PDF presets existed still load.
    let old: crate::Prefs = serde_json::from_value(json!({"keyboardIncrement": 2.0})).unwrap();
    assert!(old.pdf_presets.is_empty());
}

/// The export presets' revision grows with each change to the saved PDF or flattener presets, also one a later change
/// undoes, and stays for a save or import that leaves them as they were and for a refused command.
#[test]
fn export_presets_revision_counts_every_change() {
    let mut s = session();
    let changes = |s: &mut Session, id: &str, p: Value| {
        let before = s.export_presets_revision();
        s.execute(id, &p).unwrap();
        s.export_presets_revision() - before
    };
    for (save, delete, import, export, first, other) in [
        (
            "pdf.preset.save",
            "pdf.preset.delete",
            "pdf.preset.import",
            "pdf.preset.export",
            json!({"name": "Mine", "thumbnails": false}),
            json!({"name": "Mine", "thumbnails": true}),
        ),
        (
            "flattener.presets.save",
            "flattener.presets.delete",
            "flattener.presets.import",
            "flattener.presets.export",
            json!({"name": "Mine", "lineArtPpi": 1200}),
            json!({"name": "Mine", "lineArtPpi": 600}),
        ),
    ] {
        assert_eq!(changes(&mut s, save, first.clone()), 1, "{save} makes a preset");
        assert_eq!(changes(&mut s, save, first.clone()), 0, "{save} with the same settings");
        assert_eq!(changes(&mut s, save, other.clone()), 1, "{save} changes it");
        assert_eq!(changes(&mut s, save, first.clone()), 1, "{save} changes it back");
        let text = s.execute(export, &json!({"names": ["Mine"]})).unwrap()["data"].as_str().unwrap().to_string();
        assert_eq!(changes(&mut s, import, json!({"data": text, "replace": true})), 0, "{import} of the same preset");
        // A file that names the preset twice: changed first, then as it was.
        s.execute(save, &other).unwrap();
        let changed = s.execute(export, &json!({"names": ["Mine"]})).unwrap()["data"].as_str().unwrap().to_string();
        s.execute(save, &first).unwrap();
        let mut twice: Value = serde_json::from_str(&changed).unwrap();
        let restored: Value = serde_json::from_str(&text).unwrap();
        twice["presets"].as_array_mut().unwrap().push(restored["presets"][0].clone());
        assert_eq!(changes(&mut s, import, json!({"data": twice.to_string(), "replace": true})), 1, "{import} that changes it and restores it");
        assert_eq!(changes(&mut s, import, json!({"data": text})), 1, "{import} adds a numbered copy");
        let before = s.export_presets_revision();
        // Without the empty name, these settings would change the preset.
        let mut unnamed = other.clone();
        unnamed["newName"] = json!("");
        let error = s.execute(save, &unnamed).unwrap_err().to_string();
        assert_eq!(error, format!("invalid parameters for `{save}`: `newName` is empty"));
        assert_eq!(s.export_presets_revision(), before, "a refused {save}");
        assert_eq!(changes(&mut s, save, first.clone()), 0, "a refused {save} leaves the preset as it was");
        assert_eq!(changes(&mut s, delete, json!({"name": "Mine"})), 1, "{delete}");
    }
    // Replacing the preferences counts only when their presets differ.
    let before = s.export_presets_revision();
    s.apply_prefs(s.prefs.clone());
    assert_eq!(s.export_presets_revision(), before, "the same presets");
    let mut prefs = s.prefs.clone();
    prefs.pdf_presets.clear();
    s.apply_prefs(prefs);
    assert_eq!(s.export_presets_revision(), before + 1, "the PDF presets replaced");
    let mut prefs = s.prefs.clone();
    prefs.flattener_presets.clear();
    s.apply_prefs(prefs);
    assert_eq!(s.export_presets_revision(), before + 2, "the flattener presets replaced");
}
