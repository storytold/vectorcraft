//! What a Repeater stores of a boundary with a plug-in effect (its outline and its backdrop
//! sample) follows the plug-ins installed and removed.

use std::sync::Arc;

use craft_geom::{Rect, shapes};
use vectorcraft_doc::repeater::BackdropSample;

use super::*;

include!("../support/repeater/plugin_boundary.rs");

#[test]
fn every_open_document_and_session_follows_the_plugins() {
    const ID: &str = "test.engine.repeater.documents";
    let mut other = session();
    let elsewhere = sampled(&mut other, Some(ID));
    let mut s = session();
    let behind = sampled(&mut s, Some(ID));
    let (_, plain) = active(&s, behind);
    s.docs[0].mark_saved();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let front = sampled(&mut s, Some(ID));

    install(&mut s, ID);
    for (index, r) in [(0, behind), (1, front)] {
        let (width, sample) = stored(&s.documents()[index].doc, r);
        assert_eq!(width, 40.0, "document {index}");
        assert!(sample != plain, "document {index}");
    }
    assert!(!s.documents()[0].is_dirty());
    assert!(!other.poll_plugin_art());
    assert_eq!(active(&other, elsewhere).0, 40.0, "a document of another session");
}

#[test]
fn only_a_plugin_change_visits_documents_and_only_those_with_a_repeater() {
    const ID: &str = "test.engine.repeater.cost";
    // Other tests' installs wait, so the visits counted are this test's. A command that installs
    // would wait for theirs, so this test changes the plug-ins itself.
    let _plugins = vectorcraft_plugins::steady::steady_plugins();
    let visits = crate::cmd::repeater::backdrop_visits;
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let before = visits();
    vectorcraft_plugins::registry::install_bytes(&wasm(ID)).unwrap();
    assert!(!s.poll_plugin_art());
    assert_eq!(visits(), before, "a document with no Repeater is left alone");

    let r = sampled(&mut s, Some(ID));
    assert_eq!(active(&s, r).0, 40.0);
    let before = visits();
    s.execute("object.repeater.info", &json!({"ids": [r.0]})).unwrap();
    assert!(!s.poll_plugin_art());
    assert_eq!(visits(), before, "the plug-ins have not changed");
    assert!(vectorcraft_plugins::registry::remove(ID));
    assert!(!s.poll_plugin_art());
    assert!(visits() > before);
    assert_eq!(active(&s, r).0, 100.0);
}
