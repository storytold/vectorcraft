//! DCS files placed with Link (`file.place`): one linked image of their plates, their spot plates
//! as spot swatches, clipped by their composite's clipping path, never opened or embedded; and
//! the Links panel's Show DCS Transparency Interactions (`links.list` with `dcsTransparency`).
//! The files are made from scratch as http://www.telegraphics.net/doc/DCS.txt describes them.

use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeKind};

use crate::*;

include!("support/dcs.rs");

/// A DCS file whose main file has the same bytes at another place, beside plates of the same size and time
/// with other content, isn't a copy of the one that is gone.
#[test]
fn a_dcs_substitute_with_different_external_plates_loses_the_first_read() {
    use std::fs::{File, FileTimes};

    use crate::cmd::links::{LinkBase, resolve, resolve_with_first_read};

    let primary = temp_dir("dcs-first-read");
    let backup = temp_dir("dcs-second-read");
    let main = b"%!PS-Adobe-2.0 EPSF-1.2\n%%BoundingBox: 0 0 20 10\n%%CyanPlate: pic.C\n%%EndComments\nshowpage\n";
    let source = write(&primary, "pic.eps", main);
    let alternate = write(&backup, "pic.eps", main);
    let original_plate = write(&primary, "pic.C", plate_eps([0, 255, 255, 255]).as_bytes());
    let alternate_plate = write(&backup, "pic.C", plate_eps([255, 0, 255, 255]).as_bytes());
    let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000);
    for path in [original_plate, alternate_plate] {
        File::options().write(true).open(path).unwrap().set_times(FileTimes::new().set_modified(stamp)).unwrap();
    }

    let mut s = session();
    s.execute("file.place", &json!({"path": source})).unwrap();
    let first = s.doc().unwrap().doc.as_ref();
    std::fs::remove_file(&source).unwrap();
    let base = LinkBase::file(Some(&alternate));

    let mut second = first.clone();
    let links = resolve_with_first_read(&mut second, base, true, false, Some(first));
    assert_eq!(links.missing.len(), 1);
    assert!(links.updated.is_empty());

    let links = resolve(&mut second, base, true, false);
    assert_eq!(links.updated.len(), 1);
    assert!(crate::cmd::fileio::lost_images(first, &second, Some(&alternate)));
}

/// The first read updated the image for a changed plate file. A second read without room keeps that, unless
/// the plate file changed again: the main file has the same bytes each time.
#[test]
fn a_second_read_without_room_keeps_an_updated_dcs_image_while_its_plates_are_the_same() {
    use crate::cmd::links::{LinkBase, resolve, resolve_with_first_read, with_limit};

    let dir = temp_dir("dcs-second-read-no-room");
    let main = b"%!PS-Adobe-2.0 EPSF-1.2\n%%BoundingBox: 0 0 20 10\n%%CyanPlate: pic.C\n%%EndComments\nshowpage\n";
    let source = write(&dir, "pic.eps", main);
    write(&dir, "pic.C", plate_eps([0, 255, 255, 255]).as_bytes());
    let mut s = session();
    s.execute("file.place", &json!({"path": source})).unwrap();
    let saved = s.doc().unwrap().doc.as_ref();
    let base = LinkBase::file(None);

    write(&dir, "pic.C", plate_eps([255, 0, 255, 255]).as_bytes());
    let mut first = saved.clone();
    assert_eq!(resolve(&mut first, base, true, false).updated.len(), 1);
    let again = || {
        let links = with_limit(0, || resolve_with_first_read(&mut saved.clone(), base, true, false, Some(&first)));
        [links.missing.len(), links.modified.len(), links.updated.len(), links.warnings.len()]
    };
    // Listed as missing, so that the document takes back what the first read showed.
    assert_eq!(again(), [1, 0, 0, 0]);
    write(&dir, "pic.C", plate_eps([255, 255, 0, 255]).as_bytes());
    assert_eq!(again(), [0, 1, 0, 1]);
}

/// A second read looks for the first path of a link only where links of the document are followed. `Cargo.toml` is
/// in the folder the tests run in, which a link of a document without a path is not taken from.
#[test]
fn a_second_read_does_not_look_at_a_first_path_that_links_do_not_follow() {
    use crate::cmd::links::replaced_missing_file;

    assert!(std::path::Path::new("Cargo.toml").is_file());
    let first = vectorcraft_doc::LinkInfo { path: "Cargo.toml".into(), ..Default::default() };
    assert!(replaced_missing_file(&first, "found.png", None, || true));

    let folder = temp_dir("first-path-followed");
    write(&folder, "Cargo.toml", b"beside the document");
    let document = folder.join("art.svg").to_str().unwrap().to_owned();
    assert!(!replaced_missing_file(&first, "found.png", Some(&document), || true));
}

#[test]
fn printing_recovers_shared_dcs_plates_after_their_timestamps_change() {
    use std::fs::{File, FileTimes};

    let primary = temp_dir("print-primary");
    let backup = temp_dir("print-backup");
    let main = b"%!PS-Adobe-2.0 EPSF-1.2\n%%BoundingBox: 0 0 20 10\n%%CyanPlate: pic.C\n%%EndComments\nshowpage\n";
    let source = write(&primary, "pic.eps", main);
    let alternate = write(&backup, "pic.eps", main);
    let original = plate_eps([0, 255, 255, 255]);
    write(&primary, "pic.C", original.as_bytes());
    write(&backup, "pic.C", original.as_bytes());
    let stamp = |dir: &vectorcraft_testkit::TempDir, seconds| {
        File::options()
            .write(true)
            .open(dir.join("pic.C"))
            .unwrap()
            .set_times(FileTimes::new().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds)))
            .unwrap();
    };
    stamp(&primary, 1000);
    stamp(&backup, 1000);

    let mut s = session();
    let placed = s.execute("file.place", &json!({"path": source})).unwrap();
    let NodeKind::Image(image) = &image_of(&s, &placed["ids"][0]).kind else { not_an_image() };
    let key = image.key.clone();
    let hidden = s.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap();
    s.execute("layer.setCurrent", &json!({"id": hidden})).unwrap();
    let placed = s.execute("file.place", &json!({"path": alternate})).unwrap();
    let NodeKind::Image(image) = &image_of(&s, &placed["ids"][0]).kind else { not_an_image() };
    assert_eq!(image.key, key);
    s.execute("layer.setProps", &json!({"id": hidden, "visible": false})).unwrap();

    // Use a proxy here even though the synthetic plate is small.
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut full = doc.images[&key].clone();
    full.proxy = Some(std::sync::Arc::new(crate::tests_links::png(1, 1, crate::tests_links::RED)));
    let bytes = crate::cmd::fileio::preview_with_clip(full).proxy.unwrap();
    doc.images.insert(
        key.clone(),
        vectorcraft_doc::ImageBlob { mime: "image/png".into(), bytes: bytes.clone(), proxy: Some(bytes), file_font: Default::default() },
    );
    let saved = primary.join("parent.vectorcraft").to_string_lossy().into_owned();
    crate::tests_links::save(&mut s, &saved);
    std::fs::remove_file(&source).unwrap();
    std::fs::remove_file(&alternate).unwrap();
    crate::tests_links::open(&mut s, &saved);
    assert!(s.doc().unwrap().doc.images[&key].is_proxy());
    write(&backup, "pic.eps", main);

    let print = |s: &mut Session| s.execute("file.print", &json!({"format": "postscript"})).unwrap()["warnings"].to_string();
    assert!(!print(&mut s).contains("linked image output as its preview"), "an exact match also works");
    write(&backup, "pic.C", plate_eps([255, 0, 255, 255]).as_bytes());
    stamp(&backup, 20000);
    assert!(print(&mut s).contains("linked image output as its preview"));
    write(&backup, "pic.C", original.as_bytes());
    stamp(&backup, 20000);
    assert!(!print(&mut s).contains("linked image output as its preview"));
}

#[test]
fn printing_recovers_dcs_after_reopening_and_saving_with_restamped_plates() {
    use std::fs::{File, FileTimes};

    let dir = temp_dir("print-dcs-resave");
    let main = b"%!PS-Adobe-2.0 EPSF-1.2\n%%BoundingBox: 0 0 20 10\n%%CyanPlate: pic.C\n%%EndComments\nshowpage\n";
    let eps = write(&dir, "pic.eps", main);
    let plate = plate_eps([0, 255, 255, 255]);
    write(&dir, "pic.C", plate.as_bytes());
    let stamp = |seconds| {
        File::options()
            .write(true)
            .open(dir.join("pic.C"))
            .unwrap()
            .set_times(FileTimes::new().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds)))
            .unwrap();
    };
    stamp(1000);

    let mut s = session();
    let placed = s.execute("file.place", &json!({"path": eps})).unwrap();
    let NodeKind::Image(image) = image_of(&s, &placed["ids"][0]).kind else { not_an_image() };
    let key = image.key;
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut full = doc.images[&key].clone();
    full.proxy = Some(std::sync::Arc::new(crate::tests_links::png(1, 1, crate::tests_links::RED)));
    doc.images.insert(key.clone(), crate::cmd::fileio::preview_with_clip(full));
    let saved = dir.join("parent.vectorcraft").to_string_lossy().into_owned();
    crate::tests_links::save(&mut s, &saved);

    stamp(20000);
    crate::tests_links::open(&mut s, &saved);
    assert!(s.doc().unwrap().doc.images[&key].separated().is_some(), "opening reloads the plates");
    crate::tests_links::save(&mut s, &saved);
    std::fs::remove_file(&eps).unwrap();
    crate::tests_links::open(&mut s, &saved);
    assert!(s.doc().unwrap().doc.images[&key].is_proxy());
    write(&dir, "pic.eps", main);

    let print = |s: &mut Session| s.execute("file.print", &json!({"format": "postscript"})).unwrap()["warnings"].to_string();
    let fallback = "linked image output as its preview";
    assert!(!print(&mut s).contains(fallback), "the resaved preview can still verify the original plates");
    write(&dir, "pic.C", plate_eps([255, 0, 255, 255]).as_bytes());
    stamp(20000);
    assert!(print(&mut s).contains(fallback), "changed plates still require the preview");
}

#[test]
fn printing_verifies_changed_sidecar_plates_inside_a_recovered_document() {
    use crate::tests_links::{open, save};

    let dir = temp_dir("print-nested-plates");
    let main = b"%!PS-Adobe-2.0 EPSF-1.2\n%%BoundingBox: 0 0 20 10\n%%CyanPlate: pic.C\n%%EndComments\nshowpage\n";
    let eps = write(&dir, "pic.eps", main);
    let original = plate_eps([0, 255, 255, 255]);
    write(&dir, "pic.C", original.as_bytes());

    let mut card = session();
    let placed = card.execute("file.place", &json!({"path": eps, "at": [200, 150]})).unwrap();
    let NodeKind::Image(image) = image_of(&card, &placed["ids"][0]).kind else { not_an_image() };
    let doc = std::sync::Arc::make_mut(&mut card.doc_mut().unwrap().doc);
    let mut full = doc.images[&image.key].clone();
    // Save a preview even for the small synthetic plates.
    full.proxy = Some(std::sync::Arc::new(crate::tests_links::png(1, 1, crate::tests_links::RED)));
    let full = crate::cmd::fileio::preview_with_clip(full);
    doc.images.insert(image.key, full);
    let child = dir.join("card.vectorcraft").to_string_lossy().into_owned();
    save(&mut card, &child);
    let child_bytes = std::fs::read(&child).unwrap();

    let mut s = session();
    let placement = s.execute("file.place", &json!({"path": child, "at": [200, 150]})).unwrap();
    let id = NodeId(placement["ids"][0].as_u64().unwrap());
    let parent = dir.join("parent.vectorcraft").to_string_lossy().into_owned();
    save(&mut s, &parent);
    std::fs::remove_file(&child).unwrap();
    open(&mut s, &parent);
    let doc = &s.doc().unwrap().doc;
    let NodeKind::PlacedDocument(placed) = &doc.node(id).unwrap().kind else { panic!("expected a placed document") };
    assert!(doc.images[&placed.key].is_proxy());

    write(&dir, "card.vectorcraft", &child_bytes);
    write(&dir, "pic.C", plate_eps([255, 0, 255, 255]).as_bytes());
    let print = |s: &mut Session| s.execute("file.print", &json!({"format": "postscript"})).unwrap();
    let reply = print(&mut s);
    assert!(
        reply["warnings"].to_string().contains("linked image output as its preview: its source is missing, unreadable, or has changed"),
        "{}",
        reply["warnings"]
    );
    // The same changed sidecar must also be rejected when the recovered DCS link is top-level.
    std::fs::remove_file(&eps).unwrap();
    open(&mut card, &child);
    write(&dir, "pic.eps", main);
    let reply = print(&mut card);
    assert!(
        reply["warnings"].to_string().contains("linked image output as its preview: its source is missing, unreadable, or has changed"),
        "{}",
        reply["warnings"]
    );

    write(&dir, "pic.C", original.as_bytes());
    for session in [&mut s, &mut card] {
        let reply = print(session);
        assert!(!reply["warnings"].to_string().contains("output as its preview"), "{}", reply["warnings"]);
    }
}

#[test]
fn svg_link_export_warns_for_missing_sidecars_of_a_legacy_dcs_preview() {
    use crate::tests_links::{open, save};

    let dir = temp_dir("svg-legacy-dcs-plates");
    let main = b"%!PS-Adobe-2.0 EPSF-1.2\n%%BoundingBox: 0 0 20 10\n%%CyanPlate: pic.C\n%%EndComments\nshowpage\n";
    let eps = write(&dir, "pic.eps", main);
    let plate = write(&dir, "pic.C", plate_eps([0, 255, 255, 255]).as_bytes());
    let mut card = session();
    let placed = card.execute("file.place", &json!({"path": eps, "at": [200, 150]})).unwrap();
    let NodeKind::Image(image) = image_of(&card, &placed["ids"][0]).kind else { not_an_image() };
    let bytes = std::sync::Arc::new(crate::tests_links::png(1, 1, crate::tests_links::RED));
    let doc = std::sync::Arc::make_mut(&mut card.doc_mut().unwrap().doc);
    doc.images.insert(
        image.key.clone(),
        vectorcraft_doc::ImageBlob { mime: "image/png".into(), bytes: bytes.clone(), proxy: Some(bytes), file_font: Default::default() },
    );
    let saved = dir.join("card.vectorcraft").to_string_lossy().into_owned();
    save(&mut card, &saved);
    let backup = dir.join("saved-plate");
    std::fs::rename(&plate, &backup).unwrap();
    open(&mut card, &saved);
    let blob = &card.doc().unwrap().doc.images[&image.key];
    assert!(blob.is_proxy() && !crate::cmd::fileio::has_dcs_identity(&blob.bytes));
    let mut parent = session();
    parent.execute("file.place", &json!({"path": saved, "at": [200, 150]})).unwrap();
    for (replacement, verified) in [(None, false), (Some(plate_eps([255, 0, 255, 255])), false), (None, true)] {
        if let Some(bytes) = replacement {
            write(&dir, "pic.C", bytes.as_bytes());
        }
        if verified {
            std::fs::rename(&backup, &plate).unwrap();
        }
        for s in [&mut card, &mut parent] {
            let svg = s.execute("document.serialize", &json!({"format": "svg", "images": "link"})).unwrap();
            assert!(svg["text"].as_str().unwrap().contains(&vectorcraft_svg::xml_escape(&eps)));
            let warnings = svg["warnings"].to_string();
            assert_eq!(warnings.contains("changed or unverifiable linked image source"), !verified, "{warnings}");
        }
    }
}

#[test]
fn svg_link_export_verifies_dcs_sidecars_at_every_placement_depth() {
    use crate::tests_links::{open, save};

    let dir = temp_dir("svg-linked-dcs-plates");
    let main = b"%!PS-Adobe-2.0 EPSF-1.2\n%%BoundingBox: 0 0 20 10\n%%CyanPlate: pic.C\n%%EndComments\nshowpage\n";
    let eps = write(&dir, "pic.eps", main);
    let original = plate_eps([0, 255, 255, 255]);
    let plate = write(&dir, "pic.C", original.as_bytes());
    let mut card = session();
    let placed = card.execute("file.place", &json!({"path": eps, "at": [200, 150]})).unwrap();
    let NodeKind::Image(image) = image_of(&card, &placed["ids"][0]).kind else { not_an_image() };
    let doc = std::sync::Arc::make_mut(&mut card.doc_mut().unwrap().doc);
    let mut full = doc.images[&image.key].clone();
    full.proxy = Some(std::sync::Arc::new(crate::tests_links::png(1, 1, crate::tests_links::RED)));
    doc.images.insert(image.key.clone(), crate::cmd::fileio::preview_with_clip(full));
    let child = dir.join("card.vectorcraft").to_string_lossy().into_owned();
    save(&mut card, &child);
    let mut parent = session();
    parent.execute("file.place", &json!({"path": child, "at": [200, 150]})).unwrap();

    let saved_parent = dir.join("parent.vectorcraft").to_string_lossy().into_owned();
    save(&mut parent, &saved_parent);

    std::fs::remove_file(&eps).unwrap();
    std::fs::remove_file(&plate).unwrap();
    open(&mut card, &child);
    assert!(card.doc().unwrap().doc.images[&image.key].is_proxy());
    let child_bytes = std::fs::read(&child).unwrap();
    std::fs::remove_file(&child).unwrap();
    open(&mut parent, &saved_parent);
    write(&dir, "card.vectorcraft", &child_bytes);
    write(&dir, "pic.eps", main);
    let export = |s: &mut Session| s.execute("document.serialize", &json!({"format": "svg", "images": "link"})).unwrap();
    for (sidecar, verified) in [(None, false), (Some(plate_eps([255, 0, 255, 255])), false), (Some(original), true)] {
        if let Some(bytes) = sidecar {
            write(&dir, "pic.C", bytes.as_bytes());
        }
        for s in [&mut card, &mut parent] {
            let svg = export(s);
            assert!(svg["text"].as_str().unwrap().contains(&vectorcraft_svg::xml_escape(&eps)));
            let warnings = svg["warnings"].to_string();
            assert_eq!(warnings.contains("changed or unverifiable linked image source"), !verified, "{warnings}");
            assert!(!warnings.contains("output as its preview"), "{warnings}");
        }
    }
}

#[test]
fn an_unreadable_plate_stays_unchecked_until_a_scan_can_read_it() {
    use crate::cmd::place::dcs::FingerprintFailure;

    let dir = temp_dir("plate-unreadable");
    // A failed check for a large plate must bypass the successful-scan cooldown.
    let mut bytes = plate_eps([0, 255, 255, 255]).into_bytes();
    bytes.resize(8 * 1024 * 1024, b' ');
    let plate = write(&dir, "pic.C", &bytes);
    let main = "%!PS-Adobe-2.0 EPSF-1.2\n%%BoundingBox: 0 0 20 10\n%%CyanPlate: pic.C\n%%EndComments\nshowpage\n";
    let path = write(&dir, "pic.eps", main.as_bytes());
    let mut s = session();
    let placed = s.execute("file.place", &json!({"path": path})).unwrap();
    let id = image_of(&s, &placed["ids"][0]).id;
    let params = json!({"output": "screen"});
    let link_check =
        |report: Value| report["checks"].as_array().unwrap().iter().find(|check| check["kind"] == "links").expect("linked file check").clone();
    let scan = |s: &mut Session| {
        s.start_link_scan();
        s.wait_link_scan();
        s.poll_link_scan().expect("the background scan completed").unwrap();
    };
    let pending = json!({ "kind": "links", "status": "notChecked", "count": 0, "notChecked": 1 });
    assert_eq!(link_check(s.execute("document.preflight", &params).unwrap())["status"], "passed");
    assert_eq!(link_check(s.preflight_panel_report(&params).unwrap()), pending);

    let fault = FingerprintFailure::for_path(&plate);
    scan(&mut s);
    assert_eq!(link_check(s.preflight_panel_report(&params).unwrap()), pending, "the worker could not verify the fingerprint");
    assert_eq!(link_check(s.execute("document.preflight", &params).unwrap()), pending, "explicit Preflight also leaves the plate unchecked");

    let before = std::fs::metadata(&plate).unwrap();
    let mut rewritten = plate_eps([255, 255, 255, 0]).into_bytes();
    rewritten.resize(bytes.len(), b' ');
    std::fs::write(&plate, rewritten).unwrap();
    std::fs::File::options().write(true).open(&plate).unwrap().set_modified(before.modified().unwrap()).unwrap();
    let after = std::fs::metadata(&plate).unwrap();
    assert_eq!((before.len(), before.modified().unwrap()), (after.len(), after.modified().unwrap()));
    drop(fault);
    scan(&mut s);
    assert_eq!(s.links_view_info(&json!({"id": id.0})).unwrap()["status"], "modified", "the next scan retried the pending plate");
    let report = s.preflight_panel_report(&params).unwrap();
    assert_eq!(link_check(report.clone())["status"], "failed");
    assert_eq!(report["findings"][0]["code"], "modifiedLink");
}

#[test]
fn retrying_one_unreadable_plate_keeps_the_successful_large_plate_fingerprint() {
    use crate::cmd::place::dcs::FingerprintFailure;

    let dir = temp_dir("plate-selective-retry");
    let mut bytes = plate_eps([0, 255, 255, 255]).into_bytes();
    bytes.resize(8 * 1024 * 1024, b' ');
    let large = write(&dir, "pic.C", &bytes);
    let retry = write(&dir, "pic.M", plate_eps([255, 0, 255, 255]).as_bytes());
    let main = "%!PS-Adobe-2.0 EPSF-1.2\n%%BoundingBox: 0 0 20 10\n%%CyanPlate: pic.C\n%%MagentaPlate: pic.M\n%%EndComments\nshowpage\n";
    let path = write(&dir, "pic.eps", main.as_bytes());
    let mut s = session();
    s.execute("file.place", &json!({"path": path})).unwrap();
    let params = json!({"output": "screen"});
    let scan = |s: &mut Session| {
        s.start_link_scan();
        s.wait_link_scan();
        s.poll_link_scan().expect("completed plate scan").unwrap();
    };
    let status = |s: &mut Session| {
        let report = s.preflight_panel_report(&params).unwrap();
        report["checks"].as_array().unwrap().iter().find(|check| check["kind"] == "links").unwrap()["status"].clone()
    };

    assert_eq!(status(&mut s), "notChecked");
    let blocked = FingerprintFailure::for_path(&retry);
    scan(&mut s);
    assert_eq!(status(&mut s), "notChecked");

    // A readable plate from the first pass must not be hashed again within the retry cooldown.
    drop(blocked);
    let _blocked_large = FingerprintFailure::for_path(&large);
    scan(&mut s);
    assert_eq!(status(&mut s), "passed");
}

/// A plate file larger than the limit is read where there is memory for it, and else the error says why it
/// isn't.
#[test]
fn a_plate_file_past_the_limit_needs_free_memory() {
    use crate::cmd::place::dcs::TEST_MAX_PLATE_FILE;
    use vectorcraft_doc::source::with_free;

    let dir = temp_dir("plate-large");
    let mut plate = plate_eps([0, 255, 255, 255]).into_bytes();
    plate.resize(2 << 20, b' ');
    write(&dir, "pic.C", &plate);
    let main = "%!PS-Adobe-2.0 EPSF-1.2\n%%BoundingBox: 0 0 20 10\n%%CyanPlate: pic.C\n%%EndComments\nshowpage\n";
    let path = write(&dir, "pic.eps", main.as_bytes());
    let place = |free| {
        let old = TEST_MAX_PLATE_FILE.replace(1 << 20);
        let placed = with_free(free, None, || session().execute("file.place", &json!({"path": path})));
        TEST_MAX_PLATE_FILE.set(old);
        placed.map(|placed| placed["ids"].as_array().map_or(0, Vec::len)).map_err(|e| e.to_string())
    };
    assert_eq!(place(Some(1 << 40)), Ok(1));
    let refused = place(Some(0)).unwrap_err();
    assert!(refused.contains("there is not enough memory to read `pic.C`"), "{refused}");
    let unknown = place(None).unwrap_err();
    assert!(unknown.contains("`pic.C` is larger than 1 MB"), "{unknown}");
}

/// Canceling while the plates of a DCS file are stored stops before the next one and places nothing.
#[test]
fn canceling_the_plates_of_a_dcs_file_places_nothing() {
    use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};

    let dir = temp_dir("cancel-plates");
    let source = write(&dir, "two.eps", &two_plates());
    let mut s = session();
    let token = CancelToken::new();
    let plates = std::rc::Rc::new(std::cell::Cell::new(0));
    let (stop, stored) = (token.clone(), plates.clone());
    let sink: ProgressSink = std::rc::Rc::new(move |_, _, what| {
        if what == "Reading image plates" {
            stored.set(stored.get() + 1);
            stop.cancel();
        }
    });
    let placed = scope(&token, Some(sink), || s.execute("file.place", &json!({"path": source})));
    assert!(matches!(placed, Err(EngineError::Cancelled)), "{placed:?}");
    assert_eq!((plates.get(), s.doc().unwrap().doc.images.len()), (1, 0));
}

/// The plates `file.place.info` lists: a warning says why none are when there isn't the memory to
/// read them.
#[test]
fn plates_that_cannot_be_read_for_want_of_memory_are_warned_of() {
    use crate::cmd::place::{NO_PLATE_NAMES, plate_names};
    use vectorcraft_doc::separated::{InkPlate, Separated};
    let plate = InkPlate { name: "Ink".into(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![31, 137] };
    let blob = vectorcraft_doc::ImageBlob::separated_tiff(&Separated::new(2, 1, vec![plate]).unwrap(), None, &[]).unwrap();
    let mut warnings = vec![];
    let names = vectorcraft_doc::cmyk::with_image_room(1, || plate_names(&blob, &mut warnings));
    assert_eq!((names, warnings), (vec![], vec![NO_PLATE_NAMES.to_string()]));
    let mut warnings = vec![];
    assert_eq!((plate_names(&blob, &mut warnings), warnings), (vec!["Ink".to_string()], vec![]));
}

#[test]
fn a_dcs_header_is_found_at_the_start_of_a_file_or_behind_a_binary_eps_header() {
    use crate::cmd::place::dcs::{HEAD_BYTES, head_is_dcs, is_dcs};
    // A whole file, as `is_dcs` reads it.
    let whole = |b: &[u8]| {
        let is = head_is_dcs(b, b.len() as u64);
        assert_eq!(is, Some(is_dcs(b)));
        is
    };
    let ps = two_plates();
    assert_eq!(whole(&ps), Some(true));
    assert_eq!(whole(b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 20 10\n%%EndComments\n"), Some(false));
    let binary = |start: u32| {
        let mut b = vec![0xC5, 0xD0, 0xD3, 0xC6];
        b.extend(start.to_le_bytes());
        b.extend((ps.len() as u32).to_le_bytes());
        b.resize(start as usize, 0);
        b.extend(&ps);
        b
    };
    assert_eq!(whole(&binary(30)), Some(true));
    // A binary header whose PostScript or TIFF preview ends past the end of the file names none.
    let mut cut = binary(30);
    cut[8..12].copy_from_slice(&(64u32 << 20).to_le_bytes());
    assert_eq!(whole(&cut), Some(false));
    let mut tiff = binary(30);
    tiff[20..24].copy_from_slice(&30u32.to_le_bytes());
    tiff[24..28].copy_from_slice(&(64u32 << 20).to_le_bytes());
    assert_eq!(whole(&tiff), Some(false));
    // A file longer than the bytes read, its PostScript running past them: its header is read from
    // the part there is, unless the header puts the PostScript or the preview past the file's end.
    let mut big = binary(30);
    big.resize(HEAD_BYTES, b' ');
    big[8..12].copy_from_slice(&(64u32 << 20).to_le_bytes());
    assert_eq!(head_is_dcs(&big, 30 + (64 << 20)), Some(true));
    assert_eq!(head_is_dcs(&big, 30 + (64 << 20) - 1), Some(false));
    big[20..24].copy_from_slice(&30u32.to_le_bytes());
    big[24..28].copy_from_slice(&(65u32 << 20).to_le_bytes());
    assert_eq!(head_is_dcs(&big, 30 + (64 << 20)), Some(false));
    // PostScript that starts past the bytes read: the whole file is needed.
    let far = binary(HEAD_BYTES as u32 + 10);
    assert_eq!(head_is_dcs(&far[..HEAD_BYTES], far.len() as u64), None);
    // A header that goes on past the bytes read may name its plates further on.
    let mut long = b"%!PS-Adobe-3.0 EPSF-3.0\n".to_vec();
    while long.len() < HEAD_BYTES {
        long.extend(format!("%%Title: {}\n", "x".repeat(190)).as_bytes());
    }
    long.truncate(HEAD_BYTES);
    assert_eq!(head_is_dcs(&long, HEAD_BYTES as u64 + 1), None);
    // One that ended within them names none.
    long[30..45].copy_from_slice(b"\n%%EndComments\n");
    assert_eq!(head_is_dcs(&long, HEAD_BYTES as u64 + 1), Some(false));
}
