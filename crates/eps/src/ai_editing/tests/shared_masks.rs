//! What is done to a document before it is written, with opacity masks that objects share.

use vectorcraft_doc::shared_mask_art::{LEVELS, nested, pair, read_each, rows, shared_levels};

use super::*;

/// A path 10 pt wide and high, stroked 2 pt, with a Transform effect.
fn bent(doc: &mut Document) -> Node {
    let paint = Paint::solid(Color::BLACK);
    let mut n = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(paint.clone(), paint, 2.0));
    n.appearance.effects.push(fx("distort.transform", serde_json::json!({"moveH": 5.0})));
    n
}

fn ids(n: &Node) -> HashSet<NodeId> {
    read_each(n, |n| Some(n.id)).into_iter().collect()
}

/// The objects in shared masks of a copy take the place of those noted before.
#[test]
fn objects_in_shared_masks_are_taken_out_of_the_noted_ones() {
    let mut doc = Document::new(100.0, 100.0);
    let object = bent(&mut doc);
    let other = doc.alloc_id();
    for row in rows(&mut doc, &object) {
        let mut noted = HashSet::from([object.id, other]);
        forget_objects(&row.art, &mut HashSet::new(), &mut noted);
        assert_eq!(noted, HashSet::from([other]), "{}", row.name);
    }
}

/// The objects in a blend that baking replaces by its steps are noted, those in masks that objects share
/// included, where the blend itself is in such a mask too.
#[test]
fn objects_of_an_expanded_blend_are_noted_in_shared_masks() {
    let mut doc = Document::new(100.0, 100.0);
    let inner = bent(&mut doc);
    let masked = nested(&mut doc, inner, LEVELS);
    let children = vec![Arc::new(bent(&mut doc)), Arc::new(masked)];
    let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children, spec: Default::default() });
    let steps = Node::group(blend.id, vec![]);
    let mut contents = ids(&blend);
    assert!(contents.remove(&blend.id) && contents.len() > LEVELS);
    for (what, drawn, kinds, contents) in [("as its steps", &steps, vec![writer::BLENDS], contents), ("as a blend", &blend, vec![], HashSet::new())] {
        for (row, baked) in rows(&mut doc, &blend).into_iter().zip(rows(&mut doc, drawn)) {
            let mut after = doc.clone();
            doc.layers = vec![Arc::new(row.art)];
            after.layers = vec![Arc::new(baked.art)];
            let found = ExpandedLive::of(&doc, &after);
            assert_eq!(found.kinds, kinds, "{what}, {}", row.name);
            assert_eq!(found.contents, contents, "{what}, {}", row.name);
        }
    }
}

/// The art of a mask that objects share is baked once, and they share the baked art. The layers and the
/// symbols get baked art of their own.
#[test]
fn shared_masks_are_baked_once_and_stay_shared() {
    let mut doc = Document::new(100.0, 100.0);
    let [first, second, third] = [(); 3].map(|()| bent(&mut doc));
    let plain = Node::group(doc.alloc_id(), vec![Arc::new(first.clone())]);
    let own = pair(&mut doc, [Arc::new(second), Arc::new(third)]);
    for (what, n, levels, arts) in [("shared masks", nested(&mut doc, first, 3), 3, 1), ("masks of their own", own, 0, 2), ("no mask", plain, 0, 0)] {
        let n = Arc::new(n);
        doc.layers = vec![n.clone()];
        doc.symbols = vec![Symbol { dynamic: false, name: "Masked".into(), art: n.clone() }];
        let mut found = vec![];
        mask_arts(&n, &HashSet::new(), &mut HashSet::new(), &mut found);
        assert_eq!(found.len(), arts, "{what}");
        let held = ids(&n);
        assert!(!held.is_empty(), "{what}");
        for definitions in [false, true] {
            let what = format!("{what}, with definitions: {definitions}");
            let baked = baked_masks(&doc, definitions, &mut HashSet::new());
            assert_eq!(baked.is_some(), arts > 0, "{what}");
            let Some(baked) = baked else { continue };
            let symbol = &baked.symbols[0].art;
            assert_eq!(Arc::ptr_eq(symbol, &n), !definitions, "{what}");
            for (place, art) in [("layer", Some(&baked.layers[0])), ("symbol", definitions.then_some(symbol))] {
                let Some(art) = art else { continue };
                let left = read_each(art, |n| vectorcraft_effects::needs_bake(n).then_some(n.id));
                assert!(left.is_empty(), "{what}, {place}: {left:?}");
                assert!(ids(art).is_superset(&held), "{what}, {place}");
                assert_eq!(shared_levels(art), levels, "{what}, {place}");
            }
        }
    }
}

/// The mark of a graph design's copy goes from objects in masks that others share, and art without a mark
/// stays as it is.
#[test]
fn design_marks_go_from_shared_masks() {
    let mut doc = Document::new(100.0, 100.0);
    for marked in [false, true] {
        let mut object = bent(&mut doc);
        object.extras_mut().graph_design_art = marked;
        for row in rows(&mut doc, &object) {
            let was = Arc::new(row.art);
            let mut n = was.clone();
            unmark_design_copies(&mut n, &mut ChangedMasks::default());
            let marks = read_each(&n, |n| (n.id == object.id).then_some(n.extras().graph_design_art));
            assert_eq!(marks, vec![false; row.copies], "{}, marked: {marked}", row.name);
            assert_eq!(Arc::ptr_eq(&n, &was), !marked, "{}, marked: {marked}", row.name);
            assert_eq!(shared_levels(&n), row.shared, "{}, marked: {marked}", row.name);
        }
    }
}

/// Strokes in a mask that objects share are scaled once, and the objects still share the mask.
#[test]
fn strokes_in_shared_masks_are_scaled_once() {
    let mut doc = Document::new(100.0, 100.0);
    let object = bent(&mut doc);
    for row in rows(&mut doc, &object) {
        let mut n = row.art;
        scale_strokes(&mut n, 0.5, &mut ChangedMasks::default());
        let widths = read_each(&n, |n| n.appearance.items.iter().find_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s.width) } else { None }));
        assert_eq!(widths, vec![1.0; row.copies], "{}", row.name);
        assert_eq!(shared_levels(&n), row.shared, "{}", row.name);
    }
}
