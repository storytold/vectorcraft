//! A budget for geometry effects that are worked out only to compare objects, over all the objects of
//! a file. [`Budget::EFFECTS`] limits what the effects make of one path; this limits what they make of
//! all the objects compared together, so that a small file whose effects multiply points can't ask for
//! that much work once for each of its objects.

use std::cell::Cell;

use craft_geom::{PathData, Rect};
use vectorcraft_doc::{AppearanceItem, Node, NodeKind, TextKind};

use crate::clip::clip_takes_geometry;
use crate::geometry::{Carry, chain};
use crate::group::makes_piece;
use crate::live::expand_live_taking;
use crate::reshape::{art_cost, glyph_outlines, leaf_geometry};
use crate::{Budget, GeomContext, expand_live_for_drawing, has_geometry, measuring_effects};

/// What geometry effects may still make, or what they made: anchors, and the lines the renderer is
/// estimated to draw them with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectWork(Budget);

impl EffectWork {
    /// A budget of `anchors` anchors and `lines` lines.
    pub const fn new(anchors: usize, lines: usize) -> Self {
        Self(Budget { anchors, lines })
    }

    /// How many anchors are left, or were made.
    pub const fn anchors(self) -> usize {
        self.0.anchors
    }

    /// How many lines are left, or were made.
    pub const fn lines(self) -> usize {
        self.0.lines
    }

    /// This and `other` together.
    pub fn plus(self, other: Self) -> Self {
        Self(self.0.plus(other.0))
    }

    /// Spend `cost` when it fits; nothing is spent when it doesn't (`false`).
    pub fn take(&mut self, cost: Self) -> bool {
        self.0.take(cost.0)
    }

    /// Work out the geometry effects of `n`, of its fills and strokes, of what it holds and of its
    /// opacity masks' art, spending what they take: the outline each chain of effects starts from (the
    /// glyphs' of type, the frame of an image) and what each of its effects makes of it, a Transform's
    /// copies included. Returns what was spent, nothing for art without such effects. `None` once an
    /// effect doesn't fit in what is left: it isn't worked out, and what the ones before it took stays
    /// spent. Hidden objects count too. Symbol instances count as nothing: their art is the document's.
    pub fn work_out(&mut self, n: &Node) -> Option<Self> {
        if !reshapes(n) {
            return Some(Self::new(0, 0));
        }
        let before = self.0;
        measuring_effects(|| self.art(n, false))?;
        Some(Self(before.minus(self.0)))
    }

    /// The outlines of what `n` draws, after its effects. `held`: an effect of what holds `n` works on
    /// them, so a live object gives the art it makes.
    fn art(&mut self, n: &Node, held: bool) -> Option<Vec<PathData>> {
        self.mask(n)?;
        self.unmasked(n, held)
    }

    /// Work out the effects in the opacity mask of `n`.
    fn mask(&mut self, n: &Node) -> Option<()> {
        n.extras().mask.as_ref().map_or(Some(()), |mask| self.art(&mask.art, false).map(|_| ()))
    }

    /// [`Self::art`] without the opacity mask of `n`.
    fn unmasked(&mut self, n: &Node, held: bool) -> Option<Vec<PathData>> {
        let whole = held || own_effects(n);
        let outlines: Vec<PathData> = match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => leaf_geometry(n).map(|(path, _)| path).into_iter().collect(),
            NodeKind::Text(t) => vec![PathData::from_bezpath(&glyph_outlines(t).1).transformed(t.xf)],
            NodeKind::Image(_) => n.image_frame().map(|frame| PathData::from_bezpath(&frame)).into_iter().collect(),
            // The effects of a gradient mesh work on each of the pieces it is drawn with.
            NodeKind::Mesh(_) if whole => self.all(&expand_live_for_drawing(None, n), true)?,
            NodeKind::Blend { .. } | NodeKind::Repeat(_) if !whole => self.repeated(n)?,
            NodeKind::Blend { .. } | NodeKind::Repeat(_) => {
                // The effects of what is repeated come first; a blend's steps have the keys'.
                if matches!(n.kind, NodeKind::Repeat(_)) {
                    self.all(n.children().into_iter().flatten().map(|c| &**c), false)?;
                }
                self.room_for_outlines(n)?;
                self.all(&expand_live_for_drawing(None, n), true)?
            }
            NodeKind::Envelope { content, .. } if whole || content.iter().any(|c| reshapes(c)) => {
                if whole {
                    self.room_for_outlines(n)?;
                }
                let before = self.0;
                // The effects for each step or instance need to fit before the steps are made and bent.
                let mut unbent = *self;
                if content.iter().any(|c| repeats(c)) && unbent.all(content.iter().map(|c| &**c), false).is_none() {
                    *self = unbent;
                    return None;
                }
                let made = self.bent(n).and_then(|bent| self.all(&bent, whole));
                // They count where the bent art takes less, such as art with too many objects to make.
                let least = before.minus(unbent.0);
                self.0 = before.minus(before.minus(self.0).at_least(least));
                made?
            }
            _ if n.clips() => {
                let mut outlines = vec![];
                for (i, c) in n.children().into_iter().flatten().enumerate() {
                    self.mask(c)?;
                    outlines.extend(if i == 0 { self.clipping(c, whole, true)? } else { self.unmasked(c, whole)? });
                }
                outlines
            }
            _ => self.all(n.children().into_iter().flatten().map(|c| &**c), whole)?,
        };
        self.reshaped(n, outlines, makes_piece)
    }

    /// [`Self::unmasked`] for `n`, a clipping path or part of one: its region takes the effects of all
    /// the fills and strokes of a path, painted or not, and those of the paths in a compound path.
    /// `rows`: `n` isn't such a path in a compound path, whose own fills and strokes don't count.
    fn clipping(&mut self, n: &Node, held: bool, rows: bool) -> Option<Vec<PathData>> {
        let compound = matches!(n.kind, NodeKind::Compound { .. });
        let leaf = compound || matches!(n.kind, NodeKind::Path { .. });
        if !leaf && !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
            return self.unmasked(n, held);
        }
        let members = || n.children().into_iter().flatten();
        let outlines: Vec<PathData> = if leaf && !members().any(|c| clip_takes_geometry(c, false)) {
            leaf_geometry(n).map(|(path, _)| path).into_iter().collect()
        } else {
            let mut outlines = vec![];
            for c in members() {
                self.mask(c)?;
                outlines.extend(self.clipping(c, held || own_effects(n), rows && !compound)?);
            }
            outlines
        };
        self.reshaped(n, outlines, |row| if leaf { rows } else { makes_piece(row) })
    }

    /// `None` when less is left than live object `n` makes at least: the outlines it holds, those of
    /// type included, once for each step or instance.
    fn room_for_outlines(&self, n: &Node) -> Option<()> {
        let members = || n.children().into_iter().flatten();
        let (sizes, type_sizes): (Vec<Budget>, Vec<Budget>) = members().map(|c| (art_cost(c), type_cost(c))).unzip();
        // A step between two texts has the characters of one of them. Those of area type and type on a
        // path aren't counted: fewer can fit in the step's own frame or on its path.
        let blend = matches!(n.kind, NodeKind::Blend { .. });
        let in_steps: Vec<Budget> =
            members().zip(&type_sizes).map(|(c, size)| if blend && flows(c) { Budget { anchors: 0, lines: 0 } } else { *size }).collect();
        let type_steps = copied_by(n, &in_steps, |a, b| if a.anchors < b.anchors { a } else { b });
        let least = sizes.iter().chain(&type_sizes).copied().fold(copied(n, &sizes).plus(type_steps), Budget::plus);
        self.0.fits(least).then_some(())
    }

    /// The art that envelope `n` bends, spending what the effects worked out to bend with it take:
    /// with Distort Appearance those of paths, compound paths, images, gradient meshes and the pieces
    /// of type, on their outlines before the bend. Such objects can be in an envelope that `n` holds,
    /// and are then bent once for each step or instance of a blend or repeat round it. The effects of
    /// type, groups and live objects themselves stay on their bent art, as all effects do without
    /// Distort Appearance.
    fn bent(&mut self, n: &Node) -> Option<Vec<Node>> {
        let (left, fits) = (Cell::new(*self), Cell::new(true));
        let art = expand_live_taking(n, &|c, clipping| {
            // The mask of `c` stays on what its effects make, and bends or counts with that.
            let mut work = left.get();
            let takes = reshapes(c) || (clipping && clip_takes_geometry(c, true));
            let made = |work: &mut Self| if clipping { work.clipping(c, false, true) } else { work.unmasked(c, false) };
            fits.set(fits.get() && (!takes || made(&mut work).is_some()));
            left.set(work);
            fits.get()
        });
        *self = left.get();
        fits.get().then_some(art)
    }

    /// [`Self::art`] of what blend or repeat `n` holds, whose effects are worked out again for each
    /// step or instance ([`copied`]).
    fn repeated(&mut self, n: &Node) -> Option<Vec<PathData>> {
        let (mut outlines, mut costs) = (vec![], vec![]);
        for c in n.children().into_iter().flatten() {
            let before = self.0;
            outlines.extend(self.art(c, false)?);
            costs.push(before.minus(self.0));
        }
        self.0.take(copied(n, &costs)).then_some(outlines)
    }

    /// [`Self::art`] of each of `nodes`, together.
    fn all<'a>(&mut self, nodes: impl IntoIterator<Item = &'a Node>, held: bool) -> Option<Vec<PathData>> {
        let mut outlines = vec![];
        for n in nodes {
            outlines.extend(self.art(n, held)?);
        }
        Some(outlines)
    }

    /// `outlines`, the outlines of object `n`, after its own effects and those of its fills and
    /// strokes that `counts` picks. The effects of an object of several work on each from the box of
    /// them all.
    fn reshaped(&mut self, n: &Node, outlines: Vec<PathData>, counts: impl Fn(&AppearanceItem) -> bool) -> Option<Vec<PathData>> {
        let ap = &n.appearance;
        let rows: Vec<&AppearanceItem> = ap.items.iter().filter(|i| counts(i)).collect();
        if !has_geometry(&ap.effects) && !rows.iter().any(|i| has_geometry(i.effects())) {
            return Some(outlines);
        }
        let ctx = GeomContext::of(n);
        let from = bounds(&outlines);
        let mut carry = Carry::default();
        let mut own = vec![];
        for path in &outlines {
            own.push(chain(&ap.effects, path, from, &ctx, Budget::EFFECTS, (Some(&mut carry), None, Some(&mut self.0)))?);
        }
        let ctx = ctx.after(&carry);
        let from = bounds(&own);
        // The object's outline is drawn as it is only by what has no geometry effect of its own.
        let plain = rows.is_empty() || rows.iter().any(|i| !has_geometry(i.effects()));
        let mut made = vec![];
        for row in rows.into_iter().filter(|i| has_geometry(i.effects())) {
            for path in &own {
                made.push(chain(row.effects(), path, from, &ctx.item(row), Budget::EFFECTS, (None, None, Some(&mut self.0)))?);
            }
        }
        if plain {
            made.extend(own);
        }
        Some(made)
    }
}

/// What the steps of blend `n`, or the instances of repeat `n` after the first, cost when each object
/// in it costs its item of `costs`: a step costs as much as the costlier of the two keys it is
/// between. Nothing for any other object.
fn copied(n: &Node, costs: &[Budget]) -> Budget {
    copied_by(n, costs, Budget::at_least)
}

/// The anchors of the glyphs' outlines of the type that `n` is or that its groups and layers hold.
/// Lines are left out: a step at another size can take fewer.
fn type_cost(n: &Node) -> Budget {
    let none = Budget { anchors: 0, lines: 0 };
    match &n.kind {
        NodeKind::Text(t) => Budget { anchors: PathData::from_bezpath(&glyph_outlines(t).1).anchor_count(), lines: 0 },
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().map(|c| type_cost(c)).fold(none, Budget::plus),
        _ => none,
    }
}

/// Is `n` area type or type on a path, or a group or layer that holds any?
fn flows(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Text(t) => !matches!(t.kind, TextKind::Point),
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().any(|c| flows(c)),
        _ => false,
    }
}

/// [`copied`], a step costing what `step` gives for the costs of the two keys it is between.
fn copied_by(n: &Node, costs: &[Budget], step: fn(Budget, Budget) -> Budget) -> Budget {
    let none = Budget { anchors: 0, lines: 0 };
    if costs.iter().all(|c| *c == none) {
        return none;
    }
    match &n.kind {
        NodeKind::Blend { children, spec } => {
            let steps = vectorcraft_doc::blend::blend_steps(children, spec);
            let pairs = costs.iter().zip(costs.iter().skip(1)).map(|(a, b)| step(*a, *b));
            pairs.zip(steps).fold(none, |sum, (cost, steps)| sum.plus(cost.times(steps)))
        }
        NodeKind::Repeat(r) => costs.iter().copied().fold(none, Budget::plus).times(r.instances(None).saturating_sub(1)),
        _ => none,
    }
}

/// Does `n`, or anything it holds or is masked by, have a geometry effect that shows, its own or a
/// fill's or stroke's, or one that shapes the region of a clipping path?
fn reshapes(n: &Node) -> bool {
    own_effects(n)
        || n.extras().mask.as_ref().is_some_and(|m| reshapes(&m.art))
        || (n.clips() && n.children().and_then(|c| c.first()).is_some_and(|clip| clip_takes_geometry(clip, true)))
        || n.children().into_iter().flatten().any(|c| reshapes(c))
}

/// Does `n` itself have a geometry effect that shows, its own or a fill's or stroke's?
fn own_effects(n: &Node) -> bool {
    has_geometry(&n.appearance.effects) || n.appearance.items.iter().any(|i| makes_piece(i) && has_geometry(i.effects()))
}

/// Is `n` a blend or repeat with effects in it, or does it hold one?
fn repeats(n: &Node) -> bool {
    (matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Repeat(_)) && reshapes(n)) || n.children().into_iter().flatten().any(|c| repeats(c))
}

/// The box of all of `outlines`.
fn bounds(outlines: &[PathData]) -> Rect {
    outlines.iter().filter_map(PathData::bounds).reduce(|a, b| a.union(b)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::shapes;
    use serde_json::{Value, json};
    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, NodeId, TextObject};

    use super::*;

    fn effect(id: &str, params: Value) -> Effect {
        Effect { id: id.into(), params, visible: true }
    }

    fn copies(n: usize) -> Effect {
        effect("distort.transform", json!({"moveH": 20, "copies": n}))
    }

    /// A black square, 4 anchors and 4 lines, with `effects`.
    fn square(id: u64, effects: Vec<Effect>) -> Node {
        let appearance = Appearance { effects, ..Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0) };
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), appearance)
    }

    /// `n` costs `anchors` anchors, and `lines` lines, and is refused with one of either less.
    fn costs(what: &str, n: &Node, anchors: usize, lines: usize) {
        let mut work = EffectWork::new(anchors, lines);
        assert_eq!(work.work_out(n), Some(EffectWork::new(anchors, lines)), "{what}");
        assert_eq!(work, EffectWork::new(0, 0), "{what}");
        assert_eq!(EffectWork::new(anchors - 1, lines).work_out(n), None, "{what}: an anchor less");
        assert_eq!(EffectWork::new(anchors, lines - 1).work_out(n), None, "{what}: a line less");
    }

    /// The effects of an object count the outline they start from and what each of them makes: a
    /// Transform's copies, every effect of a chain, the effects of its fills on what its own leave,
    /// and all the members of a group or a compound path.
    #[test]
    fn work_counts_what_each_effect_takes_and_makes() {
        costs("a square and three copies", &square(1, vec![copies(3)]), 4 + 16, 4 + 16);
        costs("copies of copies", &square(1, vec![copies(3), copies(1)]), 4 + 16 + 32, 4 + 16 + 32);

        let mut filled = square(1, vec![copies(1)]);
        filled.appearance.items[0].effects_mut().push(copies(2));
        costs("a fill's copies of the object's", &filled, (4 + 8) + (8 + 24), (4 + 8) + (8 + 24));

        let pair = || vec![Arc::new(square(2, vec![])), Arc::new(square(3, vec![]))];
        let mut group = Node::group(NodeId(1), pair());
        group.appearance.effects.push(copies(3));
        costs("a group of two", &group, 2 * (4 + 16), 2 * (4 + 16));
        let mut compound = Node::new(NodeId(1), NodeKind::Compound { children: pair(), rule: Default::default() });
        compound.appearance.effects.push(copies(3));
        costs("a compound path of two", &compound, 8 + 32, 8 + 32);
    }

    /// An effect on a blend, or on a group that holds one, works on every step it makes.
    #[test]
    fn an_effect_on_a_blend_counts_its_steps() {
        let far = Rect::new(100.0, 0.0, 110.0, 10.0);
        let far = Node::path(NodeId(3), shapes::rectangle(far), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(3), ..Default::default() };
        let keys = vec![Arc::new(square(2, vec![])), Arc::new(far)];
        let blend = Node::new(NodeId(4), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        let mut group = Node::group(NodeId(5), vec![Arc::new(blend.clone())]);
        group.appearance.effects.push(copies(1));
        let mut own = blend;
        own.appearance.effects.push(copies(1));
        for (what, n) in [("the blend's own", own), ("the group's", group)] {
            costs(what, &n, 5 * (4 + 8), 5 * (4 + 8));
        }
    }

    /// The effects of what a blend or a repeat holds count again for each step beside the key that has
    /// them, and for each instance.
    #[test]
    fn effects_in_blends_and_repeats_count_for_each_copy() {
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(4), ..Default::default() };
        let keys = vec![Arc::new(square(2, vec![copies(3)])), Arc::new(square(3, vec![])), Arc::new(square(4, vec![]))];
        let blend = Node::new(NodeId(5), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        costs("a key and its four steps", &blend, 5 * (4 + 16), 5 * (4 + 16));

        let kind = vectorcraft_doc::RepeatKind::Mirror { angle: 90.0, center: craft_geom::Point::new(20.0, 0.0) };
        let source = vec![Arc::new(square(2, vec![copies(3)]))];
        let repeat = Node::new(NodeId(6), NodeKind::Repeat(vectorcraft_doc::RepeatSpec { kind, source }));
        costs("a mirrored square", &repeat, 2 * (4 + 16), 2 * (4 + 16));
    }

    /// `n` bent by an arc envelope.
    fn arched(n: Node, distort_appearance: bool) -> Node {
        use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
        let kind = EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: crate::WARP_NET };
        let kind = NodeKind::Envelope {
            content: vec![Arc::new(n)],
            kind: Box::new(kind),
            fidelity: 50.0,
            editing: false,
            options: EnvelopeOptions { distort_appearance, ..Default::default() },
            frame: Box::new(craft_geom::Affine::IDENTITY),
        };
        Node::new(NodeId(100), kind)
    }

    /// A blend of `n` and a copy of it to the right, with three steps between them.
    fn three_steps(n: Node) -> Node {
        let mut far = n.clone();
        far.transform(craft_geom::Affine::translate((100.0, 0.0)), vectorcraft_doc::Scaling::default());
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(3), ..Default::default() };
        Node::new(NodeId(101), NodeKind::Blend { children: vec![Arc::new(n), Arc::new(far)], spec: Box::new(spec) })
    }

    /// The anchors of the outlines that live object `n` makes, before the effects left on them.
    fn made_anchors(n: &Node) -> usize {
        expand_live_for_drawing(None, n).iter().map(|n| art_cost(n).anchors).sum()
    }

    /// The anchors that [`EffectWork::work_out`] counts for `n`.
    fn cost(n: &Node) -> Option<usize> {
        EffectWork::new(1_000_000, 1_000_000).work_out(n).map(EffectWork::anchors)
    }

    fn type_with(effects: Vec<Effect>) -> Node {
        let text = TextObject::point(craft_geom::Point::new(20.0, 40.0), "TILT", Default::default());
        let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
        n.appearance.effects.extend(effects);
        n
    }

    /// The effects of what an envelope bends work on its bent outline. With Distort Appearance those of
    /// a path work on the outline before it is bent.
    #[test]
    fn effects_in_an_envelope_count_the_outline_they_work_on() {
        let bent = arched(square(2, vec![copies(3)]), false);
        let outline = made_anchors(&bent);
        assert!(outline > 4, "{outline}");
        assert_eq!(cost(&bent), Some(outline + 4 * outline), "the bent outline, then four times as many");
        costs("the square, then four of it", &arched(square(2, vec![copies(3)]), true), 4 + 16, 4 + 16);
    }

    /// With Distort Appearance too, the effects of type and of a group work on their bent art. Those of
    /// the fill of type work on its outline before it is bent.
    #[test]
    fn effects_of_type_and_groups_count_their_bent_art_with_distort_appearance() {
        let mut group = Node::group(NodeId(4), vec![Arc::new(square(2, vec![])), Arc::new(square(3, vec![]))]);
        group.appearance.effects.push(copies(3));
        let text = type_with(vec![copies(3)]);
        let glyphs = art_cost(&crate::outline_text(&text).unwrap()).anchors;
        for (what, n, plain) in [("a group", group, 8), ("type", text, glyphs)] {
            let envelope = arched(n, true);
            let outline = made_anchors(&envelope);
            assert!(outline > plain, "{what}: {outline}");
            assert_eq!(cost(&envelope), Some(outline + 4 * outline), "{what}");
        }

        let mut filled = type_with(vec![]);
        filled.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        filled.appearance.items[0].effects_mut().push(copies(3));
        let pieces = crate::outline_text(&filled).unwrap();
        let fill: usize = pieces.children().unwrap().iter().filter(|c| own_effects(c)).map(|c| art_cost(c).anchors).sum();
        assert!(fill > 8, "{fill}");
        assert_eq!(cost(&arched(filled, true)), Some(fill + 4 * fill), "the fill's glyphs, then four times as many");
    }

    /// An envelope in an envelope counts the effects it works out to bend with its art, once for each
    /// step or instance of a blend or repeat round it, and those left on the art bent once.
    #[test]
    fn an_envelope_in_an_envelope_counts_the_effects_it_bends() {
        let inner = || arched(square(2, vec![copies(3)]), true);
        costs("an envelope", &arched(inner(), false), 4 + 16, 4 + 16);

        let kind = vectorcraft_doc::RepeatKind::Mirror { angle: 90.0, center: craft_geom::Point::new(20.0, 0.0) };
        let repeat = Node::new(NodeId(6), NodeKind::Repeat(vectorcraft_doc::RepeatSpec { kind, source: vec![Arc::new(inner())] }));
        costs("a mirrored envelope", &arched(repeat, false), 2 * (4 + 16), 2 * (4 + 16));

        costs("a blend of envelopes", &arched(three_steps(inner()), false), 5 * (4 + 16), 5 * (4 + 16));

        let once = arched(square(2, vec![copies(3)]), false);
        let outline = made_anchors(&once);
        assert_eq!(cost(&arched(once, true)), Some(outline + 4 * outline), "the outline bent once");
    }

    /// An envelope in an envelope is not worked out when its effects don't fit: no copy is made.
    #[test]
    fn an_envelope_in_an_envelope_that_does_not_fit_makes_no_copies() {
        let made = || crate::distort::COPIES_MADE.with(std::cell::Cell::get);
        let nested = arched(arched(square(2, vec![copies(1000)]), true), false);
        let before = made();
        let mut work = EffectWork::new(4 + 4004 - 1, 100_000);
        assert_eq!(work.work_out(&nested), None);
        assert_eq!(made(), before, "no copy of the refused effect");
        assert_eq!(work.anchors(), 4004 - 1, "only the square is spent");
    }

    /// The steps of a blend whose effects don't fit are not made to be bent. Those that fit count when
    /// there are too many steps to make.
    #[test]
    fn a_blend_in_an_envelope_that_does_not_fit_makes_no_steps() {
        use vectorcraft_doc::live::{generation_refusals, with_generation_budget};
        let envelope = arched(three_steps(square(2, vec![copies(3)])), true);
        // Making the steps would refuse them: there is room for one object.
        let worked_out = |anchors: usize| {
            with_generation_budget(1, || {
                let before = generation_refusals();
                let spent = EffectWork::new(anchors, 100_000).work_out(&envelope).map(EffectWork::anchors);
                (spent, generation_refusals() > before)
            })
        };
        assert_eq!(worked_out(5 * (4 + 16) - 1), (None, false), "an anchor less than the five squares take");
        assert_eq!(worked_out(5 * (4 + 16)), (Some(5 * (4 + 16)), true), "the steps are left out, and their effects count");
    }

    /// The steps of a blend of point type, alone or in a group, are not made when the outlines of their
    /// glyphs don't fit.
    #[test]
    fn a_blend_of_type_that_does_not_fit_makes_no_steps() {
        let text = type_with(vec![]);
        let glyphs = type_cost(&text).anchors;
        assert!(glyphs > 8, "{glyphs}");
        for (what, key) in [("type", text.clone()), ("a group", Node::group(NodeId(2), vec![Arc::new(text)]))] {
            let mut blend = three_steps(key);
            blend.appearance.effects.push(copies(1));
            // Making the steps reserves them.
            let reserved = |anchors: usize| {
                let mut left = 1_000;
                let made = vectorcraft_doc::live::with_placement_work(&mut left, || (EffectWork::new(anchors, 1_000_000).work_out(&blend), 0));
                (made.unwrap().0.map(EffectWork::anchors), 1_000 - left)
            };
            assert_eq!(reserved(5 * glyphs - 1), (None, 0), "{what}: an anchor less than the five outlines take");
            let (spent, steps) = reserved(1_000_000);
            assert_eq!(spent, Some(5 * (glyphs + 2 * glyphs)), "{what}");
            assert!(steps > 0, "{what}: the steps are made");
        }
    }

    /// A clipping path counts the effects of a fill that doesn't paint, and of the paths in a compound
    /// path: they shape its region, in an envelope with Distort Appearance too.
    #[test]
    fn a_clipping_path_counts_the_effects_that_shape_its_region() {
        let mut unpainted = square(2, vec![]);
        unpainted.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
        unpainted.appearance.items[0].effects_mut().push(copies(3));
        unpainted.set_clipping_path(true);
        costs("a path that doesn't clip", &arched(square(3, vec![copies(3)]), true), 4 + 16, 4 + 16);
        assert_eq!(cost(&Node::group(NodeId(5), vec![Arc::new(unpainted.clone())])), Some(0), "it draws nothing without a clip group");

        let contours = vec![Arc::new(square(2, vec![copies(3)])), Arc::new(square(3, vec![]))];
        let mut compound = Node::new(NodeId(4), NodeKind::Compound { children: contours, rule: Default::default() });
        compound.set_clipping_path(true);
        for (what, clip) in [("an unpainted fill", unpainted), ("a compound path", compound)] {
            let members = vec![Arc::new(clip), Arc::new(square(6, vec![]))];
            let group = Node::new(NodeId(5), NodeKind::Group { children: members, clip: true });
            costs(what, &group, 4 + 16, 4 + 16);
            costs(what, &arched(group, true), 4 + 16, 4 + 16);
        }
    }

    /// An effect on a gradient mesh works on each of the pieces it is drawn with.
    #[test]
    fn an_effect_on_a_gradient_mesh_counts_its_pieces() {
        use vectorcraft_doc::live::{GradientMesh, MeshAppearance};
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mesh = GradientMesh::for_path(&path, 2, 2, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
        let mut n = Node::new(NodeId(1), NodeKind::Mesh(mesh));
        n.appearance.effects.push(copies(2));
        let pieces = made_anchors(&n);
        assert!(pieces >= 4 * 4, "{pieces}: at least a piece for each patch");
        assert_eq!(cost(&n), Some(pieces + 3 * pieces));
    }

    /// Art without a geometry effect that shows costs nothing, however little is left.
    #[test]
    fn art_without_geometry_effects_takes_no_work() {
        let mut hidden = copies(1000);
        hidden.visible = false;
        for effects in [vec![], vec![hidden], vec![effect("stylize.dropShadow", json!({}))]] {
            let mut none = EffectWork::new(0, 0);
            assert_eq!(none.work_out(&square(1, effects.clone())), Some(EffectWork::new(0, 0)), "{effects:?}");
        }
    }

    /// Type counts the anchors of its glyphs' outlines.
    #[test]
    fn type_counts_its_glyphs_outlines() {
        let n = type_with(vec![copies(2)]);
        let NodeKind::Text(text) = &n.kind else { panic!("type") };
        let glyphs = PathData::from_bezpath(&glyph_outlines(text).1).anchor_count();
        assert!(glyphs > 8, "{glyphs}");
        assert_eq!(cost(&n), Some(4 * glyphs), "the glyphs, then three times as many");
    }

    /// An effect that doesn't fit isn't worked out: no copy is made, and what was left before it is
    /// still there for another object, less the outline it would have started from.
    #[test]
    fn an_effect_that_does_not_fit_is_not_worked_out() {
        let made = || crate::distort::COPIES_MADE.with(std::cell::Cell::get);
        let mut work = EffectWork::new(40, 40);
        let before = made();
        assert_eq!(work.work_out(&square(1, vec![copies(1000)])), None);
        assert_eq!(made(), before, "no copy of the refused effect");
        assert_eq!(work, EffectWork::new(36, 36));
        assert_eq!(work.work_out(&square(2, vec![copies(3)])), Some(EffectWork::new(20, 20)));
        assert_eq!(made(), before + 3);
        assert_eq!(work, EffectWork::new(16, 16));
    }

    /// What an effect is expected to make is what it makes, for the effects whose anchors are counted.
    #[test]
    fn counted_effects_cost_what_they_make() {
        let effects = [
            effect("distort.roughen", json!({"size": 3, "relative": false, "detail": 40})),
            effect("distort.zigZag", json!({"size": 1, "relative": false, "ridges": 7})),
            effect("distort.twist", json!({"angle": 90})),
            effect("distort.freeDistort", json!({"corners": [[0.2, 0], [1, 0], [1, 1], [0, 1]]})),
            effect("warp.arc", json!({"bend": 40.0, "version": crate::WARP_NET})),
        ];
        for e in effects {
            let n = square(1, vec![e.clone()]);
            let mut plenty = EffectWork::new(100_000, 100_000);
            let cost = plenty.work_out(&n).expect(&e.id).anchors();
            assert!(cost > 12, "{}: {cost} anchors, more than the square twice", e.id);
            // With room for the outline and one anchor less than the effect makes, it is refused
            // before it runs: only the outline is spent.
            let mut short = EffectWork::new(cost - 1, 100_000);
            assert_eq!(short.work_out(&n), None, "{}", e.id);
            assert_eq!(short.anchors(), cost - 1 - 4, "{}", e.id);
        }
    }
}
