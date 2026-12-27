//! The fonts in the Fonts folder next to a document (`document.open`'s `loadDocumentFonts`,
//! `text.useDocumentFonts`, `text.documentFonts`): used from there while a document that needs them
//! is open, and released with the last one.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::documentfonts::{SearchClock, set_search_clock};
use vectorcraft_engine::cmd::findfiles::real_path;
use vectorcraft_testkit::TempDir;
use vectorcraft_text::{FontDb, test_fonts::named_copy};

/// A font named `family`, Regular. Its glyphs are Inter's, so type set in it is wider than in the
/// font that stands in for a missing one.
fn font(family: &str, version: &str) -> Vec<u8> {
    named_copy(true, (family, "Regular", version, &format!("{}-Regular", family.replace(' ', "")))).unwrap()
}

/// A package: a folder with a document whose type is set in `family`, and a Fonts folder with
/// `files`. The folder's real path, as replies give it, and the document's. The clock of the
/// thread's font searches stands still, so a busy machine doesn't cut them short.
fn package(dir: &Path, name: &str, family: &str, files: &[(&str, &[u8])]) -> (PathBuf, PathBuf) {
    set_search_clock(SearchClock::Fixed(Duration::ZERO));
    std::fs::create_dir_all(dir.join(name).join("Fonts")).unwrap();
    let folder = real_path(dir.join(name)).unwrap();
    for (file, bytes) in files {
        std::fs::write(folder.join("Fonts").join(file), bytes).unwrap();
    }
    let doc = folder.join("doc.vectorcraft");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 40, "text": "minimum", "font": family, "size": 24})).unwrap();
    s.execute("document.save", &json!({"path": doc})).unwrap();
    (folder, doc)
}

fn open(s: &mut Session, doc: &Path) -> Value {
    s.execute("document.open", &json!({"path": doc, "loadDocumentFonts": true})).unwrap()
}

/// The status `text.fonts` gives `family` in the active document.
fn status(s: &mut Session, family: &str) -> String {
    let fonts = s.execute("text.fonts", &json!({})).unwrap();
    fonts.as_array().unwrap().iter().find(|f| f["family"] == family).unwrap()["status"].as_str().unwrap().to_string()
}

/// The files the active document's fonts are used from.
fn files(s: &mut Session) -> Vec<PathBuf> {
    let r = s.execute("text.documentFonts", &json!({})).unwrap();
    r["fonts"].as_array().unwrap().iter().map(|f| PathBuf::from(f["file"].as_str().unwrap())).collect()
}

/// The width of the active document's type as it is laid out.
fn type_width(s: &Session) -> f64 {
    let mut width = None;
    s.doc().unwrap().doc.walk(|n| {
        if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
            width = t.bounds().map(|b| b.width());
        }
    });
    width.unwrap()
}

/// Type set in `family` in a new document of `s`: is the font there?
fn available(s: &mut Session, family: &str) -> bool {
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("text.create", &json!({"x": 0, "y": 40, "text": "a", "font": family})).unwrap();
    let there = status(s, family) == "exact";
    s.execute("file.close", &json!({})).unwrap();
    there
}

/// Everything in `folder`, with the files' bytes.
fn contents(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = vec![];
    for entry in std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().path()) {
        if entry.is_dir() {
            out.extend(contents(&entry));
        } else {
            out.push((entry.clone(), std::fs::read(&entry).unwrap()));
        }
    }
    out.sort();
    out
}

#[test]
fn a_document_uses_the_fonts_next_to_it_from_open_to_close() {
    let family = "Beside Open Sans";
    let dir = TempDir::new("beside-open");
    let (folder, doc) = package(&dir, "pkg", family, &[("Open.ttf", &font(family, "Version 1.000"))]);
    let before = contents(&folder);
    let mut s = Session::new();
    // Off, as the preference is by default: the folder is not looked in.
    s.execute("document.open", &json!({"path": doc})).unwrap();
    assert_eq!(status(&mut s, family), "missing");
    assert_eq!(s.execute("text.documentFonts", &json!({})).unwrap(), json!({"fonts": [], "looked": false}));
    let stand_in = type_width(&s);
    s.execute("file.close", &json!({})).unwrap();

    s.execute("prefs.set", &json!({"key": "loadDocumentFonts", "value": true})).unwrap();
    let r = s.execute("document.open", &json!({"path": doc})).unwrap();
    let file = folder.join("Fonts").join("Open.ttf");
    assert_eq!(r["documentFonts"], json!([{"family": family, "style": "Regular", "file": file}]), "{r}");
    assert!(!r["warnings"].to_string().contains(family), "nothing to warn of: {r}");
    assert_eq!(status(&mut s, family), "exact");
    assert!(type_width(&s) > stand_in, "laid out in the font");
    assert!(!s.doc().unwrap().is_dirty());
    assert_eq!(contents(&folder), before, "nothing is written beside the document");

    // A call's own choice comes before the preference.
    s.execute("file.close", &json!({})).unwrap();
    assert!(!available(&mut s, family), "released with the document");
    s.execute("document.open", &json!({"path": doc, "loadDocumentFonts": false})).unwrap();
    assert_eq!(status(&mut s, family), "missing");
    let bad = s.execute("document.open", &json!({"path": doc, "loadDocumentFonts": "yes"}));
    assert!(bad.is_err_and(|e| e.to_string().contains("loadDocumentFonts must be true or false")));
}

#[test]
fn opening_records_a_search_only_for_an_available_fonts_folder() {
    let dir = TempDir::new("beside-unavailable");
    let (folder, doc) = package(&dir, "pkg", "Beside Unavailable Sans", &[]);
    let fonts = folder.join("Fonts");
    std::fs::remove_dir(&fonts).unwrap();
    let mut s = Session::new();
    open(&mut s, &doc);
    assert_eq!(s.execute("text.documentFonts", &json!({})).unwrap(), json!({"fonts": [], "looked": false}));

    std::fs::create_dir(&fonts).unwrap();
    s.execute("file.close", &json!({})).unwrap();
    open(&mut s, &doc);
    assert_eq!(s.execute("text.documentFonts", &json!({})).unwrap(), json!({"fonts": [], "looked": true}));

    std::fs::remove_dir(&fonts).unwrap();
    assert_eq!(s.execute("text.documentFonts", &json!({})).unwrap(), json!({"fonts": [], "looked": false}));
}

#[test]
fn an_open_document_takes_up_its_fonts_without_an_edit() {
    let family = "Beside Later Sans";
    let dir = TempDir::new("beside-later");
    let (folder, doc) = package(&dir, "pkg", family, &[("Later.ttf", &font(family, "Version 1.000"))]);
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": doc})).unwrap();
    let (stand_in, revision) = (type_width(&s), s.doc().unwrap().revision);
    let history = s.execute("document.inspect", &json!({})).unwrap()["history"].clone();
    let r = s.execute("text.useDocumentFonts", &json!({})).unwrap();
    assert_eq!(r["fonts"][0]["file"], json!(folder.join("Fonts").join("Later.ttf")), "{r}");
    assert_eq!((&r["notes"], r.get("warning")), (&json!([]), None));
    assert!(type_width(&s) > stand_in, "laid out again in the font");
    assert!(s.doc().unwrap().revision > revision, "the canvas redraws");
    assert!(!s.doc().unwrap().is_dirty());
    assert_eq!(s.execute("document.inspect", &json!({})).unwrap()["history"], history, "no undo step");

    // Again: the font it has is not loaded twice.
    let again = s.execute("text.useDocumentFonts", &json!({})).unwrap();
    assert_eq!((&again["fonts"], &again["notes"]), (&r["fonts"], &json!([])));

    // Saved in another folder, it keeps the font while it is open.
    let other = dir.join("elsewhere");
    std::fs::create_dir_all(&other).unwrap();
    s.execute("file.saveAs", &json!({"path": other.join("doc.vectorcraft")})).unwrap();
    assert_eq!(status(&mut s, family), "exact");
    assert_eq!(files(&mut s), [folder.join("Fonts").join("Later.ttf")]);
    assert_eq!(contents(&other).len(), 1, "the font is not copied along");
    // There is no Fonts folder next to it now.
    assert!(s.execute("text.useDocumentFonts", &json!({})).is_err_and(|e| e.to_string().contains("no Fonts folder")));
    s.execute("file.close", &json!({})).unwrap();
    assert!(!available(&mut s, family));
}

#[test]
fn a_font_two_documents_use_stays_until_both_close() {
    let family = "Beside Shared Sans";
    let dir = TempDir::new("beside-shared");
    let bytes = font(family, "Version 1.000");
    let (first_folder, first) = package(&dir, "first", family, &[("A.ttf", &bytes)]);
    let (second_folder, second) = package(&dir, "second", family, &[("B.ttf", &bytes)]);
    let second_file = second_folder.join("Fonts").join("B.ttf");
    // A document with no font of its own that uses the shared face.
    let (third_folder, third) = package(&dir, "third", family, &[]);
    std::fs::remove_dir(third_folder.join("Fonts")).unwrap();
    let mut s = Session::new();
    open(&mut s, &first);
    assert_eq!(files(&mut s), [first_folder.join("Fonts").join("A.ttf")]);
    open(&mut s, &second);
    assert_eq!(files(&mut s).as_slice(), std::slice::from_ref(&second_file));
    s.execute("file.close", &json!({"index": 0})).unwrap();
    assert_eq!(status(&mut s, family), "exact", "the second still uses it");
    assert_eq!(files(&mut s).as_slice(), std::slice::from_ref(&second_file));
    open(&mut s, &third);
    assert_eq!((status(&mut s, family), files(&mut s).len()), ("exact".to_string(), 0));
    s.execute("file.close", &json!({"index": 0})).unwrap();
    assert_eq!(status(&mut s, family), "exact", "the third keeps the font it is drawn in");
    assert_eq!(files(&mut s), [second_file]);
    s.execute("file.close", &json!({})).unwrap();
    assert!(!available(&mut s, family));
}

/// The document a batch places a file in keeps the font next to that file that its type is drawn in.
#[test]
fn a_batch_that_places_a_file_keeps_the_font_next_to_it() {
    let family = "Beside Batch Placed Sans";
    let dir = TempDir::new("beside-batch-placed");
    let (folder, _) = package(&dir, "pkg", family, &[("Placed.ttf", &font(family, "Version 1.000"))]);
    let mut s = Session::new();
    s.execute("prefs.set", &json!({"key": "loadDocumentFonts", "value": true})).unwrap();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let batch = json!({"folder": folder, "placeInSameDocument": true, "commands": [{"command": "object.unlockAll"}]});
    let r = s.execute("action.batch", &batch).unwrap();
    assert_eq!((&r["count"], &r["failed"]), (&json!(1), &json!(0)), "{r}");
    assert_eq!(s.documents().len(), 1, "the file is closed");
    assert_eq!(status(&mut s, family), "exact");
    assert_eq!(files(&mut s), [folder.join("Fonts").join("Placed.ttf")]);
}

#[test]
fn of_two_files_of_one_name_the_reply_says_which_is_used() {
    let family = "Beside Twin Sans";
    let dir = TempDir::new("beside-twin");
    let (one, first) = package(&dir, "first", family, &[("One.ttf", &font(family, "Version 1.000"))]);
    let (two, second) = package(&dir, "second", family, &[("Two.ttf", &font(family, "Version 2.000"))]);
    let (one, two) = (one.join("Fonts").join("One.ttf"), two.join("Fonts").join("Two.ttf"));
    let mut s = Session::new();
    open(&mut s, &first);
    let r = open(&mut s, &second);
    assert_eq!(r["documentFonts"], json!([{"family": family, "style": "Regular", "file": two, "drawnFrom": one}]), "{r}");
    let note = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).find(|w| w.contains(family)).unwrap();
    assert!(note.contains("One.ttf") && note.contains("Two.ttf"), "{note}");
    // The first document closes: the second is drawn from its own file.
    s.execute("file.close", &json!({"index": 0})).unwrap();
    let r = s.execute("text.documentFonts", &json!({})).unwrap();
    assert_eq!(r["fonts"], json!([{"family": family, "style": "Regular", "file": two}]), "{r}");
    assert_eq!(status(&mut s, family), "exact");
}

#[test]
fn snapshots_keep_the_drawn_face_when_the_document_has_its_own() {
    let family = "Beside Snapshot Sans";
    let dir = TempDir::new("beside-snapshot");
    let (_, first) = package(&dir, "first", family, &[("One.ttf", &font(family, "Version 1.000"))]);
    let (two, second) = package(&dir, "second", family, &[("Two.ttf", &font(family, "Version 2.000"))]);
    let own_file = two.join("Fonts").join("Two.ttf");
    let db = FontDb::global();
    let drawn_id = || db.face_version(family, "Regular", None).unwrap().id();
    let mut s = Session::new();
    open(&mut s, &first);
    let first_id = drawn_id();
    open(&mut s, &second);
    let second_id = db.face_version(family, "Regular", Some("Version 2.000")).unwrap().id();
    assert_ne!(first_id, second_id);
    assert_eq!(drawn_id(), first_id);

    let snapshot = s.doc().unwrap().document_fonts().unwrap();
    let other_snapshot = s.doc().unwrap().document_fonts().unwrap();
    assert!(s.close_document(0));
    assert_eq!(files(&mut s), [own_file]);
    assert_eq!(drawn_id(), first_id);
    drop(snapshot);
    assert_eq!(drawn_id(), first_id);
    drop(other_snapshot);
    assert_eq!(drawn_id(), second_id);
}

/// Let the type of the document `doc` name `version` of its font, and save it.
fn name_version(doc: &Path, version: &str) {
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": doc})).unwrap();
    let mut ids = vec![];
    s.doc().unwrap().doc.walk(|n| ids.extend(matches!(n.kind, vectorcraft_doc::NodeKind::Text(_)).then_some(n.id)));
    s.edit("version", |d, _| {
        for id in ids {
            if let vectorcraft_doc::NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind {
                t.runs.iter_mut().for_each(|r| r.style.font_version = Some(version.into()));
            }
        }
        Ok(())
    })
    .unwrap();
    s.execute("document.save", &json!({"path": doc})).unwrap();
}

#[test]
fn a_version_type_names_is_the_one_used_and_kept() {
    let family = "Beside Version Sans";
    let dir = TempDir::new("beside-version");
    let (one, two) = (font(family, "Version 1.000"), font(family, "Version 2.000"));
    // Of both versions in the folder, the one its type names is loaded.
    let (both, doc) = package(&dir, "both", family, &[("a.ttf", &one), ("b.ttf", &two)]);
    name_version(&doc, "Version 2.000");
    let mut s = Session::new();
    open(&mut s, &doc);
    let named = both.join("Fonts").join("b.ttf");
    assert_eq!(files(&mut s).as_slice(), std::slice::from_ref(&named));

    // Another document's folder has the other version alone: that is loaded, and its type is drawn in
    // the version it names, which stays when the first document closes.
    let (other, doc) = package(&dir, "other", family, &[("c.ttf", &one)]);
    name_version(&doc, "Version 2.000");
    open(&mut s, &doc);
    let own = other.join("Fonts").join("c.ttf");
    assert_eq!(files(&mut s).as_slice(), std::slice::from_ref(&own));
    let failed = s.execute(
        "command.batch",
        &json!({"commands": [{"command": "file.close", "params": {"index": 0}}, {"command": "select.set", "params": {"ids": "x"}}]}),
    );
    assert!(failed.unwrap_err().to_string().contains("`select.set`"));
    assert_eq!(files(&mut s).as_slice(), std::slice::from_ref(&own), "the hand-over rolls back");
    s.execute("file.close", &json!({"index": 0})).unwrap();
    assert_eq!(files(&mut s), [named, own]);
}

#[test]
fn a_damaged_or_oversized_font_is_not_loaded() {
    let family = "Beside Broken Sans";
    let dir = TempDir::new("beside-broken");
    // Its names can be read, and the table directory gives the outlines a place past the file's end.
    let mut damaged = font(family, "Version 1.000");
    let at = damaged.windows(4).position(|w| w == b"glyf").unwrap();
    damaged[at + 8..at + 12].copy_from_slice(&0x7fff_ff00_u32.to_be_bytes());
    // One without readable names, and one of the hidden files macOS writes, which is no font.
    let other: &[u8] = b"not a font";
    let (folder, doc) =
        package(&dir, "pkg", family, &[("a.ttf", &damaged), ("b.ttf", &font(family, "Version 1.000")), ("n.ttf", other), ("._a.ttf", other)]);
    let large = std::fs::OpenOptions::new().write(true).open(folder.join("Fonts").join("b.ttf")).unwrap();
    large.set_len((256 << 20) + 1).unwrap();
    drop(large);
    let mut s = Session::new();
    let r = open(&mut s, &doc);
    assert_eq!(status(&mut s, family), "missing");
    let notes = r["warnings"].to_string();
    assert!(r.get("documentFonts").is_none(), "{r}");
    assert!(notes.contains("a.ttf wasn't loaded: the file can't be read as a font"), "{r}");
    assert!(notes.contains("b.ttf wasn't loaded: larger than 256 MB"), "{r}");
    assert!(notes.contains("n.ttf wasn't loaded: the file can't be read as a font"), "{r}");
    assert!(!notes.contains("._a.ttf"), "{r}");

    // The next file with the font is used instead.
    std::fs::write(folder.join("Fonts").join("c.ttf"), font(family, "Version 1.000")).unwrap();
    s.execute("text.useDocumentFonts", &json!({})).unwrap();
    assert_eq!((status(&mut s, family), files(&mut s)), ("exact".to_string(), vec![folder.join("Fonts").join("c.ttf")]));
}

/// Of many files with the font, the one with the version its type names is used, whatever order the
/// folder lists them in; many files that aren't loaded are counted, not all named.
#[test]
fn a_folder_with_many_files_is_searched_whole() {
    let family = "Beside Many Sans";
    let dir = TempDir::new("beside-many");
    let bytes: Vec<Vec<u8>> = (0..14).map(|i| font(family, &format!("Version 1.{i:03}"))).collect();
    let names: Vec<String> = (0..14).map(|i| format!("f{i:02}.ttf")).collect();
    let files_of = |bytes: &[Vec<u8>]| names.iter().zip(bytes).map(|(n, b)| (n.clone(), b.clone())).collect::<Vec<_>>();
    for version in [3, 13] {
        let folder = format!("v{version}");
        let given = files_of(&bytes);
        let given: Vec<(&str, &[u8])> = given.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
        let (folder, doc) = package(&dir, &folder, family, &given);
        name_version(&doc, &format!("Version 1.{version:03}"));
        let mut s = Session::new();
        open(&mut s, &doc);
        assert_eq!(files(&mut s), [folder.join("Fonts").join(&names[version])]);
    }

    let junk: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), b"not a font".as_slice())).collect();
    let (_, doc) = package(&dir, "junk", family, &junk);
    let mut s = Session::new();
    let r = open(&mut s, &doc);
    let notes: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.contains("loaded")).collect();
    assert_eq!(notes.iter().filter(|w| w.contains("can't be read as a font")).count(), 10, "{r}");
    assert!(notes.contains(&"4 more of the document's font files weren't loaded"), "{r}");
}

/// Links aren't followed: neither one in the Fonts folder nor a Fonts folder that is one.
#[cfg(unix)]
#[test]
fn a_link_out_of_the_folder_is_not_followed() {
    use std::os::unix::fs::symlink;
    let family = "Beside Link Sans";
    let dir = TempDir::new("beside-link");
    std::fs::create_dir_all(dir.join("outside")).unwrap();
    std::fs::write(dir.join("outside").join("Out.ttf"), font(family, "Version 1.000")).unwrap();
    let (folder, doc) = package(&dir, "pkg", family, &[]);
    symlink(dir.join("outside").join("Out.ttf"), folder.join("Fonts").join("Out.ttf")).unwrap();
    symlink(dir.join("outside"), folder.join("Fonts").join("more")).unwrap();
    let mut s = Session::new();
    open(&mut s, &doc);
    assert_eq!((status(&mut s, family), files(&mut s).len()), ("missing".to_string(), 0));
    s.execute("file.close", &json!({})).unwrap();

    std::fs::remove_dir_all(folder.join("Fonts")).unwrap();
    symlink(dir.join("outside"), folder.join("Fonts")).unwrap();
    open(&mut s, &doc);
    assert_eq!(status(&mut s, family), "missing");
    assert!(s.execute("text.useDocumentFonts", &json!({})).is_err_and(|e| e.to_string().contains("no Fonts folder")));
}

#[test]
fn package_and_pdf_see_the_fonts_a_document_uses_from_beside_it() {
    let family = "Beside Print Sans";
    let dir = TempDir::new("beside-print");
    let bytes = font(family, "Version 1.000");
    let (_, doc) = package(&dir, "pkg", family, &[("Print.ttf", &bytes)]);
    let mut s = Session::new();
    open(&mut s, &doc);
    let pdf = dir.join("out.pdf");
    s.execute("document.exportPdf", &json!({"path": pdf, "preserveEditing": false})).unwrap();
    let r = s.execute("file.package", &json!({"folder": *dir, "name": "handoff", "report": false})).unwrap();
    let packaged = PathBuf::from(r["folder"].as_str().unwrap()).join("Fonts").join("Print.ttf");
    assert_eq!(std::fs::read(packaged).unwrap(), bytes);
    let bytes = std::fs::read(pdf).unwrap();
    let widths = vectorcraft_pdf::open_pdf(&bytes, None).unwrap().page_widths();
    assert!(widths.embedded().any(|name| name == "BesidePrintSans-Regular"));
}

#[test]
fn a_prepared_package_skips_another_documents_font_outside_its_read_roots() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};

    let family = "Beside Restricted Package Sans";
    let dir = TempDir::new("beside-restricted-package");
    let bytes = font(family, "Version 1.000");
    let (_, source) = package(&dir, "source", family, &[("Private.ttf", &bytes)]);
    let (allowed, drawing) = package(&dir, "allowed", family, &[]);
    let mut s = Session::new();
    open(&mut s, &source);
    s.execute("document.open", &json!({"path": drawing})).unwrap();
    assert_eq!(status(&mut s, family), "exact");

    let roots = AutomationRoots::new(&[&allowed], &[]).unwrap().unwrap();
    let params = json!({"report": false});
    let job = confine(Some(&roots), || s.prepare_package(&params)).unwrap();
    let reply = job.write(&mut |_, _| Ok(())).unwrap();
    assert_eq!(reply["fonts"], 0, "{reply}");
    assert_eq!(reply["files"], json!(["doc.vectorcraft"]));
    assert_eq!(
        reply["skippedFonts"],
        json!([{"font": format!("{family} Regular"), "reason": "the document font file is outside the allowed read scope"}])
    );
    let reply = s.prepare_package(&params).unwrap().write(&mut |_, _| Ok(())).unwrap();
    assert_eq!(reply["fonts"], 1, "{reply}");

    let copy = allowed.join("Fonts/Copy.ttf");
    std::fs::write(&copy, &bytes).unwrap();
    confine(Some(&roots), || s.execute("text.useDocumentFonts", &json!({}))).unwrap();
    assert_eq!(files(&mut s), [copy]);
    let job = confine(Some(&roots), || s.prepare_package(&params)).unwrap();
    let reply = job.write(&mut |_, _| Ok(())).unwrap();
    assert_eq!(reply["fonts"], 1, "{reply}");
    assert_eq!(reply["skippedFonts"], json!([]));
}

/// The package reads the document it places as it is written, after the only document that loaded the
/// font of the placed one has closed.
#[test]
fn a_prepared_package_keeps_the_font_of_a_document_it_places() {
    let family = "Beside Placed Package Sans";
    let dir = TempDir::new("beside-placed-package");
    let (_, placed) = package(&dir, "placed", family, &[("Placed.ttf", &font(family, "Version 1.000"))]);
    let mut s = Session::new();
    open(&mut s, &placed);
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    s.execute("file.place", &json!({"path": placed, "link": true})).unwrap();
    s.execute("document.save", &json!({"path": dir.join("outer.vectorcraft")})).unwrap();
    let job = s.prepare_package(&json!({"report": false})).unwrap();
    s.execute("file.close", &json!({"index": 0})).unwrap();
    let reply = job.write(&mut |_, _| Ok(())).unwrap();
    assert_eq!((&reply["fonts"], &reply["skippedFonts"]), (&json!(1), &json!([])), "{reply}");
}

/// The package written holds the artwork prepared first, so it needs the fonts prepared with it, also when
/// the document no longer places anything and the one that loaded the font has closed.
#[test]
fn a_package_holding_earlier_artwork_keeps_its_fonts() {
    let family = "Beside Held Package Sans";
    let dir = TempDir::new("beside-held-package");
    let (_, placed) = package(&dir, "placed", family, &[("Held.ttf", &font(family, "Version 1.000"))]);
    let mut s = Session::new();
    open(&mut s, &placed);
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    s.execute("file.place", &json!({"path": placed, "link": true})).unwrap();
    s.execute("document.save", &json!({"path": dir.join("outer.vectorcraft")})).unwrap();
    let earlier = s.prepare_package(&json!({"report": false})).unwrap();
    s.execute("file.close", &json!({"index": 0})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let now = s.prepare_package(&json!({"report": false})).unwrap();
    assert!(now.document_fonts().is_none(), "the document as it is now uses none");
    let reply = earlier.refresh(&mut s, &json!({"report": false})).unwrap().write(&mut |_, _| Ok(())).unwrap();
    assert_eq!((&reply["fonts"], &reply["skippedFonts"]), (&json!(1), &json!([])), "{reply}");
}

/// A font that may only be embedded whole goes into an SVG as its whole file, so it needs the same
/// access as a packaged copy.
#[test]
fn an_svg_embeds_another_documents_whole_font_only_inside_the_read_roots() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};

    let family = "Beside Restricted Svg Sans";
    let dir = TempDir::new("beside-restricted-svg");
    let mut bytes = font(family, "Version 1.000");
    // OS/2 `fsType`: no subsetting.
    let os2 = bytes[12..].as_chunks::<16>().0.iter().find(|record| record[..4] == *b"OS/2").unwrap();
    let os2 = u32::from_be_bytes(os2[8..12].try_into().unwrap()) as usize;
    bytes[os2 + 8..os2 + 10].copy_from_slice(&0x0100_u16.to_be_bytes());
    let (_, source) = package(&dir, "source", family, &[("Private.ttf", &bytes)]);
    let (allowed, drawing) = package(&dir, "allowed", family, &[]);
    let mut s = Session::new();
    open(&mut s, &source);
    s.execute("document.open", &json!({"path": drawing})).unwrap();
    assert_eq!(status(&mut s, family), "exact");

    let roots = AutomationRoots::new(&[&allowed], &[]).unwrap().unwrap();
    let params = json!({"format": "svg", "embedFonts": true});
    let embedded = |reply: &Value| reply["text"].as_str().unwrap().contains("@font-face{");
    let reply = confine(Some(&roots), || s.execute("document.serialize", &params)).unwrap();
    assert!(!embedded(&reply), "{}", reply["warnings"]);
    let left_out = format!("the font {family} Regular can only be embedded whole, and its file is outside the allowed read scope");
    assert!(reply["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().starts_with(&left_out)), "{}", reply["warnings"]);
    assert!(embedded(&s.execute("document.serialize", &params).unwrap()));

    std::fs::write(allowed.join("Fonts/Copy.ttf"), &bytes).unwrap();
    confine(Some(&roots), || s.execute("text.useDocumentFonts", &json!({}))).unwrap();
    assert!(embedded(&confine(Some(&roots), || s.execute("document.serialize", &params)).unwrap()));
}

/// Reverted, the document keeps the fonts; so does a batch that fails after it closed the document.
#[test]
fn a_revert_and_a_failed_batch_keep_the_fonts() {
    let family = "Beside Batch Sans";
    let second = "Beside Batch Second Sans";
    let dir = TempDir::new("beside-batch");
    let (folder, doc) = package(&dir, "pkg", family, &[("Batch.ttf", &font(family, "Version 1.000"))]);
    let mut s = Session::new();
    open(&mut s, &doc);
    let failed = s.execute("command.batch", &json!({"commands": [{"command": "file.close"}, {"command": "select.set", "params": {"ids": "x"}}]}));
    assert!(failed.is_err());
    assert_eq!((status(&mut s, family), files(&mut s).len()), ("exact".to_string(), 1));
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    assert_eq!(s.execute("text.documentFonts", &json!({})).unwrap()["looked"], true);
    s.execute("file.revert", &json!({})).unwrap();
    assert_eq!(s.execute("text.documentFonts", &json!({})).unwrap()["looked"], false);
    assert_eq!((status(&mut s, family), files(&mut s).len()), ("exact".to_string(), 1));

    s.execute("text.create", &json!({"x": 10, "y": 80, "text": "Type", "font": second})).unwrap();
    std::fs::write(folder.join("Fonts").join("Second.ttf"), font(second, "Version 1.000")).unwrap();
    let failed =
        s.execute("command.batch", &json!({"commands": [{"command": "text.useDocumentFonts"}, {"command": "select.set", "params": {"ids": "x"}}]}));
    assert!(failed.unwrap_err().to_string().contains("`select.set`"));
    assert_eq!(files(&mut s), [folder.join("Fonts").join("Batch.ttf")]);
    assert_eq!(status(&mut s, family), "exact");
    assert_eq!(status(&mut s, second), "missing");

    s.execute("text.useDocumentFonts", &json!({})).unwrap();
    assert_eq!(files(&mut s).len(), 2);
    assert_eq!(status(&mut s, second), "exact");
}

#[test]
fn a_discarded_batch_releases_fonts_and_restores_the_search_state() {
    let family = "Beside Discard Sans";
    let dir = TempDir::new("beside-discard");
    let (_, path) = package(&dir, "pkg", family, &[("Discard.ttf", &font(family, "Version 1.000"))]);
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": path, "loadDocumentFonts": false})).unwrap();
    let result = s.execute("command.batch", &json!({"discard": true, "commands": [{"command": "text.useDocumentFonts"}]})).unwrap();
    assert_eq!(result["results"][0]["fonts"][0]["family"], family);
    assert_eq!(s.execute("text.documentFonts", &json!({})).unwrap(), json!({"fonts": [], "looked": false}));
    assert_eq!(status(&mut s, family), "missing");
}

#[test]
fn a_new_document_from_a_template_uses_the_templates_fonts() {
    let family = "Beside Template Sans";
    let dir = TempDir::new("beside-template");
    let (folder, path) = package(&dir, "pkg", family, &[("Template.ttf", &font(family, "Version 1.000")), ("Broken.ttf", b"bad font")]);
    let mut s = Session::new();
    let off = s.execute("file.newFromTemplate", &json!({"path": path})).unwrap();
    assert!(off.get("documentFonts").is_none());
    let stand_in = type_width(&s);
    s.execute("file.close", &json!({})).unwrap();

    s.execute("prefs.set", &json!({"key": "loadDocumentFonts", "value": true})).unwrap();
    let on = s.execute("file.newFromTemplate", &json!({"path": path})).unwrap();
    assert_eq!(on["documentFonts"][0]["file"], json!(folder.join("Fonts").join("Template.ttf")));
    assert!(on["warnings"].to_string().contains("Broken.ttf"), "{on}");
    assert!(s.doc().unwrap().path.is_none());
    assert_eq!(s.execute("text.documentFonts", &json!({})).unwrap()["looked"], true);
    assert!(type_width(&s) > stand_in);
}

#[test]
fn closing_all_documents_releases_shared_faces_and_other_versions() {
    use vectorcraft_text::FontDb;

    let family = "Beside Close All Sans";
    let dir = TempDir::new("beside-close-all");
    let one = font(family, "Version 1.000");
    let (_, first) = package(&dir, "first", family, &[("One.ttf", &one)]);
    let (_, second) = package(&dir, "second", family, &[("Shared.ttf", &one)]);
    let (_, third) = package(&dir, "third", family, &[("Two.ttf", &font(family, "Version 2.000"))]);
    name_version(&third, "Version 2.000");
    let mut s = Session::new();
    for path in [&first, &second, &third] {
        assert_eq!(open(&mut s, path)["documentFonts"][0]["family"], family);
    }
    let db = FontDb::global();
    let ids = ["Version 1.000", "Version 2.000"].map(|v| db.face_version(family, "Regular", Some(v)).unwrap().id());
    assert_ne!(ids[0], ids[1]);
    assert_eq!(s.execute("file.closeAll", &json!({})).unwrap()["closed"], 3);
    assert!(ids.into_iter().all(|id| db.face_by_id(id).is_none()));
}
