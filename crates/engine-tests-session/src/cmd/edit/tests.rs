//! Cut with direct-selected anchors removes the objects selected whole and the paths it empties
//! through one [`Beside`](super::super::pathops::Beside), and leaves the document, the selection,
//! the clipboard and the undo history exactly as removing each of them on its own does.

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use super::*;

include!("../../../../engine/src/tests/support/cmd/edit/tests.rs");

/// With a direct-selected anchor of another path in the selection, Clear still removes the outer
/// compound path that an emptied inner one leaves empty.
#[test]
fn clear_with_direct_anchors_removes_a_compound_path_emptied_through_an_emptied_inner_one() {
    let mut s = new_doc();
    let outer_paths = [(); 2].map(|()| rect(&mut s));
    let (outer, outer_members) = compound(&mut s, &outer_paths);
    let inner_paths = [(); 2].map(|()| rect(&mut s));
    let (inner, inner_members) = compound(&mut s, &inner_paths);
    let other = rect(&mut s);
    s.edit("Nest", |d, _| {
        let taken = d.remove_many(&[inner])?;
        d.insert(Some(outer), 1, (*taken[0]).clone())?;
        Ok(())
    })
    .unwrap();
    let whole: Vec<NodeId> = outer_members.iter().chain(&inner_members).copied().collect();
    select_direct(&mut s, &whole, &[(other, two_anchors())]);
    run(&mut s, "edit.clear", json!({}));
    let d = &s.doc().unwrap().doc;
    assert!(d.node(inner).is_none(), "the emptied inner compound path goes");
    assert!(d.node(outer).is_none(), "the outer compound path it leaves empty goes too");
    assert!(d.node(other).is_some(), "the path with anchors picked keeps its other sides");
}
