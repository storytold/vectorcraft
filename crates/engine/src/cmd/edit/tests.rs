//! Cut with direct-selected anchors removes the objects selected whole and the paths it empties
//! through one [`Beside`](super::super::pathops::Beside), and leaves the document, the selection,
//! the clipboard and the undo history exactly as removing each of them on its own does.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId, NodeKind, tree_walks};

use super::*;
use crate::tests_large_edits::{session, square};

include!("../../tests/support/cmd/edit/tests.rs");

/// Cut's removal with every root selected whole or emptied taken out by its own
/// [`Document::remove`], and its compound path removed right after when that left it empty. The
/// tests compare [`cut_direct_selection`] with it.
fn cut_one_at_a_time(s: &mut Session, roots: &[NodeId]) -> Result<Value> {
    let st = s.doc()?;
    let sel = st.selection.clone();
    s.edit("Cut", |d, selection| {
        let gone = selection.guides.clone();
        d.retain_guides(selection, |g| !g.id.is_some_and(|id| gone.contains(&id)));
        let mut survivors = vec![];
        let mut pieces = super::super::pathops::Beside::replacing(d, roots);
        for id in roots {
            let Some(node) = d.node(*id) else { continue };
            let has_direct = sel.anchors.contains_key(id) || sel.segments.contains_key(id);
            if !has_direct || node.path_data().is_none() {
                remove_one(d, *id)?;
                continue;
            }
            let original = super::super::path::deletion_source(d, *id)?;
            let seg_refs = sel.segments.get(id);
            let anchor_refs = sel.anchors.get(id);
            let mut subpaths = Vec::new();
            let owned = std::mem::take(&mut super::super::path::path_mut(d, *id)?.subpaths);
            for (si, sp) in owned.into_iter().enumerate() {
                let cuts = super::super::clipboard::subpath_selected_segments(&sp, si, seg_refs, anchor_refs);
                if cuts.is_empty() {
                    subpaths.push(sp);
                } else if seg_refs.is_some_and(|segments| !segments.is_empty()) {
                    subpaths.extend(super::super::path::without_segments(sp, &cuts));
                } else {
                    let gone: BTreeSet<usize> = anchor_refs.into_iter().flat_map(|refs| super::super::path::subpath_refs(refs, si)).collect();
                    subpaths.extend(super::super::path::without_anchors(sp, &gone));
                }
            }
            subpaths.retain(|sp| sp.anchors.len() >= 2);
            if subpaths.is_empty() {
                remove_one(d, *id)?;
            } else {
                survivors.extend(super::super::path::replace_deleted_pieces(d, &mut pieces, original, subpaths)?);
            }
        }
        pieces.finish(d)?;
        selection.set(survivors);
        selection.anchors.clear();
        selection.segments.clear();
        Ok(())
    })?;
    ok()
}

/// Removes object `id`, and the compound path that held it when it was the compound's last member.
fn remove_one(d: &mut Document, id: NodeId) -> Result<()> {
    let parent = d.parent_of(id).filter(|p| matches!(d.node(*p).map(|n| &n.kind), Some(NodeKind::Compound { .. })));
    d.remove(id)?;
    if let Some(p) = parent
        && d.node(p).is_some_and(|n| n.children().is_some_and(|c| c.is_empty()))
    {
        d.remove(p)?;
    }
    Ok(())
}

/// Cut as `edit.cut` runs it for a direct selection, with [`cut_one_at_a_time`] in place of
/// [`cut_direct_selection`].
fn reference_cut(s: &mut Session) {
    let (direct, roots) = copy_cut_targets(s).unwrap();
    assert!(direct, "the selection is a direct selection");
    copy(s, &json!({})).unwrap();
    cut_one_at_a_time(s, &roots).unwrap();
}

/// The ids of every node of the document, depth first, with the depth of each.
fn tree(d: &Document) -> Vec<(usize, NodeId)> {
    fn walk(n: &vectorcraft_doc::Node, depth: usize, out: &mut Vec<(usize, NodeId)>) {
        out.push((depth, n.id));
        for c in n.children().into_iter().flatten() {
            walk(c, depth + 1, out);
        }
    }
    let mut out = vec![];
    for l in &d.layers {
        walk(l, 0, &mut out);
    }
    out
}

/// Whether `a` and `b` hold the same document, selection, clipboard and number of undo and redo
/// steps.
fn assert_same(a: &Session, b: &Session, when: &str) {
    let (x, y) = (a.doc().unwrap(), b.doc().unwrap());
    assert_eq!(tree(&x.doc), tree(&y.doc), "{when}: the tree");
    // `file.new` stamps each document with the second it was made, and the two can be a second apart.
    let unstamped = |d: &Document| {
        let mut d = d.clone();
        d.metadata.created = None;
        d
    };
    assert!(unstamped(&x.doc) == unstamped(&y.doc), "{when}: the document");
    assert_eq!(x.selection, y.selection, "{when}: the selection");
    // Each session's document has its own uid; the clipboard names the one it came from.
    assert_eq!(a.clipboard.source_doc.is_some(), b.clipboard.source_doc.is_some(), "{when}: the clipboard's source");
    let unsourced = |c: &Clipboard| Clipboard { source_doc: None, ..c.clone() };
    assert!(unsourced(&a.clipboard) == unsourced(&b.clipboard), "{when}: the clipboard");
    assert_eq!(x.history.undo.len(), y.history.undo.len(), "{when}: the undo steps");
    assert_eq!(x.history.redo.len(), y.history.redo.len(), "{when}: the redo steps");
}

/// Runs `edit.cut` on one session that `make` builds and [`reference_cut`] on another, and checks
/// that both hold the same after the Cut, after Undo and after Redo. Returns the first session after
/// the Cut.
fn same_as_one_at_a_time(make: impl Fn() -> Session) -> Session {
    let (mut a, mut b) = (make(), make());
    let before = a.doc().unwrap().doc.clone();
    assert_same(&a, &b, "before");
    run(&mut a, "edit.cut", json!({}));
    reference_cut(&mut b);
    assert_same(&a, &b, "Cut");
    let after = a.doc().unwrap().doc.clone();
    run(&mut a, "edit.undo", json!({}));
    run(&mut b, "edit.undo", json!({}));
    assert_same(&a, &b, "Undo");
    assert!(*a.doc().unwrap().doc == *before, "Undo gives back the document");
    run(&mut a, "edit.redo", json!({}));
    run(&mut b, "edit.redo", json!({}));
    assert_same(&a, &b, "Redo");
    assert!(*a.doc().unwrap().doc == *after, "Redo gives back the Cut");
    run(&mut a, "edit.undo", json!({}));
    run(&mut a, "edit.redo", json!({}));
    a
}

/// Anchors 0 to 2 of a square: Cut leaves it no segment, so it is removed.
fn three_anchors() -> Value {
    json!([[0, 0], [0, 1], [0, 2]])
}

/// The compound path whose members are cut one whole and one emptied goes with them; the other
/// compound path keeps its one member left, as a compound path.
#[test]
fn cut_removes_a_compound_whose_members_all_go_and_keeps_one_with_one_member_left() {
    let make = || {
        let mut s = new_doc();
        let first = [(); 2].map(|()| rect(&mut s));
        let (gone, gone_members) = compound(&mut s, &first);
        let second = [(); 3].map(|()| rect(&mut s));
        let (kept, kept_members) = compound(&mut s, &second);
        let other = rect(&mut s);
        select_direct(
            &mut s,
            &[gone_members[0], kept_members[0]],
            &[(gone_members[1], three_anchors()), (kept_members[1], three_anchors()), (other, two_anchors())],
        );
        (s, gone, kept, kept_members[2], other)
    };
    let s = same_as_one_at_a_time(|| make().0);
    let (_, gone, kept, left, other) = make();
    let d = &s.doc().unwrap().doc;
    assert!(d.node(gone).is_none(), "the compound path whose members all went is removed");
    let kept = d.node(kept).expect("the compound path with a member left stays");
    assert!(matches!(kept.kind, NodeKind::Compound { .. }));
    assert_eq!(kept.children().unwrap().iter().map(|m| m.id).collect::<Vec<_>>(), [left]);
    assert_eq!(s.doc().unwrap().selection.objects, [other], "the cut square's other sides stay selected");
}

/// Objects inside two groups and on the layer, removed whole, emptied or cut apart between kept
/// siblings, keep the order and ids that removing them one at a time leaves.
#[test]
fn cut_inside_groups_keeps_the_order_and_ids_of_removing_one_at_a_time() {
    let make = || {
        let mut s = new_doc();
        let a = [(); 4].map(|()| rect(&mut s));
        run(&mut s, "select.set", json!({"ids": a.iter().map(|id| id.0).collect::<Vec<_>>()}));
        run(&mut s, "object.group", json!({}));
        let b = [(); 4].map(|()| rect(&mut s));
        run(&mut s, "select.set", json!({"ids": b.iter().map(|id| id.0).collect::<Vec<_>>()}));
        run(&mut s, "object.group", json!({}));
        let c = [(); 4].map(|()| rect(&mut s));
        select_direct(
            &mut s,
            &[a[0], a[2], b[3], c[1]],
            &[(a[1], two_anchors()), (b[0], three_anchors()), (b[2], two_anchors()), (c[3], three_anchors())],
        );
        s
    };
    let s = same_as_one_at_a_time(make);
    assert_eq!(s.doc().unwrap().selection.objects.len(), 2, "the two squares cut apart stay selected");
}

/// Selected ruler guides go with the objects, in the Cut's undo step.
#[test]
fn cut_removes_the_selected_guides_with_the_objects() {
    let make = || {
        let mut s = new_doc();
        let [a, b, c] = [(); 3].map(|()| rect(&mut s));
        run(&mut s, "guide.add", json!({"vertical": true, "pos": 30}));
        run(&mut s, "guide.add", json!({"vertical": false, "pos": 40}));
        select_direct(&mut s, &[a, c], &[(b, two_anchors())]);
        run(&mut s, "guide.select", json!({"indexes": [1], "toggle": true}));
        s
    };
    let s = same_as_one_at_a_time(make);
    assert_eq!(s.doc().unwrap().doc.ruler_guides().len(), 1, "the selected guide is removed");
    assert_eq!(s.clipboard.guides.len(), 1, "the selected guide is on the clipboard");
}

/// Roots that are not separate (one inside another) are removed one at a time, as before.
#[test]
fn cut_of_roots_inside_another_root_matches_removing_one_at_a_time() {
    let make = || {
        let mut s = new_doc();
        let a = [(); 3].map(|()| rect(&mut s));
        run(&mut s, "select.set", json!({"ids": a.iter().map(|id| id.0).collect::<Vec<_>>()}));
        let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
        let b = rect(&mut s);
        select_direct(&mut s, &[group, b], &[(a[1], two_anchors())]);
        (s, vec![a[1], group, b])
    };
    let (mut x, roots) = make();
    let (mut y, _) = make();
    copy(&mut x, &json!({})).unwrap();
    copy(&mut y, &json!({})).unwrap();
    cut_direct_selection(&mut x, &roots).unwrap();
    cut_one_at_a_time(&mut y, &roots).unwrap();
    assert_same(&x, &y, "Cut");
}

/// One layer of 10,000 squares with every fifth of the first 10,000 selected whole (2,000) and
/// anchors 0 and 1 of the square after them picked.
fn many() -> Session {
    let mut s = session(10_001, square);
    let ids = crate::tests_large_edits::layer(&s, 0);
    let whole: Vec<NodeId> = ids.iter().take(10_000).step_by(5).copied().collect();
    select_direct(&mut s, &whole, &[(ids[10_000], two_anchors())]);
    s
}

/// The tree walks [`tree_walks`] counts while `f` runs on `s`.
fn walks(s: &mut Session, f: impl FnOnce(&mut Session)) -> u64 {
    let before = tree_walks();
    f(s);
    tree_walks() - before
}

/// Cut of 2,000 objects selected whole among 10,000, with a direct selection, walks the document's
/// tree a few times, where removing them one at a time walks it several times for each object.
#[test]
fn direct_selection_cut_of_2000_of_10000_objects_takes_few_tree_walks() {
    let s = same_as_one_at_a_time(many);
    assert_eq!(crate::tests_large_edits::layer(&s, 0).len(), 8_001);
    let (mut a, mut b) = (many(), many());
    let batched = walks(&mut a, |s| {
        run(s, "edit.cut", json!({}));
    });
    let one_at_a_time = walks(&mut b, reference_cut);
    println!("tree walks: Cut {batched}, one at a time {one_at_a_time}");
    assert!(batched <= 64, "Cut walked the document's tree {batched} times");
    assert!(one_at_a_time >= 4 * batched.max(1), "one at a time walked it {one_at_a_time} times, Cut {batched}");
}

/// This thread's CPU time, where the system reports it (`/proc/thread-self/schedstat` on Linux).
fn cpu_time() -> Option<Duration> {
    let stat = std::fs::read_to_string("/proc/thread-self/schedstat").ok()?;
    stat.split_whitespace().next()?.parse().ok().map(Duration::from_nanos)
}

/// The middle of `v`.
fn median(mut v: Vec<Duration>) -> Duration {
    v.sort_unstable();
    v[v.len() / 2]
}

/// Times Cut of [`many`] and [`reference_cut`] seven times each, in turn, and prints every run's
/// CPU and wall-clock time with the medians. Run it with
/// `cargo test --release -p vectorcraft-engine --lib -- --ignored --nocapture direct_selection_cut_timing`.
#[test]
#[ignore = "timing; prints the numbers"]
fn direct_selection_cut_timing() {
    let mut runs: [(Vec<Duration>, Vec<Duration>); 2] = Default::default();
    for round in 0..7 {
        for (k, (cpu, wall)) in runs.iter_mut().enumerate() {
            let mut s = many();
            let (c0, w0) = (cpu_time(), Instant::now());
            if k == 0 {
                reference_cut(&mut s);
            } else {
                run(&mut s, "edit.cut", json!({}));
            }
            let w = w0.elapsed();
            let c = c0.zip(cpu_time()).map(|(a, b)| b.saturating_sub(a)).unwrap_or(w);
            println!("round {round} {}: cpu {c:?}, wall {w:?}", ["one at a time", "Cut"][k]);
            cpu.push(c);
            wall.push(w);
        }
    }
    for (k, (cpu, wall)) in runs.into_iter().enumerate() {
        println!("median {}: cpu {:?}, wall {:?}", ["one at a time", "Cut"][k], median(cpu), median(wall));
    }
}

/// Finding the selected roots (for the menus, for Move and its siblings, for Copy and Cut, and
/// inside an isolated group) walks the tree once for the paint order and the roots together, in
/// paint order whatever order the objects were selected in.
#[test]
fn finding_the_selected_roots_walks_the_tree_once() {
    let mut s = session(2_000, square);
    let all = crate::tests_large_edits::layer(&s, 0);
    let reversed: Vec<u64> = all.iter().rev().map(|id| id.0).collect();
    s.execute("select.set", &json!({"ids": reversed})).unwrap();
    type Find = fn(&Session) -> Vec<NodeId>;
    let finds: [(&str, Find); 3] = [
        ("the selected roots", |s| selected_roots(s).unwrap()),
        ("the roots to transform", |s| selected_roots_to_transform(s).unwrap()),
        ("Copy's targets", |s| copy_cut_targets(s).unwrap().1),
    ];
    for (what, find) in finds {
        let walks = tree_walks();
        assert!(find(&s) == all, "{what} in paint order");
        assert_eq!(tree_walks() - walks, 1, "finding {what} walked the tree {} times", tree_walks() - walks);
    }
    s.execute("object.group", &json!({})).unwrap();
    let group = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
    s.execute("select.set", &json!({"ids": reversed})).unwrap();
    // The first call also builds the lookup cache that the isolation check reads.
    assert!(selected_roots_inside(&s, group, false).unwrap() == all, "the roots inside the group in paint order");
    let walks = tree_walks();
    assert!(selected_roots_inside(&s, group, false).unwrap() == all);
    assert_eq!(tree_walks() - walks, 1, "finding the roots inside the group walked the tree {} times", tree_walks() - walks);
}

/// The selected roots are found once for a document version and its selected objects, however many enabled checks
/// read them, and found again after the selection changes, after an edit, and for another selection.
#[test]
fn selected_roots_are_found_once_for_each_document_and_selection() {
    let mut s = session(30, square);
    let all = selected_roots(&s).unwrap();
    assert_eq!(all.len(), 30);
    let before = roots_found();
    for _ in 0..20 {
        assert_eq!(selected_roots(&s).unwrap(), all);
    }
    assert_eq!(roots_found() - before, 0, "reading the same selection again finds nothing");
    s.execute("select.set", &json!({"ids": [all[3].0, all[7].0]})).unwrap();
    assert_eq!(selected_roots(&s).unwrap(), vec![all[3], all[7]]);
    assert_eq!(roots_found() - before, 1, "a new selection is found once");
    s.execute("object.group", &json!({})).unwrap();
    let grouped = selected_roots(&s).unwrap();
    assert_eq!(grouped.len(), 1, "the group is the one root: {grouped:?}");
    assert_ne!(grouped, vec![all[3], all[7]]);
    selected_roots(&s).unwrap();
    assert_eq!(roots_found() - before, 2, "an edit finds the roots once again");
}

/// Clear removes a compound path whose members are cleared paths and a compound path the clear
/// empties, whichever order the ids come in, and the tracing guard's set counts both as deleted.
#[test]
fn clear_removes_a_compound_path_emptied_through_an_emptied_inner_one() {
    for reversed in [false, true] {
        let mut s = new_doc();
        let outer_paths = [(); 2].map(|()| rect(&mut s));
        let (outer, outer_members) = compound(&mut s, &outer_paths);
        let inner_paths = [(); 2].map(|()| rect(&mut s));
        let (inner, inner_members) = compound(&mut s, &inner_paths);
        s.edit("Nest", |d, _| {
            let taken = d.remove_many(&[inner])?;
            d.insert(Some(outer), 1, (*taken[0]).clone())?;
            Ok(())
        })
        .unwrap();
        let mut ids: Vec<NodeId> = outer_members.iter().chain(&inner_members).copied().collect();
        if reversed {
            ids.reverse();
        }
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.parent_of(inner), Some(outer), "the inner compound path is a member of the outer one");
        let want: Vec<NodeId> = BTreeSet::from([outer, inner]).into_iter().collect();
        assert_eq!(emptied_compounds(d, &ids), want, "reversed: {reversed}");
        run(&mut s, "edit.clear", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}));
        let d = &s.doc().unwrap().doc;
        assert!(d.node(inner).is_none(), "the emptied inner compound path goes (reversed: {reversed})");
        assert!(d.node(outer).is_none(), "the outer compound path it leaves empty goes too (reversed: {reversed})");
    }
}

/// A paste warns only when its offset exceeds the tolerance for its art. A pixel-aligned object
/// anywhere in the paste allows up to half a point on each axis.
#[test]
fn pasted_art_counts_as_centered_off_the_point_only_on_the_pixel_grid() {
    let mut s = new_doc();
    let plain = rect(&mut s);
    let aligned = rect(&mut s);
    run(&mut s, "object.setPixelAligned", json!({"ids": [aligned.0], "on": true}));
    let d = &s.doc().unwrap().doc;
    for (off, with_aligned_art, without_aligned_art) in
        [((0.0, 0.0), true, true), ((0.5, -0.5), true, false), ((-0.25, 0.0), true, false), ((0.6, 0.0), false, false), ((0.0, -0.6), false, false)]
    {
        assert_eq!(is_centered(d, &[plain], off.into()), without_aligned_art, "{off:?}");
        assert_eq!(is_centered(d, &[plain, aligned], off.into()), with_aligned_art, "{off:?}");
    }
}

/// A paste that lands beside its center is made again, moved by as much, and the closer of the two places is kept. What
/// is still off gives the warning. Art that is wholly on the pixel grid stays within half a point after one paste, and
/// other art with pixel-aligned art in it is corrected. Each case is one undo step and leaves no object of a paste that
/// was taken back.
#[test]
fn centered_paste_keeps_the_best_placement_in_one_undo_step() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;

    enum Art {
        Plain,
        Mixed,
        Grouped,
        Aligned,
    }
    use Art::{Aligned, Grouped, Mixed, Plain};

    let center = Point::new(100.6, 100.0);
    let horizontal = |x| Vec2::new(x, 0.0);
    for (name, art, initial, corrected, expected_calls, warns) in [
        ("closer", Plain, horizontal(4.0), horizontal(2.0), 2, true),
        ("no closer", Plain, horizontal(4.0), horizontal(6.0), 3, true),
        ("on point", Plain, horizontal(4.0), Vec2::ZERO, 2, false),
        ("mixed", Mixed, horizontal(0.4), Vec2::ZERO, 2, false),
        ("mixed group", Grouped, horizontal(0.4), Vec2::ZERO, 2, false),
        ("pixel-aligned", Aligned, horizontal(0.4), Vec2::ZERO, 1, false),
        ("mixed on both axes", Mixed, horizontal(0.51), Vec2::new(0.4, 0.4), 2, false),
    ] {
        let mut s = new_doc();
        let st = s.doc().unwrap();
        let (before, steps) = (st.doc.clone(), st.history.undo.len());
        let layer = before.layers[0].id;
        let calls = Cell::new(0);
        // The objects land at the initial offset, then at the corrected offset when moved.
        let put = |d: &mut Document, sel: &mut Selection, by: Vec2| -> Result<Pasted> {
            calls.set(calls.get() + 1);
            let offset = if calls.get() == 2 {
                assert!(within(by + initial, ON_POINT), "{name}: correction {by:?}");
                corrected
            } else {
                assert_eq!(by, Vec2::ZERO, "{name}");
                initial
            };
            let mut rectangle = |at: Point, half: f64, aligned: bool| {
                let bounds = Rect::new(at.x - half, at.y - half, at.x + half, at.y + half);
                let mut n = Node::path(d.alloc_id(), shapes::rectangle(bounds), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
                n.extras_mut().pixel_aligned = aligned;
                n
            };
            let outer = rectangle(center + offset, 20.0, matches!(art, Aligned));
            let inner_at = Point::new(101.0, 100.0);
            let nodes = match art {
                Plain | Aligned => vec![outer],
                Mixed => vec![outer, rectangle(inner_at, 2.0, true)],
                Grouped => {
                    let inner = rectangle(inner_at, 2.0, true);
                    vec![Node::group(d.alloc_id(), vec![Arc::new(outer), Arc::new(inner)])]
                }
            };
            let ids = nodes.into_iter().enumerate().map(|(i, n)| d.insert(Some(layer), i, n)).collect::<std::result::Result<Vec<_>, _>>()?;
            sel.set(ids.iter().copied());
            Ok((ids, Default::default(), vec![], None))
        };
        let (ids, imported, _, _) = run_paste(&mut s, PasteMode::Offset, Some(center), put).unwrap();
        assert_eq!(calls.get(), expected_calls, "{name}");
        assert_eq!(imported.warnings, if warns { vec![PASTE_NOT_CENTERED] } else { vec![] }, "{name}");
        let st = s.doc().unwrap();
        let placed = super::super::clipboard::placed_bounds(&st.doc, &ids, false).unwrap().center();
        let expected = if expected_calls == 2 { corrected } else { initial };
        assert!(within(placed - (center + expected), ON_POINT), "{name}: {placed:?}");
        let roots: Vec<_> = st.doc.children(Some(layer)).unwrap().iter().map(|n| n.id).collect();
        assert_eq!(roots, ids, "{name}");
        let added = match art {
            Plain | Aligned => 1,
            Mixed => 2,
            Grouped => 3,
        };
        assert_eq!(st.doc.node_count(), before.node_count() + added, "{name}");
        assert_eq!(st.history.undo.len(), steps + 1, "{name}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc, before, "{name}");
    }
}

/// A new document with the pixel-aligned symbols "Dot" and "Px", each made of a square, and the ids of their instances.
fn aligned_symbols() -> (Session, [NodeId; 2]) {
    let mut s = new_doc();
    let ids = ["Dot", "Px"].map(|name| {
        let art = rect(&mut s);
        NodeId(run(&mut s, "symbol.new", json!({"name": name, "ids": [art.0], "alignToPixelGrid": true}))["id"].as_u64().unwrap())
    });
    (s, ids)
}

/// In the art of a pixel-aligned symbol being edited, the pixel grid moves paths, and a path stays beside its center after
/// one paste. The grid moves neither type nor instances there. They are moved onto their center when they land less than
/// half a point beside it, and give the warning when they stay there.
#[test]
fn a_centered_paste_corrects_type_and_instances_in_the_art_of_a_pixel_aligned_symbol() {
    let (mut s, [dot, px]) = aligned_symbols();
    let path = rect(&mut s);
    let text = NodeId(run(&mut s, "text.create", json!({"x": 50, "y": 50, "text": "word", "size": 12}))["id"].as_u64().unwrap());
    let copied = s.doc().unwrap().doc.clone();
    run(&mut s, "symbol.edit", json!({"id": px.0}));
    let layer = s.doc().unwrap().doc.symbol_edit.as_ref().unwrap().layer;
    let (center, beside) = (Point::new(100.0, 100.0), Vec2::new(0.4, 0.0));
    for (name, id, follows, expected_calls, expected_off) in [
        ("path", path, true, 1, Vec2::new(0.5, 0.5)),
        ("type", text, true, 2, Vec2::ZERO),
        ("instance", dot, true, 2, Vec2::ZERO),
        ("type that stays", text, false, 3, beside),
    ] {
        let steps = s.doc().unwrap().history.undo.len();
        let from = super::super::clipboard::placed_bounds(&copied, &[id], false).unwrap().center();
        let calls = Cell::new(0);
        // The object lands beside the center, and the correction moves it when it follows.
        let put = |d: &mut Document, sel: &mut Selection, by: Vec2| -> Result<Pasted> {
            calls.set(calls.get() + 1);
            let mut n = d.reid(copied.node(id).unwrap());
            let moved = if follows { by } else { Vec2::ZERO };
            n.transform(Affine::translate(center - from + beside + moved), false);
            let id = d.insert(Some(layer), usize::MAX, n)?;
            sel.set([id]);
            Ok((vec![id], Default::default(), vec![], None))
        };
        let (ids, imported, _, _) = run_paste(&mut s, PasteMode::Offset, Some(center), put).unwrap();
        assert_eq!(calls.get(), expected_calls, "{name}");
        assert_eq!(imported.warnings, if follows { vec![] } else { vec![PASTE_NOT_CENTERED] }, "{name}");
        let st = s.doc().unwrap();
        let off = super::super::clipboard::placed_bounds(&st.doc, &ids, false).unwrap().center() - center;
        assert!(within(off - expected_off, ON_POINT), "{name}: {off:?}");
        assert_eq!(st.history.undo.len(), steps + 1, "{name}");
    }
}

/// Only a paste that is refused for the coordinate limit is made again at another place. When its objects are past the
/// limit and it is refused for another reason, it is tried once, and the document stays as it was.
#[test]
fn a_centered_paste_refused_for_another_reason_is_not_moved() {
    let (mut s, [_, px]) = aligned_symbols();
    let copied = s.doc().unwrap().doc.clone();
    run(&mut s, "symbol.edit", json!({"id": px.0}));
    let st = s.doc().unwrap();
    let (before, steps) = (st.doc.clone(), st.history.undo.len());
    let (layer, limit) = (before.symbol_edit.as_ref().unwrap().layer, before.coord_limit());
    let calls = Cell::new(0);
    // An instance of the symbol in its own art.
    let put = |d: &mut Document, sel: &mut Selection, by: Vec2| -> Result<Pasted> {
        calls.set(calls.get() + 1);
        let mut n = d.reid(copied.node(px).unwrap());
        n.transform(Affine::translate(by + Vec2::new(limit, 0.0)), false);
        let id = d.insert(Some(layer), usize::MAX, n)?;
        sel.set([id]);
        Ok((vec![id], Default::default(), vec![], None))
    };
    let Err(e) = run_paste(&mut s, PasteMode::Offset, Some(Point::new(limit, 0.0)), put) else { panic!("the symbol holds itself") };
    assert!(e.to_string().contains("can't hold an instance of itself"), "{e}");
    assert_eq!(calls.get(), 1);
    let st = s.doc().unwrap();
    assert_eq!(st.doc, before);
    assert_eq!(st.history.undo.len(), steps);
}

/// Pasted objects go onto the canvas together with their guides, as near to the point as they can. An object as wide as the
/// canvas fits at one place, also with a guide on its edge, and so do guides as far apart. Anything wider fits nowhere. A
/// guide at an angle moves the objects along both axes, and they stay on the canvas then.
#[test]
fn pasted_objects_go_onto_the_canvas_with_their_guides() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::Guide;

    let limit = Document::new(400.0, 300.0).coord_limit();
    let moved_near = |off: Vec2, bounds: Rect, guides: &[Guide]| {
        let mut d = Document::new(400.0, 300.0);
        let (layer, id) = (d.layers[0].id, d.alloc_id());
        d.insert(Some(layer), 0, Node::path(id, shapes::rectangle(bounds), Default::default())).unwrap();
        let ids: Vec<_> = guides.iter().map(|guide| d.add_ruler_guide(guide)).collect();
        let by = fitting_move(&d, &[id], &ids, off, false)?;
        // Without the pixel grid there is one move to try.
        assert_eq!(fitting_moves(&d, &[id], &ids, off), [by]);
        let farthest = guides.iter().map(|guide| (guide.pos + guide.normal().dot(by)).abs()).fold(0.0, f64::max);
        assert!(d.canvas.contains_rect(bounds + by) && farthest <= limit, "{by:?} takes {bounds:?} or {guides:?} past the limit");
        Some(by)
    };
    let moved = |bounds: Rect, guides: &[Guide]| moved_near(Vec2::ZERO, bounds, guides);
    let (near, far) = (100.0 - limit, 100.0 + limit);
    let small = Rect::new(0.0, 0.0, 20.0, 20.0);
    let (wide, tall) = (Rect::new(near, 0.0, far, 20.0), Rect::new(0.0, near, 20.0, far));
    let upside_down = Guide { angle: 180.0, ..Guide::new(false, -far) };
    for (bounds, guides, by) in [
        (wide, vec![], Vec2::new(-100.0, 0.0)),
        (wide, vec![Guide::new(true, far)], Vec2::new(-100.0, 0.0)),
        (small, vec![Guide::new(true, near), Guide::new(true, far)], Vec2::new(-100.0, 0.0)),
        (tall, vec![Guide::new(false, near)], Vec2::new(0.0, -100.0)),
        (tall, vec![upside_down], Vec2::new(0.0, -100.0)),
    ] {
        let to = moved(bounds, &guides).unwrap_or_else(|| panic!("{bounds:?} with {guides:?} fits nowhere"));
        assert!(within(to - by, 1e-6), "{bounds:?} with {guides:?}: {to:?}");
    }
    assert_eq!(moved(Rect::new(near, 0.0, far + 1.0, 20.0), &[]), None);
    assert_eq!(moved(small, &[Guide::new(true, near), Guide::new(true, far + 1.0)]), None);

    // The guide runs down to the right, 1000 pt too far down to the left. The square is in the lower right corner, where it
    // can only go up to take the guide onto the canvas, as an object as wide as the canvas can anywhere.
    let slanted = |angle: f64, pos: f64| Guide { angle, ..Guide::new(false, pos) };
    let corner = Rect::new(limit - 10.0, limit - 10.0, limit + 10.0, limit + 10.0);
    for (bounds, left) in [(corner, 10.0), (wide, 100.0)] {
        let by = moved(bounds, &[slanted(-45.0, limit + 1000.0)]).unwrap();
        assert!(within(by - Vec2::new(-left, -left - 1000.0 * 2f64.sqrt()), 0.01), "{bounds:?}: {by:?}");
    }
    // The steeper the guide, the further up that object goes.
    let (sin, cos) = 89f64.to_radians().sin_cos();
    let by = moved(wide, &[slanted(89.0, limit + 200.0)]).unwrap();
    assert!(within(by - Vec2::new(-100.0, (100.0 * sin - 200.0 - ON_POINT) / cos), 0.01), "{by:?}");
    // Two guides on the edge of the canvas that cross where they are keep an object that fits there from a point far away.
    let crossing = [slanted(-140.0, -limit), slanted(92.0, limit)];
    let by = moved_near(Vec2::new(2_480_000.0, 1_000_000.0), Rect::new(-3_980_000.0, 1_799_990.0, 3_820_000.0, 1_800_010.0), &crossing).unwrap();
    assert!(within(by, 0.01), "{by:?}");
    // Parallel guides that fit with half a thousandth of a point to spare, and some that are a point too far apart.
    assert!(moved(small, &[slanted(-45.0, limit + 1000.0), slanted(-45.0, 1000.0005 - limit)]).is_some());
    assert_eq!(moved(small, &[slanted(-45.0, limit + 1000.0), slanted(-45.0, 999.0 - limit)]), None);
    // An object as large as the canvas can't go up for a guide.
    assert_eq!(moved(Rect::new(near, near, far, far), &[slanted(-45.0, limit + 1.0)]), None);
}

/// A pasted object that the pixel grid moves can go up to a point past the limit, where the grid brings it back. What goes
/// with it stays within the limit: a guide, and an object that the grid leaves where it is.
#[test]
fn a_pasted_object_goes_as_far_past_the_limit_as_the_pixel_grid_brings_it_back() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::Guide;

    let limit = Document::new(400.0, 300.0).coord_limit();
    // Whether the grid moves the object, how much further from its left side to the other object's or the guide's right
    // side it is than the canvas is wide, how far left the point to be near to is, and whether both fit.
    for (aligned, past, left, fits) in [
        (true, 0.25, 0.0, true),
        (true, 1.5, 0.0, false),
        (false, 0.25, 0.0, false),
        // With room for a part of its margin only, the object gets all of that room.
        (true, -0.5, 5.0 * limit, true),
    ] {
        for with_guide in [true, false] {
            let case = format!("aligned {aligned}, {past} past the width, {left} to the left, with a guide {with_guide}");
            let mut d = Document::new(400.0, 300.0);
            let layer = d.layers[0].id;
            let add = |d: &mut Document, x: f64, aligned: bool| {
                let mut object = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0)), Default::default());
                object.extras_mut().pixel_aligned = aligned;
                d.insert(Some(layer), 0, object).unwrap()
            };
            let far = 100.0 + 2.0 * limit + past;
            let mut ids = vec![add(&mut d, 100.0, aligned)];
            let mut guides = vec![];
            if with_guide {
                guides.push(d.add_ruler_guide(&Guide::new(true, far)));
            } else {
                ids.push(add(&mut d, far - 20.0, false));
            }
            // Where the right side goes: to the limit, as far right as it can.
            let end = fitting_move(&d, &ids, &guides, Vec2::new(-left, 0.0), false).map(|by| (far + by.x, by.y));
            let at_the_limit = end.map(|(x, down)| x <= limit && x > limit - 1e-3 && down == 0.0);
            assert_eq!(at_the_limit, fits.then_some(true), "{case}: {end:?}");
        }
    }
}
