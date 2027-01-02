//! Missing linked files looked for in a folder on threads of their own (`links.findFiles`), the
//! files found ranked by the size and hash saved with each link, and `links.relink {copy}`, which
//! puts the file in the document's folder without replacing a file there.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};

use crate::cmd::findfiles::{self, Rules};
use crate::tests_links::{BLUE, RED, place, png};
use crate::{EngineError, Session};

include!("../../../engine/src/tests/support/linkfiles.rs");

/// Place the file at `path`, linked → its id.
fn placed(s: &mut Session, path: &Path) -> u64 {
    place(s, &path.to_string_lossy()).0
}

/// `links.findFiles {}` once the search ended ([`WAIT`] at most).
fn finished(s: &mut Session) -> Value {
    let until = Instant::now() + WAIT;
    loop {
        let r = s.execute("links.findFiles", &json!({})).unwrap();
        if r["state"] != "searching" || Instant::now() > until {
            return r;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The files a search found for the linked file named `name`, best first: (path below `root`,
/// match, whether the name's letter case differs).
fn found(r: &Value, name: &str, root: &Path) -> Vec<(String, String, bool)> {
    let link = r["links"].as_array().unwrap().iter().find(|l| l["name"] == name).unwrap_or_else(|| panic!("{name} in {r}"));
    link["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            let path = Path::new(f["path"].as_str().unwrap()).strip_prefix(root).unwrap();
            let path = path.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
            (path, f["match"].as_str().unwrap().to_string(), f["caseDiffers"] == true)
        })
        .collect()
}

/// The same file comes first, then the same size, then the name only; within each, the name in its
/// own letter case, then the folder names the file shares with the saved path, counted from the
/// innermost out up to the first that differs.
#[test]
fn files_found_are_ranked_by_what_the_link_saved() {
    let (_dir, root) = folder("rank");
    let mut s = session_for(&root);
    let (logo, photo) = (png(60, 40, RED), png(50, 30, BLUE));
    write(&root.join("orig/logo.png"), &logo);
    write(&root.join("orig/photo.png"), &photo);
    placed(&mut s, &root.join("orig/logo.png"));
    let photo_id = placed(&mut s, &root.join("orig/photo.png"));
    // A link saved without a hash (as older documents saved them) can't be the same file.
    s.edit("old link", |d, _| {
        if let NodeKind::Image(im) = &mut d.node_mut(NodeId(photo_id)).unwrap().kind {
            im.link.as_mut().unwrap().hash = None;
        }
        Ok(())
    })
    .unwrap();
    std::fs::remove_dir_all(root.join("orig")).unwrap();
    let search = root.join("search");
    let mut changed = logo.clone();
    *changed.last_mut().unwrap() ^= 1;
    let mut longer = logo.clone();
    longer.push(0);
    write(&search.join("a-other/logo.png"), &longer);
    write(&search.join("z/orig/logo.png"), &changed);
    write(&search.join("0/LOGO.PNG"), &logo);
    write(&search.join("a/b/logo.png"), &logo);
    write(&search.join("photo.png"), &photo);
    write(&search.join("q/photo.png"), &[photo.as_slice(), &[0]].concat());
    write(&search.join("readme.txt"), b"logo.png");
    write(&search.join("logo.png.txt"), &logo);
    let r = s.execute("links.findFiles", &json!({"folder": search})).unwrap();
    assert!(matches!(r["state"].as_str(), Some("searching" | "done")), "{r}");
    let r = finished(&mut s);
    assert_eq!((r["state"].as_str(), r["searched"]["read"].as_u64()), (Some("done"), Some(6)), "{r}");
    let row = |(path, kind, case): (&str, &str, bool)| (format!("search/{path}"), kind.to_string(), case);
    let logo_files =
        [("a/b/logo.png", "same", false), ("0/LOGO.PNG", "same", true), ("z/orig/logo.png", "name", false), ("a-other/logo.png", "name", false)];
    assert_eq!(found(&r, "logo.png", &root), logo_files.map(row));
    assert_eq!(found(&r, "photo.png", &root), [("photo.png", "size", false), ("q/photo.png", "name", false)].map(row));
    let photo_row = r["links"].as_array().unwrap().iter().find(|l| l["name"] == "photo.png").unwrap();
    assert_eq!((&photo_row["ids"], &photo_row["files"][0]["size"]), (&json!([photo_id]), &json!(photo.len())));
    assert_eq!(photo_row["path"], json!(root.join("orig/photo.png")));
}

/// A link saved as a classic Mac OS path (`Disk:Folder:file`) is looked for by its file name, and
/// the files found are ranked by the folder names they share with that path.
#[test]
fn a_classic_mac_path_is_found_by_its_name_and_folders() {
    let (_dir, root) = folder("classic");
    let mut s = session_for(&root);
    let photo = png(50, 30, BLUE);
    write(&root.join("orig/photo.png"), &photo);
    let id = placed(&mut s, &root.join("orig/photo.png"));
    s.edit("classic path", |d, _| {
        if let NodeKind::Image(im) = &mut d.node_mut(NodeId(id)).unwrap().kind {
            im.link.as_mut().unwrap().path = "Old Disk:Art:Images:photo.png".into();
        }
        Ok(())
    })
    .unwrap();
    std::fs::remove_dir_all(root.join("orig")).unwrap();
    // Other files of the name (a search ends once it finds the same file).
    let search = root.join("search");
    let mut changed = photo.clone();
    *changed.last_mut().unwrap() ^= 1;
    write(&search.join("a/photo.png"), &changed);
    write(&search.join("z/Art/Images/photo.png"), &changed);
    s.execute("links.findFiles", &json!({"folder": search})).unwrap();
    let r = finished(&mut s);
    assert_eq!(r["state"].as_str(), Some("done"), "{r}");
    let files = [("search/z/Art/Images/photo.png", "name", false), ("search/a/photo.png", "name", false)];
    assert_eq!(found(&r, "photo.png", &root), files.map(|(p, k, c)| (p.to_string(), k.to_string(), c)));
}

/// The folders a saved path shares with a file found are counted after its parent components are
/// resolved: `Art::` in a classic Mac OS path and `Art/..` in any other path go back to `Projects`.
#[test]
fn parent_components_in_a_saved_path_are_resolved_before_ranking() {
    for (tag, saved) in [("classic-up", "Old Disk:Projects:Art::photo.png"), ("slash-up", "/old/Projects/Art/../photo.png")] {
        let (_dir, root) = folder(tag);
        let mut s = session_for(&root);
        let photo = png(50, 30, BLUE);
        write(&root.join("orig/photo.png"), &photo);
        let id = placed(&mut s, &root.join("orig/photo.png"));
        s.edit("saved path", |d, _| {
            if let NodeKind::Image(im) = &mut d.node_mut(NodeId(id)).unwrap().kind {
                im.link.as_mut().unwrap().path = saved.into();
            }
            Ok(())
        })
        .unwrap();
        std::fs::remove_dir_all(root.join("orig")).unwrap();
        let search = root.join("search");
        let mut changed = photo.clone();
        *changed.last_mut().unwrap() ^= 1;
        write(&search.join("Art/photo.png"), &changed);
        write(&search.join("Projects/photo.png"), &changed);
        s.execute("links.findFiles", &json!({"folder": search})).unwrap();
        let r = finished(&mut s);
        assert_eq!(r["state"].as_str(), Some("done"), "{saved}: {r}");
        let files = [("search/Projects/photo.png", "name", false), ("search/Art/photo.png", "name", false)];
        assert_eq!(found(&r, "photo.png", &root), files.map(|(p, k, c)| (p.to_string(), k.to_string(), c)), "{saved}");
    }
}

/// Without `ids`, a search looks for the files that can't be found; with them, for those objects'
/// files, whatever their status.
#[test]
fn a_search_looks_for_the_missing_files_or_the_objects_given() {
    let (_dir, root) = folder("which");
    let mut s = session_for(&root);
    write(&root.join("orig/gone.png"), &png(40, 30, RED));
    write(&root.join("orig/here.png"), &png(40, 30, BLUE));
    let gone = placed(&mut s, &root.join("orig/gone.png"));
    let here = placed(&mut s, &root.join("orig/here.png"));
    std::fs::remove_file(root.join("orig/gone.png")).unwrap();
    let search = root.join("search");
    std::fs::create_dir_all(&search).unwrap();
    let names = |r: &Value| r["links"].as_array().unwrap().iter().map(|l| l["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let r = s.execute("links.findFiles", &json!({"folder": search})).unwrap();
    assert_eq!((names(&r), &r["links"][0]["ids"]), (vec!["gone.png".to_string()], &json!([gone])));
    let r = s.execute("links.findFiles", &json!({"folder": search, "ids": [here]})).unwrap();
    assert_eq!(names(&r), ["here.png"]);
    assert_eq!(finished(&mut s)["links"][0]["files"], json!([]));
    // What isn't an image, an embedded image, and a document with nothing missing.
    let rect = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    let embedded = s.execute("file.place", &json!({"path": root.join("orig/here.png"), "link": false})).unwrap()["ids"][0].as_u64().unwrap();
    for (ids, why) in [(json!([rect]), "is not an image"), (json!([embedded]), "show no linked files"), (json!([u64::MAX]), "no such object")] {
        let r = s.execute("links.findFiles", &json!({"folder": search, "ids": ids}));
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg.contains(why)), "{ids}: {r:?}");
    }
    write(&root.join("orig/gone.png"), &png(40, 30, RED));
    let r = s.execute("links.findFiles", &json!({"folder": search}));
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg.contains("no linked files are missing")), "{r:?}");
    let r = s.execute("links.findFiles", &json!({"folder": "relative/folder", "ids": [here]}));
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg.contains("absolute")), "{r:?}");
    // Without a document: the last search's state, and no new search.
    let mut none = Session::new();
    assert_eq!(none.execute("links.findFiles", &json!({})).unwrap(), json!({"state": "idle", "links": []}));
    assert!(matches!(none.execute("links.findFiles", &json!({"folder": search})), Err(EngineError::BadParams { .. })));
}

/// A search ends once every linked file has its same file, and only then: a file of the name with
/// other contents leaves it to search every folder.
#[test]
fn a_search_ends_once_every_linked_file_has_its_same_file() {
    let (_dir, root) = folder("early");
    let mut s = session_for(&root);
    s.search_threads = Some(1);
    let bytes = png(40, 30, RED);
    write(&root.join("orig/logo.png"), &bytes);
    placed(&mut s, &root.join("orig/logo.png"));
    std::fs::remove_file(root.join("orig/logo.png")).unwrap();
    let search = root.join("search");
    for a in 0..40 {
        for b in 0..40 {
            std::fs::create_dir_all(search.join(format!("f{a}/g{b}"))).unwrap();
        }
    }
    write(&search.join("logo.png"), &png(40, 30, BLUE));
    s.execute("links.findFiles", &json!({"folder": search})).unwrap();
    let r = finished(&mut s);
    assert_eq!((r["state"].as_str(), r["searched"]["folders"].as_u64()), (Some("done"), Some(1641)), "{r}");
    assert_eq!(r["links"][0]["files"][0]["match"], "name");
    write(&search.join("logo.png"), &bytes);
    s.execute("links.findFiles", &json!({"folder": search})).unwrap();
    let r = finished(&mut s);
    assert_eq!(r["links"][0]["files"][0]["match"], "same");
    assert!(r["state"] == "done" && r["searched"]["folders"].as_u64().unwrap() < 100, "{r}");
}

/// A caller confined by read roots sees, in the replies to a search another caller started and to
/// its own, only the paths inside its read roots: the files found outside them, a link's saved path
/// outside them and the folder searched are left out, and the rows, ids and counts stay. Without
/// roots, the replies are as before.
#[test]
fn a_search_shows_a_confined_caller_only_paths_inside_its_read_roots() {
    let (_dir, root) = folder("read-roots");
    let mut s = session_for(&root);
    let photo = png(40, 30, RED);
    write(&root.join("lrf-away/photo.png"), &photo);
    let id = placed(&mut s, &root.join("lrf-away/photo.png"));
    std::fs::remove_file(root.join("lrf-away/photo.png")).unwrap();
    // Files of the name with other contents: the search reads every folder.
    let other = png(40, 30, BLUE);
    let (home, wide) = (root.join("home"), root.join("lrf-wide"));
    write(&home.join("photo.png"), &other);
    write(&wide.join("photo.png"), &other);
    let roots = |read: &[&Path], write: &[&Path]| crate::file_access::AutomationRoots::new(read, write).unwrap().unwrap();
    let (narrow, write_only, broad) = (roots(&[&home], &[]), roots(&[], &[&root]), roots(&[&root], &[]));
    let ask = |s: &mut Session, r: &Arc<crate::file_access::AutomationRoots>, p: Value| {
        crate::file_access::confine(Some(r), || s.execute("links.findFiles", &p).unwrap())
    };
    let hidden = |r: &Value| {
        let text = r.to_string();
        assert!(!text.contains("lrf-away") && !text.contains("lrf-wide") && r.get("folder").is_none(), "{r}");
        let row = &r["links"][0];
        assert_eq!((row["name"].as_str(), &row["ids"], row.get("path")), (Some("photo.png"), &json!([id]), None), "{r}");
    };
    // Started with the broad roots, over the whole folder.
    let r = ask(&mut s, &broad, json!({"folder": root}));
    assert_eq!(r["folder"], json!(root), "{r}");
    finished(&mut s);
    let all = ask(&mut s, &broad, json!({}));
    assert_eq!(all["links"][0]["files"].as_array().map(Vec::len), Some(2), "{all}");
    for r in [ask(&mut s, &narrow, json!({})), ask(&mut s, &narrow, json!({"stop": true}))] {
        hidden(&r);
        assert_eq!(r["links"][0]["files"], json!([{"path": home.join("photo.png"), "size": other.len(), "match": "name"}]), "{r}");
        assert_eq!((&r["state"], &r["searched"], &r["id"]), (&all["state"], &all["searched"], &all["id"]), "{r}");
    }
    let r = ask(&mut s, &write_only, json!({}));
    hidden(&r);
    assert_eq!(r["links"][0]["files"], json!([]), "{r}");
    // Without roots, every path shows.
    let r = s.execute("links.findFiles", &json!({})).unwrap();
    assert_eq!((&r["folder"], &r["links"][0]["path"]), (&json!(root), &json!(root.join("lrf-away/photo.png"))), "{r}");
    assert_eq!(r["links"][0]["files"].as_array().map(Vec::len), Some(2), "{r}");
    // The narrow caller's own search shows the folder it gave.
    let r = ask(&mut s, &narrow, json!({"folder": home}));
    assert_eq!(r["folder"], json!(home), "{r}");
    finished(&mut s);
    let r = ask(&mut s, &narrow, json!({}));
    assert_eq!((&r["folder"], r["links"][0].get("path")), (&json!(home), None), "{r}");
    // A search that failed: the reason shows without the path to a caller outside its folder.
    ask(&mut s, &broad, json!({"folder": root.join("lrf-wide/gone")}));
    let r = finished(&mut s);
    assert!(r["error"].as_str().is_some_and(|e| e.contains("lrf-wide")), "{r}");
    let r = ask(&mut s, &narrow, json!({}));
    assert_eq!((r["state"].as_str(), r["error"].as_str()), (Some("failed"), Some("the folder can't be read")), "{r}");
    hidden(&r);
}

/// A link's saved path relative to the document is shown to a confined caller when it leads to a
/// file inside its read roots, and left out when `..` leads out of them.
#[test]
fn a_relative_link_path_is_judged_from_the_documents_folder() {
    let (_dir, root) = folder("read-roots-relative");
    let mut s = session_for(&root);
    let home = root.join("home");
    write(&root.join("lrf-away/photo.png"), &png(40, 30, RED));
    let id = placed(&mut s, &root.join("lrf-away/photo.png"));
    std::fs::create_dir_all(&home).unwrap();
    s.execute("document.save", &json!({"path": home.join("poster.vectorcraft")})).unwrap();
    let narrow = crate::file_access::AutomationRoots::new(&[&home], &[]).unwrap().unwrap();
    for (saved, shown) in [("sub/photo.png", true), ("../lrf-away/photo.png", false)] {
        s.edit("relative path", |d, _| {
            if let NodeKind::Image(im) = &mut d.node_mut(NodeId(id)).unwrap().kind {
                im.link.as_mut().unwrap().path = saved.into();
            }
            Ok(())
        })
        .unwrap();
        let r = crate::file_access::confine(Some(&narrow), || s.execute("links.findFiles", &json!({"folder": home, "ids": [id]})).unwrap());
        assert_eq!(r["links"][0].get("path"), shown.then(|| json!(saved)).as_ref(), "{saved}: {r}");
        finished(&mut s);
    }
}

/// `image.info` leaves a linked file outside the confined caller's read roots unnamed (`link`
/// null), as `links.info` leaves it out, and keeps the other fields.
#[test]
fn image_info_leaves_out_a_link_outside_the_read_roots() {
    let (_dir, root) = folder("read-roots-info");
    let mut s = session_for(&root);
    let pic = root.join("lrf-away/photo.png");
    write(&pic, &png(40, 30, RED));
    let id = placed(&mut s, &pic);
    std::fs::create_dir_all(root.join("home")).unwrap();
    let narrow = crate::file_access::AutomationRoots::new(&[&root.join("home")], &[]).unwrap().unwrap();
    let ask = |s: &mut Session, cmd: &str| crate::file_access::confine(Some(&narrow), || s.execute(cmd, &json!({"id": id})).unwrap());
    let r = ask(&mut s, "image.info");
    assert_eq!((&r["link"], &r["linked"], &r["pixelWidth"], &r["id"]), (&Value::Null, &json!(true), &json!(40), &json!(id)), "{r}");
    assert!(!r.to_string().contains("lrf-away"), "{r}");
    let info = ask(&mut s, "links.info");
    assert!(info.get("link").is_none() && !info.to_string().contains("lrf-away"), "{info}");
    assert_eq!(s.execute("image.info", &json!({"id": id})).unwrap()["link"], json!(pic));
}

#[test]
fn relinking_with_copy_puts_the_file_in_the_documents_folder() {
    let (_dir, root) = folder("copy");
    let mut s = session_for(&root);
    write(&root.join("orig/photo.png"), &png(40, 30, RED));
    let id = placed(&mut s, &root.join("orig/photo.png"));
    std::fs::create_dir_all(root.join("doc")).unwrap();
    s.execute("document.save", &json!({"path": root.join("doc/poster.vectorcraft")})).unwrap();
    std::fs::remove_dir_all(root.join("orig")).unwrap();
    let (found, blue) = (root.join("found/photo.png"), png(40, 30, BLUE));
    write(&found, &blue);
    let copy = root.join("doc").join("photo.png");
    let relink = |s: &mut Session, path: &Path| s.execute("links.relink", &json!({"ids": [id], "path": path, "copy": true}));
    let r = relink(&mut s, &found).unwrap();
    assert_eq!(r, json!({"relinked": [id], "notFound": [], "copied": [{"from": found, "to": copy}], "kept": []}));
    assert_eq!(std::fs::read(&copy).unwrap(), blue);
    let link = |s: &Session| match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Image(im) => im.link.clone().unwrap(),
        k => panic!("not an image: {k:?}"),
    };
    assert_eq!((link(&s).path, link(&s).hash), (copy.to_string_lossy().into_owned(), Some(vectorcraft_doc::links::hash_bytes(&blue))));
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Relink");
    // The same file again: the copy is used.
    let r = relink(&mut s, &found).unwrap();
    assert_eq!((&r["copied"], &r["kept"]), (&json!([]), &json!([{"from": found, "to": copy}])));
    assert!(!root.join("doc/photo 2.png").exists());
    // Another file of the name: the copy gets a number, and the file there stays as it was.
    let (other, red) = (root.join("other/photo.png"), png(50, 30, RED));
    write(&other, &red);
    let numbered = root.join("doc").join("photo 2.png");
    assert_eq!(relink(&mut s, &other).unwrap()["copied"], json!([{"from": other, "to": numbered}]));
    assert_eq!((std::fs::read(&copy).unwrap(), std::fs::read(&numbered).unwrap()), (blue, red));
    // That file again: the numbered copy holds the same contents and is used.
    assert_eq!(relink(&mut s, &other).unwrap()["kept"], json!([{"from": other, "to": numbered}]));
    assert!(!root.join("doc/photo 3.png").exists());
    // A file in the document's folder is linked where it is.
    assert_eq!(relink(&mut s, &numbered).unwrap()["kept"], json!([{"from": numbered, "to": numbered}]));
    assert_eq!(link(&s).path, numbered.to_string_lossy());
    // A file that can't be shown isn't copied.
    write(&root.join("found/junk.png"), b"not an image");
    assert!(relink(&mut s, &root.join("found/junk.png")).is_err());
    assert!(!root.join("doc/junk.png").exists());
    // Copy takes a file, not a folder, and a saved document.
    let r = s.execute("links.relink", &json!({"ids": [id], "folder": root.join("found"), "copy": true}));
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg.contains("needs path")), "{r:?}");
    let mut unsaved = session_for(&root);
    let image = placed(&mut unsaved, &found);
    let r = unsaved.execute("links.relink", &json!({"ids": [image], "path": found, "copy": true}));
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg.contains("save the document first")), "{r:?}");
}

/// Copy takes images only: with copy, a call that includes a placed document fails and copies
/// nothing; without it, the document is relinked where its file is.
#[test]
fn copy_refuses_placed_documents() {
    let (_dir, root) = folder("copy-placed");
    let mut s = session_for(&root);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    let badge = root.join("badge.vectorcraft");
    s.execute("document.save", &json!({"path": badge})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = s.execute("file.place", &json!({"path": badge, "link": true})).unwrap()["ids"][0].clone();
    std::fs::create_dir_all(root.join("doc")).unwrap();
    s.execute("document.save", &json!({"path": root.join("doc/poster.vectorcraft")})).unwrap();
    let r = s.execute("links.relink", &json!({"ids": [id], "path": badge, "copy": true}));
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg.contains("images only")), "{r:?}");
    assert!(!root.join("doc/badge.vectorcraft").exists());
    assert_eq!(s.execute("links.relink", &json!({"ids": [id], "path": badge})).unwrap()["relinked"], json!([id]));
}

/// With automation roots in force, a copy is written only where the write root allows, whichever
/// name it takes: a link of the file's name into the write root doesn't let a numbered copy land
/// beside it.
#[cfg(unix)]
#[test]
fn a_copy_stays_inside_the_write_root() {
    let (_dir, root) = folder("roots");
    let mut s = session_for(&root);
    write(&root.join("orig/photo.png"), &png(40, 30, RED));
    let id = placed(&mut s, &root.join("orig/photo.png"));
    std::fs::create_dir_all(root.join("doc")).unwrap();
    s.execute("document.save", &json!({"path": root.join("doc/poster.vectorcraft")})).unwrap();
    let found = root.join("found/photo.png");
    write(&found, &png(40, 30, BLUE));
    let allowed = root.join("allowed");
    write(&allowed.join("photo.png"), b"kept as it is");
    std::os::unix::fs::symlink(allowed.join("photo.png"), root.join("doc/photo.png")).unwrap();
    let roots = crate::file_access::AutomationRoots::new(&[&root], &[&allowed]).unwrap();
    let r = crate::file_access::confine(roots.as_ref(), || s.execute("links.relink", &json!({"ids": [id], "path": found, "copy": true})));
    assert!(matches!(&r, Err(EngineError::Other(m)) if m.contains("outside the write root")), "{r:?}");
    assert!(!root.join("doc/photo 2.png").exists());
    assert_eq!(std::fs::read(allowed.join("photo.png")).unwrap(), b"kept as it is");
}

#[test]
fn a_refused_copy_folder_gives_the_same_error_when_the_name_is_taken() {
    let (_dir, root) = folder("refused-copy-folder");
    let mut s = session_for(&root);
    let original = root.join("orig/photo.png");
    write(&original, &png(4, 4, RED));
    let id = placed(&mut s, &original);
    let doc = root.join("doc");
    std::fs::create_dir_all(&doc).unwrap();
    s.execute("document.save", &json!({"path": doc.join("poster.vectorcraft")})).unwrap();
    let found = root.join("found/photo.png");
    let bytes = png(4, 4, BLUE);
    write(&found, &bytes);
    let roots = crate::file_access::AutomationRoots::new(&[&root.join("found")], &[&root.join("found")]).unwrap();
    let params = json!({"ids": [id], "path": found, "copy": true});
    let refused = |s: &mut Session| crate::file_access::confine(roots.as_ref(), || s.execute("links.relink", &params)).unwrap_err().to_string();
    let free = refused(&mut s);
    assert!(free.contains("outside the write root"), "{free}");
    let copy = doc.join("photo.png");
    write(&copy, &bytes);
    assert_eq!(refused(&mut s), free);
    // Where the folder may be read, the same file there is used: that writes nothing.
    let readable = crate::file_access::AutomationRoots::new(&[&root], &[&root.join("found")]).unwrap();
    let r = crate::file_access::confine(readable.as_ref(), || s.execute("links.relink", &params)).unwrap();
    assert_eq!((&r["copied"], &r["kept"]), (&json!([]), &json!([{"from": found, "to": copy}])));
}

/// A link in a folder that may only be read, to a file outside the read root, is a taken name: the same
/// file under the next name is used.
#[cfg(unix)]
#[test]
fn a_copy_folder_that_may_only_be_read_is_searched_past_a_link_that_leads_out() {
    let (_dir, root) = folder("readable-copy-folder");
    let mut s = session_for(&root);
    let original = root.join("orig/photo.png");
    write(&original, &png(4, 4, RED));
    let id = placed(&mut s, &original);
    let doc = root.join("doc");
    std::fs::create_dir_all(&doc).unwrap();
    s.execute("document.save", &json!({"path": doc.join("poster.vectorcraft")})).unwrap();
    let (found, bytes) = (root.join("found/photo.png"), png(4, 4, BLUE));
    write(&found, &bytes);
    let secret = root.join("secret/photo.png");
    write(&secret, &bytes);
    std::os::unix::fs::symlink(&secret, doc.join("photo.png")).unwrap();
    let numbered = doc.join("photo 2.png");
    write(&numbered, &bytes);
    let roots = crate::file_access::AutomationRoots::new(&[&doc, &root.join("found")], &[&root.join("found")]).unwrap();
    let params = json!({"ids": [id], "path": found, "copy": true});
    let r = crate::file_access::confine(roots.as_ref(), || s.execute("links.relink", &params)).unwrap();
    assert_eq!((&r["copied"], &r["kept"]), (&json!([]), &json!([{"from": found, "to": numbered}])));
}

/// A `maxSeconds` outside 1 to 600, or one that is no number, is refused and starts no search.
#[test]
fn a_search_time_outside_its_range_is_refused() {
    let (_dir, root) = folder("seconds");
    let mut s = session_for(&root);
    write(&root.join("orig/a.png"), &png(4, 4, RED));
    placed(&mut s, &root.join("orig/a.png"));
    std::fs::remove_file(root.join("orig/a.png")).unwrap();
    for command in ["links.findFiles", "text.findFontFiles"] {
        for seconds in [json!(0), json!(601), json!(-5), json!("5"), json!(null)] {
            let error = s.execute(command, &json!({"folder": root, "maxSeconds": seconds})).unwrap_err().to_string();
            assert!(error.contains("`maxSeconds`"), "{command} {seconds}: {error}");
        }
    }
    assert_eq!(s.execute("links.findFiles", &json!({})).unwrap()["state"], "idle", "no search started");
    for seconds in [1, 600] {
        s.execute("links.findFiles", &json!({"folder": root, "maxSeconds": seconds})).unwrap();
        assert_ne!(finished(&mut s)["state"], "searching");
    }
}

#[test]
fn junk_search_params_never_fail_internally() {
    let (_dir, root) = folder("junk");
    let mut s = session_for(&root);
    write(&root.join("orig/a.png"), &png(4, 4, RED));
    let id = placed(&mut s, &root.join("orig/a.png"));
    std::fs::remove_file(root.join("orig/a.png")).unwrap();
    let internal = |r: &crate::Result<Value>| matches!(r, Err(EngineError::Internal { .. }));
    let mut cases = vec![];
    for v in vectorcraft_testkit::strategies::junk_values() {
        cases.extend([
            json!({"folder": root, "maxSeconds": v}),
            json!({"folder": root, "ids": v}),
            json!({"folder": root, "ids": [v]}),
            json!({"folder": root, "stop": v}),
            json!({"folder": v}),
        ]);
        for p in [
            json!({"ids": [id], "path": root.join("b.png"), "copy": v}),
            json!({"ids": [id], "folder": root, "copy": v}),
            json!({"ids": v, "path": root.join("b.png"), "copy": true}),
        ] {
            let r = s.execute("links.relink", &p);
            assert!(!internal(&r), "{p}: {r:?}");
        }
    }
    cases.extend([
        json!({"folder": "/a\u{0}b"}),
        json!({"folder": "relative/folder"}),
        json!({"folder": "/\u{FFFD}"}),
        json!({"folder": format!("/{}", "x".repeat(4096))}),
        json!({"folder": root.join("No Such Folder")}),
        json!({"folder": root, "ids": [-1]}),
        json!({"folder": root, "ids": [id, id]}),
    ]);
    for p in &cases {
        let r = s.execute("links.findFiles", p);
        assert!(!internal(&r), "{p}: {r:?}");
        // None of the junk values is a time from 1 to 600 seconds, and only `true` is a switch.
        let junk = p.get("maxSeconds").is_some() || p.get("stop").is_some_and(|stop| !stop.is_boolean());
        assert!(!junk || matches!(r, Err(EngineError::BadParams { .. })), "{p}: {r:?}");
        if r.is_ok() && p.get("folder").is_some_and(Value::is_string) {
            assert_ne!(finished(&mut s)["state"], "searching", "{p}");
        }
    }
    for seconds in [0.5, 601.0] {
        let e = s.execute("links.findFiles", &json!({"folder": root, "maxSeconds": seconds})).unwrap_err().to_string();
        assert!(e.contains(&format!("`maxSeconds` must be from 1 to 600, not {seconds}")), "{e}");
    }
    // The same keys with good values start a search after all of those.
    for p in [
        json!({"folder": root}),
        json!({"folder": root, "maxSeconds": 1}),
        json!({"folder": root, "maxSeconds": 600}),
        json!({"folder": root, "stop": false}),
        json!({"folder": root, "ids": [id]}),
    ] {
        let before = s.execute("links.findFiles", &json!({})).unwrap()["id"].clone();
        let r = s.execute("links.findFiles", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
        assert!(r["id"].is_u64() && r["id"] != before, "{p}: a search of its own: {r}");
        assert_ne!(finished(&mut s)["state"], "searching", "{p}");
    }
}
