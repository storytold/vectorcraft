//! Linked files changing while their document is open (`link_watch`): `links.updateChanged`,
//! and the background look following Preferences → File Handling → Update Links.

use serde_json::{Value, json};

use crate::tests_links::{BLUE, Folder, RED, centre_colour, image, place, png, session, settle, write};
use crate::*;

include!("../../../engine/src/tests/support/linkwatch.rs");

/// `bytes` with another last byte.
fn same_size_as(bytes: &[u8]) -> Vec<u8> {
    let mut other = bytes.to_vec();
    *other.last_mut().unwrap() ^= 1;
    other
}

/// The status of the only linked file, object `id`, in the Links panel and in its Link Info.
fn panel_statuses(s: &mut Session, id: NodeId) -> [String; 2] {
    let list = s.links_view_list(&json!({})).unwrap();
    let info = s.links_view_info(&json!({"id": id.0})).unwrap();
    [&list["links"][0]["status"], &info["status"]].map(|status| status.as_str().unwrap().to_string())
}

/// The Links panel and Link Info tell a change of the same size from what the look read. The look reads a
/// file again that was rewritten with the size and time it had.
#[test]
fn the_links_panel_shows_a_change_of_the_same_size_once_the_look_read_the_file() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let dir = Folder::new("watch-panel-contents");
    let page = pdf(&[PdfPage::new(100.0, 50.0, "0 g 0 0 10 10 re f")], None);
    for (name, bytes) in [("art.png", png(40, 40, RED)), ("page.pdf", page)] {
        let path = dir.file(name);
        let other = same_size_as(&bytes);
        write(&path, &bytes);
        settle(&path);
        let mut s = session();
        s.prefs.update_links = "manually".into();
        let id = place(&mut s, &path);
        assert_eq!(panel_statuses(&mut s, id), ["ok", "ok"], "{name}");

        save(&path, &other);
        assert_eq!(panel_statuses(&mut s, id), ["ok", "ok"], "{name}: the panel does not read the file");
        assert_eq!(s.execute("links.check", &json!({})).unwrap()["modified"], 1, "{name}: the command reads it");
        look(&mut s);
        assert_eq!(panel_statuses(&mut s, id), ["modified", "modified"], "{name}");

        let time = std::fs::metadata(&path).unwrap().modified().unwrap();
        write(&path, &bytes);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
        assert_eq!(panel_statuses(&mut s, id), ["modified", "modified"], "{name}: the panel keeps what the look found");
        look(&mut s);
        assert_eq!(panel_statuses(&mut s, id), ["ok", "ok"], "{name}: rewritten with the same time");

        // The size of a file and its absence tell without a look.
        save(&path, &[other.as_slice(), &b" "[..]].concat());
        assert_eq!(panel_statuses(&mut s, id), ["modified", "modified"], "{name}: another size");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(panel_statuses(&mut s, id), ["missing", "missing"], "{name}");
    }
}

/// Preflight counts a changed file as not checked until the look has read it.
#[test]
fn the_preflight_panel_leaves_a_changed_file_unchecked_until_the_look_read_it() {
    let dir = Folder::new("watch-preflight-contents");
    let path = dir.file("art.png");
    let bytes = png(40, 40, RED);
    write(&path, &bytes);
    settle(&path);
    let mut s = session();
    s.prefs.update_links = "manually".into();
    place(&mut s, &path);
    // The status of the links check and how many links it left unchecked, for Screen and Print.
    let links = |s: &mut Session| {
        ["screen", "print"].map(|output| {
            let report = s.preflight_panel_report(&json!({"output": output})).unwrap();
            let check = report["checks"].as_array().unwrap().iter().find(|check| check["kind"] == "links").unwrap();
            format!("{} {}", check["status"].as_str().unwrap(), check["notChecked"])
        })
    };
    assert_eq!(links(&mut s), ["passed 0", "passed 0"]);
    save(&path, &same_size_as(&bytes));
    assert_eq!(links(&mut s), ["notChecked 1", "notChecked 1"]);
    look(&mut s);
    assert_eq!(links(&mut s), ["failed 0", "failed 0"]);

    // A file that changes again after the look is unchecked again.
    save(&path, &bytes);
    look(&mut s);
    assert_eq!(links(&mut s), ["passed 0", "passed 0"]);
    save(&path, &same_size_as(&bytes));
    assert_eq!(links(&mut s), ["notChecked 1", "notChecked 1"]);
}

/// A link that keeps no hash of its file is compared by the image that the file decodes to, also by the look.
/// Another document in front meanwhile does not lose the answer.
#[test]
fn the_look_compares_the_file_of_a_link_without_a_hash() {
    let dir = Folder::new("watch-panel-no-hash");
    let path = dir.file("art.png");
    write(&path, &png(40, 40, RED));
    settle(&path);
    let mut s = session();
    s.prefs.update_links = "manually".into();
    let id = place(&mut s, &path);
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).update_links(|link| (link.hash, link.modified) = (None, None));
    panel_statuses(&mut s, id);
    look(&mut s);
    assert_eq!(panel_statuses(&mut s, id), ["ok", "ok"]);
    save(&path, &png(40, 40, BLUE));
    assert_eq!(panel_statuses(&mut s, id), ["ok", "ok"], "the panel does not read the file");
    look(&mut s);
    assert_eq!(panel_statuses(&mut s, id), ["modified", "modified"]);

    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    assert_eq!(panel_statuses(&mut s, id), ["modified", "modified"], "back in front");
}

#[test]
fn update_changed_reads_changed_files_again_once() {
    let dir = Folder::new("watch-update");
    let path = dir.file("art.png");
    std::fs::write(&path, png(40, 40, RED)).unwrap();
    let mut s = session();
    let id = place(&mut s, &path);
    // First look: remembered, nothing to read.
    assert_eq!(s.execute("links.updateChanged", &json!({})).unwrap()["updated"], json!([]));
    save(&path, &png(40, 40, BLUE));
    assert_eq!(s.execute("links.updateChanged", &json!({})).unwrap()["updated"], json!([id.0]));
    assert_eq!(colour(&s), BLUE);
    // Undoing it is respected: the link stays modified until the file changes again.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(colour(&s), RED);
    assert_eq!(s.execute("links.updateChanged", &json!({})).unwrap()["updated"], json!([]));
    assert_eq!(s.execute("links.check", &json!({})).unwrap()["modified"], 1);
}

#[test]
fn the_background_watch_detects_a_rewrite_with_identical_size_and_mtime() {
    let dir = Folder::new("watch-preserved-stamp");
    let path = dir.file("art.bmp");
    let bmp = |rgb: [u8; 3]| {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(40, 40, image::Rgb(rgb))).write_to(&mut bytes, image::ImageFormat::Bmp).unwrap();
        bytes.into_inner()
    };
    std::fs::write(&path, bmp(RED)).unwrap();
    crate::tests_links::settle(&path);
    let before = std::fs::metadata(&path).unwrap();
    let mut s = session();
    s.prefs.update_links = "automatically".into();
    let id = place(&mut s, &path);
    assert_eq!(look(&mut s)["updated"], json!([]));

    std::fs::write(&path, bmp(BLUE)).unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(before.modified().unwrap()).unwrap();
    let after = std::fs::metadata(&path).unwrap();
    assert_eq!(before.len(), after.len());
    assert_eq!(before.modified().unwrap(), after.modified().unwrap());
    assert_eq!(look(&mut s)["updated"], json!([id.0]));
    assert_eq!(colour(&s), BLUE);
    assert_eq!(look(&mut s)["updated"], json!([]), "the next look does not repeat the update");
}

/// A file only a symbol's art shows is watched too, and read again by the id of the symbol's image.
#[test]
fn update_changed_reads_a_file_only_a_symbol_shows() {
    let dir = Folder::new("watch-symbol");
    let path = dir.file("art.png");
    std::fs::write(&path, png(40, 40, RED)).unwrap();
    let mut s = session();
    let id = place(&mut s, &path);
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [id.0]})).unwrap();
    let instance = s.doc().unwrap().selection.objects[0];
    s.execute("edit.clear", &json!({"ids": [instance.0]})).unwrap();
    let mut in_symbol = None;
    s.doc().unwrap().doc.symbols[0].art.walk(&mut |n| {
        if matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)) {
            in_symbol = Some(n.id.0);
        }
    });
    let in_symbol = in_symbol.expect("the symbol's image");
    assert_eq!(s.execute("links.updateChanged", &json!({})).unwrap()["updated"], json!([]));
    save(&path, &png(40, 40, BLUE));
    assert_eq!(s.execute("links.updateChanged", &json!({})).unwrap()["updated"], json!([in_symbol]));
    assert_eq!(s.execute("links.check", &json!({})).unwrap()["modified"], 0);
}

#[test]
fn a_background_look_follows_update_links() {
    for (mode, key) in [("automatically", "updated"), ("askWhenModified", "ask"), ("manually", "modified")] {
        let dir = Folder::new(&format!("watch-{mode}"));
        let path = dir.file("art.png");
        std::fs::write(&path, png(40, 40, RED)).unwrap();
        let mut s = session();
        s.prefs.update_links = mode.into();
        let id = place(&mut s, &path);
        assert_eq!(look(&mut s), json!({"updated": [], "ask": [], "modified": []}), "{mode}");
        save(&path, &png(40, 40, BLUE));
        let r = look(&mut s);
        assert_eq!(r[key], json!([id.0]), "{mode}: {r}");
        assert_eq!(colour(&s), if mode == "automatically" { BLUE } else { RED }, "{mode}");
        // Acted on once: the next look finds nothing new.
        assert_eq!(look(&mut s), json!({"updated": [], "ask": [], "modified": []}), "{mode}");
        assert!(s.link_scan.is_none());
    }
}

/// `links.updateChanged`, with the result of [`look`].
fn update_changed(s: &mut Session) -> Value {
    s.execute("links.updateChanged", &json!({})).unwrap()
}

/// A file moved beside its open document is found by its name there, and its changes are seen too.
#[test]
fn a_file_found_away_from_its_stored_path_is_watched() {
    for (name, watch) in [("look", look as fn(&mut Session) -> Value), ("command", update_changed)] {
        let dir = Folder::new(&format!("watch-moved-{name}"));
        let (stored, moved) = (dir.file("old/art.png"), dir.file("art.png"));
        write(&stored, &png(40, 40, RED));
        let mut s = session();
        s.prefs.update_links = "automatically".into();
        s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
        let id = place(&mut s, &stored);
        assert_eq!(watch(&mut s)["updated"], json!([]), "{name}");
        std::fs::rename(&stored, &moved).unwrap();
        assert_eq!(watch(&mut s)["updated"], json!([]), "{name}: a place seen for the first time is remembered");
        save(&moved, &png(40, 40, BLUE));
        assert_eq!(watch(&mut s)["updated"], json!([id.0]), "{name}");
        assert_eq!(colour(&s), BLUE, "{name}");
        assert_eq!(watch(&mut s)["updated"], json!([]), "{name}: acted on once");
    }
}

/// Objects that store one path each follow their own relative path, so a change of one file is a
/// change for the objects showing that file only.
#[test]
fn a_change_is_one_of_the_objects_whose_relative_path_leads_to_the_file() {
    let dir = Folder::new("watch-relative");
    let stored = dir.file("gone/art.png");
    write(&stored, &png(40, 40, RED));
    let mut s = session();
    let ids = [place(&mut s, &stored), place(&mut s, &stored)];
    let st = s.doc_mut().unwrap();
    st.path = Some(dir.file("doc.vectorcraft"));
    let doc = std::sync::Arc::make_mut(&mut st.doc);
    for (id, folder) in ids.iter().zip(["a", "b"]) {
        write(&dir.file(&format!("{folder}/art.png")), &png(40, 40, RED));
        let Some(vectorcraft_doc::NodeKind::Image(image)) = doc.node_mut(*id).map(|node| &mut node.kind) else { panic!("not an image") };
        image.link.as_mut().unwrap().relative = Some(format!("{folder}/art.png"));
    }
    std::fs::remove_file(&stored).unwrap();
    assert_eq!(update_changed(&mut s)["updated"], json!([]));
    save(&dir.file("b/art.png"), &png(40, 40, BLUE));
    assert_eq!(update_changed(&mut s)["updated"], json!([ids[1].0]));
    assert_eq!(update_changed(&mut s)["updated"], json!([]));
}

/// After a save to another folder, a relative path still leads from the file the document was opened
/// from, and the file there is the one watched.
#[test]
fn a_relative_path_is_watched_from_the_file_the_document_was_opened_from() {
    let dir = Folder::new("watch-links-from");
    let stored = dir.file("gone/art.png");
    write(&stored, &png(40, 40, RED));
    for folder in ["opened", "saved"] {
        write(&dir.file(&format!("{folder}/links/art.png")), &png(40, 40, RED));
    }
    let mut s = session();
    s.prefs.update_links = "automatically".into();
    let id = place(&mut s, &stored);
    let st = s.doc_mut().unwrap();
    st.path = Some(dir.file("saved/doc.vectorcraft"));
    st.links_from = Some(dir.file("opened/doc.vectorcraft"));
    let node = std::sync::Arc::make_mut(&mut st.doc).node_mut(id);
    let Some(vectorcraft_doc::NodeKind::Image(image)) = node.map(|node| &mut node.kind) else { panic!("not an image") };
    image.link.as_mut().unwrap().relative = Some("links/art.png".into());
    std::fs::remove_file(&stored).unwrap();
    look(&mut s);
    save(&dir.file("saved/links/art.png"), &png(40, 40, BLUE));
    assert_eq!(look(&mut s)["updated"], json!([]));
    save(&dir.file("opened/links/art.png"), &png(40, 40, BLUE));
    assert_eq!(look(&mut s)["updated"], json!([id.0]));
}

/// While an app replaces a file by deleting it first, a file of its name beside the document can be
/// found instead. The new file is still compared with the one it replaces.
#[test]
fn a_file_that_comes_back_to_its_stored_path_is_compared_with_the_one_before() {
    let dir = Folder::new("watch-comes-back");
    let (stored, beside) = (dir.file("links/art.png"), dir.file("art.png"));
    write(&stored, &png(40, 40, RED));
    write(&beside, &png(40, 40, RED));
    let mut s = session();
    s.prefs.update_links = "automatically".into();
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    let id = place(&mut s, &stored);
    look(&mut s);
    std::fs::remove_file(&stored).unwrap();
    assert_eq!(look(&mut s)["updated"], json!([]));
    write(&stored, &png(40, 40, BLUE));
    assert_eq!(look(&mut s)["updated"], json!([id.0]));
    assert_eq!(colour(&s), BLUE);
}

/// An object whose file is away for a moment is not given a file of the same name that another
/// object links to and that changed meanwhile: it keeps its own link.
#[test]
fn a_change_of_a_file_found_for_the_first_time_is_not_one_of_the_object_finding_it() {
    let dir = Folder::new("watch-other-link");
    let (stored, beside) = (dir.file("links/art.png"), dir.file("art.png"));
    write(&stored, &png(40, 40, RED));
    write(&beside, &png(40, 40, RED));
    let mut s = session();
    s.prefs.update_links = "automatically".into();
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    let (first, second) = (place(&mut s, &stored), place(&mut s, &beside));
    look(&mut s);
    std::fs::remove_file(&stored).unwrap();
    save(&beside, &png(40, 40, BLUE));
    assert_eq!(look(&mut s)["updated"], json!([second.0]));
    assert_eq!(image(&s, first).link.unwrap().path, stored);
}

/// A changed file that goes away before the look is applied is not replaced by the next file its
/// link leads to.
#[test]
fn a_changed_file_that_went_away_since_the_look_is_tried_again() {
    let dir = Folder::new("watch-went-away");
    let (stored, beside) = (dir.file("links/art.png"), dir.file("art.png"));
    write(&stored, &png(40, 40, RED));
    write(&beside, &png(40, 40, RED));
    let mut s = session();
    s.prefs.update_links = "automatically".into();
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    let id = place(&mut s, &stored);
    look(&mut s);
    save(&stored, &png(40, 40, BLUE));
    s.start_link_scan();
    s.wait_link_scan();
    std::fs::remove_file(&stored).unwrap();
    assert_eq!(s.poll_link_scan().expect("a look ran").unwrap()["updated"], json!([]));
    assert_eq!(image(&s, id).link.unwrap().path, stored);
    write(&stored, &png(40, 40, BLUE));
    assert_eq!(look(&mut s)["updated"], json!([id.0]));
    assert_eq!(colour(&s), BLUE);
}

/// A file that comes back to a link's stored path between the look and its end is not read for the
/// change of the file found beside the document before it. It is remembered, and its next change counts.
#[test]
fn a_file_that_came_back_since_the_look_is_not_read_for_the_change_of_another() {
    let dir = Folder::new("watch-came-back");
    let (stored, moved) = (dir.file("links/art.png"), dir.file("art.png"));
    write(&stored, &png(40, 40, RED));
    let mut s = session();
    s.prefs.update_links = "automatically".into();
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    let id = place(&mut s, &stored);
    std::fs::rename(&stored, &moved).unwrap();
    look(&mut s);
    save(&moved, &png(40, 40, BLUE));
    s.start_link_scan();
    s.wait_link_scan();
    write(&stored, &png(20, 20, RED));
    assert_eq!(s.poll_link_scan().expect("a look ran").unwrap()["updated"], json!([]));
    assert_eq!(look(&mut s)["updated"], json!([]), "the file that came back is remembered");
    save(&stored, &png(40, 40, BLUE));
    assert_eq!(look(&mut s)["updated"], json!([id.0]));
    assert_eq!(colour(&s), BLUE);
}

/// Two objects find one file, and the file of one of them comes back to its path before the look ends. A
/// change of the found file still counts for that object when its own file goes away again.
#[test]
fn a_change_skipped_for_one_of_two_objects_is_kept_for_it() {
    let dir = Folder::new("watch-skipped-one");
    let (first_path, second_path, beside) = (dir.file("one/art.png"), dir.file("two/art.png"), dir.file("art.png"));
    let mut s = session();
    s.prefs.update_links = "automatically".into();
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    let [first, second] = [&first_path, &second_path].map(|path| {
        write(path, &png(40, 40, RED));
        place(&mut s, path)
    });
    std::fs::rename(&first_path, &beside).unwrap();
    std::fs::remove_file(&second_path).unwrap();
    look(&mut s);
    save(&beside, &png(40, 40, BLUE));
    s.start_link_scan();
    s.wait_link_scan();
    write(&first_path, &png(20, 20, RED));
    assert_eq!(s.poll_link_scan().expect("a look ran").unwrap()["updated"], json!([second.0]));
    std::fs::remove_file(&first_path).unwrap();
    assert_eq!(look(&mut s)["updated"], json!([first.0]));
}

/// An object that finds another object's file while that file can't be read yet follows it from then on.
/// The file as it was found is no change for that object, and the next one is.
#[test]
fn an_object_that_found_a_file_still_being_written_follows_it() {
    let dir = Folder::new("watch-found-partial");
    let (stored, beside) = (dir.file("links/art.png"), dir.file("art.png"));
    write(&stored, &png(40, 40, RED));
    write(&beside, &png(40, 40, RED));
    let mut s = session();
    s.prefs.update_links = "automatically".into();
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    let (first, second) = (place(&mut s, &stored), place(&mut s, &beside));
    look(&mut s);
    std::fs::remove_file(&stored).unwrap();
    let full = png(40, 40, BLUE);
    save(&beside, &full[..16]);
    for _ in 0..2 {
        assert_eq!(look(&mut s)["updated"], json!([]));
        assert_eq!(image(&s, first).link.unwrap().path, stored);
    }
    save(&beside, &full);
    let mut updated: Vec<u64> = serde_json::from_value(look(&mut s)["updated"].clone()).unwrap();
    updated.sort_unstable();
    assert_eq!(updated, [first.0, second.0]);
    assert_eq!(look(&mut s)["updated"], json!([]));
}

#[test]
fn a_file_still_being_written_is_tried_again() {
    let dir = Folder::new("watch-partial");
    let path = dir.file("art.png");
    std::fs::write(&path, png(40, 40, RED)).unwrap();
    let mut s = session();
    s.prefs.update_links = "automatically".into();
    let id = place(&mut s, &path);
    look(&mut s);
    // Another app has only written the start of the file so far.
    let full = png(40, 40, BLUE);
    save(&path, &full[..16]);
    assert_eq!(look(&mut s)["updated"], json!([]));
    assert_eq!(colour(&s), RED, "the last good pixels stay");
    save(&path, &full);
    assert_eq!(look(&mut s)["updated"], json!([id.0]));
    assert_eq!(colour(&s), BLUE);
}

#[test]
fn a_change_during_a_script_waits_for_the_script_to_end() {
    let dir = Folder::new("watch-script");
    let path = dir.file("art.png");
    std::fs::write(&path, png(40, 40, RED)).unwrap();
    let mut s = session();
    s.prefs.update_links = "automatically".into();
    let id = place(&mut s, &path);
    look(&mut s);
    save(&path, &png(40, 40, BLUE));
    s.start_link_scan();
    s.wait_link_scan();
    s.script_frames = true;
    s.execute("script.run", &json!({"source": "while (true) {}"})).unwrap();
    assert!(s.poll_link_scan().is_none(), "the finished look waits");
    assert!(s.script_abandon());
    assert_eq!(s.poll_link_scan().expect("the stamps are applied").unwrap()["updated"], json!([id.0]));
    assert_eq!(colour(&s), BLUE);
}

#[test]
fn a_change_during_a_drag_waits_for_the_drag_to_end() {
    let dir = Folder::new("watch-drag");
    let path = dir.file("art.png");
    std::fs::write(&path, png(40, 40, RED)).unwrap();
    let mut s = session();
    s.prefs.update_links = "automatically".into();
    let id = place(&mut s, &path);
    look(&mut s);
    s.begin_interaction("Move").unwrap();
    save(&path, &png(40, 40, BLUE));
    // The preview would throw the update away, so it is not applied (nor its stamp kept).
    assert_eq!(look(&mut s), json!({"updated": [], "ask": [], "modified": []}));
    s.cancel_interaction().unwrap();
    assert_eq!(look(&mut s)["updated"], json!([id.0]));
    assert_eq!(colour(&s), BLUE);
}
