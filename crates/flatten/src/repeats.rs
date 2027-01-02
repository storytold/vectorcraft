//! Repeats replaced by their placed copies.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_doc::pattern::RepeatKind;
use vectorcraft_doc::swatches::walk_with_masks_once;
use vectorcraft_doc::{ChangedMasks, Document, Node, NodeId, NodeKind, pattern};
use vectorcraft_engine_base::{EngineError, Result};
use vectorcraft_render::effects::{builds_faces, in_faces};

use crate::own_paint::{PaintScope, before_samples, linked_in_envelopes, repeats_sampled};
use crate::symbols::InstanceClip;

/// Gives `n` and everything in it new ids, and notes the new ids of the sampled Repeaters in `placed` and
/// those of the sources in `tracked`. `masks` is for all the copies: objects that share an opacity mask go
/// on sharing it, with one set of new ids.
fn fix_ids(d: &mut Document, n: &mut Node, placed: &mut HashSet<NodeId>, tracked: &mut HashMap<NodeId, Vec<NodeId>>, masks: &mut ChangedMasks) {
    let original = n.id;
    d.set_fresh_id(n);
    if let Some(copies) = tracked.get_mut(&original) {
        copies.push(n.id);
    }
    mark_placed_sample(n, placed);
    n.remap_blend_child_ids(|n| {
        for c in n.children_mut().into_iter().flatten() {
            fix_ids(d, Arc::make_mut(c), placed, tracked, masks);
        }
    });
    if let Some(mask) = n.extras_if_any().and_then(|extras| extras.mask.as_mut())
        && let Some(art) = masks.changed(&mask.art, |art, masks| {
            let mut art = Node::clone(art);
            d.with_connectors_kept(&mut art, |d, art| fix_ids(d, art, placed, tracked, masks));
            Some(Arc::new(art))
        })
    {
        mask.art = art;
    }
}

fn mark_placed_sample(node: &Node, placed: &mut HashSet<NodeId>) {
    if matches!(&node.kind, NodeKind::Repeat(r) if matches!(&r.kind, RepeatKind::Repeater(g) if g.backdrop.sample.is_some())) {
        placed.insert(node.id);
    }
}

fn mark_materialized_samples(art: &Node, placed: &mut HashSet<NodeId>) {
    walk_with_masks_once(art, &mut HashSet::new(), &mut |node| mark_placed_sample(node, placed));
}

/// The error of command `label` for copies past the expansion limit.
fn past_expansion_limit(label: &str) -> EngineError {
    EngineError::Other(format!("{label}: generated artwork exceeds the expansion limit"))
}

/// Live object `n`, its knockout settled ([`crate::envelope::settle_knockouts`]), as the group that
/// `expanded` holds, with `n`'s own look; `solid` is as for [`crate::envelope::keep_own_look`]. Each copy
/// in it gets its own ids, and what the copy records by id (the objects on a path, a connector's ends)
/// names them.
fn nested_group(d: &mut Document, n: &Node, solid: bool, expanded: Option<(Node, usize)>, label: &str) -> Result<Node> {
    let (mut group, _) = expanded.ok_or_else(|| past_expansion_limit(label))?;
    crate::envelope::keep_own_look(d, n, &mut group, false, solid);
    // The existing mask keeps the IDs that seed its random effects.
    let mask = group.extras_if_any().and_then(|extras| extras.mask.take());
    let id = group.id;
    let mut group = d.reid_placed_copies(n, group, |d, group| d.reid_drawn_with_connectors(group, id));
    if let Some(mask) = mask {
        group.extras_mut().mask = Some(mask);
    }
    Ok(group)
}

/// Whether `n` is or holds a Repeat, the art of opacity masks included.
pub fn holds_repeat(n: &Node) -> bool {
    let mut found = false;
    walk_with_masks_once(n, &mut HashSet::new(), &mut |n| found |= pattern::is_repeat(n));
    found
}

/// The Repeats in `n`, itself included.
pub fn repeats_in(n: &Node) -> Vec<NodeId> {
    let mut ids = vec![];
    n.walk(&mut |c| {
        if pattern::is_repeat(c) {
            ids.push(c.id);
        }
    });
    ids
}

pub struct RepeatExpansion<'a> {
    placed: &'a mut HashSet<NodeId>,
    copies_left: usize,
    symbols_left: u64,
    linked_sampled_symbols: Vec<NodeId>,
    /// Whether the Repeats discard their own unused paint ([`crate::expand::discard_own_paint`]).
    pub painting: bool,
    /// The objects that stay as they are to keep the look of the art; `None` when Expand refuses them
    /// instead. `scope` is what the groups around the art being expanded do to it.
    pub kept: Option<HashSet<NodeId>>,
    /// The Repeats in the copies that are left to the envelope around them.
    pub left_to_envelopes: HashSet<NodeId>,
    /// Whether placing selected sources leaves group paint that reaches a changed Repeat.
    pub(crate) painted_over: bool,
    scope: PaintScope,
    /// Whether a 3D effect around the art being expanded builds faces from it.
    solid: bool,
    /// Whether an envelope in the copies holds the art being expanded. One around the selected Repeat does not
    /// count: it does not expand with the Repeat.
    enveloped: bool,
}

impl<'a> RepeatExpansion<'a> {
    pub fn new(placed: &'a mut HashSet<NodeId>) -> Self {
        Self {
            placed,
            copies_left: vectorcraft_doc::live::max_generated(),
            symbols_left: crate::symbols::MAX_EXPAND_NODES as u64,
            linked_sampled_symbols: Vec::new(),
            painting: false,
            kept: Some(HashSet::new()),
            left_to_envelopes: HashSet::new(),
            painted_over: false,
            scope: PaintScope::default(),
            solid: false,
            enveloped: false,
        }
    }

    /// Whether `n` stays as it is.
    fn stays(&self, n: &Node) -> bool {
        self.kept.as_ref().is_some_and(|kept| kept.contains(&n.id))
    }

    /// Whether Repeat `n` at `clip` is left to an envelope around it in the copies, because its own copies can
    /// become art of symbol instances. Notes it with the Repeats in it.
    fn leave_to_envelope(&mut self, n: &Node, clip: InstanceClip) -> bool {
        let left = self.enveloped && clip.bends_art() && repeats_sampled(n);
        if left {
            self.left_to_envelopes.extend(repeats_in(n));
        }
        left
    }

    /// Prepare `art`, new art at the current scope and at `clip`, for expanding what is in it, the Repeats too
    /// with `nested` ([`before_samples`]).
    fn keep_look(&mut self, d: &mut Document, art: &mut Node, nested: bool, clip: InstanceClip) {
        if let Some(kept) = &mut self.kept {
            // With `nested` the envelopes in the copies expand later, with the instances in them.
            let linked = if nested && self.enveloped { HashSet::new() } else { linked_in_envelopes(art, clip, nested) };
            kept.extend(before_samples(d, art, self.scope, nested, &linked, &mut self.copies_left));
        }
    }

    /// Install the completed subtree at the original Repeat's ID and position.
    pub fn replace(&mut self, d: &mut Document, id: NodeId, nested: bool) -> Result<()> {
        self.replace_tracking(d, id, nested, &mut HashMap::new())
    }

    /// Place a Repeat, recording new IDs for the source IDs the caller already chose to track.
    /// Flattening a selected descendant uses one placement for all selected source roots. The caller
    /// keeps the boxes of the envelopes around the Repeat with [`Document::keep_envelope_sources_each`].
    pub fn replace_tracking(&mut self, d: &mut Document, id: NodeId, nested: bool, tracked: &mut HashMap<NodeId, Vec<NodeId>>) -> Result<()> {
        let Some(mut n) = d.node(id).cloned() else { return Ok(()) };
        // The Repeats in it that become copies too, with `nested`, need their own settings before
        // they are laid out in it.
        let enclosing = crate::envelope::in_knockout_group(d, id);
        crate::envelope::settle_knockouts(&mut n, enclosing, &|r| pattern::is_repeat(r) && (nested || r.id == id));
        let _marks = crate::intertwine::marks_around(d, id);
        let mut art = self.copies(d, &n, tracked)?;
        let mut final_ids: HashMap<_, _> = tracked.values().flatten().map(|id| (*id, *id)).collect();
        let clip = InstanceClip::of(d, id);
        let check_paint = self.painting && d.is_visible(id);
        self.scope = PaintScope::of(d, id);
        self.solid = in_faces(d, id);
        self.enveloped = false;
        self.keep_look(d, &mut art, nested, clip);
        self.finish_copies(d, &mut art, (nested, check_paint), 0, &mut final_ids, clip)?;
        for id in tracked.values_mut().flatten() {
            *id = final_ids[id];
        }
        vectorcraft_render::effects::settle_object_pieces(d, &mut art, crate::analysis::in_clipping_path(d, id));
        let (parent, index, _) = d.position(id).ok_or(EngineError::NoNode(id))?;
        d.remove(id)?;
        d.insert(parent, index, art)?;
        Ok(())
    }

    /// The symbol copies with sampled colors that stay linked, each once, in the order they were first found. Objects
    /// that share an opacity mask share the copies in it.
    pub fn into_linked(self) -> Vec<NodeId> {
        let mut seen = HashSet::new();
        let mut linked = self.linked_sampled_symbols;
        linked.retain(|id| seen.insert(*id));
        linked
    }

    /// Repeat `n`, its knockout settled ([`crate::envelope::settle_knockouts`]), as a group of its
    /// copies that draws as `n` did, with `n`'s object effects and attributes
    /// ([`crate::envelope::keep_own_look`]), for the caller to settle
    /// ([`vectorcraft_render::effects::settle_object_pieces`]).
    fn copies(&mut self, d: &mut Document, n: &Node, tracked: &mut HashMap<NodeId, Vec<NodeId>>) -> Result<Node> {
        let expanded = vectorcraft_doc::live::expanded_repeat_group_charged(n, d, &mut self.copies_left);
        self.placed_group(d, n, expanded, "Expand Repeat", tracked)
    }

    /// [`Self::copies`] with each copy drawing `drawn`, one node for each repeated source of `n`,
    /// placed as the plain copies are. `label` starts the error of an expansion past the limit.
    pub fn copies_drawing(&mut self, d: &mut Document, n: &Node, drawn: Vec<Arc<Node>>, label: &str) -> Result<Node> {
        let expanded = vectorcraft_doc::live::expanded_repeat_group_drawing(n, d, drawn, &mut self.copies_left);
        self.placed_group(d, n, expanded, label, &mut HashMap::new())
    }

    fn placed_group(
        &mut self,
        d: &mut Document,
        n: &Node,
        expanded: Option<(Node, usize)>,
        label: &str,
        tracked: &mut HashMap<NodeId, Vec<NodeId>>,
    ) -> Result<Node> {
        let (mut group, _) = expanded.ok_or_else(|| past_expansion_limit(label))?;
        crate::envelope::keep_own_look(d, n, &mut group, false, false);
        let placed = &mut *self.placed;
        let mut group = d.reid_placed_copies(n, group, |d, mut group| {
            let mut masks = ChangedMasks::default();
            d.with_connectors_kept(&mut group, |d, group| {
                for child in group.children_mut().into_iter().flatten() {
                    fix_ids(d, Arc::make_mut(child), placed, tracked, &mut masks);
                }
            });
            group
        });
        d.release_moved_connector_ends(&mut group);
        Ok(group)
    }

    /// Replace every Repeat in `art`, and in the art of its opacity masks, with its copies. A blend
    /// draws other steps between groups than between Repeats, and an envelope maps from the box of
    /// its content, which for a turned Repeat is larger than the box of the copies. So a blend with
    /// a Repeat in its keys becomes its steps first, and an envelope with one in its content becomes
    /// the art it draws. The Pathfinder effects of each of these objects stay on its group only for the
    /// faces that its 3D effect builds. The parts that Intertwine groups raise stay marked in a compound
    /// shape or a group with a Pathfinder effect in `art`; the caller holds
    /// [`crate::intertwine::marks_around`] for one around it. `label` starts the error of an expansion
    /// past the limit.
    pub fn expand_nested(&mut self, d: &mut Document, art: &mut Node, label: &str) -> Result<()> {
        let solid = holds_repeat(art) && in_faces(d, art.id);
        self.expand_nested_at(d, art, (false, solid), label)?;
        vectorcraft_render::effects::settle_object_pieces(d, art, false);
        Ok(())
    }

    /// [`Self::expand_nested`] of `art`, which is a clipping path or in one with `clipping`, and which
    /// a 3D effect around it builds faces from with `solid`. The copies have new ids, so the document
    /// does not tell their place.
    fn expand_nested_at(&mut self, d: &mut Document, art: &mut Node, (clipping, solid): (bool, bool), label: &str) -> Result<()> {
        if !holds_repeat(art) {
            return Ok(());
        }
        // The Repeats and the envelopes that become their art below. Other live objects stay as they
        // are, also those with a Repeat in their opacity mask only.
        crate::envelope::settle_knockouts(art, false, &|n| match &n.kind {
            NodeKind::Repeat(_) => true,
            NodeKind::Envelope { content, .. } => content.iter().any(|member| holds_repeat(member)),
            _ => false,
        });
        self.expand_settled(d, art, (clipping, solid), label)
    }

    /// [`Self::expand_nested_at`] once the knockout of what becomes copies is settled.
    fn expand_settled(&mut self, d: &mut Document, art: &mut Node, (clipping, solid): (bool, bool), label: &str) -> Result<()> {
        if !holds_repeat(art) {
            return Ok(());
        }
        let builds = !clipping && (solid || builds_faces(d, art));
        // The gradients of a group's own paint fit that larger box too.
        if let Some(pinned) = vectorcraft_render::effects::pinned_container_appearance(d, art) {
            art.appearance = pinned.into();
        }
        let holds = |members: &[Arc<Node>]| members.iter().any(|member| holds_repeat(member));
        match &art.kind {
            NodeKind::Repeat(_) => {
                let placed = vectorcraft_doc::live::expanded_repeat_group_charged(art, d, &mut self.copies_left);
                *art = nested_group(d, art, solid, placed, label)?;
            }
            NodeKind::Blend { children, .. } if holds(children) => {
                let placed = vectorcraft_doc::live::expanded_group_charged(art, Default::default(), &mut self.copies_left);
                *art = nested_group(d, art, solid, placed, label)?;
            }
            NodeKind::Envelope { content, .. } if holds(content) => {
                let left = &mut self.copies_left;
                *art = crate::envelope::envelope_art(d, art, false, (clipping, solid), label, |d, n| {
                    let expanded = vectorcraft_render::effects::expanded_live_group_charged(Some(d), n, left);
                    expanded.map(|(group, _)| group).ok_or_else(|| past_expansion_limit(label))
                })?;
            }
            _ => {}
        }
        if let Some(mask) = art.extras_if_any().and_then(|extras| extras.mask.as_mut()) {
            self.expand_nested_at(d, Arc::make_mut(&mut mask.art), (false, false), label)?;
        }
        // `art` need not be in `d`, so what is around its members is known only here.
        let _marks = vectorcraft_render::effects::holds_pathfinder(art).then(vectorcraft_doc::intertwine::MarkRaised::enter);
        // The art that a clip group clips is in no clipping path, as in `settle_object_pieces`.
        let clip_at = art.clipping_path_index();
        for (index, child) in art.children_mut().into_iter().flatten().enumerate() {
            let clipping = clip_at.map_or(clipping, |at| at == index);
            self.expand_settled(d, Arc::make_mut(child), (clipping, builds && !clipping), label)?;
        }
        Ok(())
    }

    // Lay out live Repeats before touching their sources. Repeat Expand leaves a
    // nested Repeat live, including the sampled paint on its source instances.
    // `clip` is the place of `art`: sampled instances that add nothing to a clipping region
    // stay linked, since their art would add to it, and so do those that an envelope bends.
    // `check_paint` tracks whether clipboard expansion checks paint in this visible branch.
    fn finish_copies(
        &mut self,
        d: &mut Document,
        art: &mut Node,
        (nested, check_paint): (bool, bool),
        depth: usize,
        final_ids: &mut HashMap<NodeId, NodeId>,
        clip: InstanceClip,
    ) -> Result<()> {
        if depth >= vectorcraft_doc::depth::MAX_DEPTH {
            return Err(EngineError::Other(crate::art::TOO_DEEP.into()));
        }
        let original_id = art.id;
        let stays = self.stays(art);
        let linked = clip.adds_nothing || clip.bends_art() || stays;
        let placed_depth = if linked { depth } else { crate::symbols::expand_colored_instance(d, art, self.solid, &mut self.symbols_left, depth)? };
        let check_paint = check_paint && art.visible;
        if placed_depth != depth {
            // Materializing a sampled symbol assigns IDs to artwork that fix_ids could not see.
            mark_materialized_samples(art, self.placed);
            if let Some(id) = final_ids.get_mut(&original_id) {
                *id = art.id;
            }
            // The Repeats in the symbol's art become copies too. Nothing here tells what is around
            // the instance, so they get the setting they need in a knockout group.
            if nested {
                crate::envelope::settle_knockouts(art, true, &pattern::is_repeat);
            }
            self.keep_look(d, art, nested, clip);
        }
        // Object › Expand names one that stays for its look with the other objects it leaves live.
        if !(stays && nested) && matches!(art.kind, NodeKind::SymbolInstance { .. }) && art.extras().repeater_color.is_some() {
            self.linked_sampled_symbols.push(art.id);
        }
        // The replacement group keeps the outer Repeat's existing mask.
        if (depth != 0 || placed_depth != depth)
            && let Some(mask) = &art.extras().mask
        {
            walk_with_masks_once(&mask.art, &mut HashSet::new(), &mut |node| {
                if crate::symbols::sampled_instance_stays_linked(node) {
                    self.linked_sampled_symbols.push(node.id);
                }
            });
        }
        if pattern::is_repeat(art) {
            if !nested || self.stays(art) || self.leave_to_envelope(art, clip) {
                return Ok(());
            }
            if check_paint {
                // Sampled symbol art can introduce Repeats with paint their effects read.
                crate::expand::discard_own_paint(art, self.scope)?;
            }
            *art = self.copies(d, art, &mut HashMap::new())?;
            self.keep_look(d, art, nested, clip);
        }
        // Every child but a clipping path has the same place.
        let (scope, enveloped, clip_at) = (self.scope, self.enveloped, art.clipping_path_index());
        self.enveloped = enveloped || matches!(art.kind, NodeKind::Envelope { .. });
        let path = (clip.member(art, true), scope.member(art, true));
        let rest = (clip.member(art, false), scope.member(art, false));
        let solid = self.solid;
        self.solid |= builds_faces(d, art);
        // The document does not hold the envelopes in the copies yet.
        let source = vectorcraft_doc::live::envelope_source(art);
        for (i, child) in art.children_mut().into_iter().flatten().enumerate() {
            let (clip, scope) = if clip_at == Some(i) { path } else { rest };
            self.scope = scope;
            self.finish_copies(d, Arc::make_mut(child), (nested, check_paint), placed_depth + 1, final_ids, clip)?;
        }
        vectorcraft_doc::live::keep_envelope_source(art, source);
        self.scope = scope;
        self.solid = solid;
        self.enveloped = enveloped;
        Ok(())
    }
}

/// [`RepeatExpansion::finish_copies`] of `art` at the top level.
#[cfg(feature = "test-access")]
pub fn finish_copies(
    work: &mut RepeatExpansion,
    d: &mut Document,
    art: &mut Node,
    nested: bool,
    final_ids: &mut HashMap<NodeId, NodeId>,
) -> Result<()> {
    work.finish_copies(d, art, (nested, false), 0, final_ids, InstanceClip::default())
}

#[cfg(test)]
mod tests {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;
    use vectorcraft_doc::pattern::RepeatSpec;

    use super::*;

    /// Nested Repeats count toward the expansion limit, and art without one is left as it is.
    #[test]
    fn nested_repeats_expand_within_the_limit() {
        let mut doc = Document::new(100.0, 100.0);
        let square = Node::path(
            doc.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(square.clone())], 2.0, 2.0)));
        let group = Node::group(doc.alloc_id(), vec![Arc::new(repeat)]);
        let mut placed = HashSet::new();
        let mut work = RepeatExpansion::new(&mut placed);
        let mut expanded = group.clone();
        work.expand_nested(&mut doc, &mut expanded, "Test").unwrap();
        assert!(!holds_repeat(&expanded));
        assert!(expanded.count() > group.count(), "the copies are in the group");

        work.copies_left = 3;
        let error = work.expand_nested(&mut doc, &mut group.clone(), "Test").unwrap_err().to_string();
        assert!(error.contains("Test: generated artwork exceeds the expansion limit"), "{error}");
        let mut plain = square.clone();
        work.expand_nested(&mut doc, &mut plain, "Test").unwrap();
        assert_eq!(plain, square);
    }

    /// The searches for a Repeat and for a random Transform effect look once at each of the opacity masks that objects share
    /// at 40 levels.
    #[test]
    fn repeats_and_random_effects_are_found_below_deeply_shared_masks() {
        let repeat = Node::new(NodeId(1), NodeKind::Repeat(RepeatSpec::grid(vec![], 2.0, 2.0)));
        let mut random = Node::group(NodeId(1), vec![]);
        let params = serde_json::json!({"random": true});
        random.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        let found = [Node::group(NodeId(1), vec![]), repeat, random].map(|bottom| {
            let art = (0..40).fold(bottom, |art, level| {
                let mask = vectorcraft_doc::OpacityMask::new(art, true);
                let id = 2 + level * 3;
                let children = [id + 1, id + 2].map(|id| Arc::new(Node::group(NodeId(id), vec![]).with_mask(Some(Box::new(mask.clone())))));
                Node::group(NodeId(id), children.into())
            });
            (holds_repeat(&art), crate::expand::has_seeded(&art))
        });
        assert_eq!(found, [(false, false), (true, false), (false, true)]);
    }
}
