//! A budget for geometry effects that are worked out only to compare objects, over all the objects of
//! a file. [`Budget::EFFECTS`] limits what the effects make of one path; this limits what they make of
//! all the objects compared together, so that a small file whose effects multiply points can't ask for
//! that much work once for each of its objects.

use craft_geom::{PathData, Rect};
use vectorcraft_doc::{AppearanceItem, Node, NodeKind};

use crate::geometry::{Carry, chain};
use crate::reshape::{art_cost, glyph_outlines, leaf_geometry};
use crate::{Budget, GeomContext, expand_live_for_drawing, has_geometry, measuring_effects, paints};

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
        if let Some(mask) = &n.extras().mask {
            self.art(&mask.art, false)?;
        }
        let whole = held || own_effects(n);
        let outlines: Vec<PathData> = match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => leaf_geometry(n).map(|(path, _)| path).into_iter().collect(),
            NodeKind::Text(t) => vec![PathData::from_bezpath(&glyph_outlines(t).1).transformed(t.xf)],
            NodeKind::Image(_) => n.image_frame().map(|frame| PathData::from_bezpath(&frame)).into_iter().collect(),
            NodeKind::Blend { .. } | NodeKind::Repeat(_) if !whole => self.repeated(n)?,
            // Without Distort Appearance, the effects of what is bent work on its bent outlines.
            NodeKind::Envelope { content, options, .. } if !whole && !options.distort_appearance && content.iter().any(|c| reshapes(c)) => {
                self.all(&expand_live_for_drawing(None, n), false)?
            }
            NodeKind::Blend { .. } | NodeKind::Repeat(_) | NodeKind::Envelope { .. } if whole => {
                let within = || n.children().into_iter().flatten();
                // The effects of what is bent or repeated come first; a blend's steps have the keys'.
                if !matches!(n.kind, NodeKind::Blend { .. }) {
                    self.all(within().map(|c| &**c), false)?;
                }
                // What the object makes has at least the outlines it holds, once for each step or
                // instance: with less left than that, it isn't made.
                let sizes: Vec<Budget> = within().map(|c| art_cost(c)).collect();
                if !self.0.fits(sizes.iter().copied().fold(copied(n, &sizes), Budget::plus)) {
                    return None;
                }
                self.all(&expand_live_for_drawing(None, n), true)?
            }
            _ => self.all(n.children().into_iter().flatten().map(|c| &**c), whole)?,
        };
        self.reshaped(n, outlines)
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
    /// strokes. The effects of an object of several work on each from the box of them all.
    fn reshaped(&mut self, n: &Node, outlines: Vec<PathData>) -> Option<Vec<PathData>> {
        let ap = &n.appearance;
        let rows: Vec<&AppearanceItem> = ap.items.iter().filter(|i| paints(i)).collect();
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
    let none = Budget { anchors: 0, lines: 0 };
    if costs.iter().all(|c| *c == none) {
        return none;
    }
    match &n.kind {
        NodeKind::Blend { children, spec } => {
            let steps = vectorcraft_doc::blend::blend_steps(children, spec);
            let pairs = costs.windows(2).map(|pair| pair.iter().fold(none, |most, c| most.at_least(*c)));
            pairs.zip(steps).fold(none, |sum, (cost, steps)| sum.plus(cost.times(steps)))
        }
        NodeKind::Repeat(r) => costs.iter().copied().fold(none, Budget::plus).times(r.instances(None).saturating_sub(1)),
        _ => none,
    }
}

/// Does `n`, or anything it holds or is masked by, have a geometry effect that shows, its own or a
/// fill's or stroke's?
fn reshapes(n: &Node) -> bool {
    own_effects(n)
        || n.extras().mask.as_ref().is_some_and(|m| reshapes(&m.art))
        || n.children().into_iter().flatten().any(|c| reshapes(c))
}

/// Does `n` itself have a geometry effect that shows, its own or a fill's or stroke's?
fn own_effects(n: &Node) -> bool {
    has_geometry(&n.appearance.effects) || n.appearance.items.iter().any(|i| paints(i) && has_geometry(i.effects()))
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

    /// The effects of what an envelope bends work on its bent outline, or with Distort Appearance on
    /// the outline before it is bent.
    #[test]
    fn effects_in_an_envelope_count_the_outline_they_work_on() {
        use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
        let envelope = |distort_appearance: bool| {
            let kind = EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: crate::WARP_NET };
            let kind = NodeKind::Envelope {
                content: vec![Arc::new(square(2, vec![copies(3)]))],
                kind: Box::new(kind),
                fidelity: 50.0,
                editing: false,
                options: EnvelopeOptions { distort_appearance, ..Default::default() },
                frame: Box::new(craft_geom::Affine::IDENTITY),
            };
            Node::new(NodeId(1), kind)
        };
        let cost = |n: &Node| EffectWork::new(1_000_000, 1_000_000).work_out(n).map(EffectWork::anchors);
        let bent = envelope(false);
        let outline: usize = expand_live_for_drawing(None, &bent).iter().map(|n| art_cost(n).anchors).sum();
        assert!(outline > 4, "{outline}");
        assert_eq!(cost(&bent), Some(outline + 4 * outline), "the bent outline, then four times as many");
        assert_eq!(cost(&envelope(true)), Some(4 + 16), "the square, then four of it");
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
        let text = TextObject::point(craft_geom::Point::new(20.0, 40.0), "TILT", Default::default());
        let glyphs = PathData::from_bezpath(&glyph_outlines(&text).1).anchor_count();
        assert!(glyphs > 8, "{glyphs}");
        let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
        n.appearance.effects.push(copies(2));
        let mut work = EffectWork::new(1_000_000, 1_000_000);
        assert_eq!(work.work_out(&n).map(EffectWork::anchors), Some(4 * glyphs), "the glyphs, then three times as many");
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
