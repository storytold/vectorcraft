use super::super::tests::{db, draw, take, two_styles};
use super::super::{Refusal, Settled};
use super::*;

/// A face is pending from when type asks for it until it arrives or fails; a retry asks for one that
/// failed, once, and only then (RFC-0034 section 5.3).
#[test]
fn a_failed_face_is_asked_for_again_by_a_retry() {
    let db = db();
    let (index, regular, _) = two_styles("Retry Fam 01");
    db.set_host_indexes(vec![("page".into(), index)]).unwrap();
    let state = |style| db.host_face_state("Retry Fam 01", style);
    assert_eq!(state("Regular"), None, "listed, not asked for");
    assert!(!db.retry_host_face("Retry Fam 01", "Regular"), "nothing failed");
    draw(&db, "Retry Fam 01", "Regular");
    assert_eq!((state("Regular"), state("Bold")), (Some(HostFaceState::Pending), None));
    let first = take(&db).remove(0);
    assert_eq!(state("Regular"), Some(HostFaceState::Pending));
    assert!(!db.retry_host_face("Retry Fam 01", "Regular"), "still on its way");

    let before = db.host_face_changes();
    assert_eq!(db.settle(&first, Err("HTTP 503".into())), Settled::Refused(Refusal::Fetch("HTTP 503".into())));
    assert_eq!(state("Regular"), Some(HostFaceState::Failed));
    assert_ne!(db.host_face_changes(), before, "a list of the missing fonts is out of date");
    draw(&db, "Retry Fam 01", "Regular");
    assert!(take(&db).is_empty(), "type alone doesn't ask again");

    assert!(db.retry_host_face("retry fam 01", "Regular"), "by any spelling of the family");
    assert_eq!(state("Regular"), Some(HostFaceState::Pending));
    assert!(!db.retry_host_face("Retry Fam 01", "Regular"), "asked for already");
    let again = take(&db);
    assert_eq!(again.len(), 1);
    assert_eq!(db.settle(&again[0], Ok(regular)), Settled::Added(1));
    assert_eq!(state("Regular"), None, "it is there");
}

/// The late failure of a fetch that a retry or a new set of indexes replaced doesn't fail the face.
#[test]
fn a_superseded_fetch_does_not_fail_the_face() {
    let db = db();
    let (index, ..) = two_styles("Retry Fam 02");
    db.set_host_indexes(vec![("page".into(), index.clone())]).unwrap();
    let ask = || {
        draw(&db, "Retry Fam 02", "Bold");
        take(&db).remove(0)
    };
    let first = ask();
    db.settle(&first, Err("HTTP 503".into()));
    assert!(db.retry_host_face("Retry Fam 02", "Bold"));
    assert_eq!(db.settle(&first, Err("HTTP 503".into())), Settled::Stale, "before the host takes the retry");
    let second = take(&db).remove(0);
    assert_eq!(db.settle(&first, Err("HTTP 503".into())), Settled::Stale, "while the retry is fetched");
    assert_eq!(db.host_face_state("Retry Fam 02", "Bold"), Some(HostFaceState::Pending));

    db.set_host_indexes(vec![("page".into(), index)]).unwrap();
    assert_eq!(db.host_face_state("Retry Fam 02", "Bold"), None, "forgotten with the old set");
    let third = ask();
    assert_eq!(db.settle(&second, Err("HTTP 503".into())), Settled::Stale);
    assert_eq!(db.host_face_state("Retry Fam 02", "Bold"), Some(HostFaceState::Pending));
    assert!(db.is_host_face(&third, "RETRY FAM 02", "Bold") && !db.is_host_face(&third, "Retry Fam 02", "Regular"));
}

/// Type of a document in the back asked for the face: the composite font of its name that the
/// document in front has doesn't keep it from being asked for again.
#[test]
fn a_composite_font_of_the_name_does_not_stop_a_retry() {
    let db = db();
    let (index, ..) = two_styles("Retry Fam 03");
    db.set_host_indexes(vec![("page".into(), index)]).unwrap();
    draw(&db, "Retry Fam 03", "Regular");
    db.settle(&take(&db)[0], Err("HTTP 503".into()));
    assert!(db.set_composite_font(&vectorcraft_doc::CompositeFont::new("Retry Fam 03", "Source Sans 3", "Regular")));
    assert!(db.retry_host_face("Retry Fam 03", "Regular"));
    assert_eq!(take(&db).len(), 1);
}

/// A face the database got elsewhere meanwhile adds nothing as it arrives, and is pending no longer.
#[test]
fn a_face_that_adds_nothing_still_changes_what_is_pending() {
    let db = db();
    let (index, regular, _) = two_styles("Retry Fam 04");
    db.set_host_indexes(vec![("page".into(), index)]).unwrap();
    draw(&db, "Retry Fam 04", "Regular");
    let face = take(&db).remove(0);
    assert_eq!(db.add_font(regular.clone()), 1);
    let before = (db.generation(), db.host_face_changes());
    assert_eq!(db.host_face_state("Retry Fam 04", "Regular"), Some(HostFaceState::Pending));
    assert_eq!(db.settle(&face, Ok(regular)), Settled::Added(0));
    assert_eq!(db.host_face_state("Retry Fam 04", "Regular"), None);
    assert_ne!((db.generation(), db.host_face_changes()), before, "a list of the missing fonts is out of date");
}
