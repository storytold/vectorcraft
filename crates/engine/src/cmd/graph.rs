//! Graphs: the nine graph tools and Object → Graph (Type…, Data…).
//!
//! A graph is a group carrying a [`GraphSpec`]; its children (axes, labels, one group per series
//! with that series' legend swatch, like Illustrator's group-selectable series) are generated from
//! the spec. Editing the data or the type regenerates them in place, keeping any move/scale the
//! user applied to the graph since it was generated.

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{
    Appearance, CharStyle, ColorMode, ColumnDesign, ColumnType, Document, Fractions, GraphDesign, GraphKind, GraphSpec, Justify, Node, NodeId,
    NodeKind, TextObject, TickLength, ValueAxisSide,
};

use super::newart::{default_black, default_white};
use super::typecmd::refresh_bounds;
use super::{
    CommandSpec, EngineError, Result, Session, bad, cmd, f64_req, has_doc, has_selection, named_id, number_or, ok, str_param, switch_or, text_param,
};

mod axis;
mod columns;
mod commands;
mod data;
mod designs;
mod edit;
mod generate;
mod labels;
mod markers;
mod series;

#[cfg(test)]
use axis::{nice_axis, tick_values};
pub(crate) use columns::holds_total;
#[cfg(test)]
use columns::{fill_totals, total_text};
pub use commands::specs;
pub use data::{MAX_GRAPH_DATA_FILE, graph_cell_text, graph_data_from_grid, graph_data_text, graph_grid_from_text};
pub(crate) use data::{apply_csv, graph_csv_from_file, parse_csv};
#[cfg(test)]
use data::{fmt_value, to_csv};
pub(crate) use designs::{drawn_designs, redraw_detached, redraw_symbols_with_designs, redraw_with_designs, refresh_graphs, series_drawn_designs};
pub use edit::{GraphTypeSubject, graph_type_subject, has_graph_selection};
pub(crate) use edit::{edit_graph_art, graphs_holding, keep_placed};
pub use generate::calculated_axes;
#[cfg(test)]
use generate::generate;
pub(crate) use labels::each_kept_paint;
pub(crate) use labels::{kept_line_rows, line_slot};
pub(crate) use series::{
    LabelTextChange, RowWrites, SeriesBands, SeriesCounts, capture_fold_angle, capture_label_anti_alias, capture_label_changes,
    capture_label_kind_rows, capture_label_object_opacity, capture_label_overprint, capture_label_overprint_changes, capture_label_paragraphs,
    capture_label_rows, capture_label_styles, capture_label_styles_given, capture_label_text, capture_line_changes, capture_line_fill_stroke_rows,
    capture_line_kind_rows, capture_line_paint_writes, capture_line_row_writes, capture_line_rows, capture_series_object_opacity,
    capture_series_opacity, capture_series_overprint, capture_series_top_paints, follow_wedge_shades, graph_labels_among, graph_line,
    graph_part_members, in_graph, is_design_art, is_graph_line, is_graph_mark, is_series_group, kept_graph_fold_angle, kept_graph_stroke,
    kept_label_para_styles, label_object_opacity_differs, label_rows, labels_in, paint_targets, plain_label_colors, plain_labels,
    recolor_with_wedge_labels, rows_showing_series_paint, series_group_marks, series_group_marks_where, series_groups_among, series_marks_in,
    series_object_opacity_differs, shown_paint, shown_stroke_style, wedge_shades, without_bands,
};
#[cfg(test)]
pub(crate) use series::SERIES_COUNT_SCANS;
#[cfg(test)]
use series::{WEDGE_BUDGET, default_series_color, legend_on_dark};

#[cfg(test)]
mod tests;
