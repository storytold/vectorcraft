//! Commands that write another kind of file than the drawing, to the path of an open document's own file:
//! the version that the app read or wrote is replaced, and one that another program wrote is kept.

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_testkit::TempDir;
use vectorcraft_testkit::fixtures::{Fixture, exec};

use super::lossy_exports::{files_under, last_file, session as session_with_assets};
use crate::*;

/// What another program writes over a file.
const THEIRS: &[u8] = b"another program's version";

/// Saves the document at `owner` as `own`, whatever extension that has, and brings the first document to the front.
fn save_as(s: &mut Session, owner: usize, own: &Path) {
    exec(s, "document.activate", json!({"index": owner}));
    exec(s, "document.save", json!({"path": own, "format": "vectorcraft"}));
    exec(s, "document.activate", json!({"index": 0}));
}

/// Whether the file of the document at `owner` is another version than the document knows.
fn is_changed(s: &Session, owner: usize) -> bool {
    s.documents()[owner].own_file().expect("the version of the file is known").changed()
}

/// A command that writes one file, the key of its path, the extension of the file and the other params.
type Writer = (&'static str, &'static str, &'static str, Value);

/// A session with something for each command of the table below to write, and that table.
fn data_files(dir: &Path) -> (Session, Vec<Writer>) {
    let mut s = Fixture::Multi.session();
    for (id, params) in [
        ("document.exportPresets.save", json!({"name": "P", "settings": {"formats": [{"format": "svg"}]}})),
        ("imageTrace.presets.save", json!({"name": "P"})),
        ("flattener.presets.save", json!({"name": "P"})),
        ("pdf.preset.save", json!({"name": "P"})),
        ("print.presets.save", json!({"name": "P"})),
        ("perspective.presets.save", json!({"name": "P"})),
        ("variable.define", json!({"name": "Title", "kind": "text"})),
        ("dataset.new", json!({"name": "Row", "values": {"Title": "One"}})),
        ("library.create", json!({"name": "Library"})),
        ("material.new", json!({"name": "Material"})),
        ("type.compositeFonts.set", json!({"fonts": [{"name": "Set", "parts": {"kanji": {"font": "Source Sans 3"}}}]})),
        ("type.mojikumiSets.set", json!({"sets": [{"name": "Editorial", "base": "none"}]})),
        ("shape.rectangle", json!({"x": 40, "y": 10, "width": 20, "height": 20})),
        ("symbol.new", json!({"name": "Symbol"})),
    ] {
        exec(&mut s, id, params);
    }
    let picture = dir.join("artboard.png");
    exec(&mut s, "document.export", json!({"path": picture}));
    let image = exec(&mut s, "file.place", json!({"path": picture, "link": false}))["ids"][0].clone();
    let table = vec![
        ("brush.saveLibrary", "path", "svg", json!({})),
        ("dataset.export", "path", "csv", json!({})),
        ("document.compare", "diffPath", "png", json!({"path": picture})),
        ("document.exportForWeb.saveColorTable", "path", "act", json!({"format": "gif"})),
        ("document.exportPresets.export", "path", "json", json!({})),
        ("file.info.saveTemplate", "path", "xmp", json!({})),
        ("flattener.presets.export", "path", "json", json!({})),
        ("graphicStyle.saveLibrary", "path", "svg", json!({})),
        ("imageTrace.presets.export", "path", "json", json!({})),
        ("library.export", "path", "json", json!({})),
        ("links.unembed", "path", "png", json!({"id": image})),
        ("material.export", "path", "png", json!({"name": "Material"})),
        ("pdf.preset.export", "path", "json", json!({})),
        ("perspective.presets.export", "path", "json", json!({})),
        ("prefs.export", "path", "json", json!({})),
        ("print.presets.export", "path", "json", json!({})),
        ("swatch.library.save", "path", "gpl", json!({})),
        ("symbol.saveLibrary", "path", "svg", json!({})),
        ("type.compositeFonts.export", "path", "json", json!({})),
        ("type.mojikumiSets.export", "path", "mjk", json!({})),
        ("variable.saveLibrary", "path", "xml", json!({})),
        ("view.proofSetup.save", "path", "json", json!({})),
    ];
    (s, table)
}

/// The file of the document in front and that of another open one.
#[test]
fn a_data_file_keeps_another_programs_version_of_an_open_document() {
    for owner in [0, 1] {
        let dir = TempDir::new("own-file-data");
        let (mut s, table) = data_files(&dir);
        exec(&mut s, "file.new", json!({"width": 50, "height": 50}));
        for (id, key, ext, mut params) in table {
            let own = dir.join(format!("{id}.{ext}"));
            params[key] = json!(own);
            save_as(&mut s, owner, &own);
            let saved = std::fs::read(&own).unwrap();

            std::fs::write(&own, THEIRS).unwrap();
            let refused = s.execute(id, &params);
            assert!(matches!(refused, Err(EngineError::ChangedOnDisk)), "{id}, document {owner}: {refused:?}");
            assert_eq!(std::fs::read(&own).unwrap(), THEIRS, "{id}, document {owner}");

            // The version that the document knows is replaced, and the document knows the new one.
            std::fs::write(&own, &saved).unwrap();
            exec(&mut s, id, params);
            assert_ne!(std::fs::read(&own).unwrap(), saved, "{id}, document {owner}");
            assert!(!is_changed(&s, owner), "{id}, document {owner}");
            let contents = s.documents()[owner].data_file_contents();
            assert!(contents == std::fs::read(&own).ok(), "{id}, document {owner}: the file is known to hold no drawing");
            if id == "links.unembed" {
                // The image is linked to the file now.
                exec(&mut s, "edit.undo", json!({}));
            }
            save_as(&mut s, owner, &own);
        }
    }
}

/// An export that names its files itself compares them all before it writes the first one, so that the refusal
/// of the last one leaves no other file.
#[test]
fn an_export_of_several_files_keeps_another_programs_version_of_an_open_document() {
    let rows = json!([{"format": "svg"}, {"format": "png", "suffix": ""}]);
    for (id, mut params) in [
        ("document.exportForScreens", json!({"formats": rows})),
        ("assets.export", json!({"formats": rows})),
        ("file.package", json!({"name": "package"})),
    ] {
        let dir = TempDir::new("own-file-exports");
        let out = dir.join("out");
        std::fs::create_dir(&out).unwrap();
        params["folder"] = json!(out);
        let mut s = session_with_assets();
        exec(&mut s, "document.save", json!({"path": dir.join("poster.vectorcraft")}));
        let reply = exec(&mut s, id, params.clone());
        // A package gives the names of its files without their folder.
        let own = if id == "file.package" { out.join("package").join("poster.vectorcraft") } else { last_file(&reply) };
        let written = files_under(&out).len();
        assert!(written > 1 && own.starts_with(&out), "{id}: {written} files, the last one {}", own.display());

        std::fs::remove_dir_all(&out).unwrap();
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        exec(&mut s, "file.new", json!({"width": 50, "height": 50}));
        save_as(&mut s, 1, &own);
        let saved = std::fs::read(&own).unwrap();
        std::fs::write(&own, THEIRS).unwrap();
        let refused = s.execute(id, &params);
        assert!(matches!(refused, Err(EngineError::ChangedOnDisk)), "{id}: {refused:?}");
        assert_eq!(files_under(&out), [own.as_path()], "{id}: nothing is written before the check");
        assert_eq!(std::fs::read(&own).unwrap(), THEIRS, "{id}");

        std::fs::write(&own, &saved).unwrap();
        exec(&mut s, id, params.clone());
        assert_eq!(files_under(&out).len(), written, "{id}");
        assert_ne!(std::fs::read(&own).unwrap(), saved, "{id}");
        assert!(!is_changed(&s, 1), "{id}");

        // The app asks about files that are there, and the file of the document is missing.
        save_as(&mut s, 1, &own);
        std::fs::remove_dir_all(&out).unwrap();
        std::fs::create_dir(&out).unwrap();
        s.replace_check = Some(Arc::new(|path| Path::new(path).exists()));
        exec(&mut s, id, params);
        assert_eq!(files_under(&out).len(), written, "{id}");
        assert!(!is_changed(&s, 1), "{id}: the document knows the new file");
    }
}

/// Two documents whose files are hard links to one file, and a package that replaces one of the links: the document
/// of that link knows the new version, and the other one still knows its file, whichever of them was opened first.
#[test]
fn a_package_over_one_hard_link_keeps_the_version_known_of_the_other() {
    for first_is_replaced in [true, false] {
        let dir = TempDir::new("own-file-hard-links");
        let out = dir.join("out");
        let replaced = out.join("package").join("poster.vectorcraft");
        let other = dir.join("other.vectorcraft");
        std::fs::create_dir_all(replaced.parent().unwrap()).unwrap();
        let mut s = session_with_assets();
        exec(&mut s, "document.save", json!({"path": dir.join("poster.vectorcraft")}));

        let (first, second) = if first_is_replaced { (&replaced, &other) } else { (&other, &replaced) };
        exec(&mut s, "file.new", json!({"width": 50, "height": 50}));
        save_as(&mut s, 1, first);
        std::fs::hard_link(first, second).unwrap();
        exec(&mut s, "document.open", json!({"path": second}));
        exec(&mut s, "document.activate", json!({"index": 0}));
        assert_eq!(s.documents().len(), 3, "both links are open beside the poster");
        assert_eq!([1, 2].map(|owner| is_changed(&s, owner)), [false, false], "first replaced: {first_is_replaced}");
        let saved = std::fs::read(&other).unwrap();

        exec(&mut s, "file.package", json!({"name": "package", "folder": out}));
        assert_ne!(std::fs::read(&replaced).unwrap(), saved, "first replaced: {first_is_replaced}");
        assert_eq!(std::fs::read(&other).unwrap(), saved, "first replaced: {first_is_replaced}");
        assert_eq!([1, 2].map(|owner| is_changed(&s, owner)), [false, false], "first replaced: {first_is_replaced}");
    }
}

/// Two documents of one file, one of which saved it after the other one had read it: the file holds a version of the
/// app, and both documents know the one that is written over it.
#[test]
fn a_data_file_replaces_the_version_that_one_document_of_the_file_knows() {
    let dir = TempDir::new("own-file-shared");
    let own = dir.join("drawing.vectorcraft");
    let mut s = Fixture::Single.session();
    save_as(&mut s, 0, &own);
    exec(&mut s, "document.open", json!({"path": own}));
    assert_eq!(s.documents().len(), 2, "the file is open twice");
    exec(&mut s, "shape.rectangle", json!({"x": 1, "y": 2, "width": 3, "height": 4}));
    exec(&mut s, "document.save", json!({}));
    assert_eq!([0, 1].map(|owner| is_changed(&s, owner)), [true, false]);

    let saved = std::fs::read(&own).unwrap();
    exec(&mut s, "prefs.export", json!({"path": own}));
    assert_ne!(std::fs::read(&own).unwrap(), saved);
    assert_eq!([0, 1].map(|owner| is_changed(&s, owner)), [false, false]);

    std::fs::write(&own, THEIRS).unwrap();
    let refused = s.execute("prefs.export", &json!({"path": own}));
    assert!(matches!(refused, Err(EngineError::ChangedOnDisk)), "{refused:?}");
    assert_eq!(std::fs::read(&own).unwrap(), THEIRS);
}

/// The contents of a data file over the document's file are given until another program writes the file, or the
/// document is saved or read again.
#[test]
fn a_data_file_is_given_until_the_file_has_a_later_version() {
    let dir = TempDir::new("own-file-later-version");
    let own = dir.join("drawing.vectorcraft");
    let mut s = Fixture::Single.session();
    save_as(&mut s, 0, &own);
    let saved = std::fs::read(&own).unwrap();
    assert!(s.documents()[0].data_file_contents().is_none(), "the file holds the drawing");
    for later in ["document.save", "file.revert"] {
        exec(&mut s, "prefs.export", json!({"path": own}));
        let data = std::fs::read(&own).unwrap();
        assert!(s.documents()[0].data_file_contents().as_ref() == Some(&data), "{later}");
        std::fs::write(&own, THEIRS).unwrap();
        assert!(s.documents()[0].data_file_contents().is_none(), "{later}: another program's version");

        // A revert needs a change and a drawing to read.
        exec(&mut s, "shape.rectangle", json!({"x": 1, "y": 2, "width": 3, "height": 4}));
        std::fs::write(&own, if later == "file.revert" { &saved } else { &data }).unwrap();
        exec(&mut s, later, json!({}));
        assert!(s.documents()[0].data_file_contents().is_none(), "{later}");
        // The same bytes in the file again are no data file that the document knows.
        std::fs::write(&own, &data).unwrap();
        assert!(s.documents()[0].data_file_contents().is_none(), "{later}: the same bytes again");
        std::fs::write(&own, &saved).unwrap();
        save_as(&mut s, 0, &dir.join(format!("{later}.vectorcraft")));
        save_as(&mut s, 0, &own);
    }
}
