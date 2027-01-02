//! The batched lookups ([`Document::index_paths`], `node_at`, `node_mut_at`, `ancestry_at`) agree
//! with the one-id ones on nested trees with missing and duplicated ids, and the edits of many nodes
//! ([`Document::remove_many`], `wrap`, `insert_beside`, `insert_below`) leave the tree that `remove`, `insert` and
//! `move_node` leave one node at a time.
use crate::*;
use craft_geom::shapes;

/// Layers with paths and groups nested `depth` deep; every 7th id is reused (a damaged file), so
/// first-in-tree-order matters.
fn tree(seed: u64) -> (Document, Vec<NodeId>) {
    let mut d = Document::new(612.0, 792.0);
    let mut r = seed | 1;
    let mut next = |n: u64| {
        r ^= r << 13;
        r ^= r >> 7;
        r ^= r << 17;
        r % n
    };
    let mut ids = vec![];
    let leaf = |d: &mut Document, ids: &mut Vec<NodeId>| {
        let id = if ids.len() % 7 == 6 { ids[ids.len() / 2] } else { d.alloc_id() };
        ids.push(id);
        Arc::new(Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art()))
    };
    for l in 0..3 {
        let lid = d.alloc_id();
        let mut layer = Node::layer(lid, &format!("L{l}"), LayerColor::Preset(0));
        ids.push(lid);
        for _ in 0..(5 + next(10)) {
            let child = if next(3) == 0 {
                let mut inner: Vec<Arc<Node>> = (0..(1 + next(4))).map(|_| leaf(&mut d, &mut ids)).collect();
                for _ in 0..next(3) {
                    let gid = d.alloc_id();
                    ids.push(gid);
                    inner = vec![Arc::new(Node::group(gid, inner))];
                }
                let gid = d.alloc_id();
                ids.push(gid);
                Arc::new(Node::group(gid, inner))
            } else {
                leaf(&mut d, &mut ids)
            };
            if let Some(ch) = layer.children_mut() {
                ch.push(child);
            }
        }
        d.layers.push(Arc::new(layer));
    }
    ids.push(NodeId(999_999)); // not in the tree
    (d, ids)
}

#[test]
fn batched_lookups_match_one_at_a_time() {
    for seed in 1..40 {
        let (d, ids) = tree(seed);
        let paths = d.index_paths(ids.iter().copied());
        for id in &ids {
            assert_eq!(paths.get(id).cloned(), d.index_path(*id), "seed {seed} id {id:?}");
            let p = paths.get(id);
            assert_eq!(p.and_then(|p| d.node_at(p)).map(|n| n as *const Node), d.node(*id).map(|n| n as *const Node), "seed {seed} node {id:?}");
            assert_eq!(p.and_then(|p| d.ancestry_at(p)), d.ancestry(*id), "seed {seed} ancestry {id:?}");
        }
        // A subset, and nothing.
        let some: Vec<NodeId> = ids.iter().copied().step_by(3).collect();
        let sub = d.index_paths(some.iter().copied());
        assert!(some.iter().all(|id| sub.get(id).cloned() == d.index_path(*id)));
        assert!(d.index_paths(std::iter::empty()).is_empty());
        // Mutable access reaches the same node as node_mut, copy-on-write.
        let mut a = d.clone();
        let mut b = d.clone();
        for id in ids.iter().step_by(5) {
            if let Some(n) = a.node_mut(*id) {
                n.opacity = 0.25;
            }
            if let Some(n) = d.index_path(*id).and_then(|p| b.node_mut_at(&p)) {
                n.opacity = 0.25;
            }
        }
        assert_eq!(serde_json::to_string(&a).ok(), serde_json::to_string(&b).ok(), "seed {seed}");
    }
}

/// What a walk of the tree gives for every id, checked against the cached lookups.
fn agree(d: &Document, ids: &[NodeId], what: &str) {
    agree_except(d, ids, None, what);
}

/// [`agree`], except for `dup`, an id given a second node after the cache was built: lookups of it
/// may return either of its nodes (see `id_index`), but always one with that id.
fn agree_except(d: &Document, ids: &[NodeId], dup: Option<NodeId>, what: &str) {
    if let Some(dup) = dup {
        assert_eq!(d.node(dup).map(|n| n.id), Some(dup), "{what}: node {dup:?} has its id");
    }
    let ids: Vec<NodeId> = ids.iter().copied().filter(|id| Some(*id) != dup).collect();
    let ids = &ids[..];
    for id in ids {
        let walked = d.walk_index_path(*id);
        assert_eq!(d.index_path(*id), walked, "{what}: index_path {id:?}");
        let by_walk = walked.as_deref().and_then(|p| d.node_at(p)).map(|n| n as *const Node);
        assert_eq!(d.node(*id).map(|n| n as *const Node), by_walk, "{what}: node {id:?}");
    }
    let batched = d.index_paths(ids.iter().copied());
    for id in ids {
        assert_eq!(batched.get(id).cloned(), d.walk_index_path(*id), "{what}: index_paths {id:?}");
    }
}

/// The id cache never answers differently from a walk, however the tree is changed behind its
/// back (through the public fields), including in a clone that shares the cache.
#[test]
fn cached_lookups_follow_any_edit_of_the_tree() {
    for seed in 1..30 {
        let (mut d, ids) = tree(seed);
        agree(&d, &ids, "fresh");
        let snapshot = d.clone(); // shares the cache
        // Insert at the front of the first layer: every path in it shifts.
        let extra = d.alloc_id();
        let leaf = Arc::new(Node::path(extra, shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default_art()));
        if let Some(ch) = Arc::make_mut(&mut d.layers[0]).children_mut() {
            ch.insert(0, leaf.clone());
        }
        let mut all = ids.clone();
        all.push(extra);
        agree(&d, &all, "inserted at the front");
        // Remove a child, swap two, and move one into another layer.
        if let Some(ch) = Arc::make_mut(&mut d.layers[1]).children_mut()
            && ch.len() > 3
        {
            ch.remove(1);
            ch.swap(0, 2);
        }
        let moved = Arc::make_mut(&mut d.layers[2]).children_mut().and_then(|ch| (!ch.is_empty()).then(|| ch.remove(0)));
        if let Some(m) = moved
            && let Some(ch) = Arc::make_mut(&mut d.layers[0]).children_mut()
        {
            ch.push(m);
        }
        agree(&d, &all, "removed, swapped and moved");
        // A new duplicate of an existing id, earlier in tree order than the original.
        let dup = ids[ids.len() / 3];
        let copy = Arc::new(Node::path(dup, shapes::rectangle(Rect::new(0.0, 0.0, 2.0, 2.0)), Appearance::default_art()));
        if let Some(ch) = Arc::make_mut(&mut d.layers[0]).children_mut() {
            ch.insert(0, copy);
        }
        agree_except(&d, &all, Some(dup), "a duplicate inserted earlier");
        // Delete a whole layer, then look everything up again, missing ids included.
        d.layers.remove(1);
        agree_except(&d, &all, Some(dup), "a layer deleted");
        // A rebuilt cache (as after loading a file) knows the duplicate and walks for it.
        let mut fresh = d.clone();
        fresh.layers = d.layers.clone();
        fresh.index = Default::default();
        agree(&fresh, &all, "a damaged tree, cached afresh");
        // The clone made before all this still answers for its own tree.
        agree(&snapshot, &ids, "the earlier clone");
    }
}

/// Every node whose id is in `ids`, by walking the tree.
fn every_node(d: &Document, ids: &[NodeId]) -> Vec<*const Node> {
    let mut out = vec![];
    d.walk(|n| {
        if ids.contains(&n.id) {
            out.push(n as *const Node);
        }
    });
    out
}

/// [`Document::nodes_in_order`] gives every node with each id in tree order, repeated ids
/// included, with the cache built and without it, for a few ids (cached paths) and for many (a
/// walk).
#[test]
fn nodes_in_order_match_a_walk() {
    for seed in 1..40 {
        let (d, ids) = tree(seed);
        let few: Vec<NodeId> = ids.iter().copied().step_by(17).collect();
        for cold in [true, false] {
            if cold {
                d.drop_lookup_cache();
            } else {
                d.node(ids[0]);
            }
            for list in [&ids[..], &few[..], &ids[ids.len() / 2..ids.len() / 2 + 1], &[]] {
                let found: Vec<*const Node> = d.nodes_in_order(list.iter().copied()).into_iter().map(|n| n as *const Node).collect();
                assert_eq!(found, every_node(&d, list), "seed {seed}, cold {cold}, {list:?}");
            }
        }
        // An id that the tree repeats: every node with it.
        let Some(dup) = ids.iter().enumerate().find(|(i, id)| ids[..*i].contains(id)).map(|(_, id)| *id) else { continue };
        assert!(d.nodes_in_order([dup]).len() >= 2, "seed {seed}: {dup:?} is in the tree more than once");
        // A second node given an id once held once, after the cache was built: the lookup finds the
        // cached node, which has that id; with the cache built afresh, both.
        let mut d = d;
        let once = ids.iter().copied().find(|id| every_node(&d, &[*id]).len() == 1 && d.node(*id).is_some_and(|n| !n.is_layer()));
        let Some(once) = once else { continue };
        d.node(once);
        let copy = Arc::new(Node::path(once, shapes::rectangle(Rect::new(0.0, 0.0, 2.0, 2.0)), Appearance::default_art()));
        if let Some(ch) = Arc::make_mut(&mut d.layers[0]).children_mut() {
            ch.insert(0, copy);
        }
        let found = d.nodes_in_order([once]);
        assert!(!found.is_empty() && found.iter().all(|n| n.id == once), "seed {seed}: {once:?}");
        d.drop_lookup_cache();
        d.node(once);
        let found: Vec<*const Node> = d.nodes_in_order([once]).into_iter().map(|n| n as *const Node).collect();
        assert_eq!(found, every_node(&d, &[once]), "seed {seed}: {once:?} cached afresh");
    }
}

/// Nodes of `d` picked and ordered by `seed`. None lies inside another, and each of them, and each
/// node it is in, appears in the tree once.
fn picks(d: &Document, seed: u64) -> Vec<NodeId> {
    let mut count = std::collections::HashMap::<NodeId, usize>::new();
    d.walk(|n| *count.entry(n.id).or_default() += 1);
    let once = |id: &NodeId| count.get(id) == Some(&1);
    let mut found: Vec<(Vec<usize>, NodeId)> = count
        .keys()
        .filter(|id| !(id.0 + seed).is_multiple_of(3))
        .filter_map(|id| d.index_path(*id).map(|p| (p, *id)))
        .filter(|(p, _)| d.ancestry_at(p).is_some_and(|a| a.iter().all(once)))
        .collect();
    found.sort();
    let mut kept: Vec<(Vec<usize>, NodeId)> = vec![];
    for (p, id) in found {
        if !kept.iter().any(|(q, _)| p.starts_with(q)) {
            kept.push((p, id));
        }
    }
    let mut out: Vec<NodeId> = kept.into_iter().map(|(_, id)| id).collect();
    out.sort_by_key(|id| id.0.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ seed);
    out
}

/// `a` and `b` hold the same tree, and their lookups agree with each other and with a walk.
fn same(a: &Document, b: &Document, ids: &[NodeId], what: &str) {
    assert_eq!(serde_json::to_string(a).ok(), serde_json::to_string(b).ok(), "{what}");
    for id in ids {
        assert_eq!(a.index_path(*id), b.index_path(*id), "{what}: {id:?}");
    }
    agree(b, ids, what);
}

/// A 1 pt square with a new id.
fn square(d: &mut Document) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default_art())
}

#[test]
fn remove_many_matches_removing_one_at_a_time() {
    for seed in 1..40 {
        let (d, ids) = tree(seed);
        let picked = picks(&d, seed);
        let (mut a, mut b) = (d.clone(), d.clone());
        let one: Vec<Arc<Node>> = picked.iter().map(|id| a.remove(*id).unwrap()).collect();
        let many = b.remove_many(&picked).unwrap();
        assert_eq!(many.len(), one.len(), "seed {seed}");
        assert!(one.iter().zip(&many).all(|(x, y)| Arc::ptr_eq(x, y)), "seed {seed}: the same nodes, in the order of the list");
        same(&a, &b, &ids, &format!("seed {seed}"));
    }
}

/// A document with `n` squares on its one layer, bottom to top, and their ids.
fn squares(n: usize) -> (Document, Vec<NodeId>) {
    let mut d = Document::new(612.0, 792.0);
    let layer = d.layers[0].id;
    let ids = (0..n)
        .map(|k| {
            let s = square(&mut d);
            d.insert(Some(layer), k, s).unwrap()
        })
        .collect();
    (d, ids)
}

/// The first lookup with no cache, which builds it, finds what a walk finds, an id that appears
/// more than once and one not in the tree included.
#[test]
fn a_first_lookup_with_no_cache_finds_what_a_walk_finds() {
    for seed in 1..10 {
        let (d, ids) = tree(seed);
        for id in ids.iter().chain(&[NodeId(999_999)]) {
            d.drop_lookup_cache();
            assert_eq!(d.index_path(*id), d.walk_index_path(*id), "seed {seed}: {id:?}");
        }
    }
}

/// A lookup with no cache builds it in one walk of the tree. Removing objects from the top, the
/// bottom or the middle of a layer, or a group with the objects in it, keeps the cache: the objects
/// left are found where a walk finds them, without a walk.
#[test]
fn remove_many_keeps_the_cache_whichever_objects_it_removes() {
    let (mut d, ids) = squares(100);
    let layer = d.layers[0].id;
    let inner: Vec<Arc<Node>> = (0..3).map(|_| Arc::new(square(&mut d))).collect();
    let members: Vec<NodeId> = inner.iter().map(|n| n.id).collect();
    let gid = d.alloc_id();
    let group = d.insert(Some(layer), 50, Node::group(gid, inner)).unwrap();
    d.drop_lookup_cache();
    let walks = tree_walks();
    assert!(d.node(ids[0]).is_some());
    assert_eq!(tree_walks() - walks, 1, "building the cache");
    let walks = tree_walks();
    d.remove_many(&ids[90..]).unwrap();
    d.remove_many(&ids[..10]).unwrap();
    d.remove_many(&[ids[30], ids[60], ids[45]]).unwrap();
    d.remove_many(&[group]).unwrap();
    let left: Vec<NodeId> = ids[10..90].iter().copied().filter(|id| ![ids[30], ids[45], ids[60]].contains(id)).collect();
    let found: Vec<_> = left.iter().map(|id| d.index_path(*id)).collect();
    assert_eq!(tree_walks() - walks, 0, "after the removals");
    let walked: Vec<_> = left.iter().map(|id| d.walk_index_path(*id)).collect();
    assert_eq!(found, walked);
    assert_eq!(found.len(), 77);
    assert!(found.iter().all(Option::is_some));
    let middle = [ids[30], ids[45], ids[60], group];
    let gone: Vec<&NodeId> = ids[..10].iter().chain(&ids[90..]).chain(&middle).chain(&members).collect();
    assert_eq!(gone.len(), 27);
    assert!(gone.iter().all(|id| d.node(**id).is_none()));
}

/// A layer keeps its ruler guides above its art: removing the topmost object moves the guides down,
/// and the cache still finds them, and the art left, without a walk.
#[test]
fn remove_many_keeps_the_cache_in_a_layer_with_ruler_guides() {
    let (mut d, ids) = squares(20);
    let layer = d.layers[0].id;
    let guides: Vec<NodeId> = (0..3)
        .map(|k| {
            let g = Node::new(d.alloc_id(), NodeKind::RulerGuide { vertical: k % 2 == 0, pos: k as f64, angle: 0.0, artboard: None });
            d.insert(Some(layer), usize::MAX, g).unwrap()
        })
        .collect();
    d.drop_lookup_cache();
    d.node(ids[0]);
    let walks = tree_walks();
    for id in ids.iter().rev().take(5) {
        d.remove_many(&[*id]).unwrap();
        let rest: Vec<_> = ids[..15].iter().chain(&guides).collect();
        assert_eq!(rest.len(), 18);
        assert!(rest.into_iter().all(|id| d.index_path(*id) == d.walk_index_path(*id) && d.node(*id).is_some_and(|n| n.id == *id)));
    }
    assert!(d.has_lookup_cache());
    // Each pass above walked once per id to compare: 18 ids, 5 passes.
    assert_eq!(tree_walks() - walks, 18 * 5, "only the comparison walks");
}

/// Removing the top objects one at a time keeps the cache only while the removed nodes are less
/// than half of its entries, so it doesn't keep growing stale. A removed layer counts every node in
/// it, its ruler guides included.
#[test]
fn remove_many_lets_the_cache_go_once_half_of_it_is_removed() {
    let (mut d, ids) = squares(100);
    d.drop_lookup_cache();
    d.node(ids[0]);
    // The layer and its 100 squares.
    let entries = 101;
    let mut removed = 0;
    for id in ids.iter().rev() {
        d.remove_many(&[*id]).unwrap();
        removed += 1;
        assert_eq!(d.has_lookup_cache(), removed * 2 < entries, "after {removed} removals");
        if !d.has_lookup_cache() {
            break;
        }
    }
    assert!(removed < ids.len(), "the cache went before the last removal");

    let (mut d, ids) = squares(100);
    let top = d.add_layer(None);
    let guides: Vec<Arc<Node>> = (0..200)
        .map(|k| Arc::new(Node::new(d.alloc_id(), NodeKind::RulerGuide { vertical: false, pos: k as f64, angle: 0.0, artboard: None })))
        .collect();
    d.children_mut(Some(top)).unwrap().extend(guides);
    d.drop_lookup_cache();
    d.node(ids[0]);
    d.remove_many(&[top]).unwrap();
    assert!(!d.has_lookup_cache(), "the removed layer and its 200 guides are most of the cache");
}

#[test]
fn insert_beside_matches_inserting_one_at_a_time() {
    for seed in 1..40 {
        for replace in [false, true] {
            let (mut d, mut ids) = tree(seed);
            let picked = picks(&d, seed);
            // None to three new nodes for each anchor.
            let items: Vec<(NodeId, Vec<Node>)> =
                picked.iter().enumerate().map(|(k, id)| (*id, (0..k % 4).map(|_| square(&mut d)).collect())).collect();
            ids.extend(items.iter().flat_map(|(_, new)| new.iter().map(|n| n.id)));
            let (mut a, mut b) = (d.clone(), d.clone());
            for (id, new) in items.clone() {
                let (parent, at, _) = a.position(id).unwrap();
                let at = if replace {
                    a.remove(id).unwrap();
                    at
                } else {
                    at + 1
                };
                for (k, n) in new.into_iter().enumerate() {
                    a.insert(parent, at + k, n).unwrap();
                }
            }
            b.insert_beside(items, replace).unwrap();
            same(&a, &b, &ids, &format!("seed {seed}, replace {replace}"));
        }
    }
}

#[test]
fn insert_below_matches_inserting_one_at_a_time() {
    for seed in 1..40 {
        let (mut d, mut ids) = tree(seed);
        let picked = picks(&d, seed);
        // None to three new nodes for each anchor.
        let items: Vec<(NodeId, Vec<Node>)> = picked.iter().enumerate().map(|(k, id)| (*id, (0..k % 4).map(|_| square(&mut d)).collect())).collect();
        ids.extend(items.iter().flat_map(|(_, new)| new.iter().map(|n| n.id)));
        let (mut a, mut b) = (d.clone(), d.clone());
        for (id, new) in items.clone() {
            let (parent, at, _) = a.position(id).unwrap();
            for (k, n) in new.into_iter().enumerate() {
                a.insert(parent, at + k, n).unwrap();
            }
        }
        b.insert_below(items).unwrap();
        same(&a, &b, &ids, &format!("seed {seed}"));
    }
}

#[test]
fn wrap_matches_inserting_a_group_and_moving_the_nodes_into_it_one_at_a_time() {
    for seed in 1..40 {
        let (mut d, mut ids) = tree(seed);
        let picked = picks(&d, seed);
        let Some(&last) = picked.last() else { continue };
        let group = d.alloc_id();
        ids.push(group);
        let (mut a, mut b) = (d.clone(), d.clone());
        let (parent, at, _) = a.position(last).unwrap();
        a.insert(parent, at + 1, Node::group(group, vec![])).unwrap();
        for id in &picked {
            a.move_node(*id, Some(group), usize::MAX).unwrap();
        }
        assert_eq!(b.wrap(&picked, |nodes| Node::group(group, nodes)), Ok(group), "seed {seed}");
        same(&a, &b, &ids, &format!("seed {seed}"));
    }
}

/// An id not in the tree, listed twice, or inside another listed node fails with `NoNode`, and the
/// document stays as it was.
#[test]
fn edits_of_many_refuse_missing_repeated_and_nested_ids() {
    let mut d = Document::new(612.0, 792.0);
    let layer = d.layers[0].id;
    let (x, y, z) = (square(&mut d), square(&mut d), square(&mut d));
    let (inner, other) = (y.id, z.id);
    let group = d.alloc_id();
    d.insert(Some(layer), 0, Node::group(group, vec![Arc::new(x), Arc::new(y)])).unwrap();
    d.insert(Some(layer), 1, z).unwrap();
    let saved = serde_json::to_string(&d).ok();
    let missing = NodeId(999_999);
    for (list, bad) in [(vec![other, missing], missing), (vec![other, other], other), (vec![group, inner], inner), (vec![inner, group], inner)] {
        let what = format!("{list:?}");
        let mut b = d.clone();
        assert_eq!(b.remove_many(&list).err(), Some(DocError::NoNode(bad)), "{what}");
        assert_eq!(b.wrap(&list, |nodes| Node::group(NodeId(1_000_000), nodes)).err(), Some(DocError::NoNode(bad)), "{what}");
        for replace in [false, true] {
            let items = list.iter().map(|id| (*id, vec![])).collect();
            assert_eq!(b.insert_beside(items, replace).err(), Some(DocError::NoNode(bad)), "{what}");
        }
        let items = list.iter().map(|id| (*id, vec![])).collect();
        assert_eq!(b.insert_below(items).err(), Some(DocError::NoNode(bad)), "{what}");
        assert_eq!(serde_json::to_string(&b).ok(), saved, "{what}: the document stays as it was");
    }
}

/// The nearest node passing `pred` at or above `id`, as `ancestry` read from the end with `node`
/// for each id finds it.
fn nearest_by_ancestry(d: &Document, id: NodeId, pred: impl Fn(&Node) -> bool) -> Option<*const Node> {
    d.ancestry(id).unwrap_or_default().into_iter().rev().find_map(|a| d.node(a).filter(|n| pred(n))).map(|n| n as *const Node)
}

/// [`Document::nearest_finder`] gives what [`nearest_by_ancestry`] gives for every id, on a clone
/// each, so both start from the same cache.
fn nearest_agrees(d: &Document, ids: &[NodeId], what: &str) {
    type Pred = fn(&Node) -> bool;
    let preds: [(&str, Pred); 5] = [
        ("group", |n| matches!(n.kind, NodeKind::Group { .. })),
        ("layer", |n| n.is_layer()),
        ("any", |_| true),
        ("none", |_| false),
        ("id divisible by 3", |n| n.id.0 % 3 == 0),
    ];
    for (name, pred) in preds {
        let (a, b) = (d.clone(), d.clone());
        let want: Vec<_> = ids.iter().map(|id| nearest_by_ancestry(&a, *id, pred)).collect();
        let mut find = b.nearest_finder();
        let got: Vec<_> = ids.iter().map(|id| find.nearest(*id, pred).map(|n| n as *const Node)).collect();
        assert_eq!(got, want, "{what}: {name}");
    }
}

#[test]
fn nearest_finder_matches_the_ancestry_walk() {
    for seed in 1..30 {
        let (mut d, ids) = tree(seed);
        nearest_agrees(&d, &ids, "no cache");
        d.node(ids[0]);
        nearest_agrees(&d, &ids, "cached");
        // Every path in the first layer shifts: the cache is stale there.
        let extra = d.alloc_id();
        let leaf = Arc::new(Node::path(extra, shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default_art()));
        if let Some(ch) = Arc::make_mut(&mut d.layers[0]).children_mut() {
            ch.insert(0, leaf);
        }
        nearest_agrees(&d, &ids, "a stale cache");
        // A group with the id of a node in the last layer, earlier in tree order than it, put in
        // after the cache was built.
        d.drop_lookup_cache();
        d.node(ids[0]);
        let last = d.layers.len() - 1;
        let dup = d.layers[last].children().and_then(|c| c.last()).map(|n| n.id);
        if let Some(dup) = dup
            && let Some(ch) = Arc::make_mut(&mut d.layers[0]).children_mut()
        {
            ch.insert(0, Arc::new(Node::group(dup, vec![])));
        }
        nearest_agrees(&d, &ids, "a duplicate put in after the cache was built");
        d.drop_lookup_cache();
        nearest_agrees(&d, &ids, "a duplicate, cached afresh");
    }
}

/// An id on the path that an earlier node of another kind also has: the earlier node is the one
/// tested, as `node` gives it.
#[test]
fn nearest_finder_tests_the_first_node_with_a_repeated_id() {
    let mut d = Document::new(612.0, 792.0);
    let layer = d.layers[0].id;
    let leaf = |id: u64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art()));
    d.insert(Some(layer), 0, Node::group(NodeId(500), vec![leaf(501)])).unwrap();
    d.insert(Some(layer), 1, Node::path(NodeId(600), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art())).unwrap();
    // A group that has the path's id, after the path in tree order.
    d.insert(Some(layer), 2, Node::group(NodeId(600), vec![leaf(601)])).unwrap();
    let is_group = |n: &Node| matches!(n.kind, NodeKind::Group { .. });
    for cached in [false, true] {
        d.drop_lookup_cache();
        if cached {
            d.node(layer);
        }
        let mut find = d.nearest_finder();
        assert_eq!(find.nearest(NodeId(501), is_group).map(|n| n.id), Some(NodeId(500)), "cached {cached}");
        assert_eq!(find.nearest(NodeId(601), is_group).map(|n| n.id), None, "cached {cached}: id 600 is the path");
        assert_eq!(find.nearest(NodeId(999_999), is_group).map(|n| n.id), None, "cached {cached}: not in the tree");
    }
}

/// With the cache built, finding the nearest group of every object of a large tree looks no id up
/// and walks the tree no time.
#[test]
fn nearest_finder_reads_one_path_per_object() {
    let mut d = Document::new(612.0, 792.0);
    let layer = d.layers[0].id;
    let mut leaves = vec![];
    for g in 0..2_000 {
        let kids: Vec<Arc<Node>> = (0..3)
            .map(|_| {
                let id = d.alloc_id();
                leaves.push(id);
                Arc::new(Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art()))
            })
            .collect();
        let gid = d.alloc_id();
        d.insert(Some(layer), g, Node::group(gid, kids)).unwrap();
    }
    d.drop_lookup_cache();
    d.node(layer);
    let (lookups, walks) = (path_lookups(), tree_walks());
    let mut find = d.nearest_finder();
    let found = leaves.iter().filter(|id| find.nearest(**id, |n| matches!(n.kind, NodeKind::Group { .. })).is_some()).count();
    assert_eq!(found, leaves.len());
    assert_eq!(path_lookups() - lookups, 0, "lookups by id");
    assert_eq!(tree_walks() - walks, 0, "walks of the tree");
}

/// `Document::node` reads a node from the lookup cache without copying its index path, in nested groups and after
/// objects were removed, and finds what a walk finds: 10,000 objects looked up one at a time copy no path.
#[test]
fn node_lookups_copy_no_index_path() {
    let (mut d, ids) = squares(10_000);
    let layer = d.layers[0].id;
    let mut nested = vec![];
    for g in 0..50 {
        let kids: Vec<Arc<Node>> = (0..4)
            .map(|_| {
                let id = d.alloc_id();
                nested.push(id);
                Arc::new(Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art()))
            })
            .collect();
        let (gid, inner) = (d.alloc_id(), d.alloc_id());
        d.insert(Some(layer), g, Node::group(gid, vec![Arc::new(Node::group(inner, kids))])).unwrap();
    }
    d.remove_many(&ids[..100]).unwrap();
    d.node(layer);
    let copies = path_copies();
    let found = ids[100..].iter().chain(&nested).filter(|id| d.node(**id).is_some_and(|n| n.id == **id)).count();
    assert_eq!(found, ids.len() - 100 + nested.len());
    let beside: Vec<_> = ids[100..].iter().map(|id| d.parent_of(*id)).collect();
    assert_eq!(beside, vec![Some(layer); ids.len() - 100]);
    let nested_in: Vec<_> = nested.iter().map(|id| d.parent_of(*id)).collect();
    assert_eq!(path_copies() - copies, 0, "index paths copied");
    let stepped: Vec<_> = nested.iter().map(|id| d.ancestry(*id).and_then(|up| up.iter().rev().nth(1).copied())).collect();
    assert_eq!(nested_in, stepped);
    assert_eq!((d.parent_of(layer), d.parent_of(ids[0])), (None, None), "a layer and a removed object");
    assert!(ids[..100].iter().all(|id| d.node(*id).is_none()), "removed objects are not found");
    agree(&d, &ids[..200], "after remove_many");
    agree(&d, &nested, "nested");
}

/// The lookup cache gives no parent for an object in more groups than it follows, and [`Document::parent_of`] finds it
/// along the object's index path.
#[test]
fn the_parent_of_a_deeply_nested_object_is_found() {
    let mut d = Document::new(100.0, 100.0);
    let layer = d.layers[0].id;
    let groups: Vec<_> = (0..40).map(|_| d.alloc_id()).collect();
    let leaf = d.alloc_id();
    let path = Node::path(leaf, shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art());
    let nested = groups.iter().rev().fold(path, |inner, id| Node::group(*id, vec![Arc::new(inner)]));
    d.insert(Some(layer), 0, nested).unwrap();
    assert!(d.node(leaf).is_some());
    let around: Vec<_> = groups.iter().copied().chain([leaf]).map(|id| d.parent_of(id)).collect();
    let expected: Vec<_> = [layer].iter().chain(&groups).copied().map(Some).collect();
    assert_eq!(around, expected);
}

/// Copies of one document that each add the same object, as the previews of a drag do from the document at the press,
/// find that object where a walk finds it. The first copy walks the tree once for it and the later copies do not walk,
/// and [`Document::node`] and [`Document::parent_of`] find it without copying an index path.
/// A copy that adds the object elsewhere, adds an object below it, groups it or deletes it, and the document they
/// were copied from, still find what a walk finds. A copy that adds it twice finds one node with its id, and
/// [`Document::nodes_in_order`] finds both.
#[test]
fn copies_that_add_an_object_find_it_without_walking_again() {
    let (mut base, ids) = squares(2_000);
    let layer = base.layers[0].id;
    let added = base.alloc_id();
    let new = || Node::path(added, shapes::rectangle(Rect::new(0.0, 0.0, 2.0, 2.0)), Appearance::default_art());
    base.drop_lookup_cache();
    base.node(layer);
    let walks = tree_walks();
    for copy in 0..20 {
        let mut d = base.clone();
        d.insert(Some(layer), usize::MAX, new()).unwrap();
        let copies = path_copies();
        assert!(d.node(added).is_some_and(|n| n.id == added), "copy {copy}");
        assert_eq!(d.parent_of(added), Some(layer), "copy {copy}");
        assert_eq!(path_copies() - copies, 0, "index paths copied by node or parent_of on copy {copy}");
        assert_eq!(d.index_path(added), Some(vec![0, ids.len()]), "copy {copy}");
        assert_eq!(d.index_paths([added, ids[5]]).get(&added), Some(&vec![0, ids.len()]), "copy {copy}");
        assert_eq!(d.ancestry(added), Some(vec![layer, added]), "copy {copy}");
    }
    assert_eq!(tree_walks() - walks, 1, "walks of the tree for 20 copies");

    // A copy that adds the object twice: lookups give one node with its id, and nodes_in_order,
    // which reads only the table's paths, gives both.
    let mut d = base.clone();
    d.insert(Some(layer), usize::MAX, new()).unwrap();
    d.insert(Some(layer), 3, new()).unwrap();
    agree_except(&d, &[added, ids[3], ids[0]], Some(added), "added twice");
    assert_eq!(d.nodes_in_order([ids[7], added]).iter().map(|n| n.id).collect::<Vec<_>>(), [added, ids[7], added], "added twice");
    let gone = d.index_path(added).unwrap();
    assert_eq!(d.remove(added).unwrap().id, added);
    assert_eq!(d.walk_index_path(added).filter(|p| *p != gone).map(|_| ()), Some(()), "the other one stays");
    assert_eq!(d.layers[0].children().unwrap().len(), ids.len() + 1, "removed one node");

    // The object lower in the layer, with another object below it, and the next copy back at the top.
    let mut d = base.clone();
    d.insert(Some(layer), 10, new()).unwrap();
    agree(&d, &[added, ids[9], ids[10]], "added at 10");
    let below = square(&mut d);
    let below = d.insert(Some(layer), 0, below).unwrap();
    agree(&d, &[added, below, ids[9]], "an object below it");
    let mut d = base.clone();
    d.insert(Some(layer), usize::MAX, new()).unwrap();
    agree(&d, &[added], "back at the top");

    // Grouped with the object below it, then deleted.
    let gid = d.alloc_id();
    let members = vec![d.remove(ids[ids.len() - 1]).unwrap(), d.remove(added).unwrap()];
    d.insert(Some(layer), usize::MAX, Node::group(gid, members)).unwrap();
    assert_eq!(d.index_path(added), Some(vec![0, ids.len() - 1, 1]));
    agree(&d, &[added, gid, ids[ids.len() - 1]], "grouped");
    d.remove(gid).unwrap();
    assert!(d.node(added).is_none() && d.index_path(added).is_none(), "deleted with its group");
    agree(&d, &[added, gid], "deleted");

    // The document the copies came from has no such object, and a copy that adds it again finds it.
    assert!(base.node(added).is_none() && base.index_path(added).is_none() && base.index_paths([added]).is_empty());
    let mut d = base.clone();
    d.insert(Some(layer), usize::MAX, new()).unwrap();
    agree(&d, &[added, ids[0]], "added again");
}

/// Repeated ordered lookups of an added object rebuild the table and then use its cached path.
#[test]
fn ordered_lookups_of_an_added_object_stop_walking() {
    let (mut d, _) = squares(2_000);
    let layer = d.layers[0].id;
    d.drop_lookup_cache();
    d.node(layer);
    let new = square(&mut d);
    let added = d.insert(Some(layer), usize::MAX, new).unwrap();
    assert!(d.node(added).is_some_and(|n| n.id == added));
    let walks = tree_walks();
    for lookup in 0..20 {
        assert_eq!(d.nodes_in_order([added]).iter().map(|n| n.id).collect::<Vec<_>>(), [added], "lookup {lookup}");
    }
    assert!(tree_walks() - walks <= 5, "walks of the tree for 20 ordered lookups");
}

/// [`Document::nodes_present`] gives the nodes that one lookup for each id gives, with and without a
/// cache, and with a cache of the tree as it was before an edit.
#[test]
fn nodes_present_are_those_of_single_lookups() {
    let at = |n: &Node| std::ptr::from_ref(n) as usize;
    for seed in 1..40 {
        let (mut d, ids) = tree(seed);
        for step in ["no cache", "a cache", "after an edit"] {
            if step == "after an edit" {
                let picked = picks(&d, seed);
                let taken = d.remove_many(&picked).unwrap();
                let layer = d.layers[0].id;
                if let Some(n) = taken.last() {
                    d.insert(Some(layer), 0, (**n).clone()).unwrap();
                }
            }
            let mut wanted: IdSet = ids.iter().copied().collect();
            if step == "after an edit" {
                // A lookup after an edit may return either node of an id that two nodes have.
                let mut seen = IdSet::default();
                d.walk(|n| {
                    if !seen.insert(n.id) {
                        wanted.remove(&n.id);
                    }
                });
            }
            let fresh = d.clone();
            fresh.drop_lookup_cache();
            let mut one: Vec<(NodeId, usize)> = wanted.iter().filter_map(|id| fresh.node(*id)).map(|n| (n.id, at(n))).collect();
            let mut many: Vec<(NodeId, usize)> = d.nodes_present(wanted.iter().copied()).into_iter().map(|n| (n.id, at(n))).collect();
            one.sort_unstable();
            many.sort_unstable();
            assert!(!many.is_empty(), "seed {seed}, {step}");
            assert_eq!(many, one, "seed {seed}, {step}");
        }
    }
}

/// Ids that are gone are looked for in one walk of the tree together, and an id that was gone is found
/// again as soon as an insert brings it back.
#[test]
fn many_missing_ids_take_one_walk_and_are_found_when_they_are_back() {
    let (mut d, ids) = squares(2_000);
    let layer = d.layers[0].id;
    d.node(layer);
    let (gone, kept) = ids.split_at(900);
    let taken = d.remove_many(gone).unwrap();
    let found = |d: &Document| {
        let mut found: Vec<NodeId> = d.nodes_present(ids.iter().copied()).iter().map(|n| n.id).collect();
        found.sort_unstable();
        found
    };
    let walks = tree_walks();
    assert_eq!(found(&d), kept);
    let walks = tree_walks() - walks;
    assert!(walks <= 2, "{walks} walks of the tree for {} missing ids", gone.len());
    for n in &taken {
        d.insert(Some(layer), 0, (**n).clone()).unwrap();
    }
    assert_eq!(found(&d), ids);
    agree(&d, &[ids[0], ids[700], ids[899], ids[900]], "back in the tree");
    // A list of no ids builds no cache.
    d.drop_lookup_cache();
    let walks = tree_walks();
    assert!(d.nodes_present([]).is_empty());
    assert_eq!(tree_walks(), walks);
    assert_eq!(d.nodes_present([ids[5]]).len(), 1);
    assert!(tree_walks() > walks);
}
