//! The length of the selected paths ([`Session::selection_path_length`]) and `object.setLength`,
//! which scales the selection to a length.

use serde_json::{Value, json};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::cmd::lengths_measured;
use crate::cmd::select::OBJECTS_WALKS;
use crate::*;

include!("support/pathlength.rs");

/// The paths are measured once for a document version and selection, and again after either changes.
#[test]
fn the_length_is_measured_once_for_each_document_and_selection() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 20.0, 0.0, 20.0, 20.0));
    let before = lengths_measured();
    for _ in 0..5 {
        assert_length(&s, 80.0, "the second rectangle");
    }
    assert_eq!(lengths_measured() - before, 1);
    select(&mut s, &[a, b]);
    assert_length(&s, 120.0, "both");
    s.select(|_, sel| {
        sel.anchors.insert(a, [(0, 0)].into_iter().collect());
    })
    .unwrap();
    for _ in 0..2 {
        assert!(s.selection_path_length().is_err(), "an anchor of the first");
    }
    assert_eq!(lengths_measured() - before, 3, "a new selection and picked anchors are each measured once");
    select(&mut s, &[b]);
    assert_length(&s, 80.0, "before an edit");
    let before = lengths_measured();
    s.execute("object.scale", &json!({"sx": 50})).unwrap();
    assert_length(&s, 40.0, "after an edit");
    assert_eq!(lengths_measured() - before, 1);
    // A segment stays picked only while its path has picked anchors, so every anchor is picked first.
    s.select(|_, sel| {
        sel.anchors.insert(b, (0..4).map(|anchor| (0, anchor)).collect());
    })
    .unwrap();
    assert_length(&s, 40.0, "every anchor picked");
    assert_eq!(lengths_measured() - before, 2);
    s.select(|_, sel| {
        sel.segments.insert(b, [(0, 0)].into_iter().collect());
    })
    .unwrap();
    let refused = s.selection_path_length();
    assert!(refused.as_ref().is_err_and(|why| why.contains("only some points")), "{refused:?}");
    assert_eq!(lengths_measured() - before, 3, "a picked segment alone is a new selection");
    assert_eq!(s.selection_path_length(), refused);
    assert_eq!(lengths_measured() - before, 3, "the refusal is kept");
}

/// Putting the shown picks back takes one selection change and the same walks over the selected objects for 2 paths and
/// for 40, each with all its points and segments picked. A selection change for each path's segments needs more for 40.
#[test]
fn the_shown_picks_come_back_in_one_selection_change_however_many_paths_have_them() {
    let work = |paths: usize| {
        let mut s = session();
        let third = rect(&mut s, 700.0, 500.0, 20.0, 20.0);
        let picked: Vec<NodeId> =
            (0..paths).map(|i| rect(&mut s, 100.0 + (i % 10) as f64 * 40.0, 100.0 + (i / 10) as f64 * 40.0, 20.0, 20.0)).collect();
        s.select(|_, sel| {
            sel.set(picked.iter().copied());
            for id in &picked {
                sel.anchors.insert(*id, (0..4).map(|anchor| (0, anchor)).collect());
                sel.segments.insert(*id, (0..4).map(|segment| (0, segment)).collect());
            }
        })
        .unwrap();
        s.select_tool("directSelection", no_snapping()).unwrap();
        let shown = s.shown_document();
        let length = s.selection_path_length().unwrap() * 1.5;
        s.execute("object.setLength", &json!({"length": length, "origin": [100, 100]})).unwrap();
        s.set_press_shown(shown);
        let before = (s.doc().unwrap().selections, OBJECTS_WALKS.get());
        let mods = vectorcraft_tools::Mods { shift: true, ..Default::default() };
        s.pointer(&PointerEvent::new(PointerKind::Down, 700.0, 500.0).with_mods(mods), no_snapping()).unwrap();
        let selection = &s.doc().unwrap().selection;
        assert_eq!(selection.partial(third).map(|anchors| anchors.len()), Some(1), "{paths} paths: the anchor clicked");
        assert_eq!(selection.segments.len(), paths);
        assert_eq!(selection.segments.values().map(|segments| segments.len()).sum::<usize>(), paths * 4);
        (s.doc().unwrap().selections - before.0, OBJECTS_WALKS.get() - before.1)
    };
    assert_eq!(work(40), work(2), "selection changes and walks over the selected objects");
}
