//! What live-effect plug-ins show besides their geometry ([`effects::Overlay`]): the lines the
//! canvas draws above the artwork, which the renderer itself never draws, so exports, prints,
//! thumbnails and hit tests never see them.
//!
//! An object's overlays are those of the runs drawing it made, taken from the plug-ins' cache
//! ([`effects::apply_geometry_bez_showing`]) by the steps drawing takes: its own effects, then
//! those of each fill and stroke it paints, with the paints its own effects carried along
//! ([`super::renderer::carried`]). The objects are those drawing draws with their effects, by the
//! renderer's own rules ([`crate::node_checks::left_out`], [`LayerMode::inside`]).

use std::collections::BTreeMap;

use super::bounds::{item_effects, node_bezpath, reference_box};
use super::renderer::carried;
use super::{Arc, BezPath, Document, Effect, GeomContext, Node, NodeKind, effects};
use crate::RenderOptions;
use crate::placed_document::LayerMode;

/// What the live-effect plug-ins on path or compound path `n` show besides its geometry, in the
/// order drawing runs the plug-ins (its own effects, then those of each fill and stroke drawn).
/// They are what drawing `n` made, from the plug-ins' cache: this never runs a plug-in, and is
/// `None` while one of them hasn't run on what it is given now. Guides, objects with a live effect
/// that paints its pieces (which shows none) and other objects show none. `steps` holds what the
/// other effects made of `n` on earlier looks, and keeps what they make now
/// ([`effects::Steps`]): give each object its own, kept while its overlays aren't all there.
pub fn plugin_overlays(n: &Node, steps: &mut effects::Steps) -> Option<Vec<Arc<effects::Overlay>>> {
    let mut out = Vec::new();
    if !effects::has_plugin_effect(n) || effects::has_painted_plugin_effect(n) || matches!(n.kind, NodeKind::Path { guide: true, .. }) {
        return Some(out);
    }
    let Some(bp) = node_bezpath(n) else { return Some(out) };
    let (g, carry) = showing(&n.appearance.effects, &bp, &GeomContext::of(n), (&mut out, steps))?;
    if g.elements().is_empty() {
        return Some(out);
    }
    // As drawing paints its fills and strokes: with the paints its effects carried along.
    let carried = carried(n, &carry);
    let paints = carried.as_deref().unwrap_or(n);
    let ctx = GeomContext { source: Some(n), ..GeomContext::of(paints) };
    for item in paints.appearance.items.iter().filter(|i| i.visible() && !i.paint().is_none()) {
        showing(item_effects(item), &g, &ctx.item(item), (&mut out, steps))?;
    }
    Some(out)
}

/// `effects` on `bp` as drawing applies them, gathering what their plug-ins show into `out` and
/// keeping what the other effects make in `steps`.
fn showing(
    effects: &[Effect],
    bp: &BezPath,
    ctx: &GeomContext,
    (out, steps): (&mut Vec<Arc<effects::Overlay>>, &mut effects::Steps),
) -> Option<(BezPath, effects::Carry)> {
    if !effects::has_geometry(effects) || bp.elements().is_empty() {
        return Some((bp.clone(), effects::Carry::default()));
    }
    effects::apply_geometry_bez_showing(effects, bp, reference_box(bp), ctx, (out, steps))
}

/// The objects that drawing `doc` with `opts` draws with their live-effect plug-ins, in stacking
/// order: those [`plugin_overlays`] may show something for. As drawing does, it leaves out what is
/// left out of the frame ([`crate::node_checks::left_out`]) and what draws in outline (in Outline
/// view, and in a layer whose Preview is off, but not in a template layer, which stays in Preview
/// on screen). It doesn't cull: an object outside the view is drawn once the view reaches it.
///
/// Kept from one document to the next, it looks again only at the objects that changed and at what
/// holds them ([`PluginEffectObjects::of_frame`]).
pub struct PluginEffectObjects {
    /// The document they are of, and how it draws.
    doc: Arc<Document>,
    opts: RenderOptions,
    /// The layers that are or hold one, in stacking order.
    layers: Vec<Arc<Found>>,
    visited: usize,
}

/// An object that is drawn with its live-effect plug-ins, or holds one that is.
struct Found {
    node: Arc<Node>,
    /// Whether the object itself is drawn with its own.
    own: bool,
    /// Its children that are or hold one, in stacking order.
    inside: Vec<Arc<Found>>,
}

impl PluginEffectObjects {
    /// Those of `doc` drawn with `opts`. With `old`, those of another document drawn the same way
    /// (the one before an edit), a subtree both documents hold in the same place keeps what `old`
    /// found in it.
    pub fn of_frame(old: Option<&Self>, doc: &Arc<Document>, opts: &RenderOptions) -> Self {
        // What else leaves an object out of the frame, besides the object and the options.
        let instance = |d: &Document| d.symbol_edit.as_ref().and_then(|e| e.instance);
        let old = old.filter(|o| o.opts == *opts && instance(&o.doc) == instance(doc));
        let (before, kept) = old.map_or((&[][..], &[][..]), |o| (&o.doc.layers, &o.layers));
        let mode = LayerMode { options: opts.dim_templates && !opts.skip_templates, outline: opts.outline, images: false };
        let mut walk = Walk { doc, opts, visited: 0 };
        let layers = walk.list(before, kept, &doc.layers, mode);
        Self { doc: doc.clone(), opts: opts.clone(), layers, visited: walk.visited }
    }

    /// The objects, in stacking order.
    pub fn objects(&self) -> Vec<Arc<Node>> {
        fn gather(found: &[Arc<Found>], out: &mut Vec<Arc<Node>>) {
            for f in found {
                if f.own {
                    out.push(f.node.clone());
                }
                gather(&f.inside, out);
            }
        }
        let mut out = Vec::new();
        gather(&self.layers, &mut out);
        out
    }

    /// How many objects [`Self::of_frame`] looked at to find these.
    pub fn visited(&self) -> usize {
        self.visited
    }
}

/// [`PluginEffectObjects::of_frame`] at work on `doc` drawn with `opts`.
struct Walk<'a> {
    doc: &'a Document,
    opts: &'a RenderOptions,
    visited: usize,
}

impl Walk<'_> {
    /// What the siblings `after` are or hold, drawn in `mode`; `before` are the same siblings
    /// before an edit, drawn in the same mode, and `kept` what they were found to be or hold.
    fn list(&mut self, before: &[Arc<Node>], kept: &[Arc<Found>], after: &[Arc<Node>], mode: LayerMode) -> Vec<Arc<Found>> {
        let mut changed = vectorcraft_doc::changed_nodes(before, after).peekable();
        if kept.is_empty() {
            return changed.filter_map(|(_, n, was)| self.node(n, was.map(|o| (&**o, None)), mode)).collect();
        }
        let kept: BTreeMap<*const Node, &Arc<Found>> = kept.iter().map(|f| (Arc::as_ptr(&f.node), f)).collect();
        let found = |n: &Arc<Node>| kept.get(&Arc::as_ptr(n)).copied();
        let of_each = after.iter().enumerate().filter_map(|(i, same)| match changed.next_if(|(at, ..)| *at == i) {
            Some((_, n, was)) => self.node(n, was.map(|o| (&**o, found(o).map(|f| &**f))), mode),
            None => found(same).cloned(),
        });
        of_each.collect()
    }

    /// What `n` is or holds, drawn in `mode`; `was` is the object before an edit, drawn in the same
    /// mode, and what it was found to be or hold.
    fn node(&mut self, n: &Arc<Node>, was: Option<(&Node, Option<&Found>)>, mode: LayerMode) -> Option<Arc<Found>> {
        self.visited += 1;
        if crate::node_checks::left_out(self.opts, self.doc, n) {
            return None;
        }
        let inside = mode.inside(n).unwrap_or(mode);
        // What it holds was looked at only if it was drawn, and stands only for the mode it drew in.
        let was = was.filter(|(o, _)| !crate::node_checks::left_out(self.opts, self.doc, o) && mode.inside(o).unwrap_or(mode) == inside);
        let (before, kept) = was.map_or((&[][..], &[][..]), |(o, f)| (children(o), f.map_or(&[][..], |f| &f.inside)));
        let found = self.list(before, kept, children(n), inside);
        let own = !inside.outline && effects::has_plugin_effect(n);
        (own || !found.is_empty()).then(|| Arc::new(Found { node: n.clone(), own, inside: found }))
    }
}

/// The children of `n`; none for an object that holds no others.
fn children(n: &Node) -> &[Arc<Node>] {
    n.children().map_or(&[], Vec::as_slice)
}

#[cfg(test)]
mod tests;
