use crate::Session;
use serde_json::json;

include!("../../../../../../engine/src/tests/support/cmd/addons/typetools/font_sheet/tests.rs");

#[test]
fn an_artboard_deletion_guard_checks_the_document_and_artboard_ids() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"artboards": 3})).unwrap();
    let state = s.doc().unwrap();
    let document = (state.uid, state.reverts);
    let artboard = state.doc.artboards[1].id;
    s.artboard_deletion_guard = Some(crate::ArtboardDeletionGuard { document, artboard, message: "The artboard is in use.".into() });
    s.execute("artboard.delete", &json!({"index": 0})).unwrap();
    let before = (s.doc().unwrap().doc.clone(), steps(&s));
    for params in [json!({"index": 0}), json!({"indices": [1, 0]})] {
        let error = s.execute("artboard.delete", &params).unwrap_err();
        assert_eq!(error.to_string(), "The artboard is in use.");
        assert_eq!(s.doc().unwrap().doc, before.0);
        assert_eq!(steps(&s), before.1);
    }
    s.execute("file.new", &json!({"artboards": 2})).unwrap();
    s.execute("artboard.delete", &json!({"index": 1})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 1, "another document is not protected");
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.doc_mut().unwrap().reverts += 1;
    s.execute("artboard.delete", &json!({"index": 0})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 1, "a reverted drawing is not protected");
}

/// Cut Artboard, Delete Empty Artboards and Artwork Cleanup's Empty Artboards keep the guarded artboard too.
#[test]
fn an_artboard_deletion_guard_covers_every_command_that_deletes_artboards() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"artboards": 3})).unwrap();
    let state = s.doc().unwrap();
    let document = (state.uid, state.reverts);
    let artboard = state.doc.artboards[1].id;
    s.artboard_deletion_guard = Some(crate::ArtboardDeletionGuard { document, artboard, message: "The artboard is in use.".into() });
    let before = (s.doc().unwrap().doc.clone(), steps(&s));
    for (command, params) in [
        ("artboard.cut", json!({"index": 1})),
        ("artboard.deleteEmpty", json!({})),
        ("addon.cleanup.fix", json!({"kinds": ["emptyArtboards"], "scope": "document"})),
    ] {
        let error = s.execute(command, &params).unwrap_err();
        assert_eq!(error.to_string(), "The artboard is in use.", "{command}");
        assert_eq!(s.doc().unwrap().doc, before.0, "{command}");
        assert_eq!(steps(&s), before.1, "{command}");
    }
    s.execute("artboard.cut", &json!({"index": 2})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 2, "another artboard is cut");
}

/// A sheet without `allStyles` samples each family in its default style.
#[test]
fn a_font_sheet_of_families_samples_their_default_style() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let sheet = s.execute("addon.type.fontSheet", &json!({"families": ["Inter", "Source Sans 3"], "labels": false, "text": "Ab"})).unwrap();
    assert_eq!((&sheet["count"], &sheet["skipped"]), (&json!(2), &json!([])), "{sheet}");
}
