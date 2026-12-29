//! Panel-support commands (`cmd/{panelcmds,gradient,appearance,stroke,swatch,style}.rs`).

use serde_json::json;

use crate::*;

include!("support/panelcmds.rs");

/// `n` artboards in a row, each with a guide, and a guide on no artboard; every guide is selected,
/// and the key guide is the one on artboard `key`.
fn artboards_with_selected_guides(n: usize, key: usize) -> Session {
    let mut s = row_of_artboards(n);
    s.edit("selection fixture", |d, sel| {
        d.add_ruler_guide(&vectorcraft_doc::Guide::new(false, 75.0));
        sel.guides = d.ruler_guides().iter().filter_map(|g| g.id).collect();
        let on_key = d.artboards[key].id;
        sel.key_guide = d.ruler_guides().iter().find(|g| g.artboard == Some(on_key)).and_then(|g| g.id);
        Ok(())
    })
    .unwrap();
    s
}

/// A document's artboards, ruler guides, selected guides and key guide.
type BoardsAndGuides = (Vec<vectorcraft_doc::Artboard>, Vec<vectorcraft_doc::Guide>, Vec<NodeId>, Option<NodeId>);

/// The artboards, guides, selected guides and key guide after deleting artboards `indices` of the
/// open document one at a time, the last first. A clone shares the document's retired artboard id,
/// so the clone retires none.
fn deleted_one_at_a_time(s: &Session, indices: &[usize]) -> BoardsAndGuides {
    let st = s.doc().unwrap();
    let (mut d, mut sel) = ((*st.doc).clone(), st.selection.clone());
    for &i in indices.iter().rev() {
        let id = d.artboards.remove(i).id;
        d.retain_guides(&mut sel, |g| g.artboard != Some(id));
    }
    let guides = d.ruler_guides();
    (d.artboards, guides, sel.guides, sel.key_guide)
}

/// The same as [`deleted_one_at_a_time`] for the open document as it is.
fn artboards_and_guides(s: &Session) -> BoardsAndGuides {
    let st = s.doc().unwrap();
    (st.doc.artboards.clone(), st.doc.ruler_guides(), st.selection.guides.clone(), st.selection.key_guide)
}

/// Delete Artboard with many artboards chosen walks the artboards once and the ruler guides once,
/// and leaves the same artboards, guides and selected guides as deleting them one at a time, in
/// one undo step.
#[test]
fn deleting_many_artboards_walks_the_artboards_and_guides_once() {
    use crate::cmd::layer::ARTBOARD_PASSES;
    let mut s = artboards_with_selected_guides(40, 7);
    let indices: Vec<usize> = (0..40).filter(|i| i % 2 == 1 || *i == 38).collect();
    let expected = deleted_one_at_a_time(&s, &indices);
    let steps = s.doc().unwrap().history.undo.len();
    ARTBOARD_PASSES.set(0);
    s.execute("artboard.delete", &json!({ "indices": indices })).unwrap();
    assert_eq!(ARTBOARD_PASSES.get(), 2, "one walk over the artboards and one over the guides");
    let now = artboards_and_guides(&s);
    assert_eq!(now, expected);
    assert_eq!(now.0.len(), 19);
    assert_eq!(now.1.len(), 20, "the kept artboards' guides and the guide on no artboard stay");
    assert_eq!((now.2.len(), now.3), (20, None), "the deleted guides leave the selection, the key guide with them");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 40);
    assert_eq!(s.doc().unwrap().doc.ruler_guides().len(), 41);
}

/// Delete Empty Artboards and Cut Artboard delete their artboards in the same single pass, with the
/// same result as deleting them one at a time.
#[test]
fn delete_empty_and_cut_artboards_walk_the_artboards_and_guides_once() {
    use crate::cmd::layer::ARTBOARD_PASSES;
    let mut s = artboards_with_selected_guides(30, 0);
    box_at(&mut s, 4010.0, 20.0);
    let empty: Vec<usize> = (0..30).filter(|i| *i != 10).collect();
    let expected = deleted_one_at_a_time(&s, &empty);
    ARTBOARD_PASSES.set(0);
    assert_eq!(s.execute("artboard.deleteEmpty", &json!({})).unwrap(), json!({ "deleted": empty }));
    assert_eq!(ARTBOARD_PASSES.get(), 2);
    assert_eq!(artboards_and_guides(&s), expected);
    assert_eq!(artboard_names(&s), ["Artboard 11"]);

    let mut s = artboards_with_selected_guides(30, 4);
    let cut: Vec<usize> = (2..28).collect();
    let expected = deleted_one_at_a_time(&s, &cut);
    ARTBOARD_PASSES.set(0);
    s.execute("artboard.cut", &json!({ "indices": cut, "art": false })).unwrap();
    assert_eq!(ARTBOARD_PASSES.get(), 2);
    assert_eq!(artboards_and_guides(&s), expected);
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 4);
    assert!(s.execute("artboard.cut", &json!({ "indices": [0, 1, 2, 3], "art": false })).is_err(), "a document keeps one artboard");
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 4);
}

/// Delete Empty Artboards' enabled state, as a menu asks for it, and how many times asking measured
/// a document on this thread.
fn delete_empty_enabled_counted(s: &Session) -> (bool, usize) {
    let spec = crate::cmd::command_specs().iter().find(|c| c.id == "artboard.deleteEmpty").unwrap();
    let measures = || crate::doc_state::EMPTY_ARTBOARD_MEASURES.with(std::cell::Cell::get);
    let before = measures();
    let enabled = (spec.enabled)(s).is_ok();
    (enabled, measures() - before)
}

/// A menu asks on every frame while it is open: the first frame measures the document, and the
/// others, a change of the selection among them, do not.
#[test]
fn delete_empty_artboards_check_measures_a_document_once() {
    let mut s = row_of_artboards(2);
    let art = box_at(&mut s, 10.0, 20.0);
    assert_eq!(delete_empty_enabled_counted(&s), (true, 1), "the first frame");
    for _ in 0..10 {
        assert_eq!(delete_empty_enabled_counted(&s), (true, 0), "a later frame");
    }
    s.execute("select.set", &json!({"ids": [art.0]})).unwrap();
    assert_eq!(delete_empty_enabled_counted(&s), (true, 0), "after a change of the selection");
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(delete_empty_enabled_counted(&s), (true, 0), "after another change of the selection");
}

/// Whether Fit to Artwork Bounds has art to fit on `indices`, as a menu asks for it, with the
/// plug-ins', layout inputs', and placed-document reads' generations `outside`, and how many times
/// asking measured a document on this thread.
fn art_to_fit_counted(s: &Session, indices: &[usize], outside: (u64, u64, u64)) -> (bool, usize) {
    let measures = || crate::doc_state::ART_TO_FIT_MEASURES.with(std::cell::Cell::get);
    let before = measures();
    let any = s.doc().unwrap().any_art_to_fit_with(indices, outside);
    (any, measures() - before)
}

/// A menu asks whether Fit to Artwork Bounds has art on every frame while it is open: the answer is
/// measured once for a version of the document and the artboards asked about, kept through a change
/// of the selection or the view, and measured again after an edit, for other artboards, and when
/// the plug-ins or the fonts change.
#[test]
fn art_to_fit_is_measured_once_for_a_version_of_the_document() {
    let mut s = row_of_artboards(2);
    let both = [0, 1];
    assert_eq!(art_to_fit_counted(&s, &both, (0, 0, 0)), (false, 1), "the first frame");
    assert_eq!(art_to_fit_counted(&s, &both, (0, 0, 0)), (false, 0), "a later frame");
    let art = box_at(&mut s, 10.0, 20.0);
    assert_eq!(art_to_fit_counted(&s, &both, (0, 0, 0)), (true, 1), "an edit puts art on artboard 1");
    s.execute("select.set", &json!({"ids": [art.0]})).unwrap();
    assert_eq!(art_to_fit_counted(&s, &both, (0, 0, 0)), (true, 0), "after a change of the selection");
    s.execute("view.transparencyGrid", &json!({})).unwrap();
    assert_eq!(art_to_fit_counted(&s, &both, (0, 0, 0)), (true, 0), "after a change of the view");
    assert_eq!(art_to_fit_counted(&s, &[1], (0, 0, 0)), (false, 1), "other artboards");
    assert_eq!(art_to_fit_counted(&s, &[1], (1, 0, 0)), (false, 1), "a plug-in installed or removed");
    assert_eq!(art_to_fit_counted(&s, &[1], (1, 1, 0)), (false, 1), "fonts installed");
    assert_eq!(art_to_fit_counted(&s, &[1], (1, 1, 0)), (false, 0));
}

/// A change made to the document in place (`Arc::make_mut`, with no other holder and no change
/// of revision) is measured again: the kept answer holds the document it measured weakly, so a
/// changed document is a new allocation, not the old address.
#[test]
fn art_to_fit_follows_a_change_in_place() {
    let mut s = row_of_artboards(2);
    box_at(&mut s, 10.0, 20.0);
    assert_eq!(art_to_fit_counted(&s, &[0], (0, 0, 0)), (true, 1), "art on artboard 1");
    let st = s.doc_mut().unwrap();
    assert_eq!(Arc::strong_count(&st.doc), 1, "the undo history holds the document before the edit");
    let (revision, empty_spot) = (st.revision, st.doc.artboards[1].rect);
    Arc::make_mut(&mut st.doc).artboards[0].rect = empty_spot;
    assert_eq!(st.revision, revision);
    assert_eq!(art_to_fit_counted(&s, &[0], (0, 0, 0)), (false, 1), "artboard 1 moved off the art");
}

/// The enabled state follows an edit, an undo, a redo, an added and a removed artboard, a locked
/// artboard, and each change measures the document once.
#[test]
fn delete_empty_artboards_check_follows_each_change_to_the_document() {
    let mut s = row_of_artboards(2);
    box_at(&mut s, 10.0, 20.0);
    assert_eq!(delete_empty_enabled_counted(&s), (true, 1), "artboard 2 is empty");

    let on_second = box_at(&mut s, 410.0, 20.0);
    assert_eq!(delete_empty_enabled_counted(&s), (false, 1), "an edit puts art on artboard 2");
    assert_eq!(delete_empty_enabled_counted(&s), (false, 0));

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(delete_empty_enabled_counted(&s), (true, 1), "Undo takes the art off artboard 2");
    assert_eq!(delete_empty_enabled_counted(&s), (true, 0));

    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(delete_empty_enabled_counted(&s), (false, 1), "Redo puts it back");

    s.execute("select.set", &json!({"ids": [on_second.0]})).unwrap();
    s.execute("object.move", &json!({"dx": 1000, "dy": 0})).unwrap();
    assert_eq!(delete_empty_enabled_counted(&s), (true, 1), "an edit moves the art off artboard 2");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(delete_empty_enabled_counted(&s), (false, 1));

    s.execute("artboard.new", &json!({"x": 2000, "y": 0, "width": 200, "height": 150})).unwrap();
    assert_eq!(delete_empty_enabled_counted(&s), (true, 1), "a new artboard is empty");

    s.execute("artboard.setProps", &json!({"index": 2, "locked": true})).unwrap();
    assert_eq!(delete_empty_enabled_counted(&s), (false, 1), "a locked artboard stays");
    s.execute("artboard.setProps", &json!({"index": 2, "locked": false})).unwrap();
    assert_eq!(delete_empty_enabled_counted(&s), (true, 1), "unlocked, it can go");

    s.execute("artboard.delete", &json!({"index": 2})).unwrap();
    assert_eq!(delete_empty_enabled_counted(&s), (false, 1), "with the empty artboard removed, none is left");
    assert_eq!(delete_empty_enabled_counted(&s), (false, 0));
}

/// A change made to the document directly, with nothing else holding it and no new revision, is
/// measured again too.
#[test]
fn delete_empty_artboards_check_follows_a_change_in_place() {
    let mut s = row_of_artboards(2);
    box_at(&mut s, 10.0, 20.0);
    assert_eq!(delete_empty_enabled_counted(&s), (true, 1));
    let st = s.doc_mut().unwrap();
    assert_eq!(Arc::strong_count(&st.doc), 1, "the undo history holds the document before the edit");
    let revision = st.revision;
    Arc::make_mut(&mut st.doc).artboards.truncate(1);
    assert_eq!(st.revision, revision);
    assert_eq!(delete_empty_enabled_counted(&s), (false, 1), "one artboard left");
}

/// Each open document has its own answer: switching documents gives the other's without measuring
/// again, and an edit to one leaves the other's alone.
#[test]
fn delete_empty_artboards_check_follows_a_document_switch() {
    let mut s = row_of_artboards(2);
    assert_eq!(delete_empty_enabled_counted(&s), (true, 1), "two empty artboards: the second can go");
    s.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
    assert_eq!(delete_empty_enabled_counted(&s), (false, 1), "the new document has one artboard");
    assert!(s.set_active(0));
    assert_eq!(delete_empty_enabled_counted(&s), (true, 0), "the first document's answer stands");
    assert!(s.set_active(1));
    assert_eq!(delete_empty_enabled_counted(&s), (false, 0), "the second document's answer stands");
    s.execute("artboard.new", &json!({"x": 400, "y": 0, "width": 200, "height": 150})).unwrap();
    assert_eq!(delete_empty_enabled_counted(&s), (true, 1), "the second document has an empty artboard now");
    assert!(s.set_active(0));
    assert_eq!(delete_empty_enabled_counted(&s), (true, 0), "the edit to the second document leaves the first's answer");
}

/// On documents made from a fixed seed, after each of a run of changes, the enabled state is what
/// measuring every artboard of the document gives.
#[test]
fn delete_empty_artboards_check_matches_measuring_after_varied_changes() {
    let mut seed: u64 = 0x0de1_e7e0_e3b7;
    let mut next = |n: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    let mut answers = [0usize; 2];
    let mut measured = 0;
    for _ in 0..30 {
        let mut s = row_of_artboards(1 + next(3) as usize);
        for _ in 0..12 {
            let artboards = s.doc().unwrap().doc.artboards.len();
            let index = next(artboards as u64);
            // A change can be refused (nothing to undo, a locked artboard): the state still has to match.
            let _ = match next(7) {
                0 => s.execute("shape.rectangle", &json!({"x": next(1200) as f64 - 50.0, "y": 10, "width": 20, "height": 20})),
                1 => s.execute("edit.undo", &json!({})),
                2 => s.execute("edit.redo", &json!({})),
                3 => s.execute("artboard.new", &json!({"x": 400 * (artboards + 1), "y": 0, "width": 200, "height": 150})),
                4 => s.execute("artboard.delete", &json!({"index": index})),
                5 => s.execute("artboard.setProps", &json!({"index": index, "locked": next(2) == 0})),
                _ => s.execute("select.all", &json!({})),
            };
            let (enabled, count) = delete_empty_enabled_counted(&s);
            measured += count;
            answers[usize::from(enabled)] += 1;
            let d = &s.doc().unwrap().doc;
            assert_eq!(enabled, d.artboards.len() > 1 && d.artboards.iter().any(|a| !a.locked && !d.artboard_has_art(a.rect)));
            assert_eq!(delete_empty_enabled_counted(&s), (enabled, 0), "a second frame");
        }
    }
    assert!(answers[0] > 30 && answers[1] > 30, "both answers come up: {answers:?}");
    assert!(measured < 360, "changes of the selection alone do not measure: {measured} of 360");
}
