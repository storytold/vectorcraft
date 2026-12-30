//! The size limit that the linked files of a document share when it opens or its art is placed.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{Document, LinkInfo};

use crate::cmd::fileio;
use crate::cmd::links::{LinkBase, Status, resolve_with_first_read, statuses, with_limit};
use crate::tests_links::{BLUE, Folder, RED, open, place, png, save, session, write};
use crate::*;

/// Each linked image of `doc`: the path of its link and whether it shows a preview, by path.
fn linked_images(doc: &Document) -> Vec<(PathBuf, bool)> {
    let mut images = vec![];
    doc.visit_images(|_, im| images.push((PathBuf::from(&im.link.as_ref().unwrap().path), doc.images[&im.key].is_proxy())));
    images.sort();
    images
}

/// Those of `reply`'s warnings that name the file `name`.
fn warnings_naming<'a>(reply: &'a Value, name: &str) -> Vec<&'a str> {
    reply["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|w| w.contains(name)).collect()
}

/// Saves a document at `path` that links to an image file at each of `files`.
fn save_linking(path: &str, files: &[(String, Vec<u8>)]) {
    let mut s = session();
    for (file, bytes) in files {
        write(file, bytes);
        place(&mut s, file);
    }
    save(&mut s, path);
}

#[test]
fn a_linked_file_past_the_limit_opens_as_its_preview_and_updates_later() {
    let dir = Folder::new("link-limit-open");
    let doc = dir.file("doc.vectorcraft");
    let files = [("red.png", RED), ("blue.png", BLUE)].map(|(name, rgb)| (dir.file(name), png(40, 40, rgb)));
    save_linking(&doc, &files);

    let mut whole = Session::new();
    let r = open(&mut whole, &doc);
    let read = linked_images(&whole.doc().unwrap().doc);
    assert_eq!(read.iter().map(|(_, preview)| *preview).collect::<Vec<_>>(), [false, false], "{r}");
    assert_eq!(["red.png", "blue.png"].map(|name| warnings_naming(&r, name).len()), [0, 0], "{r}");

    // Room for either file, and for none after it.
    let room = files.iter().map(|(_, bytes)| bytes.len() as u64).max().unwrap();
    let mut s = Session::new();
    let r = with_limit(room, || open(&mut s, &doc));
    let shown = linked_images(&s.doc().unwrap().doc);
    let left = shown.iter().filter(|(_, preview)| *preview).count();
    assert_eq!((shown.len(), left), (2, 1), "{r}");
    for (path, preview) in &shown {
        let name = path.file_name().unwrap().to_str().unwrap();
        assert_eq!(warnings_naming(&r, name).len(), usize::from(*preview), "{name}: {r}");
    }
    // The file is there and has not changed.
    assert_eq!([&r["missingLinks"], &r["modifiedLinks"]], [&json!([]), &json!([])]);

    s.execute("links.update", &json!({})).unwrap();
    assert_eq!(linked_images(&s.doc().unwrap().doc), read);
}

#[test]
fn a_changed_file_past_the_limit_is_listed_as_modified_and_not_updated() {
    let dir = Folder::new("link-limit-modified");
    let (doc, photo) = (dir.file("doc.vectorcraft"), dir.file("photo.png"));
    save_linking(&doc, &[(photo.clone(), png(8, 8, RED))]);
    let changed = png(300, 200, BLUE);
    assert_ne!(changed.len(), png(8, 8, RED).len());
    write(&photo, &changed);

    let mut s = Session::new();
    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "automatically"})).unwrap();
    let r = with_limit(0, || open(&mut s, &doc));
    let listed = |r: &Value| ["missingLinks", "modifiedLinks", "updatedLinks"].map(|list| r[list].as_array().unwrap().len());
    assert_eq!(listed(&r), [0, 1, 0], "{r}");
    assert_eq!(warnings_naming(&r, "photo.png").len(), 1, "{r}");
    let r = open(&mut Session::new(), &doc);
    assert_eq!(listed(&r), [0, 1, 0], "{r}");
    assert_eq!(warnings_naming(&r, "photo.png").len(), 0, "{r}");
}

/// Each page keeps a copy of the file, so the second page has no room once the first is read.
#[test]
fn the_pages_of_one_placed_file_count_one_by_one() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let dir = Folder::new("link-limit-pages");
    let (doc, flyer) = (dir.file("doc.vectorcraft"), dir.file("flyer.pdf"));
    let pages = |art: &str| pdf(&[PdfPage::new(100.0, 50.0, art), PdfPage::new(100.0, 50.0, art)], None);
    write(&flyer, &pages("0 g 0 0 10 10 re f"));
    let mut s = session();
    for page in [1, 2] {
        s.execute("file.place", &json!({"path": flyer, "link": true, "page": page})).unwrap();
    }
    save(&mut s, &doc);
    let changed = pages("0 g 0 0 100 50 re f 5 5 10 10 re f");
    write(&flyer, &changed);

    let updated = |limit| {
        let mut s = Session::new();
        s.execute("prefs.set", &json!({"key": "updateLinks", "value": "automatically"})).unwrap();
        let r = with_limit(limit, || open(&mut s, &doc));
        (["missingLinks", "modifiedLinks", "updatedLinks"].map(|list| r[list].as_array().unwrap().len()), warnings_naming(&r, "flyer.pdf").len())
    };
    assert_eq!(updated(u64::MAX), ([0, 0, 2], 0));
    assert_eq!(updated(changed.len() as u64), ([0, 1, 1], 1));
}

/// The next update of the placed document reads its file again, and with room its links too.
#[test]
fn updating_a_placed_document_names_the_files_it_links_to_that_stay_unread() {
    let dir = Folder::new("link-limit-nested");
    let (art, photo) = (dir.file("art.vectorcraft"), (dir.file("photo.png"), png(40, 40, RED)));
    save_linking(&art, std::slice::from_ref(&photo));
    let mut s = session();
    let placed = s.execute("file.place", &json!({"path": art, "link": true})).unwrap();
    assert_eq!((&placed["linked"], warnings_naming(&placed, "photo.png").len()), (&json!(true), 0), "{placed}");
    let next = dir.file("next.vectorcraft");
    save_linking(&next, &[photo.clone(), photo]);
    std::fs::copy(&next, &art).unwrap();

    let update = json!({"ids": placed["ids"]});
    let r = with_limit(0, || s.execute("links.update", &update).unwrap());
    assert_eq!(warnings_naming(&r, "photo.png").len(), 1, "{r}");
    let r = s.execute("links.update", &update).unwrap();
    assert_eq!(warnings_naming(&r, "photo.png").len(), 0, "{r}");
}

/// The Links panel asks for the status every few seconds.
#[test]
fn the_status_of_a_file_that_was_never_read_does_not_read_it() {
    let dir = Folder::new("link-limit-status");
    let (doc, photo) = (dir.file("doc.vectorcraft"), dir.file("photo.png"));
    save_linking(&doc, &[(photo.clone(), png(40, 40, RED))]);
    let mut s = Session::new();
    with_limit(0, || open(&mut s, &doc));
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).update_links(|link| *link = LinkInfo::new(link.path.clone()));

    let status = |s: &Session| {
        fileio::FILES_READ.with(|read| read.borrow_mut().clear());
        let statuses: Vec<_> = statuses(s.doc().unwrap()).into_values().map(|(status, _, preview)| (status, preview)).collect();
        (statuses, fileio::FILES_READ.with(|read| read.take()).len())
    };
    assert_eq!(status(&s), (vec![(Status::Modified, true)], 0));
    std::fs::remove_file(&photo).unwrap();
    assert_eq!(status(&s), (vec![(Status::Missing, true)], 0));
}

/// The placed art's link names the file where it was found, beside the placed document.
#[test]
fn a_link_left_unread_in_placed_art_updates_in_the_document_it_was_placed_in() {
    let dir = Folder::new("link-limit-place");
    save_linking(&dir.file("made/art.vectorcraft"), &[(dir.file("made/links/photo.png"), png(40, 40, RED))]);
    std::fs::rename(dir.file("made"), dir.file("moved")).unwrap();

    let mut s = session();
    let art = dir.file("moved/art.vectorcraft");
    let r = with_limit(0, || s.execute("file.place", &json!({"path": art, "link": false})).unwrap());
    assert_eq!(warnings_naming(&r, "photo.png").len(), 1, "{r}");
    let found = |preview| vec![(PathBuf::from(dir.file("moved/links/photo.png")), preview)];
    assert_eq!(linked_images(&s.doc().unwrap().doc), found(true));
    s.execute("links.update", &json!({})).unwrap();
    assert_eq!(linked_images(&s.doc().unwrap().doc), found(false));
}

/// Such a file is listed as missing, so that the document takes back what the earlier read showed.
#[test]
fn a_file_that_an_earlier_read_had_is_listed_when_there_is_no_room_to_read_it_again() {
    let dir = Folder::new("link-limit-again");
    let doc = dir.file("doc.vectorcraft");
    save_linking(&doc, &[(dir.file("photo.png"), png(40, 40, RED))]);
    let opened = |limit| {
        let mut s = Session::new();
        with_limit(limit, || open(&mut s, &doc));
        Document::clone(&s.doc().unwrap().doc)
    };
    let (first, unread) = (opened(u64::MAX), opened(0));

    let base = LinkBase::file(Some(&doc));
    let again = |first| with_limit(0, || resolve_with_first_read(&mut unread.clone(), base, false, false, first));
    let (of_read, of_unread) = (again(Some(&first)), again(Some(&unread)));
    assert_eq!([of_read.missing.len(), of_unread.missing.len()], [1, 0]);
    assert_eq!([of_read.warnings.len(), of_unread.warnings.len()], [0, 1]);
}
