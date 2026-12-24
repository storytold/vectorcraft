//! The Properties panel's Graph section, for one selected graph or series of one graph picked with
//! Group Selection: Graph Type… and Graph Data… open the dialogs of Object › Graph › Type… and
//! Data… ([Format pie graphs](https://helpx.adobe.com/illustrator/desktop/automate-visualize-data/visualize-data/format-pie-graphs.html)
//! opens Graph Type from the Properties panel). Column… shows when every series it would change
//! draws columns or bars, and Marker… when every one draws lines, scatter points or radar lines;
//! both run the same route as their Object › Graph items.

use craft::ui::buttons::Button;
use craft::ui::contract::{Props as _, Show as _, ShowContainer as _};
use craft::ui::layout_components::Row;
use egui::Ui;
use vectorcraft_doc::{Document, GraphKind, MAX_GRAPH_SERIES, NodeId};

use crate::VectorcraftApp;

/// The Graph section's optional buttons for the selection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shown {
    /// Column… takes the series it would change.
    pub(crate) column: bool,
    /// Marker… takes the series it would change.
    pub(crate) marker: bool,
}

/// What the Graph section shows for the selection; `None` unless everything selected is one graph
/// or lies inside the same graph.
pub(crate) fn shown(app: &VectorcraftApp) -> Option<Shown> {
    let st = app.session.active()?;
    let doc = &st.doc;
    let mut graph = None;
    for id in &st.selection.objects {
        let g = graph_of(doc, *id)?;
        if graph.is_some_and(|x| x != g) {
            return None;
        }
        graph = Some(g);
    }
    let graph = graph?;
    let spec = doc.node(graph)?.extras().graph.as_deref()?;
    let count = spec.rows.iter().map(Vec::len).max().unwrap_or(0).min(MAX_GRAPH_SERIES);
    // The series Column… and Marker… change: those picked with Group Selection when the selection is
    // only series, else every series (as `graph.column` and `graph.marker` pick them).
    let initial = Shown { column: count != 0, marker: count != 0 };
    let add_series = |shown: Shown, index| {
        let kind = spec.series_kind(index);
        Shown {
            column: shown.column && matches!(kind, GraphKind::Column | GraphKind::StackedColumn | GraphKind::Bar | GraphKind::StackedBar),
            marker: shown.marker && matches!(kind, GraphKind::Line | GraphKind::Scatter | GraphKind::Radar),
        }
    };
    let picked = st.selection.objects.iter().try_fold(initial, |shown, id| {
        let index = series_of(doc, graph, *id).filter(|i| *i < count)?;
        Some(add_series(shown, index))
    });
    Some(picked.unwrap_or_else(|| (0..count).fold(initial, add_series)))
}

/// The graph `id` is or lies in.
fn graph_of(doc: &Document, id: NodeId) -> Option<NodeId> {
    let mut cur = Some(id);
    while let Some(c) = cur {
        if doc.node(c).is_some_and(|n| n.extras().graph.is_some()) {
            return Some(c);
        }
        cur = doc.parent_of(c);
    }
    None
}

/// The index of the series of `graph` that `id` is or lies in; `None` for the graph itself, its
/// axes and its legend.
fn series_of(doc: &Document, graph: NodeId, id: NodeId) -> Option<usize> {
    let mut cur = id;
    loop {
        let parent = doc.parent_of(cur)?;
        if parent == graph {
            return doc.node(cur)?.extras().series_index.and_then(|i| usize::try_from(i).ok());
        }
        cur = parent;
    }
}

/// The Graph section for the selection; nothing without a graph.
pub(crate) fn section(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(s) = shown(app) else { return };
    super::section(tl!("Graph")).show(ui, |ui, _| {
        Row::new().wrap(true).show(ui, |ui, _| {
            Button::command("graph.setType").label(tl!("Graph Type…")).show(ui);
            Button::command("graph.setData").label(tl!("Graph Data…")).show(ui);
            if s.column {
                Button::command("graph.column").label(tl!("Column…")).show(ui);
            }
            if s.marker {
                Button::command("graph.marker").label(tl!("Marker…")).show(ui);
            }
        });
    });
}
