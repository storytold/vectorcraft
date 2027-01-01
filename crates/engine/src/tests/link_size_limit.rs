//! The size limit that the linked files of a document share when it opens or its art is placed.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_color::cms::{Cms, ColorSettings, DISPLAY_P3, Policy, WIDE_GAMUT_RGB, with_active};
use vectorcraft_doc::{Document, LinkInfo, LinkedPixels, NodeKind};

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

/// The status in the Links panel of each linked file of `s` and whether it shows a preview, and how many
/// files were read for that.
fn shown_statuses(s: &Session) -> (Vec<(Status, bool)>, usize) {
    fileio::FILES_READ.with(|read| read.borrow_mut().clear());
    let shown = statuses(s.doc().unwrap()).into_values().map(|(status, _, preview)| (status, preview)).collect();
    (shown, fileio::FILES_READ.with(|read| read.take()).len())
}

/// Those of `reply`'s warnings that name the file `name`.
fn warnings_naming<'a>(reply: &'a Value, name: &str) -> Vec<&'a str> {
    reply["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|w| w.contains(name)).collect()
}

/// Saves a document at `path` that links to an image file at each of `files`. It stores only a preview of an
/// image of more than 256 pixels a side, and a smaller one whole.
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
    let files = [("red.png", RED), ("blue.png", BLUE)].map(|(name, rgb)| (dir.file(name), png(300, 20, rgb)));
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

/// A file is decoded once for each way in which its links make the colors, so each of them needs room.
#[test]
fn a_file_linked_with_two_color_rules_takes_room_for_each() {
    let dir = Folder::new("link-limit-color-rules");
    let (doc, photo) = (dir.file("doc.vectorcraft"), dir.file("photo.png"));
    let file = png(300, 20, RED);
    write(&photo, &file);
    let mut s = session();
    let ids = [place(&mut s, &photo), place(&mut s, &photo)];
    let art = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Image(im) = &mut art.node_mut(ids[1]).unwrap().kind else { panic!("an image") };
    im.link.as_mut().unwrap().pixels = LinkedPixels::Numbers { rgb: DISPLAY_P3.to_owned() };
    assert_eq!(art.images.len(), 1, "both links start with one preview");
    save(&mut s, &doc);

    let opened = |limit| {
        let mut s = Session::new();
        let r = with_limit(limit, || open(&mut s, &doc));
        let previews: Vec<bool> = linked_images(&s.doc().unwrap().doc).into_iter().map(|(_, preview)| preview).collect();
        (s, previews, warnings_naming(&r, "photo.png").len())
    };
    let (_, previews, warned) = opened(u64::MAX);
    assert_eq!((previews, warned), (vec![false, false], 0));
    // Room for the first image, and for none after it.
    let (mut s, previews, warned) = opened(file.len() as u64);
    assert_eq!((previews, warned), (vec![false, true], 1));

    s.execute("links.update", &json!({})).unwrap();
    let read = linked_images(&s.doc().unwrap().doc);
    assert_eq!(read.iter().map(|(_, preview)| *preview).collect::<Vec<_>>(), [false, false]);
}

#[test]
fn a_changed_file_past_the_limit_is_listed_as_modified_and_not_updated() {
    let dir = Folder::new("link-limit-modified");
    let (doc, photo) = (dir.file("doc.vectorcraft"), dir.file("photo.png"));
    save_linking(&doc, &[(photo.clone(), png(300, 8, RED))]);
    let changed = png(300, 200, BLUE);
    assert_ne!(changed.len(), png(300, 8, RED).len());
    write(&photo, &changed);

    let mut s = Session::new();
    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "automatically"})).unwrap();
    let r = with_limit(0, || open(&mut s, &doc));
    let listed = |r: &Value| ["missingLinks", "modifiedLinks", "updatedLinks"].map(|list| r[list].as_array().unwrap().len());
    assert_eq!(listed(&r), [0, 1, 0], "{r}");
    assert_eq!(warnings_naming(&r, "photo.png").len(), 1, "{r}");
    // Its size tells that it changed.
    assert_eq!(shown_statuses(&s), (vec![(Status::Modified, true)], 0));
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
    let (art, photo) = (dir.file("art.vectorcraft"), (dir.file("photo.png"), png(300, 20, RED)));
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
    save_linking(&doc, &[(photo.clone(), png(300, 20, RED))]);
    let mut s = Session::new();
    with_limit(0, || open(&mut s, &doc));
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).update_links(|link| *link = LinkInfo::new(link.path.clone()));

    // Link Info and `links.check` tell the same.
    let mut id = None;
    s.doc().unwrap().doc.visit_images(|n, _| id = Some(n.id.0));
    let asked = |s: &mut Session| {
        fileio::FILES_READ.with(|read| read.borrow_mut().clear());
        let info = s.execute("links.info", &json!({"id": id})).unwrap();
        let check = s.execute("links.check", &json!({})).unwrap();
        ([&info["status"], &check["links"][0]["status"]].map(Value::clone), fileio::FILES_READ.with(|read| read.take()).len())
    };
    assert_eq!(shown_statuses(&s), (vec![(Status::Modified, true)], 0));
    assert_eq!(asked(&mut s), ([json!("modified"), json!("modified")], 0));
    std::fs::remove_file(&photo).unwrap();
    assert_eq!(shown_statuses(&s), (vec![(Status::Missing, true)], 0));
    assert_eq!(asked(&mut s), ([json!("missing"), json!("missing")], 0));
}

/// A drawing fitted to the artboard is read again when the artboard changes before it is placed. An image
/// that the first read had comes back from it, so only the one that no read had is left unread. A missing
/// image of the same name in another folder still has its warning.
#[test]
fn a_drawing_read_again_without_room_names_only_the_images_that_no_read_had() {
    let dir = Folder::new("link-limit-drawing");
    let drawing = dir.file("plan.dxf");
    let image = |def: &'static str, x: &'static str| {
        [(0, "IMAGE"), (8, "0"), (10, x), (20, "0"), (11, "1"), (21, "0"), (12, "0"), (22, "1"), (13, "30"), (23, "20"), (340, def)]
    };
    let mut pairs = vec![(0, "SECTION"), (2, "HEADER"), (9, "$ACADVER"), (1, "AC1015"), (0, "ENDSEC"), (0, "SECTION"), (2, "ENTITIES")];
    pairs.extend(image("1F", "0"));
    pairs.extend(image("2A", "100"));
    pairs.extend(image("3B", "200"));
    pairs.extend([(0, "ENDSEC"), (0, "SECTION"), (2, "OBJECTS")]);
    pairs.extend([(0, "IMAGEDEF"), (5, "1F"), (1, "here/red.png"), (10, "30"), (20, "20")]);
    pairs.extend([(0, "IMAGEDEF"), (5, "3B"), (1, "gone/red.png"), (10, "30"), (20, "20")]);
    pairs.extend([(0, "IMAGEDEF"), (5, "2A"), (1, "blue.png"), (10, "30"), (20, "20")]);
    pairs.extend([(0, "ENDSEC"), (0, "EOF")]);
    let text: String = pairs.iter().map(|(code, value)| format!("{code:>3}\n{value}\n")).collect();
    write(&drawing, text.as_bytes());
    std::fs::create_dir_all(dir.file("here")).unwrap();
    write(&dir.file("here/red.png"), &png(30, 20, RED));

    let mut s = session();
    let read = s.prepare_place(&json!({"path": drawing, "dxf": {"fit": true}})).unwrap().read().unwrap();
    write(&dir.file("blue.png"), &png(30, 20, BLUE));
    s.execute("artboard.setProps", &json!({"index": 0, "width": 1200, "height": 800})).unwrap();
    let r = with_limit(0, || s.place_read(read).unwrap());
    let shown = linked_images(&s.doc().unwrap().doc);
    let mut shown: Vec<_> = shown.iter().map(|(path, preview)| (path.file_name().unwrap().to_str().unwrap(), *preview)).collect();
    shown.sort_unstable();
    assert_eq!(shown, [("blue.png", true), ("red.png", false), ("red.png", true)], "{r}");
    let named = ["red.png", "blue.png"].map(|name| warnings_naming(&r, name));
    assert!(matches!(&named[0][..], [w] if w.contains("'red.png' wasn't found")), "{r}");
    assert_eq!(named[1].len(), 1, "{r}");
}

/// The placed art's link names the file where it was found, beside the placed document.
#[test]
fn a_link_left_unread_in_placed_art_updates_in_the_document_it_was_placed_in() {
    let dir = Folder::new("link-limit-place");
    save_linking(&dir.file("made/art.vectorcraft"), &[(dir.file("made/links/photo.png"), png(300, 20, RED))]);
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

/// A document and a drawing placed without Link show an image from a folder beside them, read or left
/// unread. Once that image is gone its link is missing, also when there is a file at the same place beside
/// the document that they were placed in.
#[test]
fn the_link_of_placed_art_does_not_lead_to_a_file_beside_the_document_it_was_placed_in() {
    let dir = Folder::new("link-limit-place-relative");
    let (art, drawing) = (dir.file("made/art.vectorcraft"), dir.file("made/plan.dxf"));
    // The last three folders of a stored path are looked for beside the document, and here there are four.
    let (photo, bytes) = (dir.file("made/a/b/c/d/photo.png"), png(300, 20, RED));
    write(&dir.file("jobs/a/b/c/d/photo.png"), &png(300, 20, BLUE));
    save_linking(&art, &[(photo.clone(), bytes.clone())]);
    let mut pairs = vec![(0, "SECTION"), (2, "HEADER"), (9, "$ACADVER"), (1, "AC1015"), (0, "ENDSEC"), (0, "SECTION"), (2, "ENTITIES")];
    pairs.extend([(0, "IMAGE"), (8, "0"), (10, "0"), (20, "0"), (11, "1"), (21, "0"), (12, "0"), (22, "1"), (13, "300"), (23, "20"), (340, "1F")]);
    pairs.extend([(0, "ENDSEC"), (0, "SECTION"), (2, "OBJECTS"), (0, "IMAGEDEF"), (5, "1F"), (1, "a/b/c/d/photo.png"), (10, "300"), (20, "20")]);
    pairs.extend([(0, "ENDSEC"), (0, "EOF")]);
    let text: String = pairs.iter().map(|(code, value)| format!("{code:>3}\n{value}\n")).collect();
    write(&drawing, text.as_bytes());
    let doc = dir.file("jobs/doc.vectorcraft");
    save(&mut session(), &doc);

    for (file, unread) in [(&art, false), (&art, true), (&drawing, false), (&drawing, true)] {
        write(&photo, &bytes);
        let mut s = Session::new();
        open(&mut s, &doc);
        let mut placed = || s.execute("file.place", &json!({"path": file, "link": false})).unwrap();
        let r = if unread { with_limit(0, placed) } else { placed() };
        assert_eq!(linked_images(&s.doc().unwrap().doc), [(PathBuf::from(&photo), unread)], "{file}: {r}");

        std::fs::remove_file(&photo).unwrap();
        let r = s.execute("links.check", &json!({})).unwrap();
        assert_eq!((&r["missing"], &r["modified"]), (&json!(1), &json!(0)), "{file}, unread: {unread}: {r}");
    }
}

/// Such a file is listed as missing, so that the document takes back what the earlier read showed.
#[test]
fn a_file_that_an_earlier_read_had_is_listed_when_there_is_no_room_to_read_it_again() {
    let dir = Folder::new("link-limit-again");
    let doc = dir.file("doc.vectorcraft");
    save_linking(&doc, &[(dir.file("photo.png"), png(300, 20, RED))]);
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

/// The reply of opening the document at `path`, tagged with a profile, whose linked files are read twice
/// because Color Settings change before it opens: with a limit of `limits[0]` bytes, then, after `between`,
/// of `limits[1]`.
fn opened_in_two_reads(path: &str, update_links: bool, limits: [u64; 2], between: impl FnOnce()) -> Value {
    let bytes = std::fs::read(path).unwrap();
    let [before, after] = [Policy::PreserveEmbedded, Policy::Convert]
        .map(|rgb_policy| Arc::new(Cms::new(&ColorSettings { rgb_policy, ..Default::default() }).unwrap()));
    let first = || fileio::read_for_open_asking(path, &bytes, Some(path.into()), &json!({}), update_links, false, false).unwrap();
    let read = with_active(before, || with_limit(limits[0], first));
    between();
    with_active(after, || {
        assert!(read.read_left(), "the linked files are to be read again");
        with_limit(limits[1], || fileio::open_read(&mut Session::new(), read).unwrap())
    })
}

/// Saves a document at `path`, tagged with a profile, with the document at `art` placed in it. With
/// `never_read`, only a preview of that file is known, as in a file of another app.
fn save_tagged_with_placed(path: &str, art: &str, never_read: bool) {
    let mut s = session();
    place(&mut s, art);
    let mut doc = Document::clone(&s.doc().unwrap().doc);
    doc.color_profiles.rgb = Some(WIDE_GAMUT_RGB.into());
    if never_read {
        doc.update_links(|link| *link = LinkInfo::new(link.path.clone()));
    }
    write(path, &vectorcraft_format::save(&doc, false));
}

/// How many missing, modified and updated links `reply` lists, and how many warnings name `name`.
fn listed_and_named(reply: &Value, name: &str) -> ([usize; 3], usize) {
    let listed = ["missingLinks", "modifiedLinks", "updatedLinks"].map(|list| reply[list].as_array().unwrap().len());
    (listed, warnings_naming(reply, name).len())
}

/// Its saved preview shows after the first read, which is not a read of the file.
#[test]
fn a_placed_document_that_neither_read_had_is_named() {
    let dir = Folder::new("link-limit-placed-twice");
    let (doc, art) = (dir.file("doc.vectorcraft"), dir.file("art.vectorcraft"));
    save_linking(&art, &[(dir.file("photo.png"), png(300, 20, RED))]);
    save_tagged_with_placed(&doc, &art, true);

    let r = opened_in_two_reads(&doc, false, [0, 0], || ());
    assert_eq!(listed_and_named(&r, "art.vectorcraft"), ([0, 0, 0], 1), "{r}");
    // The first read had the file, so the document shows what it read.
    let r = opened_in_two_reads(&doc, false, [u64::MAX, 0], || ());
    assert_eq!(listed_and_named(&r, "art.vectorcraft"), ([0, 0, 0], 0), "{r}");
}

/// A black bitmap file of 400 by 300 pixels, much larger than its preview.
fn large_bmp() -> Vec<u8> {
    let (width, height, pixels) = (400_u32, 300_u32, 400 * 300 * 3_u32);
    let mut out = b"BM".to_vec();
    let bits = 1 | (24 << 16);
    for field in [54 + pixels, 0, 54, 40, width, height, bits, 0, pixels, 2835, 2835, 0, 0] {
        out.extend(field.to_le_bytes());
    }
    out.resize(54 + pixels as usize, 0);
    out
}

/// The placed document is kept as the first read had it, which left the image it links to unread.
#[test]
fn a_file_left_unread_in_a_placed_document_that_is_kept_is_still_named() {
    let dir = Folder::new("link-limit-placed-nested");
    let (doc, art) = (dir.file("doc.vectorcraft"), dir.file("art.vectorcraft"));
    save_linking(&art, &[(dir.file("photo.bmp"), large_bmp())]);
    save_tagged_with_placed(&doc, &art, true);
    let room = std::fs::metadata(&art).unwrap().len();
    assert!(room < large_bmp().len() as u64, "the placed document has room and its image has none: {room}");

    let r = opened_in_two_reads(&doc, false, [room, 0], || ());
    assert_eq!(listed_and_named(&r, "photo.bmp"), ([0, 0, 0], 1), "{r}");
    assert_eq!(warnings_naming(&r, "art.vectorcraft").len(), 0, "{r}");
}

/// A changed placed document that the first read updated stays updated. One that it left unread is named, and
/// so is one that changed again since.
#[test]
fn a_changed_placed_document_stays_as_the_first_read_updated_it() {
    let dir = Folder::new("link-limit-placed-updated");
    let (doc, art) = (dir.file("doc.vectorcraft"), dir.file("art.vectorcraft"));
    let photo = (dir.file("photo.png"), png(300, 20, RED));
    save_linking(&art, std::slice::from_ref(&photo));
    save_tagged_with_placed(&doc, &art, false);
    let next = dir.file("next.vectorcraft");
    save_linking(&next, &[photo.clone(), photo.clone()]);
    std::fs::copy(&next, &art).unwrap();

    let r = opened_in_two_reads(&doc, true, [u64::MAX, 0], || ());
    assert_eq!(listed_and_named(&r, "art.vectorcraft"), ([0, 0, 1], 0), "{r}");
    let r = opened_in_two_reads(&doc, true, [0, 0], || ());
    assert_eq!(listed_and_named(&r, "art.vectorcraft"), ([0, 1, 0], 1), "{r}");

    save_linking(&next, &[photo.clone(), photo.clone(), photo]);
    let change = || assert_ne!(std::fs::copy(&next, &art).unwrap(), 0);
    let r = opened_in_two_reads(&doc, true, [u64::MAX, 0], change);
    assert_eq!(listed_and_named(&r, "art.vectorcraft"), ([0, 1, 0], 1), "{r}");

    // So is one of which the document knew only a preview.
    save_tagged_with_placed(&doc, &art, true);
    save_linking(&next, &[]);
    let change = || assert_ne!(std::fs::copy(&next, &art).unwrap(), 0);
    let r = opened_in_two_reads(&doc, true, [u64::MAX, 0], change);
    assert_eq!(listed_and_named(&r, "art.vectorcraft"), ([0, 1, 0], 1), "{r}");
}
