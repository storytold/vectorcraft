//! Drawing graphs: the art of the nine graph tools and Object → Graph (Type…, Data…).
//!
//! A graph is a group carrying a [`GraphSpec`]; its children (axes, labels, one group per series
//! with that series' legend swatch, so a series is selected as a group) are generated from
//! the spec. Editing the data or the type regenerates them in place, keeping any move/scale the
//! user applied to the graph since it was generated.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{
    Appearance, CharStyle, ColorMode, ColumnDesign, ColumnType, Document, Fractions, GraphDesign, GraphKind, GraphSpec, Justify, Node, NodeId,
    NodeKind, TextObject, TickLength, ValueAxisSide,
};

use vectorcraft_engine_art::type_layout::refresh_bounds;
use vectorcraft_engine_art::{
    char_stroke_scale, clip_group, default_black, default_white, doc_cms, fitted_to_labels, placed, scale_layer, semicolon_separated_sheet,
    separator_line, unplaced, unplaced_in_shape, utf16_order_without_mark,
};
use vectorcraft_engine_base::{EngineError, Result};

mod axis;
mod columns;
mod data;
mod designs;
mod edit;
mod generate;

/// Storage for the fold angles of packaging lines.
pub mod fold_angle;
mod labels;
mod markers;
mod refit;
mod series;

pub use axis::{MAX_TICK_MARKS, one_line};
pub use columns::holds_total;
pub use data::{
    MAX_GRAPH_DATA_FILE, drop_empty_rows, graph_block_from_text, graph_cell_text, graph_data_from_grid, graph_data_text, graph_grid_from_text,
    keep_right_series,
};
pub use designs::{
    design_names, drawn_designs, draws_with, holds, names_design, names_in, redraw_detached, redraw_in, redraw_with_designs, rename_in,
    rename_series, series_drawn_designs, unused_designs,
};
pub use edit::{draw_new_lines, drop_default_stroke_overprint, edit_graph_art, graphs_holding, keep_placed, regenerate};
pub use generate::{calculated_axes, column_designs_fit};
pub use labels::{Defaults, Line, defaults_in_mode, each_kept_paint, kept_line_rows, line_slot};
pub use markers::markers_fit;
pub use refit::{refit_designs, reframed};
pub use series::{
    Bands, LabelTextChange, RestoredMasks, RowWrites, SeriesBands, SeriesCounts, SeriesRef, both_kinds, capture_fold_angle, capture_label_anti_alias,
    capture_label_changes, capture_label_kind_rows, capture_label_object_opacity, capture_label_overprint, capture_label_overprint_changes,
    capture_label_paragraphs, capture_label_rows, capture_label_styles, capture_label_styles_by, capture_label_styles_given, capture_label_text,
    capture_line_changes, capture_line_fill_stroke_rows, capture_line_kind_rows, capture_line_paint_writes, capture_line_row_writes,
    capture_line_rows, capture_series_object_opacity, capture_series_opacity, capture_series_overprint, capture_series_top_paints,
    drop_label_contrast, drop_wedge_contrast, follow_wedge_shades, graph_labels_among, graph_line, graph_part_members, in_graph, is_design_art,
    is_graph_axes, is_graph_line, is_graph_mark, is_series_group, kept_graph_fold_angle, kept_graph_stroke, kept_label_characters,
    kept_label_para_styles, label_object_opacity_differs, label_rows, labels_in, labels_of, labels_of_the_kinds_of, legend_label_graphs,
    paint_targets, plain_labels, plain_type_colors, recolor_with_wedge_labels, rows_showing_series_paint, series_group_marks,
    series_group_marks_where, series_groups_among, series_marks_in, series_members, series_object_opacity_differs, set_label_contrast,
    set_wedge_contrast, shown_paint, shown_stroke_style, switch_xy, top_overprint_changed, transpose, update_kept_labels, wedge_shades,
    without_bands,
};

/// What the engine's tests of graphs read.
#[cfg(feature = "test-access")]
#[doc(hidden)]
pub mod testing {
    pub use super::axis::tick_values;
    pub use super::designs::DESIGN_WALKS;
    pub use super::edit::regenerate_detached;
    pub use super::generate::generate;
    pub use super::series::{SERIES_COUNT_SCANS, WEDGE_BUDGET, legend_on_dark};
}

#[cfg(test)]
use columns::{fill_totals, total_text};
#[cfg(test)]
use data::fmt_value;
#[cfg(test)]
use generate::generate;
#[cfg(test)]
use vectorcraft_doc::graph::scale::nice_axis;
#[cfg(test)]
mod tests;
