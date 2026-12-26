//! Release All Containers: every level taken apart as one undo step, the kinds asked for only,
//! the selection, the document and named objects, clipping layers, what stays whole, and refusals.

use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId, NodeKind};

use crate::Session;

include!("../../../../tests/support/cmd/addons/cleanup/release/tests.rs");

#[test]
fn release_all_counts_each_object_left_once() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0);
    let b = rect(&mut s, 40.0, 10.0);
    let c = rect(&mut s, 70.0, 10.0);
    let p = rect(&mut s, 100.0, 10.0);
    let second = node(&s, p).unwrap().path_data().unwrap().subpaths[0].clone();
    change(&mut s, p, |n| {
        if let NodeKind::Path { path, .. } = &mut n.kind {
            path.subpaths.push(second);
        }
    });
    let inner = group(&mut s, &[a, b, c, p]);
    change(&mut s, inner, |n| n.set_clips(true));
    let middle = group(&mut s, &[inner]);
    let outer = group(&mut s, &[middle]);
    let held = std::collections::HashSet::new();
    for clips in [true, false] {
        let mut d = (*s.doc().unwrap().doc).clone();
        let n = d.node_arc(outer).unwrap().clone();
        let mut run = super::Release {
            kinds: super::Kinds { groups: true, clips, compounds: true },
            named: false,
            held: &held,
            counts: [0; 3],
            made: 0,
            left: std::collections::HashMap::new(),
        };
        let mut out = vec![];
        run.node(&mut d, n, false, &mut out).unwrap();
        if clips {
            assert_eq!(out.len(), 5);
            assert_eq!(run.made, out.len(), "each path is counted once");
        } else {
            assert_eq!(out.len(), 1);
            let children = out[0].children().unwrap();
            assert_eq!(children.len(), 5);
            assert_eq!(run.made, out.len() + children.len(), "the kept group and its paths are counted once");
        }
    }
}
