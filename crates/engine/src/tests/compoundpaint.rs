//! Fill and stroke given to a path of a compound path paint the compound path (#3692): the
//! compound holds the paint, so a member's own appearance is never drawn. The proxies and the Stroke
//! panel show the compound's paint for a member (#11855), and the paint a member keeps is not shown.

use serde_json::{Value, json};

use crate::*;

include!("support/compoundpaint.rs");

/// Selecting every member reads a compound's stroke alignment geometry only once.
#[test]
fn stroke_mixed_reads_compound_geometry_once_for_all_selected_members() {
    for count in [8, 32] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 100}));
        let members: Vec<_> = (0..count).map(|i| rect(&mut s, f64::from(i))).collect();
        run(&mut s, "select.set", json!({"ids": members.iter().map(|id| id.0).collect::<Vec<_>>()}));
        run(&mut s, "object.compoundPath.make", json!({}));
        let mut reads = vec![];
        for ids in [&members[..1], &members[..]] {
            run(&mut s, "select.set", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}));
            crate::cmd::ENCLOSURE_NODES_READ.with(|c| c.set(0));
            assert!(s.active().unwrap().stroke_mixed().can_align);
            reads.push(crate::cmd::ENCLOSURE_NODES_READ.with(std::cell::Cell::get));
        }
        assert!(reads[0] >= members.len(), "the alignment check visits the compound's members");
        assert_eq!(reads[1], reads[0], "selecting all {count} members does no extra geometry work");
    }
}
