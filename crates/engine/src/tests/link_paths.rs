//! Paths stored with linked files and SVG images are followed only on this computer or on the
//! document's own share (`fileio::document_path`): opening a document, Link Info, watching linked
//! files, and the images an SVG file links to.

use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};

use crate::cmd::fileio::touched;
use crate::tests_links::{BLUE, Folder, RED, image, open, place, png, save, session, write};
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
    assert!(s.link_stamps.keys().all(|(_, p)| !far.contains(&p.path)), "{:?}", s.link_stamps.keys());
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

/// Saving a file refreshes the documents that place it, where they store its path and where it was found
/// elsewhere, but not a document whose opener may not read there.
#[test]
fn a_save_refreshes_placed_documents_whose_opener_may_read_the_file() {
    for elsewhere in [false, true] {
        let dir = Folder::new("placed-found");
        let other = Folder::new("placed-found-other");
        let badge = dir.file("badge.vectorcraft");
        let mut s = session();
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
        s.execute("document.save", &json!({"path": badge})).unwrap();
        let source = s.doc().unwrap().uid;
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let id = if elsewhere { place_badge(&mut s, &badge, None) } else { place(&mut s, &badge) };
        let parent = s.active_index().unwrap();
        let st = s.doc_mut().unwrap();
        st.path = Some(dir.file("doc.vectorcraft"));
        st.opened_by = crate::file_access::AutomationRoots::new(&[&other.0], &[]).unwrap();
        let Some(NodeKind::PlacedDocument(placed)) = st.doc.node(id).map(|node| &node.kind) else { panic!("not a placed document") };
        assert_eq!(placed.link.path == badge, !elsewhere);
        let before = placed_key(&s, parent, id).to_owned();

        s.execute("document.activate", &json!({"index": 0})).unwrap();
        s.execute("shape.ellipse", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let reply = s.execute("document.save", &json!({"path": badge})).unwrap();
        assert_eq!(reply["warnings"], json!([]));
        assert_eq!(placed_key(&s, parent, id), before, "the opener may not read the file");

        s.execute("document.activate", &json!({"index": parent})).unwrap();
        s.doc_mut().unwrap().opened_by = None;
        s.execute("document.activate", &json!({"index": 0})).unwrap();
        s.execute("document.save", &json!({"path": badge})).unwrap();
        let updated = placed_key(&s, parent, id).to_owned();
        assert_ne!(updated, before, "the opener may read every file");

        std::fs::remove_file(&badge).unwrap();
        assert!(crate::cmd::links::refresh_placed(&mut s, source, &badge).is_empty());
        assert_eq!(placed_key(&s, parent, id), updated, "a missing file keeps what it showed");
    }
}

/// A save whose file a document can't take, here since it would reach past the canvas, succeeds, and its
/// reply names that document and the reason. Every placement in that document keeps what it showed. A
/// document that takes the file is updated without a warning.
#[test]
fn a_save_tells_which_document_refused_the_new_version_of_a_placed_file() {
    let dir = Folder::new("placed-refused");
    let badge = dir.file("badge.vectorcraft");
    let mut s = session();
    s.execute("artboard.setProps", &json!({"index": 0, "width": 100, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    s.execute("document.save", &json!({"path": badge})).unwrap();
    // One document finds the file beside it, one stores its path, and one shows it at its own size. Each
    // also has a second placement at its own size.
    let mut placed = vec![];
    for (name, elsewhere, scale) in [("found", true, 10_000.0), ("stored", false, 10_000.0), ("small", false, 1.0)] {
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let id = if elsewhere { place_badge(&mut s, &badge, None) } else { place(&mut s, &badge) };
        let second = place(&mut s, &badge);
        let parent = s.active_index().unwrap();
        let st = s.doc_mut().unwrap();
        st.path = Some(dir.file(&format!("{name}.vectorcraft")));
        let Some(NodeKind::PlacedDocument(p)) = std::sync::Arc::make_mut(&mut st.doc).node_mut(id).map(|node| &mut node.kind) else {
            panic!("not a placed document")
        };
        p.xf = craft_geom::Affine::scale(scale);
        p.placement.preserve = vectorcraft_doc::links::Preserve::Transforms;
        placed.extend([id, second].map(|id| (parent, id, placed_key(&s, parent, id).to_owned())));
    }
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "width": 1200, "height": 800})).unwrap();
    let saved = s.execute("document.save", &json!({})).unwrap();
    let warning = |name: &str| {
        let reason = crate::session::OUT_OF_RANGE;
        format!("the open document “{name}.vectorcraft” could not be updated to show this version of the file: {reason}")
    };
    assert_eq!(saved["warnings"], json!([warning("found"), warning("stored")]));
    assert!(!s.doc().unwrap().is_dirty(), "the file is saved");
    let updated: Vec<bool> = placed.iter().map(|(parent, id, before)| placed_key(&s, *parent, *id) != before).collect();
    assert_eq!(updated, [false, false, false, false, true, true]);
}

/// Update Links and Relink refuse a file that would make an object reach past the canvas, whether or not
/// that object is selected, and every object keeps what it showed.
#[test]
fn a_file_too_large_for_an_unselected_placement_is_refused() {
    let dir = Folder::new("placed-unselected");
    let (badge, wide) = (dir.file("badge.vectorcraft"), dir.file("wide.vectorcraft"));
    let save = |path: &str, width: u32| {
        let mut s = session();
        s.execute("artboard.setProps", &json!({"index": 0, "width": width, "height": 100})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
        s.execute("document.save", &json!({"path": path})).unwrap();
    };
    save(&badge, 100);
    save(&wide, 1200);
    let mut s = session();
    let large = place(&mut s, &badge);
    let small = place(&mut s, &badge);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(NodeKind::PlacedDocument(p)) = doc.node_mut(large).map(|node| &mut node.kind) else { panic!("not a placed document") };
    p.xf = craft_geom::Affine::scale(10_000.0);
    p.placement.preserve = vectorcraft_doc::links::Preserve::Transforms;
    assert_eq!(s.doc().unwrap().selection.objects.to_vec(), [small]);
    let before = [large, small].map(|id| placed_key(&s, 0, id).to_owned());

    let ids = [large.0, small.0];
    let relink = json!({"ids": ids, "path": wide, "preserve": "transforms"});
    let refused = s.execute("links.relink", &relink).unwrap_err();
    assert_eq!(refused.to_string(), crate::session::OUT_OF_RANGE);
    assert_eq!([large, small].map(|id| placed_key(&s, 0, id).to_owned()), before);

    std::fs::copy(&wide, &badge).unwrap();
    let refused = s.execute("links.update", &json!({"ids": ids})).unwrap_err();
    assert_eq!(refused.to_string(), crate::session::OUT_OF_RANGE);
    assert_eq!([large, small].map(|id| placed_key(&s, 0, id).to_owned()), before);

    // The one that stays on the canvas takes the file.
    s.execute("links.update", &json!({"ids": [small.0]})).unwrap();
    assert_ne!(placed_key(&s, 0, small), before[1]);
}

/// Placement Options refuse to fill an unselected image past the canvas: it keeps its place and its options.
#[test]
fn placement_options_that_take_an_unselected_image_past_the_canvas_are_refused() {
    let dir = Folder::new("placement-unselected");
    let pic = dir.file("pic.png");
    write(&pic, &png(600, 10, RED));
    let mut s = session();
    let large = place(&mut s, &pic);
    let small = place(&mut s, &pic);
    let Some(NodeKind::Image(im)) = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(large).map(|node| &mut node.kind) else {
        panic!("not an image")
    };
    im.xf = craft_geom::Affine::scale_non_uniform(1_000.0, 100_000.0);
    assert_eq!(s.doc().unwrap().selection.objects.to_vec(), [small]);
    let before = s.doc().unwrap().doc.clone();
    let fill = |id: NodeId| json!({"ids": [id.0], "preserve": "fill"});
    let refused = s.execute("links.placementOptions", &fill(large)).unwrap_err();
    assert_eq!(refused.to_string(), crate::session::OUT_OF_RANGE);
    assert_eq!(*s.doc().unwrap().doc, *before);
    s.execute("links.placementOptions", &fill(small)).unwrap();
}

/// A Relink that is refused because an unselected image would reach past the canvas leaves no copy of the
/// file in the document's folder.
#[test]
fn a_refused_relink_removes_its_copy() {
    let (dir, other) = (Folder::new("relink-refused"), Folder::new("relink-refused-from"));
    let (pic, wide) = (dir.file("pic.png"), other.file("wide.png"));
    write(&pic, &png(10, 10, RED));
    write(&wide, &png(120, 10, BLUE));
    let mut s = session();
    let large = place(&mut s, &pic);
    let small = place(&mut s, &pic);
    let st = s.doc_mut().unwrap();
    st.path = Some(dir.file("doc.vectorcraft"));
    let Some(NodeKind::Image(im)) = std::sync::Arc::make_mut(&mut st.doc).node_mut(large).map(|node| &mut node.kind) else { panic!("not an image") };
    im.xf = craft_geom::Affine::scale(100_000.0);
    assert_eq!(s.doc().unwrap().selection.objects.to_vec(), [small]);

    let relink = |id: NodeId| json!({"ids": [id.0], "path": wide, "copy": true, "preserve": "transforms"});
    let refused = s.execute("links.relink", &relink(large)).unwrap_err();
    assert_eq!(refused.to_string(), crate::session::OUT_OF_RANGE);
    let copy = dir.file("wide.png");
    assert!(!std::path::Path::new(&copy).exists(), "nothing links to a copy");
    s.execute("links.relink", &relink(small)).unwrap();
    assert!(std::path::Path::new(&copy).exists(), "CONTROL: a Relink that succeeds keeps its copy");
}

/// The warnings of the documents a save could not update follow what the file itself loses.
#[test]
fn the_warnings_of_documents_not_updated_follow_those_of_the_file() {
    let mut reply = json!({"path": "a.vectorcraft", "warnings": ["the file's own"]});
    crate::cmd::fileio::add_save_warnings(&mut reply, vec![]);
    assert_eq!(reply["warnings"], json!(["the file's own"]));
    crate::cmd::fileio::add_save_warnings(&mut reply, vec!["a document's".into()]);
    assert_eq!(reply, json!({"path": "a.vectorcraft", "warnings": ["the file's own", "a document's"]}));
}

/// Two groups that show the same missing artboard give one warning. Other placements update.
#[test]
fn a_save_tells_of_a_placed_artboard_the_file_no_longer_has() {
    let dir = Folder::new("placed-artboard-gone");
    let badge = dir.file("badge.vectorcraft");
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 100, "height": 100})).unwrap();
    s.execute("document.save", &json!({"path": badge})).unwrap();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let mut place_page = |page: u32| {
        let placed = s.execute("file.place", &json!({"path": badge, "link": true, "page": page})).unwrap();
        NodeId(placed["ids"][0].as_u64().unwrap())
    };
    let (kept, gone, also_gone) = (place_page(1), place_page(2), place_page(2));
    let parent = s.active_index().unwrap();
    let st = s.doc_mut().unwrap();
    st.path = Some(dir.file("doc.vectorcraft"));
    let doc = std::sync::Arc::make_mut(&mut st.doc);
    let Some(NodeKind::PlacedDocument(p)) = doc.node_mut(also_gone).map(|n| &mut n.kind) else { panic!("not a placed document") };
    p.link.path = dir.file("old/badge.vectorcraft");
    p.link.relative = None;
    assert_eq!(s.linked_file(also_gone.0).as_deref(), Some(badge.as_str()));
    let before = [kept, gone, also_gone].map(|id| placed_key(&s, parent, id).to_owned());

    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute("artboard.delete", &json!({"index": 1})).unwrap();
    let saved = s.execute("document.save", &json!({})).unwrap();
    let warning =
        "the open document “doc.vectorcraft” could not be updated to show this version of the file: page 2: `badge.vectorcraft` has 1 artboard";
    assert_eq!(saved["warnings"], json!([warning]));
    let after = [kept, gone, also_gone].map(|id| placed_key(&s, parent, id).to_owned());
    assert_ne!(after[0], before[0]);
    assert_eq!(after[1..], before[1..]);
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

/// The stored path of the links of [`placed_in_folders`], where no file is looked for.
const STALE: &str = r"\\192.0.2.1\share\x.png";

/// An open document in `dir` with two linked images that store the path [`STALE`] and show one
/// content, whose relative paths lead to equal files `a/x.png` and `b/x.png`.
fn placed_in_folders(dir: &Folder) -> (Session, [NodeId; 2]) {
    let mut s = session();
    let ids = ["a/x.png", "b/x.png"].map(|relative| {
        let path = dir.file(relative);
        write(&path, &png(600, 300, RED));
        let id = place(&mut s, &path);
        let link = image_link_mut(&mut s, id);
        link.path = STALE.into();
        link.relative = Some(relative.into());
        id
    });
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    let [a, b] = ids.map(|id| image(&s, id).key);
    assert_eq!(a, b, "one content");
    (s, ids)
}

/// Where the file of the link of image `id` is stored to be.
fn link_path(s: &Session, id: NodeId) -> std::path::PathBuf {
    image(s, id).link.unwrap().path.into()
}

fn image_link_mut(s: &mut Session, id: NodeId) -> &mut vectorcraft_doc::LinkInfo {
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(NodeKind::Image(im)) = doc.node_mut(id).map(|n| &mut n.kind) else { panic!("not an image") };
    im.link.as_mut().unwrap()
}

/// The Links panel, Check Links, the missing-link markers and the file search follow the relative
/// path of each object, also of objects that store one path and show one content.
#[test]
fn each_objects_relative_path_gives_its_status() {
    let dir = Folder::new("status-per-relative");
    let (mut s, [first, second]) = placed_in_folders(&dir);
    let found = |s: &mut Session, id: NodeId| {
        let list = s.execute("links.list", &json!({})).unwrap();
        let row = list["links"].as_array().unwrap().iter().find(|row| row["id"] == id.0).unwrap().clone();
        (row["status"].as_str().unwrap().to_string(), row["found"].as_str().map(std::path::PathBuf::from))
    };
    let [a, b] = ["a", "b"].map(|folder| dir.0.join(folder).join("x.png"));
    assert_eq!(found(&mut s, first), ("ok".to_string(), Some(a.clone())));
    assert_eq!(found(&mut s, second), ("ok".to_string(), Some(b.clone())));
    let st = s.doc().unwrap();
    let base = crate::cmd::links::LinkBase::of(st);
    let read: Vec<std::path::PathBuf> = crate::cmd::links::files_linked(&st.doc, base).into_iter().map(Into::into).collect();
    assert_eq!(read, [a.clone(), b.clone()], "a script may read both files");

    std::fs::remove_file(&a).unwrap();
    assert_eq!(found(&mut s, first), ("missing".to_string(), None));
    assert_eq!(found(&mut s, second), ("ok".to_string(), Some(b.clone())));
    let check = s.execute("links.check", &json!({})).unwrap();
    assert_eq!((&check["missing"], check["links"].as_array().unwrap().len()), (&json!(1), 2), "{check}");
    let st = s.doc().unwrap();
    let base = crate::cmd::links::LinkBase::of(st);
    assert_eq!(crate::cmd::links::missing_markers(&st.doc, base), [first]);
    let sought: Vec<_> = crate::cmd::links::files_to_find(st, None).into_iter().map(|(_, ids)| ids).collect();
    assert_eq!(sought, [vec![first]]);

    // Files that are both missing stay one row.
    std::fs::remove_file(&b).unwrap();
    let check = s.execute("links.check", &json!({})).unwrap();
    assert_eq!(check["links"].as_array().unwrap().len(), 1, "{check}");
    assert_eq!(check["links"][0]["ids"], json!([first.0, second.0]));
}

/// A file at the stored path takes precedence over both relative paths.
#[test]
fn check_links_prefers_the_stored_path_for_both_objects() {
    let dir = Folder::new("check-stored-path");
    let (mut s, ids) = placed_in_folders(&dir);
    let stored = dir.file("stored/x.png");
    write(&stored, &png(600, 300, RED));
    for id in ids {
        image_link_mut(&mut s, id).path.clone_from(&stored);
    }
    let r = s.execute("links.check", &json!({})).unwrap();
    assert_eq!(r["links"].as_array().unwrap().len(), 1, "{r}");
    let row = &r["links"][0];
    assert_eq!(row["ids"], json!(ids.map(|id| id.0)));
    assert_eq!(row["status"], "ok");
    assert_eq!(row["path"], stored);
    assert_eq!(row.get("found"), None);
}

/// Both links find the file by name when neither relative path leads to a file.
#[test]
fn check_links_groups_both_objects_at_the_file_beside_the_document() {
    let dir = Folder::new("check-file-by-name");
    let (mut s, [first, second]) = placed_in_folders(&dir);
    image_link_mut(&mut s, first).relative = None;
    std::fs::remove_file(dir.file("b/x.png")).unwrap();
    let beside = dir.file("x.png");
    write(&beside, &png(600, 300, RED));
    let r = s.execute("links.check", &json!({})).unwrap();
    assert_eq!(r["links"].as_array().unwrap().len(), 1, "{r}");
    let row = &r["links"][0];
    assert_eq!(row["ids"], json!([first.0, second.0]));
    assert_eq!(row["status"], "ok");
    assert_eq!(row["found"], beside);
}

/// Relink to Folder and its missing-in-folder scope leave alone an object whose own file is there.
#[test]
fn relink_to_folder_takes_only_the_objects_whose_file_is_missing() {
    let dir = Folder::new("relink-per-relative");
    let (mut s, [first, second]) = placed_in_folders(&dir);
    std::fs::remove_file(dir.file("a/x.png")).unwrap();
    write(&dir.file("new/x.png"), &png(600, 300, RED));
    write(&dir.file("new/y.png"), &png(600, 300, RED));
    let other = place(&mut s, &dir.file("new/y.png"));
    let r = s.execute("links.relink", &json!({"ids": [other.0], "path": dir.file("new/y.png"), "scope": "missingInFolder"})).unwrap();
    assert_eq!(r["relinked"], json!([other.0, first.0]), "{r}");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": []})).unwrap();
    let r = s.execute("links.relink", &json!({"folder": dir.file("new")})).unwrap();
    assert_eq!(r["relinked"], json!([first.0]), "{r}");
    assert_eq!(link_path(&s, second), std::path::Path::new(STALE));
}

/// Relink All includes links that find the same file or are missing the same file.
#[test]
fn relink_all_matches_the_file_each_object_finds() {
    let dir = Folder::new("relink-all-per-relative");
    let (mut s, [first, second]) = placed_in_folders(&dir);
    let replacement = dir.file("replacement.png");
    write(&replacement, &png(200, 100, RED));
    let params = json!({"ids": [first.0], "path": replacement, "scope": "all"});
    let r = s.execute("links.relink", &params).unwrap();
    assert_eq!(r["relinked"], json!([first.0]), "{r}");
    assert_eq!(link_path(&s, first), std::path::Path::new(&replacement));
    assert_eq!(link_path(&s, second), std::path::Path::new(STALE));

    s.execute("edit.undo", &json!({})).unwrap();
    for file in ["a/x.png", "b/x.png"] {
        std::fs::remove_file(dir.file(file)).unwrap();
    }
    let r = s.execute("links.relink", &params).unwrap();
    assert_eq!(r["relinked"], json!([first.0, second.0]), "{r}");
    assert_eq!(link_path(&s, second), std::path::Path::new(&replacement));

    s.execute("edit.undo", &json!({})).unwrap();
    image_link_mut(&mut s, first).relative = None;
    write(&dir.file("x.png"), &png(600, 300, RED));
    let r = s.execute("links.relink", &params).unwrap();
    assert_eq!(r["relinked"], json!([first.0, second.0]), "{r}");
    let replaced = std::path::PathBuf::from(replacement);
    assert_eq!([first, second].map(|id| link_path(&s, id)), [replaced.clone(), replaced]);
}

/// Update Links gives each object the file at its own relative path. An object in a symbol that
/// stores the updated object's path and shows its content, but finds another file, is left alone.
#[test]
fn update_links_reads_the_file_at_each_objects_relative_path() {
    let dir = Folder::new("update-per-relative");
    let (mut s, [first, second]) = placed_in_folders(&dir);
    let old = image(&s, first).key;
    write(&dir.file("b/x.png"), &png(400, 200, RED));
    let r = s.execute("links.update", &json!({})).unwrap();
    assert_eq!((&r["updated"], &r["missing"]), (&json!([second.0]), &json!([])), "{r}");
    assert_eq!((image(&s, first).key, link_path(&s, first)), (old.clone(), STALE.into()));
    assert_eq!((image(&s, second).width, link_path(&s, second)), (400, dir.0.join("b").join("x.png")));
    s.execute("edit.undo", &json!({})).unwrap();

    s.execute("symbol.new", &json!({"name": "Mark", "ids": [second.0]})).unwrap();
    write(&dir.file("a/x.png"), &png(200, 100, RED));
    let r = s.execute("links.update", &json!({"ids": [first.0]})).unwrap();
    assert_eq!(r["updated"], json!([first.0]), "{r}");
    let mut nested = vec![];
    s.doc().unwrap().doc.visit_images(|n, im| {
        if n.id != first {
            nested.push((im.key.clone(), im.link.as_ref().unwrap().relative.clone()));
        }
    });
    assert_eq!(nested, [(old, Some("b/x.png".to_string()))]);
    assert_eq!(image(&s, first).width, 200);
}

/// Opening a document links each object to the file it finds. When only one of the files is there,
/// the other object's file is listed as missing.
#[test]
fn opening_links_each_object_to_the_file_it_finds() {
    let dir = Folder::new("open-per-relative");
    let (mut s, [first, second]) = placed_in_folders(&dir);
    let doc = dir.file("doc.vectorcraft");
    std::fs::write(&doc, vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    open(&mut s, &doc);
    assert_eq!([first, second].map(|id| link_path(&s, id)), ["a", "b"].map(|folder| dir.0.join(folder).join("x.png")));

    std::fs::remove_file(dir.file("a/x.png")).unwrap();
    let mut s = Session::new();
    let r = open(&mut s, &doc);
    let missing: Vec<&Value> = r["missingLinks"].as_array().unwrap().iter().map(|row| &row["ids"]).collect();
    assert_eq!(missing, [&json!([first.0])], "{r}");
    assert_eq!(link_path(&s, second), dir.0.join("b").join("x.png"));
}

/// Embed reads the file at each object's own relative path for images that show their preview.
#[test]
fn embed_reads_the_file_at_each_objects_relative_path() {
    let dir = Folder::new("embed-per-relative");
    let (s, ids) = placed_in_folders(&dir);
    let doc = dir.file("doc.vectorcraft");
    std::fs::write(&doc, vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    for file in ["a/x.png", "b/x.png"] {
        std::fs::remove_file(dir.file(file)).unwrap();
    }
    let mut s = Session::new();
    let r = open(&mut s, &doc);
    assert_eq!(r["missingLinks"].as_array().unwrap().len(), 1, "both show their preview: {r}");
    write(&dir.file("a/x.png"), &png(200, 100, RED));
    write(&dir.file("b/x.png"), &png(400, 200, RED));
    s.execute("links.embed", &json!({"ids": ids.map(|id| id.0)})).unwrap();
    let embedded = ids.map(|id| image(&s, id)).map(|im| (im.width, im.link.is_none()));
    assert_eq!(embedded, [(200, true), (400, true)]);
}

/// Embed uses the file read ahead for each preview and keeps a missing file linked.
#[test]
fn embed_handoff_keeps_the_missing_preview_linked() {
    use vectorcraft_color::cms::{Cms, ColorSettings, Policy, with_active};

    let dir = Folder::new("embed-handoff-per-relative");
    let (s, [first, second]) = placed_in_folders(&dir);
    let doc = dir.file("doc.vectorcraft");
    std::fs::write(&doc, vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    let [a, b] = ["a/x.png", "b/x.png"].map(|file| dir.file(file));
    std::fs::remove_file(&a).unwrap();
    std::fs::remove_file(&b).unwrap();
    let settings = ColorSettings { rgb_policy: Policy::Convert, cmyk_policy: Policy::Convert, ..Default::default() };
    with_active(std::sync::Arc::new(Cms::new(&settings).unwrap()), || {
        let mut s = Session::new();
        let r = open(&mut s, &doc);
        assert_eq!(r["missingLinks"][0]["ids"], json!([first.0, second.0]));
        let show = |s: &Session, id| {
            let im = image(s, id);
            let proxy = s.doc().unwrap().doc.images.get(&im.key).unwrap().is_proxy();
            (im.link.unwrap(), proxy)
        };
        let (first_link, first_proxy) = show(&s, first);
        let (second_link, second_proxy) = show(&s, second);
        assert_eq!([first_link.path.as_str(), second_link.path.as_str()], [STALE, STALE]);
        assert_eq!([first_proxy, second_proxy], [true, true]);
        write(&a, &png(200, 100, RED));
        let params = json!({"ids": [first.0, second.0]});
        let read = s.prepare_embed(&params).unwrap().read().unwrap();
        s.hand_in_embed(Some(read));

        // Change what a fresh read would find.
        std::fs::remove_file(&a).unwrap();
        write(&b, &png(400, 200, RED));
        let r = s.execute("links.embed", &params).unwrap();
        assert_eq!(r["embedded"], json!([first.0]), "{r}");
        assert_eq!(r["missing"], json!([second.0]), "{r}");
        let embedded = image(&s, first);
        assert_eq!((embedded.width, embedded.height, embedded.link), (200, 100, None));
        assert_eq!(show(&s, second), (second_link, true));
    });
}

/// Each image given back gets the color it had in the first read, which another file under the same name
/// had taken off.
#[test]
fn giving_back_a_missing_file_gives_each_image_its_own_color() {
    use vectorcraft_color::{Color, Paint};
    let dir = Folder::new("give-back-colors");
    let (mut s, ids) = placed_in_folders(&dir);
    let mut now = (*s.doc().unwrap().doc).clone();
    let colors = [Color::rgb8(255, 0, 0), Color::BLACK].map(Paint::solid);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    for (id, color) in ids.into_iter().zip(&colors) {
        doc.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(color.clone()));
    }
    let mut links = crate::cmd::links::Resolved { missing: vec![json!({"ids": ids.map(|id| id.0)})], ..Default::default() };
    // Both name one file, so either can be the source of the other's pixels.
    let given = crate::cmd::links::give_back(&mut now, &s.doc().unwrap().doc, |_| ids, &mut links, false, None);
    assert!(!given.is_empty());
    let shown = ids.map(|id| now.node(id).unwrap().extras().colorize.as_deref().cloned());
    assert_eq!(shown, colors.map(Some));
}

/// Giving back the content of one missing file leaves an object with another relative path linked as
/// it was, and listed as missing.
#[test]
fn giving_back_a_missing_file_leaves_the_object_with_another_relative_path() {
    let dir = Folder::new("give-back-per-relative");
    let (mut s, [first, second]) = placed_in_folders(&dir);
    let mut now = (*s.doc().unwrap().doc).clone();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(NodeKind::Image(im)) = doc.node_mut(first).map(|n| &mut n.kind) else { panic!("not an image") };
    im.link.as_mut().unwrap().path = "x.png".into();
    let mut links = crate::cmd::links::Resolved { missing: vec![json!({"ids": [first.0, second.0]})], ..Default::default() };
    let source = |id: NodeId| Some(id).filter(|id| *id == first);
    let given = crate::cmd::links::give_back(&mut now, &s.doc().unwrap().doc, source, &mut links, false, None);
    assert_eq!(given.len(), 1);
    assert_eq!(links.missing, [json!({"ids": [second.0]})]);
    let path = |id: NodeId| match now.node(id).map(|n| &n.kind) {
        Some(NodeKind::Image(im)) => im.link.as_ref().unwrap().path.clone(),
        _ => panic!("not an image"),
    };
    assert_eq!((path(first), path(second)), ("x.png".to_string(), STALE.to_string()));
}

/// Packages the document `dir/doc.vectorcraft` open in `s` into `dir/out` → the reply, and the
/// package's folder.
fn package(s: &mut Session, dir: &Folder) -> (Value, std::path::PathBuf) {
    let r = s.execute("file.package", &json!({"folder": dir.file("out"), "copyFonts": false, "report": false})).unwrap();
    (r, dir.0.join("out/doc Folder"))
}

/// The bytes of the file that the relative path of image `id` of the document at `path` leads to.
fn packaged_bytes(path: &std::path::Path, id: NodeId) -> Vec<u8> {
    let doc = vectorcraft_format::load(&std::fs::read(path).unwrap()).unwrap();
    let Some(NodeKind::Image(im)) = doc.node(id).map(|n| &n.kind) else { panic!("not an image") };
    let relative = im.link.as_ref().unwrap().relative.as_ref().unwrap();
    std::fs::read(path.parent().unwrap().join(relative)).unwrap()
}

/// Objects that store one path which is gone are each packaged with the file their relative path
/// leads to.
#[test]
fn package_copies_the_file_each_object_finds() {
    let dir = Folder::new("package-per-relative");
    let (mut s, [first, second]) = placed_in_folders(&dir);
    write(&dir.file("b/x.png"), &png(600, 300, BLUE));
    let (r, folder) = package(&mut s, &dir);
    assert_eq!((&r["links"], &r["missingLinks"]), (&json!(2), &json!([])), "{r}");
    let doc = folder.join("doc.vectorcraft");
    assert_eq!(packaged_bytes(&doc, first), png(600, 300, RED));
    assert_eq!(packaged_bytes(&doc, second), png(600, 300, BLUE));
}

/// A file that only the second object's relative path leads to is copied. The first object's file is
/// reported missing, and its link keeps the place its relative path names.
#[test]
fn package_reports_only_the_object_whose_file_is_missing() {
    let dir = Folder::new("package-one-missing");
    let (mut s, [first, second]) = placed_in_folders(&dir);
    std::fs::remove_file(dir.file("a/x.png")).unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    // The document holds only a preview of the file.
    for blob in doc.images.values_mut() {
        blob.proxy = Some(blob.bytes.clone());
    }
    let (r, folder) = package(&mut s, &dir);
    assert_eq!((&r["links"], &r["missingLinks"]), (&json!(1), &json!(["x.png"])), "{r}");
    let path = folder.join("doc.vectorcraft");
    assert_eq!(packaged_bytes(&path, second), png(600, 300, RED));
    let doc = vectorcraft_format::load(&std::fs::read(&path).unwrap()).unwrap();
    let Some(NodeKind::Image(im)) = doc.node(first).map(|n| &n.kind) else { panic!("not an image") };
    let link = im.link.as_ref().unwrap();
    assert_eq!((link.path.as_str(), link.relative.as_deref()), (STALE, Some("../../a/x.png")));
}

/// Runs `f` → its result, and how many times it read a file whose path ends in `name`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn reads_of<T>(name: &str, f: impl FnOnce() -> T) -> (T, usize) {
    use crate::cmd::fileio::FILES_READ;
    FILES_READ.with(|r| r.borrow_mut().clear());
    let out = f();
    (out, FILES_READ.with(std::cell::RefCell::take).iter().filter(|path| path.ends_with(name)).count())
}

/// A document over the limit of files a package copies is refused at the first file past the limit. The
/// files after it are not read.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn package_reads_no_file_past_the_limit_of_copies() {
    use crate::cmd::package::COPIES_ALLOWED;
    let dir = Folder::new("package-limit");
    let mut s = session();
    for i in 0..5_u8 {
        let path = dir.file(&format!("{i}/pic.png"));
        write(&path, &png(8, 8, [i, 0, 0]));
        place(&mut s, &path);
    }
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    let params = json!({"folder": dir.file("out"), "copyFonts": false, "report": false});
    COPIES_ALLOWED.set(Some(2));
    let (r, reads) = reads_of("pic.png", || s.execute("file.package", &params));
    COPIES_ALLOWED.set(None);
    assert!(r.unwrap_err().to_string().contains("package dependencies in smaller parts"));
    assert_eq!((reads, dir.0.join("out").exists()), (3, false));
    let (r, reads) = reads_of("pic.png", || s.execute("file.package", &params).unwrap());
    assert_eq!((&r["links"], reads), (&json!(5), 5), "{r}");
}

#[test]
fn package_counts_a_placed_document_while_collecting_its_links() {
    use crate::cmd::package::COPIES_ALLOWED;
    let dir = Folder::new("package-nested-limit");
    let mut part = session();
    for (name, color) in [("red.png", RED), ("blue.png", BLUE)] {
        let path = dir.file(name);
        write(&path, &png(8, 8, color));
        place(&mut part, &path);
    }
    let path = dir.file("part.vectorcraft");
    save(&mut part, &path);
    let mut s = session();
    s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    let params = json!({"folder": dir.file("out"), "copyFonts": false, "report": false});

    COPIES_ALLOWED.set(Some(2));
    let r = s.execute("file.package", &params);
    COPIES_ALLOWED.set(None);
    assert!(r.unwrap_err().to_string().contains("package dependencies in smaller parts"));

    COPIES_ALLOWED.set(Some(3));
    let r = s.execute("file.package", &params);
    COPIES_ALLOWED.set(None);
    let r = r.unwrap();
    assert_eq!(r["links"], 3, "{r}");
}

/// The package tries an unreadable file once across stored paths. Held original bytes take a copy
/// slot. A preview alone leaves the file missing.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn package_reports_an_unreadable_file_when_no_more_can_be_copied() {
    use crate::cmd::fileio::with_read_limit;
    use crate::cmd::package::COPIES_ALLOWED;
    let dir = Folder::new("package-limit-unreadable");
    let mut s = session();
    let readable = png(8, 8, BLUE);
    let unreadable = png(600, 300, RED);
    let read_limit = readable.len();
    assert!(unreadable.len() > read_limit);
    write(&dir.file("ok/pic.png"), &readable);
    write(&dir.file("a/x.png"), &unreadable);
    // The readable file has the first link visited.
    place(&mut s, &dir.file("ok/pic.png"));
    for path in [STALE, r"\\192.0.2.1\other\x.png"] {
        let id = place(&mut s, &dir.file("a/x.png"));
        let link = image_link_mut(&mut s, id);
        link.path = path.into();
        link.relative = Some("a/x.png".into());
    }
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    let params = json!({"folder": dir.file("held"), "copyFonts": false, "report": false});
    let run = |s: &mut Session, params: &Value, slots| {
        COPIES_ALLOWED.set(Some(slots));
        let result = reads_of("x.png", || with_read_limit(read_limit, || s.execute("file.package", params)));
        COPIES_ALLOWED.set(None);
        result
    };
    let (r, reads) = run(&mut s, &params, 1);
    assert!(r.unwrap_err().to_string().contains("package dependencies in smaller parts"));
    assert_eq!(reads, 1);
    assert!(!dir.0.join("held").exists());

    let (r, reads) = run(&mut s, &params, 2);
    let r = r.unwrap();
    assert_eq!((&r["links"], &r["missingLinks"], reads), (&json!(2), &json!([]), 1), "{r}");
    let folder = std::path::Path::new(r["folder"].as_str().unwrap());
    assert!(std::fs::read(folder.join("Links").join("x.png")).unwrap() == unreadable, "the copy must match the original bytes");

    for blob in std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).images.values_mut() {
        blob.proxy = Some(blob.bytes.clone());
    }
    let params = json!({"folder": dir.file("out"), "copyFonts": false, "report": false});
    for limit in [2, 1] {
        let (r, read) = run(&mut s, &params, limit);
        let r = r.unwrap();
        assert_eq!((&r["links"], &r["missingLinks"], read), (&json!(1), &json!(["x.png", "x.png"]), 1), "limit {limit}: {r}");
    }
}

/// Copies with one name are numbered in link visit order, including held versions of a file.
#[test]
fn package_numbers_held_versions_in_link_visit_order() {
    let dir = Folder::new("package-held-order");
    let (gone, other) = (dir.file("x.png"), dir.file("other/x.png"));
    let green = [0, 255, 0];
    write(&other, &png(600, 300, green));
    let mut s = session();
    write(&gone, &png(600, 300, RED));
    place(&mut s, &gone);
    place(&mut s, &other);
    write(&gone, &png(600, 300, BLUE));
    place(&mut s, &gone);
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    let check = |s: &mut Session, case: &str| {
        let (r, folder) = package(s, &dir);
        assert_eq!((&r["links"], &r["missingLinks"]), (&json!(3), &json!([])), "{case}: {r}");
        let copies = ["x.png", "x 2.png", "x 3.png"].map(|name| std::fs::read(folder.join("Links").join(name)).unwrap());
        assert!(copies == [RED, green, BLUE].map(|color| png(600, 300, color)), "{case}: {r}");
        std::fs::remove_dir_all(dir.0.join("out")).unwrap();
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&gone, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Where permissions don't hold (root), the file is read.
        if std::fs::read(&gone).is_err() {
            check(&mut s, "unreadable");
        }
    }
    std::fs::remove_file(&gone).unwrap();
    check(&mut s, "missing");
}

/// Writes a PDF with one page per entry in `fonts`. `None` leaves the page blank.
fn write_typed_pdf(dir: &Folder, relative: &str, fonts: &[Option<&str>]) {
    let mut art = session();
    for (page, font) in fonts.iter().enumerate() {
        let x = page * 1000;
        if page > 0 {
            art.execute("artboard.new", &json!({"x": x, "y": 0, "width": 400, "height": 300})).unwrap();
        }
        if let Some(font) = font {
            art.execute("text.create", &json!({"x": x + 10, "y": 40, "text": "Page", "font": font})).unwrap();
        }
    }
    let pdf = art.execute("document.serialize", &json!({"format": "pdf", "preserveEditing": false})).unwrap();
    write(&dir.file(relative), &vectorcraft_format::base64_decode(pdf["dataBase64"].as_str().unwrap()).unwrap());
}

/// Places `page` of `dir/relative` with a stored path on another computer, so that only the relative
/// path leads to the file.
fn place_by_relative(s: &mut Session, dir: &Folder, relative: &str, page: u32) {
    let placed = s.execute("file.place", &json!({"path": dir.file(relative), "page": page})).unwrap();
    let id = NodeId(placed["ids"][0].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(NodeKind::PlacedDocument(p)) = doc.node_mut(id).map(|n| &mut n.kind) else { panic!("not a placed document") };
    p.link.path = r"\\192.0.2.1\share\x.pdf".into();
    p.link.relative = Some(relative.into());
}

/// The package reads a PDF once across stored paths in either mode. It reads the raster image only
/// with Copy Links on.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn package_reads_a_file_that_two_stored_paths_lead_to_once() {
    use crate::cmd::fileio::FILES_READ;
    let dir = Folder::new("package-fonts-one-read");
    write_typed_pdf(&dir, "a/x.pdf", &[Some("SourceSans3-Regular"), Some("SourceSans3-Semibold")]);
    let mut s = session();
    s.execute("file.place", &json!({"path": dir.file("a/x.pdf"), "page": 1})).unwrap();
    place_by_relative(&mut s, &dir, "a/x.pdf", 2);
    let pic = dir.file("pic.png");
    write(&pic, &png(8, 8, BLUE));
    place(&mut s, &pic);
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    for (copy_links, links) in [(true, 2), (false, 0)] {
        let params = json!({"copyLinks": copy_links, "copyFonts": true, "report": false});
        FILES_READ.with(|r| r.borrow_mut().clear());
        let r = s.execute("file.package", &params).unwrap();
        let reads = FILES_READ.with(std::cell::RefCell::take);
        let count = |name: &str| reads.iter().filter(|path| path.ends_with(name)).count();
        assert_eq!(count("x.pdf"), 1, "copyLinks {copy_links}: {reads:?}");
        assert_eq!(count("pic.png"), usize::from(copy_links), "copyLinks {copy_links}: {reads:?}");
        assert_eq!((&r["links"], &r["fonts"], &r["skippedFonts"]), (&json!(links), &json!(2), &json!([])), "copyLinks {copy_links}: {r}");
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn package_reads_fonts_from_the_held_bytes_of_an_unreadable_pdf() {
    use crate::cmd::fileio::with_read_limit;
    let dir = Folder::new("package-fonts-unreadable");
    let mut s = session();
    // The document holds two versions of the one file.
    for font in ["SourceSans3-Regular", "SourceSans3-Semibold"] {
        write_typed_pdf(&dir, "a/x.pdf", &[Some(font)]);
        place_by_relative(&mut s, &dir, "a/x.pdf", 1);
    }
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    let pdf_len = std::fs::read(dir.file("a/x.pdf")).unwrap().len();
    let params = json!({"copyLinks": false, "copyFonts": true, "report": false});
    let (r, reads) = reads_of("x.pdf", || with_read_limit(pdf_len - 1, || s.execute("file.package", &params).unwrap()));
    assert_eq!(reads, 1);
    assert_eq!((&r["links"], &r["fonts"], &r["skippedFonts"]), (&json!(0), &json!(2), &json!([])), "{r}");
}

/// The fonts of placed pages are read from the file each object finds, with and without its copy.
#[test]
fn package_reads_the_fonts_of_the_page_each_object_finds() {
    let dir = Folder::new("package-fonts-per-relative");
    let mut s = session();
    for (relative, page, fonts) in [("a/x.pdf", 1, &[Some("SourceSans3-Regular")][..]), ("b/x.pdf", 2, &[None, Some("SourceSans3-Semibold")][..])] {
        write_typed_pdf(&dir, relative, fonts);
        place_by_relative(&mut s, &dir, relative, page);
    }
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    // The document holds only previews, so the fonts come from the files.
    for blob in std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).images.values_mut() {
        blob.proxy = Some(blob.bytes.clone());
    }
    for (copy_links, links) in [(true, 2), (false, 0)] {
        let r = s.execute("file.package", &json!({"copyLinks": copy_links, "report": false})).unwrap();
        assert_eq!((&r["links"], &r["fonts"], &r["skippedFonts"]), (&json!(links), &json!(2), &json!([])), "copyLinks {copy_links}: {r}");
    }
}

/// The content the document holds stands for each missing file: once for objects that show one
/// content, and apart for an object that shows another.
#[test]
fn package_keeps_apart_the_held_content_of_files_missing_at_one_path() {
    let dir = Folder::new("package-held-per-content");
    let (mut s, [first, second]) = placed_in_folders(&dir);
    write(&dir.file("c/x.png"), &png(600, 300, BLUE));
    let third = place(&mut s, &dir.file("c/x.png"));
    let link = image_link_mut(&mut s, third);
    link.path = STALE.into();
    link.relative = Some("c/x.png".into());
    for folder in ["a", "b", "c"] {
        std::fs::remove_dir_all(dir.0.join(folder)).unwrap();
    }
    let (r, folder) = package(&mut s, &dir);
    assert_eq!((&r["links"], &r["missingLinks"]), (&json!(2), &json!([])), "{r}");
    let doc = folder.join("doc.vectorcraft");
    let read = [first, second, third].map(|id| packaged_bytes(&doc, id));
    assert_eq!(read, [RED, RED, BLUE].map(|color| png(600, 300, color)));
}

/// Places `dir/x.png` twice as red and once more after it became blue, in a session whose document is
/// `dir/doc.vectorcraft`. The three links have one place.
fn placed_as_two_versions(dir: &Folder) -> (Session, [NodeId; 3]) {
    let path = dir.file("x.png");
    let mut s = session();
    write(&path, &png(600, 300, RED));
    let [first, second] = [(); 2].map(|()| place(&mut s, &path));
    write(&path, &png(600, 300, BLUE));
    let ids = [first, second, place(&mut s, &path)];
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    let links = ids.map(|id| image(&s, id).link.unwrap());
    assert!(links.iter().all(|l| (&l.path, &l.relative) == (&links[0].path, &links[0].relative)), "one place");
    (s, ids)
}

/// Objects that hold different versions of one missing file are each packaged with the version they
/// show, and those that show one version share its copy.
#[test]
fn package_copies_each_version_held_of_one_missing_file() {
    let dir = Folder::new("package-held-versions");
    let (mut s, ids) = placed_as_two_versions(&dir);
    std::fs::remove_file(dir.file("x.png")).unwrap();
    let (r, folder) = package(&mut s, &dir);
    assert_eq!((&r["links"], &r["missingLinks"]), (&json!(2), &json!([])), "{r}");
    let doc = folder.join("doc.vectorcraft");
    assert_eq!(ids.map(|id| packaged_bytes(&doc, id)), [RED, RED, BLUE].map(|color| png(600, 300, color)));
}

/// Objects that show different versions of one file that is found are all packaged with that file.
#[test]
fn package_copies_a_file_that_is_found_once_for_every_version_shown() {
    let dir = Folder::new("package-found-versions");
    let (mut s, ids) = placed_as_two_versions(&dir);
    let (r, folder) = package(&mut s, &dir);
    assert_eq!((&r["links"], &r["missingLinks"]), (&json!(1), &json!([])), "{r}");
    let doc = folder.join("doc.vectorcraft");
    assert_eq!(ids.map(|id| packaged_bytes(&doc, id)), [BLUE; 3].map(|color| png(600, 300, color)));
}

/// The versions held of a file that is there but can't be read are packaged as those of a missing one.
#[cfg(unix)]
#[test]
fn package_copies_each_version_held_of_an_unreadable_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Folder::new("package-unreadable-versions");
    let (mut s, ids) = placed_as_two_versions(&dir);
    let path = dir.file("x.png");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Where permissions don't hold (root), the file is read.
    let enforced = std::fs::read(&path).is_err();
    let (r, folder) = package(&mut s, &dir);
    let (links, colors) = if enforced { (2, [RED, RED, BLUE]) } else { (1, [BLUE; 3]) };
    assert_eq!((&r["links"], &r["missingLinks"]), (&json!(links), &json!([])), "{r}");
    let doc = folder.join("doc.vectorcraft");
    assert_eq!(ids.map(|id| packaged_bytes(&doc, id)), colors.map(|color| png(600, 300, color)));
}

/// The links of a placed document are packaged by the same rule, and the content it holds of a
/// missing file is told from the content the packaged document holds of a file missing at that path.
#[test]
fn package_copies_the_file_each_object_of_a_placed_document_finds() {
    let dir = Folder::new("package-nested-per-relative");
    let (part, [first, second]) = placed_in_folders(&dir);
    write(&dir.file("b/x.png"), &png(600, 300, BLUE));
    let options = vectorcraft_format::SaveOptions { include_linked: true, ..Default::default() };
    write(&dir.file("part.vectorcraft"), &vectorcraft_format::save_with(&part.doc().unwrap().doc, &options).unwrap());
    let mut s = session();
    s.execute("file.place", &json!({"path": dir.file("part.vectorcraft"), "link": true})).unwrap();
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    let (r, folder) = package(&mut s, &dir);
    assert_eq!((&r["links"], &r["missingLinks"]), (&json!(3), &json!([])), "{r}");
    let copy = folder.join("Links/part.vectorcraft");
    assert_eq!(packaged_bytes(&copy, first), png(600, 300, RED));
    assert_eq!(packaged_bytes(&copy, second), png(600, 300, BLUE));

    // An image of the packaged document stores the same path and shows the blue content.
    let own = place(&mut s, &dir.file("b/x.png"));
    let link = image_link_mut(&mut s, own);
    link.path = STALE.into();
    link.relative = None;
    for folder in ["a", "b", "out"] {
        std::fs::remove_dir_all(dir.0.join(folder)).unwrap();
    }
    let (r, folder) = package(&mut s, &dir);
    assert_eq!((&r["links"], &r["missingLinks"]), (&json!(3), &json!([])), "{r}");
    assert_eq!(packaged_bytes(&folder.join("doc.vectorcraft"), own), png(600, 300, BLUE));
    let copy = folder.join("Links/part.vectorcraft");
    assert_eq!([first, second].map(|id| packaged_bytes(&copy, id)), [png(600, 300, RED), png(600, 300, RED)]);
}
