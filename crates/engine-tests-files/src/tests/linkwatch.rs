//! Linked files changing while their document is open (`link_watch`): `links.updateChanged`,
//! and the background look following Preferences → File Handling → Update Links.

use std::collections::BTreeSet;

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
/// file again that was replaced by one of the same size and time.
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
        let next = dir.file("next");
        write(&next, &bytes);
        std::fs::File::options().write(true).open(&next).unwrap().set_modified(time).unwrap();
        std::fs::rename(&next, &path).unwrap();
        assert_eq!(panel_statuses(&mut s, id), ["modified", "modified"], "{name}: the panel keeps what the look found");
        look(&mut s);
        assert_eq!(panel_statuses(&mut s, id), ["ok", "ok"], "{name}: replaced with the same size and time");

        // The size of a file and its absence tell without a look.
        save(&path, &[other.as_slice(), &b" "[..]].concat());
        assert_eq!(panel_statuses(&mut s, id), ["modified", "modified"], "{name}: another size");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(panel_statuses(&mut s, id), ["missing", "missing"], "{name}");
    }
}

/// The Links panel shows a changed file outside the folders that the caller which opened the document may
/// read: the look compares it with the access of the panel.
#[test]
fn the_look_compares_a_file_outside_the_folders_of_the_opener_for_the_links_panel() {
    let dir = Folder::new("watch-panel-opener");
    let other = Folder::new("watch-panel-opener-roots");
    let path = dir.file("art.png");
    let bytes = png(40, 40, RED);
    write(&path, &bytes);
    settle(&path);
    let mut s = session();
    s.prefs.update_links = "manually".into();
    place(&mut s, &path);
    s.active_mut().unwrap().opened_by = crate::file_access::AutomationRoots::new(&[&other.0], &[]).unwrap();
    save(&path, &same_size_as(&bytes));
    let status = |s: &mut Session| s.links_view_list(&json!({})).unwrap()["links"][0]["status"].clone();
    assert_eq!(status(&mut s), "ok", "not compared yet");
    look(&mut s);
    assert_eq!(status(&mut s), "modified");
}

/// The status of the Preflight panel's links check and how many links it left unchecked, for Screen and Print.
fn preflight_links(s: &mut Session) -> [String; 2] {
    ["screen", "print"].map(|output| {
        let report = s.preflight_panel_report(&json!({"output": output})).unwrap();
        let check = report["checks"].as_array().unwrap().iter().find(|check| check["kind"] == "links").unwrap();
        format!("{} {}", check["status"].as_str().unwrap(), check["notChecked"])
    })
}

/// Preflight counts a changed file as not checked until the look has read it. A file found changed stays
/// changed until the next look.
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
    assert_eq!(preflight_links(&mut s), ["passed 0", "passed 0"]);
    save(&path, &same_size_as(&bytes));
    assert_eq!(preflight_links(&mut s), ["notChecked 1", "notChecked 1"]);
    look(&mut s);
    assert_eq!(preflight_links(&mut s), ["failed 0", "failed 0"]);

    save(&path, &bytes);
    assert_eq!(preflight_links(&mut s), ["failed 0", "failed 0"], "found changed, and not compared since");
    look(&mut s);
    assert_eq!(preflight_links(&mut s), ["passed 0", "passed 0"]);
    // A file found unchanged that changes again after the look is unchecked again.
    save(&path, &same_size_as(&bytes));
    assert_eq!(preflight_links(&mut s), ["notChecked 1", "notChecked 1"]);
}

/// The Preflight panel passes a placed file in the print scope when preparing the print read and compared it,
/// also before the look has. Screen output, which reads no file, counts it as not checked.
#[test]
fn the_preflight_panel_checks_a_placed_file_that_the_print_read_before_the_look() {
    use std::time::{Duration, UNIX_EPOCH};

    let dir = Folder::new("watch-preflight-print-read");
    let (card, poster) = (dir.file("card.vectorcraft"), dir.file("poster.vectorcraft"));
    let [original, other] = [1_i32, 2].map(|squares| {
        let mut d = vectorcraft_doc::Document::new(100.0, 50.0);
        for i in 0..squares {
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 20.0 + 10.0 * f64::from(i), 20.0));
            let look = vectorcraft_doc::Appearance::basic(
                vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(RED[0], RED[1], RED[2])),
                vectorcraft_color::Paint::None,
                0.0,
            );
            let (id, layer) = (d.alloc_id(), d.layers[0].id);
            d.insert(Some(layer), 0, vectorcraft_doc::Node::path(id, square, look)).unwrap();
        }
        vectorcraft_format::save_file(&d)
    });
    assert_ne!(original.len(), other.len(), "the sizes tell the two files apart");
    write(&card, &original);
    settle(&card);
    let mut s = session();
    place(&mut s, &card);
    s.execute("document.save", &json!({"path": poster})).unwrap();

    write(&card, &other);
    let mut s = Session::new();
    s.prefs.update_links = "askWhenModified".into();
    s.execute("document.open", &json!({"path": poster})).unwrap();
    assert_eq!(preflight_links(&mut s), ["failed 0", "failed 0"], "the document shows the preview of another file");

    // The file that was placed is there again with a later time: one that is no longer recent, and one in the
    // future, which does not tell whether the file changes again.
    for seconds in [1_700_000_100, 7_000_000_000] {
        let mut s = Session::new();
        s.prefs.update_links = "askWhenModified".into();
        write(&card, &other);
        s.execute("document.open", &json!({"path": poster})).unwrap();
        write(&card, &original);
        let later = UNIX_EPOCH + Duration::from_secs(seconds);
        std::fs::File::options().write(true).open(&card).unwrap().set_modified(later).unwrap();
        assert_eq!(preflight_links(&mut s), ["notChecked 1", "passed 0"], "{seconds}");
    }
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
    assert_eq!(preflight_links(&mut s), ["notChecked 1", "notChecked 1"]);
    look(&mut s);
    assert_eq!(preflight_links(&mut s), ["passed 0", "passed 0"], "compared by the look");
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

/// A placed red picture with Update Links set to `update_links`, whose file then turns blue → the session, the image
/// and the file's path.
fn changed_link(dir: &Folder, update_links: &str) -> (Session, vectorcraft_doc::NodeId, String) {
    let path = dir.file("art.png");
    std::fs::write(&path, png(40, 40, RED)).unwrap();
    let mut s = session();
    s.prefs.update_links = update_links.into();
    let id = place(&mut s, &path);
    look(&mut s);
    save(&path, &png(40, 40, BLUE));
    (s, id, path)
}

/// The files that a look leaves to be read again.
fn files_to_read(s: &mut Session) -> vectorcraft_engine::link_watch::ChangedLinks {
    s.start_link_scan();
    s.wait_link_scan();
    match s.poll_link_look() {
        Some(vectorcraft_engine::link_watch::LinkLook::Update(changed)) => changed,
        _ => panic!("the look finds a file to read again"),
    }
}

/// The caller of a look reads the changed files ahead of the update, or has the next look find them again.
#[test]
fn a_look_leaves_the_changed_files_to_be_read_ahead() {
    let dir = Folder::new("watch-ahead");
    let (mut s, id, path) = changed_link(&dir, "automatically");
    let dropped = files_to_read(&mut s);
    assert_eq!(colour(&s), RED, "the look reads no file");
    s.look_again(&dropped);
    let changed = files_to_read(&mut s);
    let followed = s.follow_changed_links(&changed).unwrap().find();
    let read = s.prepare_update(&changed.params()).unwrap().read().unwrap();
    // The update does not read the file again: it holds no picture any more.
    std::fs::write(&path, b"no picture").unwrap();
    s.hand_in_update(Some(read));
    assert_eq!(s.update_changed_links(changed, &followed, &Default::default()).unwrap()["updated"], json!([id.0]));
    assert_eq!(colour(&s), BLUE);
}

/// A file that `links.update` or `links.relink` read after it changed is no change for the next look, so nothing is
/// read again, asked about or added to the undo steps. A later change of the file still counts.
#[test]
fn a_look_leaves_out_a_change_that_a_command_read() {
    for (mode, key, command) in [
        ("automatically", "updated", "links.update"),
        ("automatically", "updated", "links.relink"),
        ("askWhenModified", "ask", "links.update"),
        ("manually", "modified", "links.update"),
    ] {
        let dir = Folder::new(&format!("watch-read-by-command-{mode}"));
        let (mut s, id, path) = changed_link(&dir, mode);
        let params = if command == "links.relink" { json!({"ids": [id.0], "path": path}) } else { json!({"ids": [id.0]}) };
        s.execute(command, &params).unwrap();
        assert_eq!(colour(&s), BLUE, "{mode} {command}");
        let steps = s.doc().unwrap().history.undo.len();
        assert_eq!(look(&mut s), json!({"updated": [], "ask": [], "modified": []}), "{mode} {command}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{mode} {command}");
        save(&path, &png(40, 40, RED));
        assert_eq!(look(&mut s)[key], json!([id.0]), "{mode} {command}");
    }
}

/// A file saved again with the content that the document shows is no change to read or to ask about, also when the link
/// keeps the file's earlier time.
#[test]
fn a_look_leaves_out_a_file_saved_again_with_the_same_content() {
    for mode in ["automatically", "askWhenModified"] {
        let dir = Folder::new(&format!("watch-same-content-{mode}"));
        let path = dir.file("art.png");
        write(&path, &png(40, 40, RED));
        crate::tests_links::settle(&path);
        let mut s = session();
        s.prefs.update_links = mode.into();
        let id = place(&mut s, &path);
        assert!(image(&s, id).link.unwrap().modified.is_some(), "{mode}: the link keeps the time");
        look(&mut s);
        save(&path, &png(40, 40, RED));
        assert_eq!(s.execute("links.update", &json!({})).unwrap()["updated"], json!([]), "{mode}");
        assert_eq!(look(&mut s), json!({"updated": [], "ask": [], "modified": []}), "{mode}");
        save(&path, &png(40, 40, BLUE));
        assert_ne!(look(&mut s), json!({"updated": [], "ask": [], "modified": []}), "{mode}: a new content counts");
    }
}

/// The session notes the objects whose files a command read since the changed files were given out, also when the
/// command found a file as the document has it, and gives them once.
#[test]
fn commands_that_read_linked_files_are_noted_while_changed_files_are_read() {
    let dir = Folder::new("watch-newer");
    let (mut s, id, path) = changed_link(&dir, "automatically");
    let changed = files_to_read(&mut s);
    std::fs::write(&path, png(40, 40, RED)).unwrap();
    assert_eq!(s.execute("links.update", &json!({})).unwrap()["updated"], json!([]), "the document has this content");
    assert!(s.take_newer_updates(&changed).is_empty(), "no file was given out yet");
    let ways = [
        ("links.update", json!({}), "updated", json!([])),
        ("links.update", json!({"ids": [id.0]}), "updated", json!([id.0])),
        ("links.relink", json!({"ids": [id.0], "path": path}), "relinked", json!([id.0])),
    ];
    for (command, params, key, read) in ways {
        assert!(s.read_changed_links(&changed).is_some());
        assert_eq!(s.execute(command, &params).unwrap()[key], read, "{command}");
        assert_eq!(s.take_newer_updates(&changed), BTreeSet::from([id.0]), "{command}");
        assert!(s.take_newer_updates(&changed).is_empty());
    }
}

/// An update of a layer's image also reads the image in a symbol that shows the same file, so that one is noted
/// too. An image that a command read after a look keeps what it shows when the older read of the look reaches the
/// layer's image.
#[test]
fn a_symbols_image_read_by_a_command_is_noted_and_kept_from_an_older_read() {
    use vectorcraft_doc::{NodeId, NodeKind};

    let dir = Folder::new("watch-newer-symbol");
    let path = dir.file("art.png");
    write(&path, &png(40, 40, RED));
    let mut s = session();
    s.prefs.update_links = "automatically".into();
    let nested = place(&mut s, &path);
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [nested.0]})).unwrap();
    let in_symbol = |s: &Session| {
        let mut found = None;
        s.doc().unwrap().doc.symbols[0].art.walk(&mut |n| {
            if let NodeKind::Image(im) = &n.kind {
                found = Some((n.id.0, im.key.clone()));
            }
        });
        found.expect("the symbol's image")
    };
    let (nested, red) = in_symbol(&s);
    let id = place(&mut s, &path);
    let key = |s: &Session, id: NodeId| match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Image(im) => im.key.clone(),
        _ => panic!("an image"),
    };
    assert_eq!(key(&s, id), red, "both show one content");
    look(&mut s);
    save(&path, &png(40, 40, BLUE));
    let changed = files_to_read(&mut s);

    // The call names the layer's image alone.
    let (job, follow) = s.read_changed_links(&changed).unwrap();
    let mut read = job.read().unwrap();
    let followed = follow.find();
    save(&path, &png(40, 40, RED));
    s.execute("links.update", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(s.take_newer_updates(&changed), BTreeSet::from([id.0, nested]));

    // The command read the symbol's image alone: the older read of the look changes the layer's.
    let mut followed = followed;
    let newer = BTreeSet::from([nested]);
    followed.leave_out(&newer);
    read.leave_out(newer);
    s.hand_in_update(Some(read));
    let r = s.update_changed_links(changed, &followed, &Default::default()).unwrap();
    s.hand_in_update(None);
    assert_eq!(r["updated"], json!([id.0]));
    assert_ne!(key(&s, id), red);
    assert_eq!(in_symbol(&s), (nested, red));
}

/// While the file found beside the document is read, the file at the link's own path comes back. The image keeps its
/// link and content, and the found file is not installed.
#[test]
fn a_file_that_came_back_during_the_read_keeps_its_link() {
    let dir = Folder::new("watch-came-back-read");
    let (stored, beside) = (dir.file("links/art.png"), dir.file("art.png"));
    write(&stored, &png(40, 40, RED));
    let mut s = session();
    s.prefs.update_links = "automatically".into();
    s.doc_mut().unwrap().path = Some(dir.file("doc.vectorcraft"));
    let id = place(&mut s, &stored);
    std::fs::rename(&stored, &beside).unwrap();
    look(&mut s);
    save(&beside, &png(40, 40, BLUE));
    let changed = files_to_read(&mut s);
    let (job, follow) = s.read_changed_links(&changed).unwrap();
    let mut followed = follow.find();
    assert_eq!(*followed.objects(), BTreeSet::from([id.0]));
    let read = job.read().unwrap();
    followed.find_again();
    assert_eq!(*followed.objects(), BTreeSet::from([id.0]), "the link still leads to the file");
    write(&stored, &png(40, 40, RED));
    followed.find_again();
    assert!(followed.objects().is_empty());
    s.hand_in_update(Some(read));
    assert_eq!(s.update_changed_links(changed, &followed, &Default::default()).unwrap()["updated"], json!([]));
    s.hand_in_update(None);
    assert_eq!((image(&s, id).link.unwrap().path, colour(&s)), (stored, RED));
}

/// A look tells a file that the last update could not read from one that changed since it was read. One that was
/// asked for counts as new.
#[test]
fn a_look_says_whether_it_only_tries_an_unreadable_file_again() {
    let dir = Folder::new("watch-unread");
    let (mut s, _, path) = changed_link(&dir, "automatically");
    let full = png(40, 40, BLUE);
    let red = png(40, 40, RED);
    let mut tries = vec![];
    for bytes in [&full[..16], &full[..20], &full[..], &red[..], &full[..16]] {
        save(&path, bytes);
        let changed = files_to_read(&mut s);
        tries.push(changed.tries_unread_again());
        s.update_changed_links_now(changed).unwrap();
    }
    assert_eq!(tries, [false, true, true, false, false]);
    assert!(files_to_read(&mut s).tries_unread_again());
    s.ask_link_update();
    assert!(!files_to_read(&mut s).tries_unread_again());
}

/// A changed file that goes away before its objects are updated leaves them as they are, and a later look tries
/// again. Objects whose links were lost meanwhile are left out.
#[test]
fn a_changed_file_that_went_away_before_the_update_is_looked_at_again() {
    let dir = Folder::new("watch-gone");
    let (mut s, id, path) = changed_link(&dir, "automatically");
    let changed = files_to_read(&mut s);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(s.update_changed_links_now(changed).unwrap()["updated"], json!([]));
    std::fs::write(&path, b"").unwrap();
    save(&path, &png(40, 40, BLUE));
    let changed = files_to_read(&mut s);
    let followed = s.follow_changed_links(&changed).unwrap().find();
    assert_eq!(s.update_changed_links(changed, &followed, &[id.0].into()).unwrap()["updated"], json!([]));
    assert_eq!(colour(&s), RED);
}

/// A look that was asked for reads the changed files again whatever Update Links says. The one after it follows the
/// preference.
#[test]
fn a_look_that_was_asked_for_updates_links_that_are_updated_manually() {
    let dir = Folder::new("watch-asked");
    let (mut s, id, path) = changed_link(&dir, "manually");
    assert!(!s.link_update_due());
    s.ask_link_update();
    assert!(s.link_update_due());
    assert_eq!(look(&mut s)["updated"], json!([id.0]));
    assert_eq!(colour(&s), BLUE);
    assert!(!s.link_update_due());
    save(&path, &png(40, 40, RED));
    assert_eq!(look(&mut s)["modified"], json!([id.0]));
    assert_eq!(colour(&s), BLUE);
    // A look that was running already when the update was asked for updates the links too.
    save(&path, &png(40, 40, RED));
    s.start_link_scan();
    s.ask_link_update();
    let changed = files_to_read(&mut s);
    // What was asked for is asked for again with the changes.
    s.look_again(&changed);
    assert_eq!(look(&mut s)["updated"], json!([id.0]));
    assert_eq!(colour(&s), RED);
}

/// Action Studio records a requested update as the command that looks for changed links, so playing it back
/// updates links that changed later. An automatic update is recorded with the links that it read.
#[test]
fn action_studio_records_a_requested_update_as_update_changed_links() {
    for (update_links, command) in [("manually", "links.updateChanged"), ("automatically", "links.update")] {
        let dir = Folder::new("watch-asked-recorded");
        let (mut s, id, _) = changed_link(&dir, update_links);
        s.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
        if update_links == "manually" {
            s.ask_link_update();
        }
        assert_eq!(look(&mut s)["updated"], json!([id.0]), "{update_links}");
        // An update by name after it is recorded as it was given.
        s.execute("links.update", &json!({"ids": [id.0]})).unwrap();
        let list = s.execute("actionStudio.list", &json!({})).unwrap();
        let entries = list["actionStudio"]["nodes"].as_array().unwrap();
        let recorded: Vec<_> = entries.iter().map(|e| (e["command"].clone(), e["params"].clone())).collect();
        let by_id = json!({"ids": [id.0]});
        let first = if command == "links.update" { by_id.clone() } else { json!({}) };
        assert_eq!(recorded, [(json!(command), first), (json!("links.update"), by_id)], "{update_links}");
    }
}

#[test]
fn a_requested_look_waits_for_the_drag_to_end() {
    let dir = Folder::new("watch-asked-drag");
    let (mut s, id, _) = changed_link(&dir, "manually");
    s.ask_link_update();
    s.begin_interaction("Move").unwrap();
    assert!(!s.link_update_due());
    assert_eq!(look(&mut s)["updated"], json!([]));
    assert_eq!(colour(&s), RED);
    s.cancel_interaction().unwrap();
    assert!(s.link_update_due());
    assert_eq!(look(&mut s)["updated"], json!([id.0]));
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
