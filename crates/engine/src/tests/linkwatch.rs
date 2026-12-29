//! Linked files changing while their document is open (`link_watch`): `links.updateChanged`,
//! and the background look following Preferences → File Handling → Update Links.

use std::sync::atomic::Ordering;

use serde_json::{Value, json};

use crate::tests_links::{BLUE, Folder, RED, centre_colour, place, png, session};
use crate::*;

include!("support/linkwatch.rs");

/// Looks at another document meanwhile do not forget the linked files of one that can be reopened.
#[test]
fn a_link_changed_while_its_document_was_closed_is_noticed_once_it_reopens() {
    let dir = Folder::new("watch-reopened");
    let path = dir.file("art.png");
    std::fs::write(&path, png(40, 40, RED)).unwrap();
    let mut s = session();
    s.prefs.update_links = "automatically".into();
    let id = place(&mut s, &path);
    look(&mut s);
    let uid = s.active().unwrap().uid;
    s.keep_closed(None, |s| s.execute("file.close", &json!({}))).unwrap();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("links.updateChanged", &json!({})).unwrap();
    save(&path, &png(40, 40, BLUE));
    s.reopen_closed(uid).unwrap();
    assert_eq!(colour(&s), RED);
    assert_eq!(look(&mut s)["updated"], json!([id.0]));
    assert_eq!(colour(&s), BLUE);
}

#[test]
fn a_look_whose_worker_ended_without_stamps_does_not_stop_later_looks() {
    let dir = Folder::new("watch-unwound");
    let path = dir.file("art.png");
    std::fs::write(&path, png(40, 40, RED)).unwrap();
    let mut s = session();
    s.prefs.update_links = "automatically".into();
    let id = place(&mut s, &path);
    look(&mut s);
    let scan = link_watch::LinkScan::default();
    s.link_scan = Some(scan.clone());
    // Still running: the look stays in flight.
    assert!(s.poll_link_scan().is_none());
    assert!(s.link_scan.is_some(), "a look still running stays");
    let worker = std::thread::spawn(move || {
        let _ended = link_watch::Ended(scan);
        panic!("the look's worker unwinds");
    });
    assert!(worker.join().is_err());
    assert!(s.poll_link_scan().is_none(), "there are no stamps to apply");
    assert!(s.link_scan.is_none(), "the look ended");
    save(&path, &png(40, 40, BLUE));
    assert_eq!(look(&mut s)["updated"], json!([id.0]));
    assert_eq!(colour(&s), BLUE);
}

#[test]
fn a_look_that_stores_its_stamps_between_the_polls_reads_keeps_them() {
    let dir = Folder::new("watch-stored");
    let path = dir.file("art.png");
    std::fs::write(&path, png(40, 40, RED)).unwrap();
    let mut s = session();
    s.prefs.update_links = "automatically".into();
    let id = place(&mut s, &path);
    look(&mut s);
    let uid = s.doc().unwrap().uid;
    let st = s.doc().unwrap();
    let files = crate::cmd::links::watched_files(&crate::cmd::links::watched_links(&st.doc), crate::cmd::links::LinkBase::of(st));
    let stamps: Vec<_> = files.found.into_iter().map(|file| (file, Some(link_watch::Stamp::metadata_only(1, 1)))).collect();
    let scan = link_watch::LinkScan::default();
    s.link_scan = Some(scan.clone());
    // The worker takes its turn after the slot is read and before the flag is, if the slot is free.
    let ended = link_watch::ended_without_stamps(&scan, |flag| {
        if let Ok(mut slot) = scan.0.try_lock() {
            *slot = Some(link_watch::LinkScanResult::stamps(uid, stamps.clone()));
            flag.store(true, Ordering::SeqCst);
        }
        flag.load(Ordering::SeqCst)
    });
    assert!(!ended, "the worker waits for the poll, so the look has not ended without stamps");
    // The worker's turn comes once the poll has let go of the slot.
    let worker = std::thread::spawn({
        let scan = scan.clone();
        move || {
            let _ended = link_watch::Ended(scan.clone());
            *scan.0.lock().unwrap() = Some(link_watch::LinkScanResult::stamps(uid, stamps));
        }
    });
    worker.join().unwrap();
    assert_eq!(s.poll_link_scan().expect("the stamps are applied").unwrap()["updated"], json!([id.0]));
    assert!(s.link_scan.is_none());
}
