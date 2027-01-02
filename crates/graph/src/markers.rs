use super::generate::has_swatch;
use super::labels::copy_cost;
use super::{Affine, Arc, Document, GraphDesign, GraphSpec, Node, Rect};

/// Most objects a graph's marker designs may add (each data point and legend swatch draws a copy of its design).
pub(super) const MARKER_BUDGET: usize = 200_000;

/// Each series' marker design art, when the document has the design.
pub(super) fn marker_designs(d: &Document, g: &GraphSpec) -> Vec<Option<Arc<Node>>> {
    let nser = g.rows.iter().map(Vec::len).max().unwrap_or(0).clamp(1, vectorcraft_doc::MAX_GRAPH_SERIES);
    (0..nser)
        .map(|s| {
            let name = g.series_markers.get(s)?.as_deref()?;
            d.graph_designs.iter().find(|x| x.name == name).map(|x| x.art.clone())
        })
        .collect()
}

/// How many objects the marker designs `designs` of graph `g`'s series add to it: a copy per row and one for the swatch
/// of a series the legend shows, each as many as [`copy_cost`] says.
pub(super) fn marker_cost(g: &GraphSpec, designs: &[Option<Arc<Node>>]) -> usize {
    let points = g.rows.len().min(vectorcraft_doc::MAX_GRAPH_CATEGORIES);
    let copies = |s: usize| points + usize::from(has_swatch(g, designs.len(), s));
    designs.iter().enumerate().filter_map(|(s, a)| Some(copy_cost(a.as_ref()?).saturating_mul(copies(s)))).fold(0, usize::saturating_add)
}

/// Graph design `art` scaled into `cell` (Object › Graph › Marker): its backmost object, the rectangle a design is
/// drawn around, fills the cell (the whole art does when the design is a single object), strokes scaling with it.
/// Fresh ids. `None` for art with no area.
pub(super) fn fit_design(d: &mut Document, art: &Node, cell: Rect) -> Option<Arc<Node>> {
    let a = fit_affine(GraphDesign::frame(art)?, cell);
    // Strokes, effects, pattern tiles and unlinked opacity masks scale with the art.
    let art = super::placed(art.clone(), a);
    Some(Arc::new(d.reid_redrawn(art)))
}

/// The map that puts a design's frame `frame` on `cell` ([`fit_design`]).
pub(super) fn fit_affine(frame: Rect, cell: Rect) -> Affine {
    Affine::translate(cell.origin().to_vec2())
        * Affine::scale_non_uniform(cell.width() / frame.width(), cell.height() / frame.height())
        * Affine::translate(-frame.origin().to_vec2())
}

/// Whether the marker designs of `g`, the art `d` has for them, can be drawn at every data point within
/// [`MARKER_BUDGET`] objects.
pub fn markers_fit(d: &Document, g: &GraphSpec) -> bool {
    marker_cost(g, &marker_designs(d, g)) <= MARKER_BUDGET
}
