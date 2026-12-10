//! What live-effect plug-ins show besides their geometry ([`effects::Overlay`]): the lines the
//! canvas draws above the artwork, which the renderer itself never draws, so exports, prints,
//! thumbnails and hit tests never see them.
//!
//! An object's overlays are those of the runs drawing it made, taken from the plug-ins' cache
//! ([`effects::apply_geometry_bez_showing`]) by the steps drawing takes: its own effects, then
//! those of each fill and stroke it paints, with the paints its own effects carried along
//! ([`super::renderer::carried`]). The objects are those drawing draws with their effects, by the
//! renderer's own rules ([`crate::node_checks::left_out`], [`LayerMode::inside`]).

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
    let ctx = GeomContext::of(paints);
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
pub fn plugin_effect_objects(doc: &Document, opts: &RenderOptions) -> Vec<Arc<Node>> {
    fn walk(doc: &Document, n: &Arc<Node>, opts: &RenderOptions, mode: LayerMode, out: &mut Vec<Arc<Node>>) {
        if crate::node_checks::left_out(opts, doc, n) {
            return;
        }
        let mode = mode.inside(n).unwrap_or(mode);
        if !mode.outline && effects::has_plugin_effect(n) {
            out.push(n.clone());
        }
        for c in n.children().into_iter().flatten() {
            walk(doc, c, opts, mode, out);
        }
    }
    let mode = LayerMode { options: opts.dim_templates && !opts.skip_templates, outline: opts.outline, images: false };
    let mut out = Vec::new();
    for layer in &doc.layers {
        walk(doc, layer, opts, mode, &mut out);
    }
    out
}

#[cfg(test)]
mod tests;
