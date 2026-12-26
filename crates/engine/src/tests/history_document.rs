//! History panel › New Document from State (`edit.newDocumentFromState`).

use std::sync::Arc;

use serde_json::json;

use super::session;

include!("support/history_document.rs");

/// The created date is the new document's own and joins the journal entry, so a replay gives the
/// same date. An action leaves it out. The new document has no modified date until it is saved.
#[test]
fn the_created_date_is_the_new_documents_own() {
    let mut s = session();
    Arc::make_mut(&mut s.active_mut().unwrap().doc).metadata.modified = Some(500);
    let source = s.doc().unwrap().doc.metadata.created;
    s.execute(CMD, &json!({"created": 1000})).unwrap();
    assert_eq!(s.doc().unwrap().doc.metadata.created, Some(1000));
    assert_eq!(s.doc().unwrap().doc.metadata.modified, None, "the new document has not been saved");
    assert_eq!(s.documents()[0].doc.metadata.modified, Some(500));
    assert_eq!(s.documents()[0].doc.metadata.created, source);
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute(CMD, &json!({"created": null})).unwrap();
    assert_eq!(s.doc().unwrap().doc.metadata.created, None);
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute(CMD, &json!({})).unwrap();
    let noted = s.journal.last().unwrap().1["created"].as_i64();
    assert!(noted.is_some() && noted == s.doc().unwrap().doc.metadata.created, "{noted:?}");
    let mut action = s.journal.last().unwrap().1.clone();
    crate::command_sets::strip_replay_only(CMD, &mut action);
    assert_eq!(action, json!({}), "an action leaves the date out");
}
