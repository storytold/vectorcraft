//! What a live object clips by as the clipping path of a clip group, to measure one that only partly
//! clips.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use super::kind::NodeKind;
use super::{Affine, Arc, Node, Rect, shapes};
use crate::hit::{LIVE_KEPT_SIZE, art_size};

/// The shapes a live object clips by ([`Node::evaluated_clip`]).
pub(crate) struct EvaluatedShapes {
    /// The objects in its evaluated art that supply the shapes. None of them is live.
    pub(crate) sources: Vec<Arc<Node>>,
    /// The union of their geometric boxes, `None` when nothing clips.
    pub(crate) bounds: Option<Rect>,
    /// The [`art_size`] of the sources.
    pub(crate) size: usize,
    /// The [`art_size`] of all the evaluated art, with the parts of it that do not clip.
    pub(crate) made: usize,
}

/// A live object measured by [`Node::evaluated_clip`]: the object and the inputs of its type's
/// measure as they were, what it gave and the sizes of both.
struct Kept {
    node: Node,
    inputs: Option<u64>,
    shapes: Option<Rc<EvaluatedShapes>>,
    size: usize,
}

/// How many objects [`Node::evaluated_clip`] keeps the shapes of on each thread.
const SHAPES_KEPT: usize = 256;

/// How many of them share an id: an object on the page and the copy that a transform preview places.
const SHAPES_KEPT_EACH: usize = 2;

// Not carried: a cache, which costs only time where it is empty.
thread_local! {
    /// The live objects [`Node::evaluated_clip`] keeps the shapes of, the last one read at the back,
    /// and the sum of their sizes.
    static KEPT: RefCell<(VecDeque<Kept>, usize)> = const { RefCell::new((VecDeque::new(), 0)) };
}

#[cfg(test)]
thread_local! {
    /// How many live objects [`Node::evaluated_clip`] evaluated on this thread.
    static CLIPS_EVALUATED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Node {
    /// Whether this is a blend, envelope, Repeat or Intertwine group that holds something which adds
    /// nothing to the region it clips to ([`Self::clip_shapes`]): a symbol instance, a guide or a
    /// hidden member. As a clipping path it is measured by the shapes it clips by
    /// ([`Self::clip_box`]). A clipped Repeater clips to its boundary whatever it repeats.
    pub fn clips_in_part(&self) -> bool {
        let any = |nodes: &[Arc<Node>]| nodes.iter().any(|c| c.adds_box_without_clipping());
        match &self.kind {
            NodeKind::Blend { children, .. } | NodeKind::Intertwine { children } => any(children),
            NodeKind::Envelope { content, .. } => any(content),
            NodeKind::Repeat(r) => !matches!(&r.kind, crate::RepeatKind::Repeater(g) if g.clipped) && any(r.repeated()),
            _ => false,
        }
    }

    /// Whether an object that supplies shapes to the region this object clips to, itself or at any
    /// depth of its groups, layers and nested clip groups, clips only in part
    /// ([`Self::clips_in_part`]).
    pub(crate) fn holds_clip_in_part(&self) -> bool {
        self.clip_sources().map_or_else(|| self.clips_in_part(), |sources| sources.into_iter().any(|n| n.clips_in_part()))
    }

    /// Whether the box of this member of a live object takes in art that adds nothing to a region.
    /// A clip group's box is already that of what clips.
    fn adds_box_without_clipping(&self) -> bool {
        !self.visible
            || match &self.kind {
                NodeKind::Path { guide: true, .. } | NodeKind::SymbolInstance { .. } => true,
                NodeKind::Group { children, clip: false } | NodeKind::Layer { children, .. } => {
                    children.iter().skip(usize::from(self.extras().shaper.is_some())).any(|c| c.adds_box_without_clipping())
                }
                _ => self.clips_in_part(),
            }
    }

    /// What [`Self::evaluated_clip`] holds of this object besides its shapes ([`held_size`]). `None`
    /// when that alone is more than [`LIVE_KEPT_SIZE`], so the object is not evaluated.
    pub(crate) fn clip_evaluation_size(&self) -> Option<usize> {
        Some(held_size(self)).filter(|own| *own <= LIVE_KEPT_SIZE)
    }

    /// The shapes this live object clips by, evaluated, when it clips only in part
    /// ([`Self::clips_in_part`]). `None` for other objects, and for one whose evaluation makes more
    /// than [`LIVE_KEPT_SIZE`] objects and anchors or that holds more together with its shapes: such
    /// objects are measured whole. The shapes are kept until the object or the installed fonts
    /// change, because boxes are read on every pointer move.
    pub(crate) fn evaluated_clip(&self) -> Option<Rc<EvaluatedShapes>> {
        if !self.clips_in_part() {
            return None;
        }
        let inputs = crate::live::type_ink_inputs();
        let kept = KEPT.with_borrow_mut(|(kept, _)| {
            let found = kept.iter().position(|k| k.node.id == self.id && k.inputs == inputs && k.node == *self)?;
            let found = kept.remove(found)?;
            let shapes = found.shapes.clone();
            kept.push_back(found);
            Some(shapes)
        });
        if let Some(shapes) = kept {
            return shapes;
        }
        let own = self.clip_evaluation_size()?;
        #[cfg(test)]
        CLIPS_EVALUATED.with(|c| c.set(c.get() + 1));
        let shapes = self.evaluate_clip().filter(|shapes| own.saturating_add(shapes.size) <= LIVE_KEPT_SIZE).map(Rc::new);
        let size = own.saturating_add(shapes.as_ref().map_or(0, |shapes| shapes.size));
        KEPT.with_borrow_mut(|(kept, total)| {
            loop {
                let mut same = kept.iter().enumerate().filter(|(_, k)| k.node.id == self.id).map(|(i, _)| i);
                let oldest = same.next().filter(|_| same.count() + 1 >= SHAPES_KEPT_EACH);
                let full = kept.len() >= SHAPES_KEPT || total.saturating_add(size) > LIVE_KEPT_SIZE;
                let Some(old) = oldest.or(full.then_some(0)).and_then(|i| kept.remove(i)) else { break };
                *total = total.saturating_sub(old.size);
            }
            kept.push_back(Kept { node: self.clone(), inputs, shapes: shapes.clone(), size });
            *total = total.saturating_add(size);
        });
        shapes
    }

    /// The shapes for [`Self::evaluated_clip`]. Type in an envelope is measured by the box of its
    /// glyphs, bent by the envelope, as an envelope's own box is. This crate has the box of the glyphs
    /// and not their outlines ([`crate::live::set_type_ink`]), so the bent box can reach past the bent
    /// glyphs. A placed document is measured by its frame, as its own box is, although it clips by its
    /// art: reading the file here would put file access on pointer moves. Art past the frame is then
    /// outside the box.
    fn evaluate_clip(&self) -> Option<EvaluatedShapes> {
        let type_box = |n: &Node| {
            matches!(n.kind, NodeKind::Text(_)).then(|| match crate::live::envelope_content_geometry(&Arc::new(n.clone()), Affine::IDENTITY, false) {
                Some(b) => Node::path(n.id, shapes::rectangle(b), Default::default()),
                None => Node::group(n.id, vec![]),
            })
        };
        let mut source = region_source(self, false, &mut std::iter::empty());
        let mut limited = vec![];
        if holds_mask(self, true) {
            let (masked, bare) = (crate::pattern::kept_instances(self), crate::pattern::kept_instances(&source));
            limited = masked.iter().zip(&bare).map(|(masked, bare)| masked != bare).collect();
        }
        if limited.contains(&true) {
            source = region_source(self, false, &mut limited.iter().copied());
        }
        let art = crate::live::expanded_for_measuring(&source, Some(&type_box), LIVE_KEPT_SIZE)?;
        let made = art_size(std::slice::from_ref(&art));
        let sources: Vec<Arc<Node>> = art.clip_sources()?.into_iter().map(without_masks).collect();
        let size = sources.iter().map(|n| art_size(std::slice::from_ref(&**n))).fold(0, usize::saturating_add);
        let bounds = sources.iter().fold(None, |acc, n| craft_geom::union_opt(acc, n.geometric(None)));
        Some(EvaluatedShapes { sources, bounds, size, made })
    }

    /// The objects this object is measured by as the clipping path of a clip group:
    /// [`Self::clip_objects`], with the shapes of the live ones that clip only in part
    /// ([`Self::clips_in_part`]) in place of those.
    pub(crate) fn clip_measured(self: &Arc<Self>) -> Vec<Arc<Node>> {
        let measured = |n: &Arc<Node>| n.evaluated_clip().map_or_else(|| vec![n.clone()], |shapes| shapes.sources.clone());
        self.clip_objects().into_iter().flat_map(measured).collect()
    }
}

/// The size of `n` as [`Node::evaluated_clip`] keeps it: its [`art_size`] with the anchors of its
/// Intertwine areas, and the same of the art of its opacity masks.
fn held_size(n: &Node) -> usize {
    let mut size = 0usize;
    n.walk(&mut |c| {
        let areas = crate::intertwine::tier_areas(c).fold(0, |total: usize, (_, area)| total.saturating_add(area.anchor_count()));
        let mask = c.extras().mask.as_ref().map_or(0, |m| held_size(&m.art));
        size = [1, c.own_anchors(), areas, mask].into_iter().fold(size, usize::saturating_add);
    });
    size
}

/// Whether `n` or an object in it has an opacity mask, with `enabled` one that is not disabled.
fn holds_mask(n: &Node, enabled: bool) -> bool {
    let mut any = false;
    n.walk(&mut |c| any |= c.extras().mask.as_ref().is_some_and(|m| !(enabled && m.disabled)));
    any
}

/// `n` without the opacity masks in it.
fn without_masks(n: &Arc<Node>) -> Arc<Node> {
    if !holds_mask(n, false) {
        return n.clone();
    }
    let mut out = (**n).clone();
    if let Some(extras) = out.extras_if_any() {
        extras.mask = None;
    }
    out.children_mut().into_iter().flatten().for_each(|c| *c = without_masks(c));
    Arc::new(out)
}

/// `n` to evaluate for its region, with a path of its frame in place of every placed document, whose
/// art would be read from its file. The opacity masks in it add nothing to a region and are left out,
/// except the enabled ones in a Repeat that keeps fewer instances because of them
/// ([`crate::pattern::kept_instances`]). `limited` tells which Repeats do, in the order of
/// [`Node::walk`], and `masks` whether `n` is in one.
fn region_source(n: &Node, masks: bool, limited: &mut dyn Iterator<Item = bool>) -> Node {
    let mut out = n.clone();
    if let Some(extras) = out.extras_if_any()
        && !(masks && extras.mask.as_ref().is_some_and(|m| !m.disabled))
    {
        extras.mask = None;
    }
    // Read for every Repeat, so the later ones read their own.
    let own = matches!(n.kind, NodeKind::Repeat(_)) && limited.next().unwrap_or(false);
    let masks = masks || own;
    if let NodeKind::PlacedDocument(p) = &n.kind {
        out.kind = Node::path(n.id, shapes::rectangle(p.natural()).transformed(p.xf), Default::default()).kind;
    } else if let Some(children) = out.children_mut() {
        children.iter_mut().for_each(|c| *c = Arc::new(region_source(c, masks, limited)));
    }
    out
}

#[cfg(test)]
mod tests {
    use craft_geom::Point;
    use craft_geom::kurbo::Shape as _;

    use super::*;
    use crate::live::{BlendSpacing, BlendSpec, EnvelopeKind};
    use crate::{Document, NodeId, OpacityMask, RepeatKind, RepeatSpec, TextKind, TextObject};

    fn square(id: u64, x: f64, y: f64, side: f64) -> Arc<Node> {
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, y, x + side, y + side)), Default::default()))
    }

    fn instance(id: u64, x: f64) -> Arc<Node> {
        Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::translate((x, 0.0)) }))
    }

    /// Clip group 100 with art far wider than any clipping path here.
    fn clip(mask: &Arc<Node>) -> Node {
        Node::new(NodeId(100), NodeKind::Group { children: vec![mask.clone(), square(101, -2000.0, -2000.0, 4000.0)], clip: true })
    }

    /// Of a nested clip group only the clipping path shapes a region, below its art or above it.
    #[test]
    fn a_nested_clip_group_is_read_by_its_clipping_path_wherever_it_lies() {
        let mut mask = (*square(102, 0.0, 0.0, 40.0)).clone();
        mask.set_clipping_path(true);
        let mut nested = clip(&Arc::new(mask));
        for on_top in [false, true] {
            if on_top {
                nested.children_mut().unwrap().reverse();
            }
            let holds = |id: u64| nested.live_clip_source_has(&|n: &Node| n.id == NodeId(id));
            assert_eq!((holds(102), holds(101)), (true, false), "the clipping path on top: {on_top}");
        }
    }

    /// The box of the region `mask` clips to, in the axes `to` takes the page to.
    fn region(mask: &Node, to: Affine) -> Option<Rect> {
        mask.clip_shapes(None).into_iter().map(|(path, _)| (to * path).bounding_box()).reduce(|a, b| a.union(b))
    }

    #[track_caller]
    fn assert_close(a: Option<Rect>, b: Option<Rect>, what: &str) {
        let (Some(a), Some(b)) = (a, b) else { panic!("{what}: {a:?} and {b:?}") };
        let far = [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].into_iter().map(f64::abs).fold(0.0, f64::max);
        assert!(far < 1e-6, "{what}: {a:?} and {b:?}");
    }

    fn grid(source: Vec<Arc<Node>>) -> Node {
        Node::new(NodeId(50), NodeKind::Repeat(RepeatSpec::grid(source, 5.0, 5.0)))
    }

    fn envelope(content: Vec<Arc<Node>>) -> Node {
        let kind = EnvelopeKind::Warp { style: "arc".into(), bend: 40.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
        let kind = NodeKind::Envelope {
            content,
            kind: Box::new(kind),
            frame: Box::new(Affine::IDENTITY),
            options: Default::default(),
            fidelity: 50.0,
            editing: false,
        };
        Node::new(NodeId(50), kind)
    }

    /// Makes the object with an id that stands beside the square of a live object.
    type Member<'a> = &'a dyn Fn(u64) -> Arc<Node>;

    fn blend(other: Member) -> Node {
        let key = |id: u64, y: f64| Arc::new(Node::group(NodeId(id), vec![square(id + 1, 0.0, y, 20.0), other(id + 2)]));
        let spec = BlendSpec { spacing: BlendSpacing::Steps(2), ..Default::default() };
        Node::new(NodeId(50), NodeKind::Blend { children: vec![key(10, 0.0), key(20, 60.0)], spec: Box::new(spec) })
    }

    /// A Repeat, a blend and an envelope of a square beside a symbol instance, a guide or a hidden
    /// path: as the clipping path of a clip group, alone, in a group or in a nested clip group, each
    /// gives the clip group the box of the region it clips to, on the page, in turned axes and where
    /// a transform places it.
    #[test]
    fn a_live_object_that_clips_in_part_is_measured_by_its_shapes() {
        let doc = Document::new(400.0, 400.0);
        let symbols = doc.symbol_boxes();
        let guide = |id: u64| {
            let mut n = square(id, 300.0, 0.0, 20.0);
            if let NodeKind::Path { guide, .. } = &mut Arc::make_mut(&mut n).kind {
                *guide = true;
            }
            n
        };
        let hidden = |id: u64| {
            let mut n = square(id, 300.0, 0.0, 20.0);
            Arc::make_mut(&mut n).visible = false;
            n
        };
        let placed = |id: u64| instance(id, 300.0);
        let turn = Affine::rotate(0.5);
        let others: [(&str, Member); 3] = [("an instance", &placed), ("a guide", &guide), ("a hidden path", &hidden)];
        for (what, other) in others {
            let beside = || vec![square(1, 0.0, 0.0, 20.0), other(2)];
            let mut masks = vec![("a Repeat", grid(beside())), ("an envelope", envelope(beside()))];
            // The steps between guides and between hidden paths can clip.
            if what == "an instance" {
                masks.push(("a blend", blend(other)));
            }
            for (live, mask) in masks {
                let mask = Arc::new(mask);
                assert!(mask.clips_in_part(), "{live} with {what}");
                let page = region(&mask, Affine::IDENTITY);
                let whole = mask.geometric_bounds_with(&symbols).unwrap();
                assert!(page.unwrap().width() + 10.0 < whole.width(), "{live} with {what}: {page:?} in {whole:?}");
                let grouped = Arc::new(Node::group(NodeId(60), vec![mask.clone()]));
                let mut nested = clip(&grouped);
                nested.id = NodeId(70);
                let nested = Arc::new(nested);
                for (held, path) in [("alone", &mask), ("in a group", &grouped), ("in a nested clip group", &nested)] {
                    let what = format!("{live} with {what}, {held}");
                    let clip = clip(path);
                    assert_close(clip.geometric_bounds_with(&symbols), page, &what);
                    assert_close(clip.visual_bounds_with(&symbols), page, &what);
                    assert_close(clip.bounds_in_frame(&symbols, turn, true), region(&mask, turn), &format!("{what}, in turned axes"));
                    let mut turned = clip.clone();
                    turned.transform(turn, false);
                    assert_close(clip.bounds_in(&symbols, turn, false), turned.geometric_bounds_with(&symbols), &format!("{what}, turned"));
                }
            }
        }
    }

    /// A Repeat that clips is measured with all its instances while the room for copies is limited, and
    /// the measure, which is kept, takes none of that room.
    #[test]
    fn a_live_clip_is_measured_whole_without_room_for_copies() {
        let clip = clip(&Arc::new(grid(vec![square(1, 0.0, 0.0, 20.0), instance(2, 300.0)])));
        let (measured, made) = crate::live::with_copy_room(0, || clip.geometric_bounds());
        assert_eq!(made, crate::live::CopiesMade::default());
        let measured = measured.unwrap();
        assert!(measured.width() > 300.0 && measured.height() > 60.0, "three columns and rows: {measured:?}");
        assert_eq!(clip.geometric_bounds(), Some(measured));
    }

    /// Hidden type in an envelope that clips adds nothing to the region or to its box.
    #[test]
    fn hidden_type_in_an_envelope_adds_nothing_to_its_region() {
        let mut text = Node::new(NodeId(2), NodeKind::Text(Box::new(TextObject::point(Point::new(300.0, 10.0), "Hi", Default::default()))));
        text.visible = false;
        let mask = Arc::new(envelope(vec![square(1, 0.0, 0.0, 20.0), Arc::new(text)]));
        let outline = |n: &Node| matches!(n.kind, NodeKind::Text(_)).then(|| (*square(n.id.0, 300.0, 0.0, 20.0)).clone());
        assert_eq!(mask.clip_shapes(Some(&outline)).len(), 1);
        assert_close(clip(&mask).geometric_bounds(), region(&mask, Affine::IDENTITY), "the region of the square");
    }

    /// A blend of symbol instances alone clips to nothing.
    #[test]
    fn a_blend_of_instances_gives_no_box() {
        let children = vec![instance(1, 0.0), instance(2, 100.0)];
        let spec = BlendSpec { spacing: BlendSpacing::Steps(2), ..Default::default() };
        let mask = Arc::new(Node::new(NodeId(50), NodeKind::Blend { children, spec: Box::new(spec) }));
        assert!(mask.clip_shapes(None).is_empty());
        assert_eq!(clip(&mask).geometric_bounds(), None);
    }

    /// The shapes are evaluated once for an unchanged object and again when it changes.
    #[test]
    fn the_shapes_are_kept_until_the_object_changes() {
        let evaluated = || CLIPS_EVALUATED.with(std::cell::Cell::get);
        let before = evaluated();
        for (side, evaluations) in [(20.0, 1), (30.0, 2)] {
            let mask = Arc::new(grid(vec![square(1, 0.0, 0.0, side), instance(2, 300.0)]));
            for _ in 0..3 {
                assert_close(clip(&mask).geometric_bounds(), region(&mask, Affine::IDENTITY), "the region");
            }
            assert_eq!(evaluated() - before, evaluations);
        }
    }

    /// The copy that a transform preview places, which has the id of the object on the page and
    /// changes on each pointer move, leaves the shapes of that object kept.
    #[test]
    fn a_placed_copy_leaves_the_shapes_of_its_original_kept() {
        let evaluated = || CLIPS_EVALUATED.with(std::cell::Cell::get);
        let mask = |x: f64| Arc::new(grid(vec![square(1, x, 0.0, 20.0), instance(2, 300.0)]));
        let page = mask(0.0);
        clip(&page).geometric_bounds();
        let before = evaluated();
        for moved in 1..=5 {
            clip(&mask(moved as f64)).geometric_bounds();
            assert_eq!(evaluated() - before, moved);
            assert_close(clip(&page).geometric_bounds(), region(&page, Affine::IDENTITY), "the object on the page");
            assert_eq!(evaluated() - before, moved, "the object on the page after move {moved}");
        }
    }

    /// A zigzag about 1 pt high with `anchors` anchors, 1000 of them to the point.
    fn dense(id: u64, anchors: usize) -> Arc<Node> {
        let points: Vec<Point> = (0..anchors).map(|i| Point::new(i as f64 / 1000.0, (i % 2) as f64)).collect();
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true));
        Arc::new(Node::path(NodeId(id), path, Default::default()))
    }

    /// A Repeat of a path with thousands of anchors beside a symbol instance is evaluated while its
    /// copies hold fewer than the limit of objects and anchors in all.
    #[test]
    fn a_repeat_of_a_dense_path_is_measured_by_its_shapes() {
        let doc = Document::new(400.0, 400.0);
        let symbols = doc.symbol_boxes();
        for (side, anchors) in [(3, 5_000), (10, 1_000)] {
            let mut mask = grid(vec![dense(1, anchors), instance(2, 300.0)]);
            if let NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Grid { rows, cols, .. }, .. }) = &mut mask.kind {
                (*rows, *cols) = (side, side);
            }
            let mask = Arc::new(mask);
            let page = region(&mask, Affine::IDENTITY);
            let whole = mask.geometric_bounds_with(&symbols).unwrap();
            assert!(page.unwrap().width() + 10.0 < whole.width(), "{side} by {side}: {page:?} in {whole:?}");
            assert_close(clip(&mask).geometric_bounds_with(&symbols), page, &format!("{side} by {side}"));
        }
    }

    /// The evaluation takes each object and anchor it makes from its limit once, however dense the
    /// paths are.
    #[test]
    fn the_limit_counts_each_generated_object_and_anchor_once() {
        let beside = || vec![dense(1, 100), instance(2, 300.0)];
        let key = |id: u64| Arc::new(Node::group(NodeId(id), vec![dense(id + 1, 100), instance(id + 2, 300.0)]));
        let spec = BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() };
        let blend = Node::new(NodeId(50), NodeKind::Blend { children: vec![key(10), key(20)], spec: Box::new(spec) });
        let nested = Node::group(NodeId(60), vec![Arc::new(grid(beside())), Arc::new(envelope(beside()))]);
        for (what, mask) in [("a Repeat", grid(beside())), ("an envelope", envelope(beside())), ("a blend", blend), ("both in a group", nested)] {
            let made = |limit: usize| crate::live::expanded_for_measuring(&mask, None, limit);
            let art = made(LIVE_KEPT_SIZE).unwrap();
            // A group around the live objects is not generated.
            let size = art_size(std::slice::from_ref(&art)) - usize::from(matches!(mask.kind, NodeKind::Group { .. }));
            assert!(size > 100, "{what}: {size}");
            assert!(made(size).is_some(), "{what}: room for {size}");
            assert!(made(size - 1).is_none(), "{what}: room for one less than {size}");
        }
    }

    /// An object too large to evaluate for its box is measured whole, and is not tried again while
    /// it is unchanged. The evaluation leaves no trace in the count of refusals.
    #[test]
    fn an_object_too_large_to_evaluate_is_measured_whole() {
        // Eight copies of the path fit the limit, and the Repeat makes nine.
        let mask = Arc::new(grid(vec![dense(1, LIVE_KEPT_SIZE / 8 - 8), instance(2, 300.0)]));
        let (evaluated, refusals) = (CLIPS_EVALUATED.with(std::cell::Cell::get), crate::live::generation_refusals());
        for _ in 0..2 {
            assert_eq!(clip(&mask).geometric_bounds(), mask.geometric_bounds());
        }
        assert_eq!(CLIPS_EVALUATED.with(std::cell::Cell::get) - evaluated, 1);
        assert_eq!(crate::live::generation_refusals(), refusals);
    }

    /// The size an object is kept under counts its Intertwine areas and the art of its opacity masks,
    /// and an object that holds more than the limit in them is measured whole without an evaluation.
    #[test]
    fn the_kept_size_counts_intertwine_areas_and_opacity_masks() {
        let area = |anchors: usize| dense(9, anchors).path_data().cloned().unwrap();
        let mask = |masked: usize| {
            let mut member = (*square(1, 0.0, 0.0, 20.0)).clone().with_mask(Some(Box::new(OpacityMask::new((*dense(3, masked)).clone(), true))));
            member.extras_mut().intertwine = Some(Box::new(area(5_000)));
            member.extras_mut().intertwine_tiers = vec![area(3_000)];
            Arc::new(Node::new(NodeId(50), NodeKind::Intertwine { children: vec![Arc::new(member), instance(2, 300.0)] }))
        };
        let small = mask(2_000);
        let shapes = small.evaluated_clip().unwrap();
        let kept = KEPT.with_borrow(|(kept, _)| kept.back().map(|k| k.size)).unwrap();
        // The group, the instance and the art of the mask, and the square with its anchors.
        assert_eq!(kept - shapes.size, 3 + 5 + 5_000 + 3_000 + 2_000);

        let large = mask(LIVE_KEPT_SIZE);
        let evaluated = CLIPS_EVALUATED.with(std::cell::Cell::get);
        assert_eq!(clip(&large).geometric_bounds(), large.geometric_bounds());
        assert_eq!(CLIPS_EVALUATED.with(std::cell::Cell::get), evaluated);
    }

    /// Type whose frame or path has `anchors` anchors.
    fn dense_type(id: u64, on_path: bool, anchors: usize) -> Arc<Node> {
        let path = dense(id, anchors).path_data().cloned().unwrap();
        let mut text = TextObject::point(Point::ZERO, "Hi", Default::default());
        text.kind = if on_path { TextKind::OnPath { path, start: 0.0, end: None } } else { TextKind::Area { frame: path } };
        Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(text))))
    }

    /// The size an object is kept under counts the frames and paths of its type and the reshaped
    /// outline a Repeater keeps of its boundary. An object that holds more than the limit in one of
    /// them is not evaluated.
    #[test]
    fn the_kept_size_counts_type_frames_and_reshaped_boundaries() {
        let repeater = |anchors: usize| {
            let mut spec = RepeatSpec::repeater(vec![square(1, 0.0, 0.0, 20.0), instance(2, 40.0)], square(5, 0.0, 0.0, 300.0));
            let RepeatKind::Repeater(options) = &mut spec.kind else { panic!("a Repeater") };
            options.clipped = false;
            let outline = dense(9, anchors).path_data().cloned().unwrap();
            let distortion = crate::repeater::BoundaryDistortion { outline: Some((outline, craft_geom::FillRule::NonZero)), effects: vec![] };
            options.boundary_distortion = Some(Box::new(distortion));
            Node::new(NodeId(50), NodeKind::Repeat(spec))
        };
        let typed = |on_path: bool, anchors: usize| envelope(vec![dense_type(1, on_path, anchors), instance(2, 300.0)]);
        // The other objects and their anchors: the envelope, the type and the instance, or the
        // Repeater, the instance and two squares.
        for (what, [small, large], others) in [
            ("area type", [2_000, LIVE_KEPT_SIZE].map(|anchors| typed(false, anchors)), 3),
            ("type on a path", [2_000, LIVE_KEPT_SIZE].map(|anchors| typed(true, anchors)), 3),
            ("a Repeater", [2_000, LIVE_KEPT_SIZE].map(repeater), 4 + 8),
        ] {
            assert_eq!(held_size(&small), others + 2_000, "{what}");
            let evaluated = CLIPS_EVALUATED.with(std::cell::Cell::get);
            assert!(large.clips_in_part() && large.evaluated_clip().is_none(), "{what}");
            assert_eq!(CLIPS_EVALUATED.with(std::cell::Cell::get), evaluated, "{what}");
        }
    }

    /// The copies of dense type frames in a Repeat and in the steps of a blend are taken from the limit
    /// of the evaluation, and count in the size of its art.
    #[test]
    fn the_limit_counts_the_anchors_of_copied_type_frames() {
        let spec = BlendSpec { spacing: BlendSpacing::Steps(7), ..Default::default() };
        let mut second = dense_type(2, false, 1_000);
        Arc::make_mut(&mut second).transform(Affine::translate((0.0, 50.0)), false);
        let children = vec![dense_type(1, false, 1_000), second];
        let blend = Node::new(NodeId(50), NodeKind::Blend { children, spec: Box::new(spec) });
        for (what, mask) in [("a Repeat", grid(vec![dense_type(1, false, 1_000)])), ("a blend", blend)] {
            assert!(crate::live::expanded_for_measuring(&mask, None, 9_000).is_none(), "{what}");
            let art = crate::live::expanded_for_measuring(&mask, None, 9_100).unwrap();
            assert!(art_size(&[art]) > 9_000, "{what}");
        }
    }

    /// What an object stores beside its members counts in the size of each copy: the outlines that
    /// type wraps around, the uncut outline of a path with live corners, a blend's spine and the
    /// outline of an envelope.
    #[test]
    fn the_size_of_a_copy_counts_all_the_outlines_it_stores() {
        let outline = |anchors: usize| dense(9, anchors).path_data().cloned().unwrap();
        let mut wrapped = (*dense_type(1, false, 100)).clone();
        if let NodeKind::Text(t) = &mut wrapped.kind {
            t.wrap = vec![crate::WrapShape { path: outline(700), member_ends: vec![], wrap: Default::default() }];
        }
        let mut cut = (*dense(2, 100)).clone();
        if let NodeKind::Path { live, .. } = &mut cut.kind {
            let base = outline(700);
            *live = Some(Box::new(crate::LiveShape::Path { base, radii: vec![], kinds: vec![], radii_relative: false }));
        }
        let spec = BlendSpec { spine: Some(outline(792)), ..Default::default() };
        let blend =
            Node::new(NodeId(3), NodeKind::Blend { children: vec![square(4, 0.0, 0.0, 20.0), square(5, 50.0, 0.0, 20.0)], spec: Box::new(spec) });
        let mut bent = envelope(vec![square(6, 0.0, 0.0, 20.0)]);
        if let NodeKind::Envelope { kind, .. } = &mut bent.kind {
            **kind = EnvelopeKind::TopObject { path: outline(796), corners: None, axes: None };
        }
        for (what, n, objects) in [("type", wrapped, 1), ("a path", cut, 1), ("a blend", blend, 3), ("an envelope", bent, 2)] {
            assert_eq!(held_size(&n), 800 + objects, "{what}");
            // Copies in the evaluation take the same from its limit.
            let copies = grid(vec![Arc::new(n)]);
            assert!(crate::live::expanded_for_measuring(&copies, None, 9 * 800).is_none(), "{what}");
        }
    }

    /// A Repeat whose source has an opacity mask of 250,000 instances keeps one of its own. Its box is
    /// that of the one copy, on its own and in an envelope.
    #[test]
    fn opacity_masks_that_limit_a_repeat_limit_its_box() {
        let masked = || {
            let mut art = grid(vec![square(4, 0.0, 0.0, 1.0)]);
            if let NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Grid { rows, cols, .. }, .. }) = &mut art.kind {
                (*rows, *cols) = (500, 500);
            }
            Arc::new((*square(1, 0.0, 0.0, 20.0)).clone().with_mask(Some(Box::new(OpacityMask::new(art, true)))))
        };
        let limited = Arc::new(grid(vec![masked(), instance(2, 300.0)]));
        let mut single = grid(vec![square(1, 0.0, 0.0, 20.0), instance(2, 300.0)]);
        if let NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Grid { rows, cols, .. }, .. }) = &mut single.kind {
            (*rows, *cols) = (1, 1);
        }
        let single = Arc::new(single);
        assert_close(region(&limited, Affine::IDENTITY), region(&single, Affine::IDENTITY), "the region of one copy");
        assert_close(clip(&limited).geometric_bounds(), region(&limited, Affine::IDENTITY), "the box of one copy");
        let shapes = limited.evaluated_clip().unwrap();
        assert!(!shapes.sources.iter().any(|n| holds_mask(n, false)), "the kept shapes hold no masks");
        let bent = |n: &Arc<Node>| clip(&Arc::new(envelope(vec![n.clone()]))).geometric_bounds();
        assert_close(bent(&limited), bent(&single), "the box of one copy in an envelope");

        // Two limited Repeats, the first with another Repeat in its source.
        let nested = Arc::new(grid(vec![masked(), Arc::new(grid(vec![square(7, 0.0, 0.0, 5.0)]))]));
        let both = Arc::new(Node::new(NodeId(51), NodeKind::Intertwine { children: vec![nested, limited] }));
        assert_close(clip(&both).geometric_bounds(), region(&both, Affine::IDENTITY), "the box of two limited Repeats");
    }

    /// Dense opacity masks that do not change how many copies a Repeat or a Repeater makes, and
    /// disabled ones in a Repeat that another mask limits, are left out of the evaluation.
    #[test]
    fn opacity_masks_that_limit_no_copies_are_left_out() {
        let masked = |anchors: usize, disabled: bool| {
            let mut mask = OpacityMask::new((*dense(3, anchors)).clone(), true);
            mask.disabled = disabled;
            Arc::new((*square(1, 0.0, 0.0, 20.0)).clone().with_mask(Some(Box::new(mask))))
        };
        let mut repeater = RepeatSpec::repeater(vec![masked(20_000, false), instance(2, 40.0)], square(5, 0.0, 0.0, 300.0));
        let RepeatKind::Repeater(options) = &mut repeater.kind else { panic!("a Repeater") };
        options.clipped = false;
        let repeater = Node::new(NodeId(50), NodeKind::Repeat(repeater));
        // The mask on the second square makes 10,000 instances, so the Repeat keeps 25 of its 36.
        let mut art = grid(vec![square(4, 0.0, 0.0, 1.0)]);
        if let NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Grid { rows, cols, .. }, .. }) = &mut art.kind {
            (*rows, *cols) = (100, 100);
        }
        let limiting = Arc::new((*square(6, 0.0, 0.0, 20.0)).clone().with_mask(Some(Box::new(OpacityMask::new(art, true)))));
        let mut limited = grid(vec![masked(20_000, true), limiting, instance(2, 300.0)]);
        if let NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Grid { rows, cols, .. }, .. }) = &mut limited.kind {
            (*rows, *cols) = (6, 6);
        }
        let repeat = grid(vec![masked(40_000, false), instance(2, 300.0)]);
        for (what, mask) in [("a Repeat", repeat), ("a Repeater", repeater), ("a limited Repeat", limited)] {
            let mask = Arc::new(mask);
            assert!(mask.evaluated_clip().is_some(), "{what}");
            assert_close(clip(&mask).geometric_bounds(), region(&mask, Affine::IDENTITY), what);
        }
    }

    /// The copies of dense opacity masks are taken from the limit of the evaluation.
    #[test]
    fn the_limit_counts_the_anchors_of_copied_opacity_masks() {
        let masked = (*square(1, 0.0, 0.0, 20.0)).clone().with_mask(Some(Box::new(OpacityMask::new((*dense(3, 1_000)).clone(), true))));
        let mask = grid(vec![Arc::new(masked)]);
        assert!(crate::live::expanded_for_measuring(&mask, None, 9_000).is_none());
        assert!(crate::live::expanded_for_measuring(&mask, None, 9_100).is_some());
    }

    /// Text Wrap, an envelope's contents (with type in them or not, in the page's axes or turned) and
    /// a Repeat of the clip group take the same box.
    #[test]
    fn wrap_envelopes_and_repeats_use_the_region_of_a_clip_group() {
        let mask = Arc::new(grid(vec![square(1, 0.0, 0.0, 20.0), instance(2, 300.0)]));
        let page = region(&mask, Affine::IDENTITY).unwrap();
        let clip = clip(&mask);
        let outline = crate::text::wrap_outline(&clip);
        assert_eq!(outline.subpaths.len(), 1);
        assert_close(outline.bounds(), Some(page), "the wrap outline");

        let text = TextObject::point(Point::new(10.0, 50.0), "Hi", Default::default());
        let text = Arc::new(Node::new(NodeId(102), NodeKind::Text(Box::new(text))));
        let typed = Node::new(NodeId(100), NodeKind::Group { children: vec![mask.clone(), text], clip: true });
        let frame = Affine::rotate(0.5);
        for (what, n) in [("without type", clip.clone()), ("with type", typed)] {
            let content = [Arc::new(n)];
            assert_close(crate::live::envelope_content_bounds(&content), Some(page), what);
            let (_, turned) = crate::live::envelope_content_boxes_with(&content, frame, false).unwrap();
            assert_close(Some(turned), region(&mask, frame.inverse()), &format!("{what}, turned"));
        }

        let plain = Arc::new(Node::path(NodeId(103), shapes::rectangle(page), Default::default()));
        let copies = |source: Arc<Node>| RepeatSpec::grid(vec![source], 5.0, 5.0).transforms(None);
        let (copies, expected) = (copies(Arc::new(clip)), copies(plain));
        assert_eq!((copies.len(), expected.len()), (9, 9));
        for (a, b) in copies.iter().zip(&expected) {
            for (a, b) in a.as_coeffs().into_iter().zip(b.as_coeffs()) {
                assert!((a - b).abs() < 1e-6, "{copies:?} and {expected:?}");
            }
        }
    }

    /// A clip group whose clipping path clips to where its members overlap wraps text by the region of
    /// a live member that clips only in part, also when the members are too complex to intersect.
    #[test]
    fn wrap_by_an_overlap_uses_the_region_of_a_live_member() {
        let mask = Arc::new(grid(vec![square(1, 0.0, 0.0, 20.0), instance(2, 300.0)]));
        let page = region(&mask, Affine::IDENTITY).unwrap();
        let whole = mask.geometric_bounds().unwrap();
        assert!(page.width() + 10.0 < whole.width(), "{page:?} in {whole:?}");
        let around = whole.inflate(10.0, 10.0);
        let plain = Node::path(NodeId(61), shapes::rectangle(around), Default::default());
        let points: Vec<Point> = (0..5_000).map(|i| Point::new(around.x0 + around.width() * f64::from(i) / 5_000.0, around.y0)).collect();
        let edge = [Point::new(around.x1, around.y0), Point::new(around.x1, around.y1), Point::new(around.x0, around.y1)];
        let complex = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[points, edge.to_vec()].concat(), true));
        let complex = Node::path(NodeId(61), complex, Default::default());
        for (what, other) in [("intersected", plain), ("by the shared box", complex)] {
            let mut group = Node::group(NodeId(60), vec![mask.clone(), Arc::new(other)]);
            group.extras_mut().clip_intersect = true;
            let outline = crate::text::wrap_outline(&clip(&Arc::new(group)));
            assert_eq!(outline.subpaths.len(), 1, "{what}");
            let b = outline.bounds().unwrap();
            let far = [b.x0 - page.x0, b.y0 - page.y0, b.x1 - page.x1, b.y1 - page.y1].into_iter().map(f64::abs).fold(0.0, f64::max);
            assert!(far < 1e-3, "{what}: {b:?} and {page:?}");
        }
    }

    /// Text Wrap evaluates the live clipping paths of a layer from the top down until their limit has no
    /// room, and those past it count by the box of the whole object. The evaluations are no part of
    /// the wrap work, and overlaps below keep the whole of theirs.
    #[test]
    fn text_wrap_evaluates_the_live_clipping_paths_of_a_layer_up_to_a_limit() {
        let mask = |k: u64| {
            let mut mask = grid(vec![dense(k + 1, 18_000), instance(k + 2, 300.0)]);
            mask.id = NodeId(k + 50);
            Arc::new(mask)
        };
        let clip = |k: u64, path: Arc<Node>| {
            let mut clip =
                Node::new(NodeId(k + 100), NodeKind::Group { children: vec![path, square(k + 101, -2000.0, -2000.0, 4000.0)], clip: true });
            clip.extras_mut().wrap = Some(crate::TextWrap::default());
            clip
        };
        // Area type with `clips` above it, the last one on top.
        let above_type = |clips: Vec<Node>| {
            let mut doc = Document::new(400.0, 400.0);
            let layer = doc.layers[0].id;
            for n in std::iter::once((*dense_type(9_000, false, 4)).clone()).chain(clips) {
                doc.insert(Some(layer), usize::MAX, n).unwrap();
            }
            doc
        };
        // Two have room in a layer's limit of 500,000 and three do not.
        let one = mask(1_000).clip_evaluation_size().unwrap() + mask(1_000).evaluated_clip().unwrap().made;
        assert!((166_667..=250_000).contains(&one), "{one}");

        // The box that two squares share, 10 pt wide, below three live clipping paths.
        let mut group = Node::group(NodeId(5_060), vec![square(5_061, 0.0, 0.0, 20.0), square(5_062, 10.0, 0.0, 20.0)]);
        group.extras_mut().clip_intersect = true;
        let squares = clip(5_000, Arc::new(group));
        let outline = crate::text::wrap_outline(&squares).anchor_count();
        let clips = std::iter::once(squares).chain([2_000, 3_000, 4_000].map(|k| clip(k, mask(k)))).collect();
        let doc = above_type(clips);
        let evaluated = CLIPS_EVALUATED.with(std::cell::Cell::get);
        // Each outline counts its anchors, one for the shape and one for its member boundary, and the
        // overlap of 8 anchors counts 73.
        assert_eq!(crate::text::wrap_work(&doc), 3 * 6 + outline + 2 + 73);
        assert_eq!(CLIPS_EVALUATED.with(std::cell::Cell::get) - evaluated, 3);
        let mut widths = vec![];
        crate::text::wrap_sources(&doc, |_, _, shapes| widths.extend(shapes.iter().map(|s| s.path.bounds().unwrap().width())));
        widths.sort_by(f64::total_cmp);
        let (page, whole) = (region(&mask(1_000), Affine::IDENTITY).unwrap().width(), mask(1_000).geometric_bounds().unwrap().width());
        assert!(page + 10.0 < whole, "{page} in {whole}");
        assert_eq!(widths.len(), 4);
        for (width, want) in widths.into_iter().zip([10.0, page, page, whole]) {
            assert!((width - want).abs() < 1e-3, "{width} for {want}");
        }
    }

    /// The art an evaluation makes counts whole, with the copies of a guide that clip nothing.
    #[test]
    fn an_evaluation_counts_the_art_that_does_not_clip() {
        let mut guide = dense(2, 1_000);
        if let NodeKind::Path { guide, .. } = &mut Arc::make_mut(&mut guide).kind {
            *guide = true;
        }
        let shapes = grid(vec![square(1, 0.0, 0.0, 20.0), guide]).evaluated_clip().unwrap();
        // Nine squares, each an object with 4 anchors, and nine guides.
        assert_eq!(shapes.size, 9 * 5);
        assert!(shapes.made >= 9 * 5 + 9 * 1_001, "{}", shapes.made);
    }
}
