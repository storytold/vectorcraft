//! Area type around the wrap objects in the art a document keeps outside its layers' stacks: the art
//! of its symbols, graph designs and patterns, and of the opacity masks on any object.
//!
//! Each such art is a stack of its own, as it is when it is edited
//! ([`vectorcraft_doc::text::resolve_symbol_wrap`]): the wrap objects in it wrap the area type below
//! them in the same art, and nothing outside it.

use super::build::{MAX_PLACED_DEPTH, PlacedMoves};
use super::{Arc, Document, Node, NodeId, NodeKind};
use crate::import::file_fonts::{document_art, remeasure};
use std::collections::{HashMap, HashSet};
use vectorcraft_doc::text::{resolve_symbol_wrap, symbol_wrap_copy_units};
use vectorcraft_doc::{TextObject, swatches::walk_with_masks_once};

/// The note that some of that type has its lines as they are without wrap.
pub(super) const TOO_MUCH_WRAPPED: &str =
    "some area type in symbols or opacity masks isn't wrapped around the objects above it: there is too much to wrap in the file";

/// Clears what was measured of `t` in the lines it had before its wrap shapes changed.
pub(super) fn lay_out_again(t: &mut TextObject) {
    t.cached_bounds = None;
    t.cached_baselines.clear();
}

/// Does any object of `doc` have text wrap options, on its layers or in the art [`wrap_stored_art`]
/// lays out?
pub(super) fn any_wraps(doc: &Document) -> bool {
    let (mut wraps, mut seen) = (false, HashSet::new());
    document_art(doc).for_each(|root| walk_with_masks_once(root, &mut seen, &mut |n| wraps |= n.extras().wrap.is_some()));
    wraps
}

/// Lays out the area type in the art of `doc`'s opacity masks, symbols, graph designs and patterns
/// around the wrap objects in the same art. All of it together takes at most `left` of the work
/// [`symbol_wrap_copy_units`] counts, in that order. The first art past it and every one after it have
/// their type without wrap. Art whose lines stay is still shared. Whether some art was past it.
pub(super) fn wrap_stored_art(doc: &mut Document, left: usize) -> bool {
    let mut wraps = StoredWraps { left, full: false, masks: HashMap::new() };
    // All of it is made before any of it is replaced: the mask art looked at is known by its address.
    let layers = made_of(doc.layers.iter(), |l| wraps.masks_in(l, 1));
    let symbols = made_of(doc.symbols.iter(), |s| wraps.art(&s.art, 1));
    let designs = made_of(doc.graph_designs.iter(), |g| wraps.art(&g.art, 1));
    let patterns = made_of(doc.patterns.iter(), |p| wraps.tile(&p.art));
    for (i, layer) in layers {
        doc.layers[i] = layer;
    }
    for (i, art) in symbols {
        doc.symbols[i].art = art;
    }
    for (i, art) in designs {
        doc.graph_designs[i].art = art;
    }
    for (i, art) in patterns {
        doc.patterns[i].art = art;
    }
    wraps.full
}

/// What `f` makes of each of `items`, with its index, where it makes something.
pub(super) fn made_of<T, U>(items: impl Iterator<Item = T>, mut f: impl FnMut(T) -> Option<U>) -> Vec<(usize, U)> {
    items.enumerate().filter_map(|(i, item)| Some((i, f(item)?))).collect()
}

struct StoredWraps {
    /// The work there is still room for.
    left: usize,
    /// Some art had no room.
    full: bool,
    /// The mask art looked at, by where it is, with what its type laid out again made of it (`None`: it
    /// is as it was). Objects that share their mask's art still share it.
    masks: HashMap<*const Node, Option<Arc<Node>>>,
}

impl StoredWraps {
    /// `n`, at level `depth`, with the art of the opacity masks on it and in it laid out, or `None` when
    /// none of it changes.
    fn masks_in(&mut self, n: &Arc<Node>, depth: usize) -> Option<Arc<Node>> {
        if depth > MAX_PLACED_DEPTH {
            return None;
        }
        let mask = n.extras().mask.as_ref().and_then(|m| self.mask(&m.art, depth + 1));
        let children = made_of(n.children().into_iter().flatten(), |c| self.masks_in(c, depth + 1));
        (mask.is_some() || !children.is_empty()).then(|| PlacedMoves::copy_with(n, None, false, mask, children))
    }

    /// The art of an opacity mask, laid out once wherever it is shared.
    fn mask(&mut self, art: &Arc<Node>, depth: usize) -> Option<Arc<Node>> {
        if let Some(made) = self.masks.get(&Arc::as_ptr(art)) {
            return made.clone();
        }
        let made = self.art(art, depth);
        self.masks.insert(Arc::as_ptr(art), made.clone());
        made
    }

    /// The art of a symbol, a graph design or a mask. The members of a group that doesn't clip are the
    /// stack, as when it is edited.
    fn art(&mut self, art: &Arc<Node>, depth: usize) -> Option<Arc<Node>> {
        self.stack(art, matches!(art.kind, NodeKind::Group { clip: false, .. }), depth)
    }

    /// The art of a pattern's tile, whose objects are one stack.
    fn tile(&mut self, art: &[Arc<Node>]) -> Option<Vec<Arc<Node>>> {
        let made = self.stack(&Arc::new(Node::group(NodeId(0), art.to_vec())), true, 1)?;
        made.children().cloned()
    }

    fn stack(&mut self, art: &Arc<Node>, group: bool, depth: usize) -> Option<Arc<Node>> {
        let masked = self.masks_in(art, depth);
        let laid_out = self.laid_out(masked.as_ref().unwrap_or(art), group);
        laid_out.or(masked)
    }

    /// `art` with its area type around its wrap objects, or without wrap where there is no room for the
    /// work. `None` when its lines stay.
    fn laid_out(&mut self, art: &Arc<Node>, group: bool) -> Option<Arc<Node>> {
        if self.full {
            return unwrapped(art);
        }
        let units = symbol_wrap_copy_units(art, group);
        if units == 0 {
            return None;
        }
        let Some(left) = self.left.checked_sub(units) else {
            self.full = true;
            return unwrapped(art);
        };
        self.left = left;
        // Type wraps around the box of other type, which is only known once that is laid out.
        let measured = measured(art, false);
        let around = measured.as_ref().unwrap_or(art);
        resolve_symbol_wrap(around, group, lay_out_again).or(measured)
    }
}

/// `n` with the type in its wrap objects measured where it isn't yet (`wrapping`: `n` is in one), or
/// `None` when there is none.
fn measured(n: &Arc<Node>, wrapping: bool) -> Option<Arc<Node>> {
    if !n.visible {
        return None;
    }
    let wrapping = wrapping || n.extras().wrap.is_some();
    if let NodeKind::Text(t) = &n.kind {
        return (wrapping && t.cached_bounds.is_none()).then(|| with_text(n, remeasure));
    }
    let children = made_of(n.children().into_iter().flatten(), |c| measured(c, wrapping));
    (!children.is_empty()).then(|| PlacedMoves::copy_with(n, None, false, None, children))
}

/// `n` without the wrap shapes its type has from an earlier layout, or `None` when it has none.
fn unwrapped(n: &Arc<Node>) -> Option<Arc<Node>> {
    if let NodeKind::Text(t) = &n.kind {
        return (!t.wrap.is_empty()).then(|| {
            with_text(n, |t| {
                t.wrap.clear();
                lay_out_again(t);
            })
        });
    }
    let children = made_of(n.children().into_iter().flatten(), unwrapped);
    (!children.is_empty()).then(|| PlacedMoves::copy_with(n, None, false, None, children))
}

/// A copy of the text object `n` with its type changed by `f`.
fn with_text(n: &Node, f: impl FnOnce(&mut TextObject)) -> Arc<Node> {
    let mut copy = n.clone();
    if let NodeKind::Text(t) = &mut copy.kind {
        f(t);
    }
    Arc::new(copy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Point, Rect, shapes};
    use vectorcraft_doc::{GraphDesign, OpacityMask, PatternDef, Symbol, TextKind, TextRun, TextWrap};

    const WORDS: &str = "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen";

    /// Area type 100 wide and 90 high, below a wrap object in its middle.
    fn stack(doc: &mut Document) -> Vec<Arc<Node>> {
        let mut t = TextObject::point(Point::ZERO, "", Default::default());
        t.runs = vec![TextRun::new(WORDS, Default::default())];
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 90.0)) };
        let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        let mut over = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(30.0, 0.0, 60.0, 60.0)), Default::default());
        over.extras_mut().wrap = Some(TextWrap { offset: 5.0, invert: false });
        vec![Arc::new(text), Arc::new(over)]
    }

    fn art(doc: &mut Document) -> Arc<Node> {
        let members = stack(doc);
        Arc::new(Node::group(doc.alloc_id(), members))
    }

    fn masked(doc: &mut Document, art: Arc<Node>) -> Node {
        let mut n = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 90.0)), Default::default());
        n.extras_mut().mask = Some(Box::new(OpacityMask { art, clip: true, invert: false, disabled: false, linked: true }));
        n
    }

    fn put(doc: &mut Document, n: Node) {
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), usize::MAX, n).unwrap();
    }

    fn text_in(n: &Node) -> &TextObject {
        let mut found = None;
        n.walk(&mut |n| {
            if let NodeKind::Text(t) = &n.kind {
                found = Some(&**t);
            }
        });
        found.expect("area type")
    }

    /// The boxes of the wrap shapes of the area type in `n`, with their offsets.
    fn shapes_in(n: &Node) -> Vec<([f64; 4], f64)> {
        let corners = |b: Rect| [b.x0, b.y0, b.x1, b.y1];
        text_in(n).wrap.iter().map(|s| (corners(s.path.bounds().expect("a shape")), s.wrap.offset)).collect()
    }

    fn mask_of(n: &Node) -> &Arc<Node> {
        &n.extras().mask.as_ref().expect("a mask").art
    }

    const AROUND: [([f64; 4], f64); 1] = [([30.0, 0.0, 60.0, 60.0], 5.0)];

    /// Area type under a wrap object gets the same shape and the same lines in a symbol, a graph design,
    /// a pattern, an opacity mask and a mask in a symbol as on a layer.
    #[test]
    fn stored_art_wraps_its_type_as_a_layer_does() {
        let mut doc = Document::new(200.0, 200.0);
        for n in stack(&mut doc) {
            put(&mut doc, Arc::unwrap_or_clone(n));
        }
        let of_mask = art(&mut doc);
        let holder = masked(&mut doc, of_mask);
        put(&mut doc, holder);
        let of_symbol = art(&mut doc);
        doc.symbols.push(Symbol { name: "Plain".into(), art: of_symbol, dynamic: false });
        let of_nested = art(&mut doc);
        let nested = masked(&mut doc, of_nested);
        doc.symbols.push(Symbol { name: "Masked".into(), art: Arc::new(nested), dynamic: false });
        let of_design = art(&mut doc);
        doc.graph_designs.push(GraphDesign { name: "Bar".into(), art: of_design });
        let of_tile = stack(&mut doc);
        doc.patterns.push(PatternDef::new("Tile", of_tile));

        assert!(!wrap_stored_art(&mut doc, usize::MAX));
        vectorcraft_doc::text::resolve_wrap(None, &mut doc);
        let layer = doc.layers[0].children().unwrap();
        let on_layer = &layer[0];
        assert_eq!(shapes_in(on_layer), AROUND);
        let lines = |n: &Node| vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text_in(n)).baselines();
        let want = lines(on_layer);
        assert!(!want.is_empty());
        let stored = [
            ("mask", mask_of(&layer[2])),
            ("symbol", &doc.symbols[0].art),
            ("mask in a symbol", mask_of(&doc.symbols[1].art)),
            ("graph design", &doc.graph_designs[0].art),
            ("pattern", &doc.patterns[0].art[0]),
        ];
        for (what, n) in stored {
            assert_eq!(shapes_in(n), AROUND, "{what}");
            assert_eq!(lines(n), want, "{what}");
        }
    }

    /// Objects that share their mask's art share the art laid out again, and art without a wrap object
    /// above its area type stays the same art.
    #[test]
    fn shared_and_plain_art_stays_shared() {
        let mut doc = Document::new(200.0, 200.0);
        let shared = art(&mut doc);
        for _ in 0..2 {
            let holder = masked(&mut doc, shared.clone());
            put(&mut doc, holder);
        }
        // The wrap object is below the type.
        let mut under = stack(&mut doc);
        under.reverse();
        let plain = Arc::new(Node::group(doc.alloc_id(), under.clone()));
        doc.symbols.push(Symbol { name: "Plain".into(), art: plain.clone(), dynamic: false });
        doc.patterns.push(PatternDef::new("Tile", under.clone()));

        assert!(!wrap_stored_art(&mut doc, usize::MAX));
        let holders = doc.layers[0].children().unwrap();
        assert_eq!(shapes_in(mask_of(&holders[0])), AROUND);
        assert!(!Arc::ptr_eq(mask_of(&holders[0]), &shared));
        assert!(Arc::ptr_eq(mask_of(&holders[0]), mask_of(&holders[1])));
        assert!(Arc::ptr_eq(&doc.symbols[0].art, &plain));
        assert_eq!(doc.patterns[0].art.len(), 2);
        assert!(Arc::ptr_eq(&doc.patterns[0].art[0], &under[0]) && Arc::ptr_eq(&doc.patterns[0].art[1], &under[1]));
        // Art laid out already stays as it is.
        let layer = doc.layers[0].clone();
        assert!(!wrap_stored_art(&mut doc, usize::MAX));
        assert!(Arc::ptr_eq(&doc.layers[0], &layer));
    }

    /// The limit is one for all of a document's stored art: with room for two of three symbols, the
    /// third keeps its lines, and with one more unit of work all three wrap.
    #[test]
    fn stored_art_shares_one_limit() {
        for (short, wrapped) in [(0, [1, 1, 1]), (1, [1, 1, 0])] {
            let mut doc = Document::new(200.0, 200.0);
            for name in ["A", "B", "C"] {
                let art = art(&mut doc);
                doc.symbols.push(Symbol { name: name.into(), art, dynamic: false });
            }
            let units = symbol_wrap_copy_units(&doc.symbols[0].art, true);
            assert!(units > 1);
            let third = doc.symbols[2].art.clone();
            assert_eq!(wrap_stored_art(&mut doc, 3 * units - short), short == 1);
            let got: Vec<usize> = doc.symbols.iter().map(|s| text_in(&s.art).wrap.len()).collect();
            assert_eq!(got, wrapped);
            assert_eq!(Arc::ptr_eq(&doc.symbols[2].art, &third), short == 1);
        }
    }

    /// Art past the limit loses the wrap shapes of an earlier layout.
    #[test]
    fn stored_art_past_the_limit_has_no_wrap() {
        let mut doc = Document::new(200.0, 200.0);
        let art = art(&mut doc);
        doc.symbols.push(Symbol { name: "A".into(), art, dynamic: false });
        assert!(!wrap_stored_art(&mut doc, usize::MAX));
        assert_eq!(shapes_in(&doc.symbols[0].art), AROUND);
        assert!(wrap_stored_art(&mut doc, 1));
        assert!(text_in(&doc.symbols[0].art).wrap.is_empty());
    }

    /// Point type that wraps other type is measured first, so its box is that of its characters.
    #[test]
    fn type_wraps_around_the_measured_box_of_other_type() {
        let mut doc = Document::new(200.0, 200.0);
        let mut members = stack(&mut doc);
        let label = TextObject::point(Point::new(20.0, 30.0), "MMMM", Default::default());
        let mut label = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(label)));
        label.extras_mut().wrap = Some(TextWrap::default());
        members[1] = Arc::new(label);
        let art = Arc::new(Node::group(doc.alloc_id(), members));
        doc.symbols.push(Symbol { name: "Label".into(), art, dynamic: false });

        assert!(!wrap_stored_art(&mut doc, usize::MAX));
        let members = doc.symbols[0].art.children().unwrap();
        let NodeKind::Text(label) = &members[1].kind else { panic!("point type") };
        assert!(label.cached_bounds.is_some());
        let NodeKind::Text(body) = &members[0].kind else { panic!("area type") };
        assert_eq!(body.wrap.len(), 1);
        assert_eq!(body.wrap[0].path.bounds(), members[1].geometric_bounds());
    }
}
