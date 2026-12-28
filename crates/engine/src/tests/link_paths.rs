//! Paths stored with linked files and SVG images are followed only on this computer or on the
//! document's own share (`fileio::document_path`): opening a document, Link Info, watching linked
//! files, and the images an SVG file links to.

use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};

use crate::cmd::fileio::touched;
use crate::tests_links::{Folder, RED, place, png, session};
use crate::*;

/// Paths to other computers (and, on Unix, a local file written as one: `//tmp/…`, which Linux
/// reads as `/tmp/…`).
fn far(dir: &Folder) -> Vec<String> {
    let mut out = vec![r"\\192.0.2.1\share\x.png".to_string(), "file://192.0.2.1/s/x.png".to_string()];
    if cfg!(unix) {
        out.push(format!("/{}", dir.file("far/far.png")));
    }
    out
}

/// Did any path read reach another computer (or the local file written as one)?
fn far_reads(seen: &[String]) -> Vec<&String> {
    seen.iter().filter(|p| p.contains("192.0.2.1") || p.starts_with("//") || p.starts_with(r"\\")).collect()
}

/// A document saved at `dir/doc.vectorcraft` with one linked image per path in `paths`, each
/// showing `dir/pic.png` until its link is set → the document's path.
fn save_linked(dir: &Folder, paths: &[String]) -> String {
    let pic = dir.file("pic.png");
    std::fs::write(&pic, png(8, 8, RED)).unwrap();
    let mut s = session();
    let ids: Vec<NodeId> = paths.iter().map(|_| place(&mut s, &pic)).collect();
    let mut doc = (*s.doc().unwrap().doc).clone();
    for (id, path) in ids.iter().zip(paths) {
        let Some(NodeKind::Image(im)) = doc.node_mut(*id).map(|n| &mut n.kind) else { panic!("not an image") };
        im.link = Some(vectorcraft_doc::LinkInfo::new(path.clone()));
    }
    let path = dir.file("doc.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save(&doc, false)).unwrap();
    path
}

fn names(rows: &Value) -> Vec<&str> {
    rows.as_array().unwrap().iter().map(|r| r["path"].as_str().unwrap()).collect()
}

#[test]
fn linked_files_on_other_computers_are_never_read() {
    let dir = Folder::new("docpath-open");
    std::fs::create_dir_all(dir.0.join("far")).unwrap();
    std::fs::write(dir.file("far/far.png"), png(8, 8, RED)).unwrap();
    std::fs::write(dir.file("near.png"), png(8, 8, RED)).unwrap();
    let far = far(&dir);
    let mut paths = far.clone();
    paths.push("near.png".into());
    let doc = save_linked(&dir, &paths);

    let mut s = Session::new();
    let (r, seen) = touched(|| s.execute("document.open", &json!({"path": doc})).unwrap());
    assert_eq!(far_reads(&seen), Vec::<&String>::new());
    // The far paths are missing, saying why; the file beside the document is found.
    assert_eq!(names(&r["missingLinks"]), far.iter().map(String::as_str).collect::<Vec<_>>(), "{r}");
    for row in r["missingLinks"].as_array().unwrap() {
        assert_eq!(row["refused"], "the path is on another computer", "{row}");
    }
    let check = s.execute("links.check", &json!({})).unwrap();
    let near = check["links"].as_array().unwrap().iter().find(|l| l["name"] == "near.png").unwrap();
    assert_ne!(near["status"], "missing", "{check}");

    // Link Info and the linked-file watch don't look at them either.
    let ids: Vec<u64> = r["missingLinks"].as_array().unwrap().iter().map(|row| row["ids"][0].as_u64().unwrap()).collect();
    let (_, seen) = touched(|| {
        for id in &ids {
            let info = s.execute("links.info", &json!({"id": id})).unwrap();
            assert_eq!(info["refused"], "the path is on another computer", "{info}");
        }
        s.execute("links.updateChanged", &json!({})).unwrap();
        s.start_link_scan();
        s.wait_link_scan();
        assert!(s.poll_link_scan().is_some(), "no look ran");
    });
    assert_eq!(far_reads(&seen), Vec::<&String>::new());
    // The watch kept no stamp of them (`//tmp/…` would have one had it been looked at).
    assert!(s.link_stamps.keys().all(|(_, p)| !far.contains(p)), "{:?}", s.link_stamps.keys());
}

/// The file a link leads to is the one found, never a stored path that is not followed, and only
/// one the caller asking may read.
#[test]
fn linked_file_gives_the_file_found_for_the_caller() {
    let dir = Folder::new("linked-file");
    let other = Folder::new("linked-file-other");
    let doc = save_linked(&dir, &[r"\\192.0.2.1\share\x.png".to_string()]);
    let mut s = Session::new();
    let opened = s.execute("document.open", &json!({"path": doc})).unwrap();
    let id = opened["missingLinks"][0]["ids"][0].as_u64().unwrap();
    assert_eq!(s.linked_file(id), None);
    let beside = dir.file("x.png");
    std::fs::write(&beside, png(8, 8, RED)).unwrap();
    let (found, seen) = touched(|| s.linked_file(id));
    assert_eq!(found.as_deref().map(std::path::Path::new), Some(std::path::Path::new(&beside)));
    assert_eq!(far_reads(&seen), Vec::<&String>::new());
    let roots = crate::file_access::AutomationRoots::new(&[&other.0], &[]).unwrap().unwrap();
    assert_eq!(crate::file_access::confine(Some(&roots), || s.linked_file(id)), None);
}

/// Objects that store one path and show the same content each have the file at their own relative
/// path.
#[test]
fn linked_file_follows_the_relative_path_of_its_object() {
    let dir = Folder::new("linked-file-relative");
    let far = r"\\192.0.2.1\share\x.png".to_string();
    let doc = save_linked(&dir, &[far.clone(), far]);
    let mut s = Session::new();
    let opened = s.execute("document.open", &json!({"path": doc})).unwrap();
    let ids: Vec<u64> = opened["missingLinks"][0]["ids"].as_array().unwrap().iter().map(|id| id.as_u64().unwrap()).collect();
    assert_eq!(ids.len(), 2);
    for (id, folder) in ids.iter().zip(["a", "b"]) {
        std::fs::create_dir_all(dir.0.join(folder)).unwrap();
        std::fs::write(dir.0.join(folder).join("x.png"), png(8, 8, RED)).unwrap();
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let Some(NodeKind::Image(image)) = doc.node_mut(NodeId(*id)).map(|node| &mut node.kind) else { panic!("not an image") };
        image.link.as_mut().unwrap().relative = Some(format!("{folder}/x.png"));
    }
    for (id, folder) in ids.iter().zip(["a", "b"]) {
        assert_eq!(s.linked_file(*id).map(std::path::PathBuf::from), Some(dir.0.join(folder).join("x.png")));
    }
}

/// Place a badge with a link that must be found away from its stored path.
fn place_badge(s: &mut Session, path: &str, relative: Option<&str>) -> NodeId {
    let id = NodeId(s.execute("file.place", &json!({"path": path, "link": true})).unwrap()["ids"][0].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(NodeKind::PlacedDocument(placed)) = doc.node_mut(id).map(|node| &mut node.kind) else { panic!("not a placed document") };
    placed.link.path = r"\\192.0.2.1\share\badge.vectorcraft".into();
    placed.link.relative = relative.map(str::to_owned);
    id
}

fn placed_key(s: &Session, parent: usize, id: NodeId) -> &str {
    match s.documents()[parent].doc.node(id).map(|node| &node.kind) {
        Some(NodeKind::PlacedDocument(placed)) => &placed.key,
        _ => panic!("not a placed document"),
    }
}

/// Saving a file refreshes the documents that place it where it was found, but not a document whose
/// opener may not read there.
#[test]
fn a_save_refreshes_placed_documents_found_away_from_their_stored_path() {
    let dir = Folder::new("placed-found");
    let other = Folder::new("placed-found-other");
    let badge = dir.file("badge.vectorcraft");
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    s.execute("document.save", &json!({"path": badge})).unwrap();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let id = place_badge(&mut s, &badge, None);
    let parent = s.active_index().unwrap();
    let st = s.doc_mut().unwrap();
    st.path = Some(dir.file("doc.vectorcraft"));
    st.opened_by = crate::file_access::AutomationRoots::new(&[&other.0], &[]).unwrap();
    let before = placed_key(&s, parent, id).to_owned();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    assert_eq!(placed_key(&s, parent, id), before, "the opener may not read the file");
    s.execute("document.activate", &json!({"index": parent})).unwrap();
    s.doc_mut().unwrap().opened_by = None;
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute("document.save", &json!({"path": badge})).unwrap();
    assert_ne!(placed_key(&s, parent, id), before, "the file found beside the document is read again");
}

/// Placements with the same stored path and content refresh according to their own relative paths.
/// A placement that stores the saved path refreshes in the same undo step.
#[test]
fn a_save_refreshes_only_placements_that_match_the_saved_file_in_one_step() {
    let dir = Folder::new("placed-relative");
    std::fs::create_dir_all(dir.0.join("a")).unwrap();
    std::fs::create_dir_all(dir.0.join("b")).unwrap();
    let a = dir.file("a/badge.vectorcraft");
    let b = dir.file("b/badge.vectorcraft");
    let mut s = session();
    let source = s.active_index().unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    s.execute("document.save", &json!({"path": b})).unwrap();
    std::fs::copy(&b, &a).unwrap();

    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let first = place_badge(&mut s, &a, Some("a/badge.vectorcraft"));
    let second = place_badge(&mut s, &b, Some("b/badge.vectorcraft"));
    let direct = place(&mut s, &b);
    let parent = s.active_index().unwrap();
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    let before = placed_key(&s, parent, first).to_owned();
    assert_eq!(placed_key(&s, parent, second), before);
    let direct_before = placed_key(&s, parent, direct).to_owned();
    let undo = s.documents()[parent].history.undo.len();

    s.execute("document.activate", &json!({"index": source})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    assert_eq!(placed_key(&s, parent, first), before);
    assert_ne!(placed_key(&s, parent, second), before);
    assert_ne!(placed_key(&s, parent, direct), direct_before);
    assert_eq!(s.documents()[parent].history.undo.len(), undo + 1);
}

/// In symbols too, a save refreshes only the placements whose own link leads to the saved file.
#[test]
fn a_save_refreshes_only_the_symbols_whose_link_leads_to_the_saved_file() {
    let dir = Folder::new("placed-relative-symbols");
    std::fs::create_dir_all(dir.0.join("a")).unwrap();
    std::fs::create_dir_all(dir.0.join("b")).unwrap();
    let (a, b) = (dir.file("a/badge.vectorcraft"), dir.file("b/badge.vectorcraft"));
    let mut s = session();
    let source = s.active_index().unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    s.execute("document.save", &json!({"path": b})).unwrap();
    std::fs::copy(&b, &a).unwrap();

    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let first = place_badge(&mut s, &a, Some("a/badge.vectorcraft"));
    let second = place_badge(&mut s, &b, Some("b/badge.vectorcraft"));
    let parent = s.active_index().unwrap();
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    for (name, of) in [("First", first), ("Second", second)] {
        let mut art = doc.node(of).unwrap().clone();
        art.id = doc.alloc_id();
        doc.symbols.push(vectorcraft_doc::Symbol { name: name.into(), art: std::sync::Arc::new(art), dynamic: false });
    }
    let before = placed_key(&s, parent, first).to_owned();

    s.execute("document.activate", &json!({"index": source})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    let saved = placed_key(&s, parent, second).to_owned();
    assert_ne!(saved, before);
    let shown: Vec<(&str, &str)> = s.documents()[parent]
        .doc
        .symbols
        .iter()
        .map(|symbol| match &symbol.art.kind {
            NodeKind::PlacedDocument(placed) => (symbol.name.as_str(), placed.key.as_str()),
            _ => panic!("not a placed document"),
        })
        .collect();
    assert_eq!(shown, [("First", before.as_str()), ("Second", saved.as_str())]);
}

/// On Windows, a link that names the saved file in another letter case leads to it.
#[test]
fn a_save_refreshes_a_placement_that_names_the_file_in_another_case_on_windows() {
    let dir = Folder::new("placed-case");
    std::fs::create_dir_all(dir.0.join("Links")).unwrap();
    let badge = dir.file("Links/badge.vectorcraft");
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    s.execute("document.save", &json!({"path": badge})).unwrap();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let id = place_badge(&mut s, &badge, Some("Links/BADGE.vectorcraft"));
    let parent = s.active_index().unwrap();
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    let before = placed_key(&s, parent, id).to_owned();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    assert_eq!(placed_key(&s, parent, id) != before, cfg!(windows));
}

/// A place a link names from the file the document was read from is followed only when the
/// document's own file follows it too: after a document read from a network share is saved on
/// this computer, its links are not looked for on that share.
#[test]
fn places_named_from_a_share_are_not_followed_after_a_save_elsewhere() {
    use crate::cmd::links::follow_from;
    let resolve =
        |stored: &str, doc: Option<&str>| craft_docpath::resolve(stored, doc.map(std::path::Path::new)).map(|p| p.to_string_lossy().into_owned());
    let (link, on_share) = (r"\\server\share\a\art\photo.png", Some(r"\\server\share\a\poster.vectorcraft"));
    assert_eq!(follow_from(link, on_share, on_share, resolve).as_deref(), Some(link));
    assert_eq!(follow_from(link, on_share, Some(r"\\server\share\b\poster.vectorcraft"), resolve).as_deref(), Some(link));
    assert_eq!(follow_from(link, on_share, Some("/local/b/poster.vectorcraft"), resolve), None);
    assert_eq!(follow_from(link, on_share, Some(r"C:\b\poster.vectorcraft"), resolve), None);
}

#[test]
fn capture_sources_exclude_paths_the_document_cannot_follow() {
    let dir = Folder::new("capture-paths");
    let mut paths = far(&dir);
    paths.push(dir.file("local.png"));
    let path = save_linked(&dir, &paths);
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": path})).unwrap();
    let st = s.active().unwrap();
    let places = crate::cmd::links::link_read_places(&st.doc, crate::cmd::links::LinkBase::of(st));
    assert_eq!(far_reads(&places), Vec::<&String>::new(), "{places:?}");
    assert!(places.contains(&dir.file("local.png")), "local links remain capture sources: {places:?}");
}

/// The final path Windows gives a folder of the drive `Z:` mapped to `\\server\share`. The
/// share's root folder has no trailing separator (`\\?\UNC\server\share`).
fn on_share(folder: &str) -> Option<std::path::PathBuf> {
    let rest = folder.get(2..)?.trim_start_matches(['\\', '/']).replace('/', "\\");
    let root = r"\\?\UNC\server\share";
    Some(if rest.is_empty() { root.into() } else { format!(r"{root}\{rest}").into() })
}

#[test]
fn a_document_on_a_mapped_drive_is_on_the_share_behind_it() {
    use crate::cmd::fileio::share_of;
    // craft-docpath refuses a link on the share when the document is given by its drive letter.
    let link = r"\\server\share\img\logo.png";
    assert_eq!(craft_docpath::resolve(link, Some(std::path::Path::new(r"Z:\jobs\doc.vectorcraft"))), Err(craft_docpath::Refused::Network));
    assert!(craft_docpath::resolve(link, Some(std::path::Path::new(r"\\server\share\jobs\doc.vectorcraft"))).is_ok());

    // The document's path on the share, from its folder's final path.
    let mut asked = vec![];
    let mut ask = |folder: &str| {
        asked.push(folder.to_string());
        on_share(folder)
    };
    assert_eq!(share_of(r"Z:\jobs\doc.vectorcraft", &mut ask).as_deref(), Some(r"\\server\share\jobs\doc.vectorcraft"));
    assert_eq!(share_of(r"Z:\doc.vectorcraft", &mut ask).as_deref(), Some(r"\\server\share\doc.vectorcraft"));
    assert_eq!(share_of("Z:/jobs/doc.vectorcraft", &mut ask).as_deref(), Some(r"\\server\share\jobs\doc.vectorcraft"));
    assert_eq!(asked, [r"Z:\jobs", r"Z:\", "Z:/jobs"]);
    let unc = |p: &'static str| move |_: &str| Some(std::path::PathBuf::from(p));
    assert_eq!(share_of(r"Z:\doc.vectorcraft", unc(r"\\?\unc\server\share\")).as_deref(), Some(r"\\server\share\doc.vectorcraft"));

    // A folder on a local volume (also behind a `subst` drive), a folder that can't be opened,
    // and a final path without a share name give no path on a share.
    assert_eq!(share_of(r"C:\art\doc.vectorcraft", unc(r"\\?\C:\art")), None);
    assert_eq!(share_of(r"S:\doc.vectorcraft", unc(r"\\?\D:\real")), None);
    assert_eq!(share_of(r"Z:\gone\doc.vectorcraft", |_| None), None);
    assert_eq!(share_of(r"Z:\doc.vectorcraft", unc(r"\\?\UNC\server")), None);
    // A document given by its share, or not by a drive, is not looked up.
    for doc in [
        r"\\server\share\doc.vectorcraft",
        r"\\?\Z:\doc.vectorcraft",
        "/Users/a/doc.vectorcraft",
        "doc.vectorcraft",
        "Z:doc.vectorcraft",
        r"Z:\jobs\",
    ] {
        assert_eq!(share_of(doc, |f: &str| panic!("{doc}: looked up {f}")), None, "{doc}");
    }
}

/// The final path Windows gives a folder on a drive: `Z:` and `V:` are mapped to `\\server\share`,
/// `Y:` is mapped to `\\server\other` and `W:` is mapped to `\\far\jobs`; `C:` and `D:` are volumes
/// of this computer.
fn mapped(folder: &str) -> Option<std::path::PathBuf> {
    let root = match folder.get(..1)?.to_ascii_uppercase().as_str() {
        "Z" | "V" => r"\\?\UNC\server\share",
        "Y" => r"\\?\UNC\server\other",
        "W" => r"\\?\UNC\far\jobs",
        "C" => r"\\?\C:",
        "D" => r"\\?\D:",
        _ => return None,
    };
    let rest = folder.get(2..)?.trim_start_matches(['\\', '/']).replace('/', "\\");
    Some(if rest.is_empty() { root.into() } else { format!(r"{root}\{rest}").into() })
}

#[test]
fn a_path_on_a_mapped_drive_is_on_the_share_behind_it() {
    use crate::cmd::fileio::drive_share_of;
    // Only the drive's root folder is looked up, so a path in a folder that doesn't exist still gets
    // its path on the share.
    let mut asked = vec![];
    let mut ask = |root: &str| {
        asked.push(root.to_string());
        mapped(root)
    };
    assert_eq!(drive_share_of(r"Y:\art\gone\x.png", &mut ask).as_deref(), Some(r"\\server\other\art\gone\x.png"));
    assert_eq!(drive_share_of(r"Y:\x.png", &mut ask).as_deref(), Some(r"\\server\other\x.png"));
    assert_eq!(drive_share_of(r"\\?\Y:\x.png", &mut ask).as_deref(), Some(r"\\server\other\x.png"));
    assert_eq!(drive_share_of("y:/art/x.png", &mut ask).as_deref(), Some(r"\\server\other\art\x.png"));
    assert_eq!(asked, [r"Y:\", r"Y:\", r"Y:\", "y:/"]);
    // A volume of this computer, and a drive that can't be opened, give no path on a share.
    assert_eq!(drive_share_of(r"D:\art\x.png", mapped), None);
    assert_eq!(drive_share_of(r"Q:\art\x.png", mapped), None);
    // UNC, root-relative, relative and drive-relative paths, and a drive's root, are not looked up.
    for path in [r"\\server\other\x.png", r"\\?\UNC\server\other\x.png", "/Users/a/x.png", "x.png", "Y:x.png", r"Y:\"] {
        assert_eq!(drive_share_of(path, |r: &str| panic!("{path}: looked up {r}")), None, "{path}");
    }
}

#[cfg(windows)]
// test-lint: allow never-run Windows only; CI runs tests on Linux and FreeBSD
#[test]
fn links_on_a_mapped_drives_share_are_followed() {
    use crate::cmd::fileio::{document_path_with, share_of};
    let doc = Some(r"Z:\jobs\doc.vectorcraft");
    let share = |d: &str| share_of(d, on_share);
    // A link on the share behind the drive is followed; one on another share still isn't.
    assert_eq!(document_path_with(r"\\server\share\img\logo.png", doc, share).as_deref(), Ok(r"\\server\share\img\logo.png"));
    assert_eq!(document_path_with(r"\\SERVER\Share\logo.png", doc, share).as_deref(), Ok(r"\\SERVER\Share\logo.png"));
    assert_eq!(document_path_with(r"\\other\share\logo.png", doc, share), Err(craft_docpath::Refused::Network));
    assert_eq!(document_path_with("file://server/share/logo.png", doc, share), Err(craft_docpath::Refused::Network));
    // On a local volume, the link stays refused.
    assert_eq!(document_path_with(r"\\server\share\logo.png", doc, |_| None), Err(craft_docpath::Refused::Network));
    // Links that were followed resolve as before, without looking the share up.
    let unasked = |d: &str| -> Option<String> { panic!("looked up {d}") };
    assert_eq!(document_path_with(r"img\logo.png", doc, unasked).as_deref(), Ok(r"Z:\jobs\img\logo.png"));
    assert_eq!(document_path_with(r"D:\art\logo.png", doc, unasked).as_deref(), Ok(r"D:\art\logo.png"));
}

#[cfg(windows)]
// test-lint: allow never-run Windows only; CI runs tests on Linux and FreeBSD
#[test]
fn links_on_a_drive_mapped_to_another_share_are_not_followed() {
    use crate::cmd::fileio::{document_path_on, drive_share_of, share_of};
    let share = |d: &str| share_of(d, mapped);
    let drive = |p: &str| drive_share_of(p, mapped);
    let refused = Err(craft_docpath::Refused::Network);
    // From a document on this computer, a drive mapped to any share is another computer.
    let local = Some(r"C:\art\doc.vectorcraft");
    for link in [r"Y:\img\logo.png", r"Z:\logo.png", r"\\?\Y:\logo.png", "file:///Y:/logo.png", r"Y:\gone\logo.png"] {
        assert_eq!(document_path_on(link, local, share, drive), refused, "{link}");
    }
    // Links on a mapped drive are refused from a document on a third share, given by its drive or
    // by its share, and from a document without a path.
    for doc in [Some(r"W:\jobs\doc.vectorcraft"), Some(r"\\far\jobs\doc.vectorcraft"), None] {
        assert_eq!(document_path_on(r"Y:\img\logo.png", doc, share, drive), refused, "{doc:?}");
        assert_eq!(document_path_on(r"Z:\img\logo.png", doc, share, drive), refused, "{doc:?}");
    }
}

#[cfg(windows)]
// test-lint: allow never-run Windows only; CI runs tests on Linux and FreeBSD
#[test]
fn links_on_the_documents_share_or_this_computer_are_followed() {
    use crate::cmd::fileio::{document_path_on, drive_share_of, share_of};
    let share = |d: &str| share_of(d, mapped);
    let drive = |p: &str| drive_share_of(p, mapped);
    // Links on the document's share are followed: through another drive mapped to it, by the share's
    // own path, and from the document given by its share.
    let doc = Some(r"Z:\jobs\doc.vectorcraft");
    assert_eq!(document_path_on(r"V:\img\logo.png", doc, share, drive).as_deref(), Ok(r"V:\img\logo.png"));
    let by_share = Some(r"\\server\share\jobs\doc.vectorcraft");
    assert_eq!(document_path_on(r"Z:\img\logo.png", by_share, share, drive).as_deref(), Ok(r"Z:\img\logo.png"));
    assert_eq!(document_path_on(r"\\server\share\logo.png", doc, share, drive).as_deref(), Ok(r"\\server\share\logo.png"));
    // A document written `\\?\Z:\…` is on the same share.
    let verbatim = Some(r"\\?\Z:\jobs\doc.vectorcraft");
    assert_eq!(document_path_on(r"V:\img\logo.png", verbatim, share, drive).as_deref(), Ok(r"V:\img\logo.png"));
    assert_eq!(document_path_on(r"\\server\share\logo.png", verbatim, share, drive).as_deref(), Ok(r"\\server\share\logo.png"));
    assert_eq!(document_path_on(r"Y:\img\logo.png", verbatim, share, drive), Err(craft_docpath::Refused::Network));
    // Links on this computer and on a drive that can't be opened are followed, from a document
    // anywhere.
    for doc in [Some(r"C:\art\doc.vectorcraft"), doc, Some(r"\\far\jobs\doc.vectorcraft"), None] {
        assert_eq!(document_path_on(r"D:\art\logo.png", doc, share, drive).as_deref(), Ok(r"D:\art\logo.png"), "{doc:?}");
        assert_eq!(document_path_on(r"Q:\art\logo.png", doc, share, drive).as_deref(), Ok(r"Q:\art\logo.png"), "{doc:?}");
    }
    // A path on the document's own drive is not looked up.
    let unasked = |p: &str| -> Option<String> { panic!("looked up {p}") };
    assert_eq!(document_path_on(r"img\logo.png", doc, share, unasked).as_deref(), Ok(r"Z:\jobs\img\logo.png"));
    assert_eq!(document_path_on(r"z:\logo.png", doc, share, unasked).as_deref(), Ok(r"z:\logo.png"));
    assert_eq!(document_path_on(r"C:\x\logo.png", Some(r"C:\art\doc.vectorcraft"), share, unasked).as_deref(), Ok(r"C:\x\logo.png"));
}

#[test]
fn a_document_off_a_mapped_drive_keeps_its_path() {
    use crate::cmd::fileio::{drive_share_path, share_path};
    let dir = Folder::new("docpath-share");
    // A folder on this computer's own disk, and one that doesn't exist.
    assert_eq!(share_path(&dir.file("doc.vectorcraft")), None);
    assert_eq!(share_path(&dir.file("gone/doc.vectorcraft")), None);
    assert_eq!(drive_share_path(&dir.file("gone/x.png")), None);
    // Elsewhere than Windows, no document or link is looked up.
    if cfg!(not(windows)) {
        assert_eq!(share_path(r"Z:\jobs\doc.vectorcraft"), None);
        assert_eq!(drive_share_path(r"Y:\img\logo.png"), None);
    }
}

#[test]
fn svg_images_on_other_computers_are_never_read() {
    let dir = Folder::new("docpath-svg");
    std::fs::create_dir_all(dir.0.join("far")).unwrap();
    std::fs::write(dir.file("far/far.png"), png(8, 8, RED)).unwrap();
    std::fs::write(dir.file("near.png"), png(8, 8, RED)).unwrap();
    let mut hrefs = vec![r"\\192.0.2.1\share\x.png".to_string(), "file:////192.0.2.1/s/x.png".to_string(), "file://192.0.2.1/s/x.png".to_string()];
    if cfg!(unix) {
        hrefs.push(format!("/{}", dir.file("far/far.png")));
    }
    hrefs.push("near.png".into());
    let images: String = hrefs.iter().map(|h| format!("<image width=\"8\" height=\"8\" href=\"{h}\"/>")).collect();
    let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\">{images}</svg>");
    let path = dir.file("art.svg");
    std::fs::write(&path, &svg).unwrap();

    let mut s = Session::new();
    let (r, seen) = touched(|| s.execute("document.open", &json!({"path": path})).unwrap());
    assert_eq!(far_reads(&seen), Vec::<&String>::new());
    // Every far image is a placeholder; only the one beside the SVG is read.
    let warnings = r["warnings"].as_array().unwrap();
    assert_eq!(warnings.iter().filter(|w| w.as_str().unwrap().contains("a placeholder keeps its place")).count(), hrefs.len() - 1, "{r}");
    let near = |p: &&String| p.contains("docpath-svg") && p.ends_with("near.png");
    assert!(seen.iter().any(|p| near(&p)), "{seen:?}");

    // Pasted SVG text has no folder: only absolute local paths are read.
    let (_, seen) = touched(|| crate::cmd::fileio::import_svg(&svg, None).unwrap());
    assert_eq!(far_reads(&seen), Vec::<&String>::new());
    assert!(!seen.iter().any(|p| near(&p)), "{seen:?}");
}

/// A file packaged beside its document (`Links/a.png`) is found from a link stored as the absolute
/// path of the computer that wrote it, on either system's separators.
#[test]
fn links_stored_as_absolute_paths_are_found_in_the_documents_links_folder() {
    let dir = Folder::new("links-folder");
    std::fs::create_dir_all(dir.0.join("Links")).unwrap();
    std::fs::write(dir.file("Links/packaged.png"), png(8, 8, RED)).unwrap();
    let found = [
        r"C:\Users\someone\Work\Flyer\Links\packaged.png",
        "/Users/someone/Work/Flyer/Links/packaged.png",
        // A classic Mac path, which Windows' own path rules take for a URL.
        "Disk:Work:Flyer:Links:packaged.png",
    ];
    let missing = [
        r"C:\Users\someone\Work\Flyer\Links\absent.png",
        // A URL names another computer, whatever the case of its scheme.
        "FILE:/Users/someone/Work/Flyer/Links/packaged.png",
        // Nor is a URL without `//` a path, with slashes or with colons.
        "data:,old/Links/packaged.png",
        "data:Work:Links:packaged.png",
        "webdav:Work:Links:packaged.png",
        "tel+data:Work:Links:packaged.png",
    ];
    let packaged = dir.file("Links/packaged.png");
    // A script's image capture reads the places of the document as saved, before `document.open`
    // rewrites a link it found: the folder is looked in for the found ones only.
    for (stored, is_found) in found.iter().map(|p| (p, true)).chain(missing.iter().map(|p| (p, false))) {
        let doc = save_linked(&dir, &[stored.to_string()]);
        let saved = vectorcraft_format::load(&std::fs::read(&doc).unwrap()).unwrap();
        let places = crate::cmd::links::link_read_places(&saved, crate::cmd::links::LinkBase::file(Some(&doc)));
        assert_eq!(places.contains(&packaged), is_found, "{stored}: {places:?}");
    }

    let stored: Vec<String> = found.iter().chain(&missing).map(|p| p.to_string()).collect();
    let doc = save_linked(&dir, &stored);
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"path": doc})).unwrap();
    // Only the file that isn't in the folder and the URLs are missing.
    assert_eq!(names(&r["missingLinks"]), missing, "{r}");
}
