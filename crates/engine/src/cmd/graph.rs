//! Graphs: the commands of the nine graph tools and Object → Graph (Type…, Data…). The `vectorcraft-graph`
//! crate draws the graphs.

mod commands;

pub(crate) use commands::data::{apply_csv, graph_csv_from_file};
pub(crate) use commands::designs::{
    measured_art, redraw_brushes_with_designs, redraw_patterns_with_designs, redraw_symbols_with_designs, refit_measured_designs, refresh_graphs,
    tile_fits_art,
};
pub use commands::edit::{GraphTypeSubject, graph_type_subject, has_graph_selection};
pub use commands::specs;
pub(crate) use vectorcraft_doc::graph::parse_csv;
pub(crate) use vectorcraft_graph::{
    LabelTextChange, RestoredMasks, RowWrites, SeriesBands, SeriesCounts, both_kinds, capture_fold_angle, capture_label_anti_alias,
    capture_label_changes, capture_label_kind_rows, capture_label_object_opacity, capture_label_overprint, capture_label_overprint_changes,
    capture_label_paragraphs, capture_label_rows, capture_label_styles, capture_label_styles_by, capture_label_styles_given, capture_label_text,
    capture_line_changes, capture_line_fill_stroke_rows, capture_line_kind_rows, capture_line_paint_writes, capture_line_row_writes,
    capture_line_rows, capture_series_object_opacity, capture_series_opacity, capture_series_overprint, capture_series_top_paints, drawn_designs,
    drop_label_contrast, drop_wedge_contrast, each_kept_paint, edit_graph_art, follow_wedge_shades, graph_labels_among, graph_line,
    graph_part_members, graphs_holding, holds_total, in_graph, is_design_art, is_graph_line, is_series_group, keep_placed, kept_graph_stroke,
    kept_label_characters, kept_label_para_styles, kept_line_rows, label_object_opacity_differs, label_rows, labels_in, labels_of,
    labels_of_the_kinds_of, legend_label_graphs, line_slot, paint_targets, plain_labels, plain_type_colors, recolor_with_wedge_labels,
    redraw_detached, redraw_with_designs, rows_showing_series_paint, series_drawn_designs, series_group_marks, series_group_marks_where,
    series_groups_among, series_marks_in, series_object_opacity_differs, set_label_contrast, set_wedge_contrast, shown_paint, shown_stroke_style,
    top_overprint_changed, update_kept_labels, wedge_shades, without_bands,
};
pub use vectorcraft_graph::{
    MAX_GRAPH_DATA_FILE, calculated_axes, graph_block_from_text, graph_cell_text, graph_data_from_grid, graph_data_text, graph_grid_from_text,
};

#[cfg(test)]
use vectorcraft_doc::default_series_color;
#[cfg(test)]
use vectorcraft_graph::testing::{DESIGN_WALKS, WEDGE_BUDGET, generate, legend_on_dark, regenerate_detached, tick_values};
#[cfg(test)]
mod tests;
