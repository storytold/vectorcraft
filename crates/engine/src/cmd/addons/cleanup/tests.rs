//! Artwork Cleanup's commands: Simplify Anchors (Keep Shape), the health check's kinds found and
//! fixed one by one, Fix as one undo step, scopes, Show, Deep Ungroup and Rejoin Path Pieces.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};

use crate::Session;

include!("../../../tests/support/cmd/addons/cleanup/tests.rs");

/// How many scope roots fixing `n` selected stray points above `n` selected clean objects looks at.
fn roots_seen_removing(n: usize) -> usize {
    use vectorcraft_addons::cleanup::checks::ROOTS_SEEN;
    let mut s = session();
    let mut ids: Vec<NodeId> = (0..n).map(|i| rect(&mut s, (i % 20) as f64 * 15.0, (i / 20) as f64 * 15.0, 10.0, 10.0)).collect();
    ids.extend((0..n).map(|i| path(&mut s, json!([{"x": i % 300, "y": i / 300}]), false)));
    select(&mut s, &ids);
    ROOTS_SEEN.set(0);
    let r = s.execute("addon.cleanup.fix", &json!({"kinds": ["strayPoints"], "scope": "selection"})).unwrap();
    assert_eq!(r["total"].as_u64(), Some(n as u64));
    assert_eq!(layer_ids(&s), ids[..n]);
    ROOTS_SEEN.get()
}

#[test]
fn removing_many_selected_objects_looks_at_each_root_once_a_pass() {
    let (small, large) = (roots_seen_removing(150), roots_seen_removing(300));
    assert_eq!(small, 300, "one pass over the 300 roots");
    assert!(large <= 2 * small, "{small} roots looked at for 150 removals, {large} for 300");
}

#[test]
fn deleting_many_empty_artboards_walks_the_artboards_and_guides_once() {
    use crate::cmd::layer::ARTBOARD_PASSES;
    let mut s = session();
    rect(&mut s, 200.0, 20.0, 80.0, 60.0);
    let (keep, gone) = s
        .edit("t", |d, _| {
            let first = d.artboards[0].id;
            let keep = d.add_ruler_guide(&vectorcraft_doc::Guide { artboard: Some(first), ..vectorcraft_doc::Guide::new(true, 100.0) });
            let mut gone = vec![];
            for i in 0..40 {
                let mut a = d.artboards[0].clone();
                a.id = d.next_artboard_id();
                let x = 1000.0 + i as f64 * 200.0;
                a.rect = Rect::new(x, 1000.0, x + 100.0, 1100.0);
                gone.push(d.add_ruler_guide(&vectorcraft_doc::Guide { artboard: Some(a.id), ..vectorcraft_doc::Guide::new(true, x + 50.0) }));
                d.artboards.push(a);
            }
            Ok((keep, gone))
        })
        .unwrap();
    let first = s.doc().unwrap().doc.artboards[0].clone();
    ARTBOARD_PASSES.set(0);
    let r = s.execute("addon.cleanup.fix", &json!({"kinds": ["emptyArtboards"], "scope": "document"})).unwrap();
    assert_eq!(r["total"].as_u64(), Some(40), "{r}");
    assert_eq!(ARTBOARD_PASSES.get(), 2, "one walk over the artboards and one over the guides");
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.artboards, vec![first]);
    let left: Vec<Option<NodeId>> = d.ruler_guides().into_iter().map(|g| g.id).collect();
    assert_eq!(left, vec![Some(keep)]);
    assert!(gone.iter().all(|id| !left.contains(&Some(*id))));
}
