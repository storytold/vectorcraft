//! Opacity masks that objects share, in one another: a search looks at the art of each once, and a change makes
//! one copy of it, which the objects go on sharing.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, Vec2, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};

use super::group_with_template;
use crate::placed_document::{brushed_strokes, rebase_mounted_art, start_brush_spaces};
use crate::shared_mask_art::{nested, pair, read_each, rows, shared_levels};
use crate::swatches::{walk_with_mask_uses, walk_with_masks};
use crate::{
    Appearance, ChangedMasks, CharStyle, Document, Effect, ImageBlob, ImageObject, LinkInfo, Mojikumi, Node, NodeId, NodeKind, ObjectTag, PageBox,
    PlacedDocument, PlacementOptions, Symbol, TextObject, edit_branches_where,
};

fn square(x0: f64) -> Node {
    Node::path(NodeId(900), shapes::rectangle(Rect::new(x0, 0.0, 9.0, 9.0)), Appearance::default())
}

fn with_effect(mut n: Node, id: &str, params: serde_json::Value) -> Node {
    n.appearance.effects = vec![Effect { id: id.into(), params, visible: true }];
    n
}

fn image(key: &str) -> ImageObject {
    ImageObject { key: key.into(), width: 4, height: 4, xf: Affine::IDENTITY, link: None, placement: PlacementOptions::default(), pixels: None }
}

#[test]
fn an_edit_of_a_branch_changes_a_shared_mask_once() {
    let mut doc = Document::new(100.0, 100.0);
    for row in rows(&mut doc, &square(1.0)) {
        let before = Arc::new(row.art);
        let is_path = |n: &Node| matches!(n.kind, NodeKind::Path { .. });
        let (mut after, mut edits) = (before.clone(), 0);
        let mut edit = |n: &mut Node| {
            edits += 1;
            n.name = Some("Edited".into());
        };
        edit_branches_where(&mut after, &is_path, &mut edit, &mut ChangedMasks::default());
        assert_eq!(edits, row.copies, "{}", row.name);
        let names = |n: &Node| read_each(n, |n| is_path(n).then(|| n.name.clone()));
        assert_eq!(names(&after), vec![Some("Edited".to_string()); row.copies], "{}", row.name);
        assert_eq!(names(&before), vec![None; row.copies], "{}: the art before the edit", row.name);
        assert_eq!(shared_levels(&after), row.shared, "{}", row.name);

        let mut same = before.clone();
        let mut edits = 0;
        edit_branches_where(&mut same, &|n: &Node| n.is_template(), &mut |_: &mut Node| edits += 1, &mut ChangedMasks::default());
        assert_eq!(edits, 0, "{}", row.name);
        assert!(Arc::ptr_eq(&same, &before), "{}: nothing is copied", row.name);
    }
}

/// The pixels of an image in a shared mask go to the document once. The key is taken, so they get the next one.
#[test]
fn the_pixels_in_a_shared_mask_are_taken_in_once() {
    let blob = |byte: u8| ImageBlob::new("image/png", vec![byte]);
    let object = Node::new(NodeId(900), NodeKind::Image(Box::new(ImageObject { pixels: Some(Arc::new(blob(2))), ..image("art") })));
    for row in rows(&mut Document::new(100.0, 100.0), &object) {
        let mut doc = Document::new(100.0, 100.0);
        doc.images.insert("art".into(), blob(1));
        let mut art = row.art;
        doc.adopt_pixels(&mut art);
        let images = read_each(&art, |n| match &n.kind {
            NodeKind::Image(im) => Some((im.key.clone(), im.pixels.is_some())),
            _ => None,
        });
        assert_eq!(images, vec![("art-2".to_string(), false); row.copies], "{}", row.name);
        let held: HashMap<_, _> = doc.images.iter().map(|(key, blob)| (key.as_str(), blob.bytes[0])).collect();
        assert_eq!(held, HashMap::from([("art", 1), ("art-2", 2)]), "{}", row.name);
        assert_eq!(shared_levels(&art), row.shared, "{}", row.name);
    }
}

/// A mask that a layer shares with a symbol whose art is kept smaller is rounded for each of them.
#[test]
fn rounding_changes_a_shared_mask_once_for_each_precision() {
    let mut doc = Document::new(100.0, 100.0);
    for row in rows(&mut doc, &square(1.23456789)) {
        let mut doc = Document::new(100.0, 100.0);
        let art = Arc::new(row.art);
        doc.layers = vec![art.clone()];
        // A symbol 400 pt wide keeps its art 20 times smaller, which takes two more places.
        doc.unknown.insert(crate::inline::SYMBOL_SIZES.into(), json!({ "Large": [400.0, 40.0] }));
        doc.symbols.push(Symbol { name: "Large".into(), art, dynamic: false });
        doc.round_geometry(2);
        let left = |n: &Node| read_each(n, |n| matches!(n.kind, NodeKind::Path { .. }).then(|| n.geometric_bounds().unwrap().x0));
        assert_eq!(left(&doc.layers[0]), vec![1.23; row.copies], "{}", row.name);
        assert_eq!(left(&doc.symbols[0].art), vec![1.2346; row.copies], "{}", row.name);
        assert_eq!([shared_levels(&doc.layers[0]), shared_levels(&doc.symbols[0].art)], [row.shared; 2], "{}", row.name);
    }
}

#[test]
fn template_layers_in_a_shared_mask_are_emptied_once() {
    let mut doc = Document::new(100.0, 100.0);
    let (group, _) = group_with_template(&mut doc);
    let group = with_effect(group, "distort.transform", json!({}));
    let held = |n: &Node| read_each(n, |n| n.is_template().then(|| n.children().unwrap().len()));
    for row in rows(&mut doc, &group) {
        let mut doc = Document::new(100.0, 100.0);
        doc.layers = vec![Arc::new(row.art)];
        for emptied in [doc.without_template_sublayers(), doc.without_template_layers()] {
            assert_eq!(held(&emptied.layers[0]), vec![0; row.copies], "{}", row.name);
            assert_eq!(shared_levels(&emptied.layers[0]), row.shared, "{}", row.name);
        }
        assert_eq!(held(&doc.layers[0]), vec![1; row.copies], "{}: the document is not changed", row.name);
        let mut layers = doc.layers.clone();
        Document::empty_template_sublayers(&mut layers);
        assert_eq!((held(&layers[0]), shared_levels(&layers[0])), (vec![0; row.copies], row.shared), "{}", row.name);
    }
    for row in rows(&mut doc, &square(1.0)) {
        let mut doc = Document::new(100.0, 100.0);
        doc.layers = vec![Arc::new(row.art)];
        assert!(matches!(doc.without_template_layers(), Cow::Borrowed(_)), "{}: there is no template layer", row.name);
    }
}

/// An instance in a shared mask that an effect reads gets the copy of its symbol, and the instance in a blend, whose
/// place the box of the symbol decides, keeps the symbol.
#[test]
fn an_instance_in_a_shared_mask_gets_the_copy_of_its_symbol_once() {
    let mut doc = Document::new(100.0, 100.0);
    let (art, _) = group_with_template(&mut doc);
    let art = Arc::new(art);
    let instance = || Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
    let read = with_effect(Node::group(NodeId(902), vec![Arc::new(instance())]), "distort.transform", json!({}));
    let symbols = |n: &Node| {
        read_each(n, |n| match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => Some(symbol.clone()),
            _ => None,
        })
    };
    for row in rows(&mut doc, &read) {
        let mut doc = Document::new(100.0, 100.0);
        doc.symbols.push(Symbol { name: "Art".into(), art: art.clone(), dynamic: false });
        let blend = Node::new(NodeId(903), NodeKind::Blend { children: vec![Arc::new(instance())], spec: Box::default() });
        doc.layers = vec![Arc::new(row.art), Arc::new(blend)];
        let (apart, copies) = doc.read_symbols_apart().unwrap();
        assert_eq!(copies, HashMap::from([("Art read".to_string(), "Art".to_string())]), "{}", row.name);
        assert_eq!(symbols(&apart.layers[0]), vec!["Art read"; row.copies], "{}", row.name);
        assert_eq!(symbols(&apart.layers[1]), ["Art"], "{}", row.name);
        assert_eq!(shared_levels(&apart.layers[0]), row.shared, "{}", row.name);
    }
}

#[test]
fn files_that_objects_in_shared_masks_show_are_found() {
    let placed = PlacedDocument {
        link: LinkInfo::new("/art.vectorcraft"),
        key: "file".into(),
        bounding: false,
        page_box: PageBox::default(),
        width: 10.0,
        height: 10.0,
        xf: Affine::IDENTITY,
        placement: PlacementOptions::default(),
    };
    let linked = ImageObject { link: Some(LinkInfo::new("/file.png")), ..image("file") };
    let objects = [
        (NodeKind::PlacedDocument(Box::new(placed)), true, vec!["file"]),
        (NodeKind::Image(Box::new(linked)), false, vec!["file"]),
        (NodeKind::Image(Box::new(image("file"))), false, vec![]),
    ];
    let mut blob = ImageBlob::new("image/png", vec![1]);
    blob.proxy = Some(Arc::new(vec![2]));
    for (kind, is_placed, linked_only) in objects {
        for row in rows(&mut Document::new(100.0, 100.0), &Node::new(NodeId(900), kind)) {
            let mut doc = Document::new(100.0, 100.0);
            doc.images.insert("file".into(), blob.clone());
            doc.layers = vec![Arc::new(row.art)];
            assert_eq!(doc.has_placed(), is_placed, "{}", row.name);
            let mut placed = 0;
            doc.visit_placed(|_, _| placed += 1);
            assert_eq!(placed, if is_placed { row.copies } else { 0 }, "{}", row.name);
            assert_eq!(doc.linked_only_images().into_iter().collect::<Vec<_>>(), linked_only, "{}", row.name);
        }
    }
}

/// A name and a change of a document.
type Way<'a> = (&'a str, &'a dyn Fn(&mut Document));

/// A link gets one mark at its end for each time that it is changed.
#[test]
fn a_link_in_a_shared_mask_is_visited_and_changed_once() {
    let linked = ImageObject { link: Some(LinkInfo::new("/file.png")), ..image("file") };
    let mark = |link: &mut LinkInfo| link.path.push('+');
    let ways: [Way<'_>; 3] = [
        ("all links", &|doc| doc.update_links(mark)),
        ("picked links", &|doc| doc.update_links_where(|link| link.path == "/file.png", mark)),
        ("picked images", &|doc| doc.update_images(|im| im.key == "file", |im| im.link.iter_mut().for_each(mark))),
    ];
    for (way, change) in ways {
        for row in rows(&mut Document::new(100.0, 100.0), &Node::new(NodeId(900), NodeKind::Image(Box::new(linked.clone())))) {
            let mut doc = Document::new(100.0, 100.0);
            doc.layers = vec![Arc::new(row.art)];
            change(&mut doc);
            let mut paths = vec![];
            doc.visit_images(|_, im| paths.extend(im.link.as_ref().map(|link| link.path.clone())));
            assert_eq!(paths, vec!["/file.png+"; row.copies], "{way}, {}", row.name);
            assert_eq!(shared_levels(&doc.layers[0]), row.shared, "{way}, {}", row.name);

            let changed = doc.layers.clone();
            doc.update_links_where(|link| link.path == "/file.png", mark);
            doc.update_images(|im| im.key == "other", |im| im.key.clear());
            assert!(Arc::ptr_eq(&doc.layers[0], &changed[0]), "{way}, {}: nothing is copied when nothing matches", row.name);
        }
    }
}

#[test]
fn a_symbol_instance_in_a_shared_mask_is_found() {
    let instance = Node::new(NodeId(900), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
    for (object, held) in [(instance, true), (square(1.0), false)] {
        for row in rows(&mut Document::new(100.0, 100.0), &object) {
            assert_eq!(crate::inline::holds_instances(&row.art), held, "{}", row.name);
        }
    }
}

/// The effects and the type that a save for an earlier version converts are converted once in a shared mask. A Twist
/// angle that is negated for each object that shares the mask would end as it was.
#[test]
fn a_save_for_an_earlier_version_converts_a_shared_mask_once() {
    let angles = |n: &Node| read_each(n, |n| n.appearance.effects.first().map(|e| e.params["angle"].clone()));
    for row in rows(&mut Document::new(100.0, 100.0), &with_effect(square(1.0), crate::twist::TWIST, json!({ "angle": 30.0 }))) {
        let mut doc = Document::new(100.0, 100.0);
        doc.layers = vec![Arc::new(row.art)];
        doc.store_legacy_twist_angles();
        assert_eq!(angles(&doc.layers[0]), vec![json!(-30.0); row.copies], "{}", row.name);
        assert_eq!(shared_levels(&doc.layers[0]), row.shared, "{}", row.name);

        let mut fixes = 0;
        doc.each_effect(crate::twist::TWIST, &mut |e| {
            fixes += 1;
            e.params = json!({ "angle": 5.0 });
        });
        assert_eq!(fixes, row.copies, "{}", row.name);
        assert_eq!(angles(&doc.layers[0]), vec![json!(5.0); row.copies], "{}", row.name);
        assert_eq!(shared_levels(&doc.layers[0]), row.shared, "{}", row.name);
    }

    let mut text = TextObject::point(Point::new(10.0, 10.0), "「あ」", CharStyle::default());
    text.para.mojikumi = Mojikumi::BetaGumi;
    let sets = |n: &Node| {
        read_each(n, |n| match &n.kind {
            NodeKind::Text(t) => Some(t.para.mojikumi),
            _ => None,
        })
    };
    for row in rows(&mut Document::new(100.0, 100.0), &Node::new(NodeId(900), NodeKind::Text(Box::new(text)))) {
        let mut doc = Document::new(100.0, 100.0);
        doc.layers = vec![Arc::new(row.art)];
        assert!(doc.store_known_mojikumi(), "{}", row.name);
        assert_eq!(sets(&doc.layers[0]), vec![Mojikumi::LineEndHalf; row.copies], "{}", row.name);
        assert_eq!(shared_levels(&doc.layers[0]), row.shared, "{}", row.name);
        assert!(!doc.has_late_mojikumi(), "{}", row.name);
    }
}

/// Two layers whose opacity masks share `art`.
fn layers_with_mask(doc: &mut Document, art: Node) -> Vec<Arc<Node>> {
    let art = Arc::new(art);
    pair(doc, [art.clone(), art]).children().unwrap().clone()
}

/// The art of the mask that the two layers of `doc` still share.
fn shared_by_layers(doc: &Document) -> &Node {
    let [a, b] = [0, 1].map(|i| &doc.layers[i].extras().mask.as_deref().unwrap().art);
    assert!(Arc::ptr_eq(a, b), "the layers share their mask");
    a
}

/// A type size below zero becomes the size of new type, once in a mask that the layers share.
#[test]
fn values_in_a_shared_mask_are_kept_in_range_once() {
    let text = TextObject::point(Point::new(10.0, 10.0), "a", CharStyle { size: -1.0, ..CharStyle::default() });
    let sizes = |n: &Node| {
        read_each(n, |n| match &n.kind {
            NodeKind::Text(t) => Some(t.runs[0].style.size),
            _ => None,
        })
    };
    for row in rows(&mut Document::new(100.0, 100.0), &Node::new(NodeId(900), NodeKind::Text(Box::new(text)))) {
        let kept = vec![CharStyle::default().size; row.copies];
        let mut art = row.art.clone();
        art.keep_values_in_range();
        assert_eq!((sizes(&art), shared_levels(&art)), (kept.clone(), row.shared), "{}", row.name);

        let mut doc = Document::new(100.0, 100.0);
        doc.layers = layers_with_mask(&mut doc, row.art);
        doc.keep_values_in_range();
        let art = shared_by_layers(&doc);
        assert_eq!((sizes(art), shared_levels(art)), (kept, row.shared), "{}", row.name);
    }
}

/// A tag without an id gets one id in a mask that the layers share, and the next node id is the one after it.
#[test]
fn a_tag_in_a_shared_mask_gets_one_id() {
    let mut tagged = square(1.0);
    tagged.edit_attrs(|a| a.tags = vec![ObjectTag { id: 0, name: "Part".into(), value: "Lid".into() }]);
    let ids = |n: &Node| read_each(n, |n| n.extras().attrs.as_deref().map(|a| a.tags[0].id));
    for row in rows(&mut Document::new(100.0, 100.0), &tagged) {
        let mut doc = Document::new(100.0, 100.0);
        let first = doc.peek_next_id();
        let after = first + row.copies as u64;
        let mut art = row.art.clone();
        doc.tidy_tags_of(&mut art);
        assert_eq!((ids(&art), doc.peek_next_id()), ((first..after).collect::<Vec<_>>(), after), "{}", row.name);
        assert_eq!(shared_levels(&art), row.shared, "{}", row.name);

        doc.layers = layers_with_mask(&mut doc, row.art);
        let first = doc.peek_next_id();
        let after = first + row.copies as u64;
        doc.tidy_tags();
        let art = shared_by_layers(&doc);
        assert_eq!((ids(art), doc.peek_next_id()), ((first..after).collect::<Vec<_>>(), after), "{}", row.name);
        assert_eq!(shared_levels(art), row.shared, "{}", row.name);
    }
}

/// The art of a placed file is moved and marked once in a shared mask: an instance keeps the transform it had, and a
/// brushed stroke gets the space of its brush.
#[test]
fn placed_art_in_a_shared_mask_is_marked_once() {
    let instance = Node::new(NodeId(900), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
    let places = |n: &Node| {
        read_each(n, |n| match &n.kind {
            NodeKind::SymbolInstance { xf, .. } => Some((*xf, n.extras().mounted_source_xf)),
            _ => None,
        })
    };
    for mut row in rows(&mut Document::new(100.0, 100.0), &instance) {
        rebase_mounted_art(&mut row.art, Vec2::new(1.0, 2.0));
        let moved = (Affine::translate((-1.0, -2.0)), Some(Affine::IDENTITY));
        assert_eq!((places(&row.art), shared_levels(&row.art)), (vec![moved; row.copies], row.shared), "{}", row.name);
    }

    let mut brushed = square(1.0);
    brushed.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
    let stroke = brushed.appearance.stroke_mut().unwrap();
    (stroke.brush, stroke.brush_placement) = (Some("Ink".into()), Some("file".into()));
    let spaces = |n: &Node| read_each(n, |n| brushed_strokes(n).next().map(|s| s.brush_space.as_deref().copied()));
    for mut row in rows(&mut Document::new(100.0, 100.0), &brushed) {
        start_brush_spaces(&mut row.art);
        assert_eq!((spaces(&row.art), shared_levels(&row.art)), (vec![Some(Affine::IDENTITY); row.copies], row.shared), "{}", row.name);
    }
}

/// Each object is visited once, with the number of times that a walk into the mask of each object visits it. A mask
/// counts for the objects that have it at every depth and in every tree.
#[test]
fn the_uses_of_a_mask_are_those_of_a_walk_that_enters_it_each_time() {
    let mut doc = Document::new(100.0, 100.0);
    let inner = Arc::new(nested(&mut doc, square(1.0), 2));
    let middle = Arc::new(pair(&mut doc, [inner.clone(), inner.clone()]));
    let roots = [pair(&mut doc, [inner.clone(), middle.clone()]), pair(&mut doc, [middle, inner])];
    let mut plain: HashMap<NodeId, usize> = HashMap::new();
    for root in &roots {
        walk_with_masks(root, &mut |n| *plain.entry(n.id).or_default() += 1);
    }
    let mut visits = vec![];
    walk_with_mask_uses(&roots, &mut |n, uses| visits.push((n.id, uses)));
    assert_eq!(visits.len(), plain.len());
    assert_eq!(visits.into_iter().collect::<HashMap<_, _>>(), plain);
    // Each root has the inner mask once and in the middle one twice, and two levels in it hold the square 4 times.
    assert_eq!(plain[&NodeId(900)], 2 * 3 * 4);
}

/// The saved form holds the art of a mask for each object that has it, so its size counts each of them. A size that
/// is too large to count is the largest count.
#[test]
fn the_size_of_the_saved_form_counts_a_shared_mask_for_each_object() {
    let mut doc = Document::new(100.0, 100.0);
    let size = |art: Node| {
        let mut doc = Document::new(100.0, 100.0);
        doc.layers = vec![Arc::new(art)];
        doc.native_read_size()
    };
    assert_eq!(size(square(1.0)), (1, 4));
    let chain = |doc: &mut Document, levels| nested(doc, square(1.0), levels);
    // Each level has three objects of its own and the art of its mask twice.
    assert_eq!(size(chain(&mut doc, 1)), (3 + 2, 2 * 4));
    assert_eq!(size(chain(&mut doc, 3)), (3 + 2 * (3 + 2 * (3 + 2)), 8 * 4));
    assert_eq!(size(chain(&mut doc, usize::BITS as usize + 1)), (usize::MAX, usize::MAX));
    let [_, own, none] = rows(&mut doc, &square(1.0));
    assert_eq!((size(own.art), size(none.art)), ((3 + 2, 2 * 4), (1 + 1, 4)));
}
