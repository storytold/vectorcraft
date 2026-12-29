//! The scope's objects after a fix.

use vectorcraft_doc::{Node, NodeId, NodeKind};

#[test]
fn replacing_roots_takes_each_found_object_at_its_first_place() {
    use super::checks::replace_roots;
    let n = |id: u64| Node::new(NodeId(id), NodeKind::Group { children: vec![], clip: false });
    let ids = |v: &[u64]| v.iter().map(|i| NodeId(*i)).collect::<Vec<_>>();
    let roots = ids(&[1, 2, 1, 3]);
    assert_eq!(replace_roots(&roots, &[(NodeId(1), vec![n(10), n(11)])]), ids(&[10, 11, 2, 1, 3]));
    assert_eq!(replace_roots(&roots, &[(NodeId(1), vec![]), (NodeId(1), vec![])]), ids(&[2, 3]), "listed twice: both places");
    assert_eq!(replace_roots(&roots, &[(NodeId(3), vec![]), (NodeId(2), vec![n(20)])]), ids(&[1, 20, 1]));
    // A found object inside a root leaves the roots as they are.
    assert_eq!(replace_roots(&roots, &[(NodeId(7), vec![n(70)])]), roots);
    assert_eq!(replace_roots(&[], &[(NodeId(7), vec![])]), ids(&[]));
}
