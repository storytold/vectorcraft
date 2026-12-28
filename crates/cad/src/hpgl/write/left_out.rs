//! The art of a document that a plot leaves out, by the reason why.

use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::{PathData, bez::has_length};
use kurbo::PathSeg;
use vectorcraft_brush::BrushLookup;
use vectorcraft_doc::{Document, Node, NodeKind};

use super::{MAX_NEST, adds_plot_art, paints, plots_nothing};

/// Why art of a document is not in its plot. Guides, template layers and images without line art of
/// their own are left out of these notes. Symbols, live objects and placed files each count as one
/// object.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LeftOut {
    /// Art that would plot lies off the plotted region and off every artboard. For a plot without
    /// lines: off the plotted region.
    pub off: bool,
    /// Art is hidden, at 0% opacity or on a non-printing layer.
    pub hidden: bool,
    /// A path or type has no fill or stroke that paints.
    pub unpainted: bool,
}

impl LeftOut {
    /// What the layers of `doc`, a document as it is drawn ([`Document::with_open_fills_hidden`]),
    /// hold that no plot of it draws, wherever the plotted region lies.
    pub(super) fn in_layers(doc: &Document) -> Self {
        let (mut found, brushes) = (Self::default(), BrushLookup::default());
        for l in &doc.layers {
            found.look(doc, &brushes, l, false);
        }
        found
    }

    /// Look at `n` and the objects in it. `painted`: a group or layer around it has fills, strokes or
    /// effects of its own, which can paint it. Clipping paths and the source art of Shaper groups are
    /// not looked at.
    fn look(&mut self, doc: &Document, brushes: &BrushLookup, n: &Node, painted: bool) {
        if (self.hidden && self.unpainted) || n.is_guide() || n.is_template() {
            return;
        }
        if !n.visible || n.opacity <= 0.0 || matches!(n.kind, NodeKind::Layer { printable: false, .. }) {
            self.hidden = self.hidden || holds_art(doc, n);
            return;
        }
        match &n.kind {
            NodeKind::Layer { .. } | NodeKind::Group { .. } => {
                let painted = painted || has_own_look(doc, brushes, n);
                members(n).for_each(|c| self.look(doc, brushes, c, painted));
            }
            NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_) if !painted && !self.unpainted => {
                self.unpainted = holds_art(doc, n) && plots_nothing(doc, brushes, n);
            }
            _ => {}
        }
    }
}

/// Whether `n` has a fill or stroke of its own that paints, or a visible effect.
fn has_own_look(doc: &Document, brushes: &BrushLookup, n: &Node) -> bool {
    paints(doc, brushes, n) || n.appearance.effects.iter().any(|e| e.visible)
}

/// The members of group or layer `n` without its clipping path and without the source art of a Shaper
/// group, its first member, which draws nothing.
fn members(n: &Node) -> impl Iterator<Item = &Arc<Node>> {
    let skipped = n.clipping_path_index().or_else(|| n.extras().shaper.is_some().then_some(0));
    n.children().into_iter().flatten().enumerate().filter(move |(i, _)| Some(*i) != skipped).map(|(_, c)| c)
}

/// Does `n` hold art that can count toward an omission?
fn holds_art(doc: &Document, n: &Node) -> bool {
    if n.is_guide() || n.is_template() {
        return false;
    }
    match &n.kind {
        NodeKind::Layer { .. } | NodeKind::Group { .. } => members(n).any(|c| holds_art(doc, c)),
        NodeKind::Path { path, .. } => path_has_length(path),
        NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).any(path_has_length),
        NodeKind::Text(t) => !t.plain_text().trim().is_empty(),
        NodeKind::Image(_) => adds_plot_art(doc, n),
        _ => true,
    }
}

fn path_has_length(path: &PathData) -> bool {
    path.subpaths.iter().any(|s| (0..s.segment_count()).any(|i| has_length(&PathSeg::Cubic(s.segment(i)))))
}

/// Would a plot draw some of `n` if it lay on the plotted region?
pub(super) fn draws(doc: &Document, brushes: &BrushLookup, n: &Node, nest: u32) -> bool {
    // A symbol whose art draws ends the search, so an already visited definition can be skipped.
    draws_with_seen(doc, brushes, n, nest, &mut HashSet::new())
}

fn draws_with_seen<'a>(doc: &'a Document, brushes: &BrushLookup, n: &'a Node, nest: u32, seen: &mut HashSet<&'a str>) -> bool {
    if !n.visible || n.is_guide() || n.is_template() || plots_nothing(doc, brushes, n) {
        return false;
    }
    match &n.kind {
        NodeKind::Layer { .. } | NodeKind::Group { .. } => {
            (has_own_look(doc, brushes, n) && holds_art(doc, n))
                || n.children().into_iter().flatten().any(|c| draws_with_seen(doc, brushes, c, nest, seen))
        }
        NodeKind::SymbolInstance { symbol, .. } => {
            has_own_look(doc, brushes, n)
                || (nest < MAX_NEST
                    && seen.insert(symbol.as_str())
                    && doc.symbol(symbol).is_some_and(|s| draws_with_seen(doc, brushes, &s.art, nest + 1, seen)))
        }
        NodeKind::Image(_) => true,
        _ => holds_art(doc, n),
    }
}

/// `nodes` with the envelopes in them that distort appearance bending each stroked path along its own
/// line, as they do with [`vectorcraft_doc::live::EnvelopeOptions::keep_stroke_weight`], instead of
/// the outline of its stroke: a plot draws strokes as their center lines. `None` when nothing changes.
pub(super) fn with_center_lines(nodes: &[Arc<Node>]) -> Option<Vec<Arc<Node>>> {
    let mut out: Option<Vec<Arc<Node>>> = None;
    for (i, n) in nodes.iter().enumerate() {
        let outlines = matches!(&n.kind, NodeKind::Envelope { options, .. } if options.distort_appearance && !options.keep_stroke_weight);
        let members = n.children().and_then(|c| with_center_lines(c));
        if !outlines && members.is_none() {
            continue;
        }
        let mut new = (**n).clone();
        if let NodeKind::Envelope { options, .. } = &mut new.kind {
            options.keep_stroke_weight |= outlines;
        }
        if let (Some(members), Some(held)) = (members, new.children_mut()) {
            *held = members;
        }
        if let Some(slot) = out.get_or_insert_with(|| nodes.to_vec()).get_mut(i) {
            *slot = Arc::new(new);
        }
    }
    out
}

/// `doc` with [`with_center_lines`] in its layers and in the art of its symbols. `None` when nothing
/// changes.
pub(super) fn document_with_center_lines(doc: &Document) -> Option<Document> {
    let layers = with_center_lines(&doc.layers);
    let symbols: Vec<(usize, Arc<Node>)> =
        doc.symbols.iter().enumerate().filter_map(|(i, s)| Some((i, with_center_lines(std::slice::from_ref(&s.art))?.pop()?))).collect();
    if layers.is_none() && symbols.is_empty() {
        return None;
    }
    let mut d = doc.clone();
    if let Some(layers) = layers {
        d.layers = layers;
    }
    for (i, art) in symbols {
        if let Some(s) = d.symbols.get_mut(i) {
            s.art = art;
        }
    }
    Some(d)
}
