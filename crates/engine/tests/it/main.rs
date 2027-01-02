//! Integration tests: one test binary for the crate, one module per area.
// Unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/affinity_docs.rs"]
mod affinity_docs;
#[path = "../../../affinity/tests/support/text_fixture.rs"]
mod text_fixture;

mod affinity_features;
mod affinity_local;
mod align_automatic_reference;
mod artboard_click;
mod beyond_canvas;
mod blend_isolation;
mod blend_render_consistency;
mod bounds_global_edit;
mod clear_commands;
mod cmd_drag_snapping;
mod color_contrast;
mod compound_attributes;
mod confined_folders;
mod copy_direct_selection;
mod current_paint_swatches;
mod delete_path_pieces;
mod dimensions;
mod direct_handle_mirror;
mod document_fonts;
mod document_patch;
mod ellipse_drag_anchors;
mod eraser_open_fill;
mod eyedropper_sources;
mod find_replace_paras;
mod font_reflow_selection;
mod gradient_mesh;
mod graph_design_patterns;
mod group3_reference;
mod inline_text;
mod interaction_paints;
mod js_lexer_vs_scriptcheck;
mod known_bugs;
mod live_corner_targets;
mod live_paint_placement;
mod lossy_overwrite;
mod model_based;
mod named_pattern;
mod param_keys;
mod paste_many;
mod pasted_clipping_path;
mod path_fill_hits;
mod pen_click_after_smooth;
mod pen_endpoint_picking;
mod pen_rubber_band;
mod pen_space_handle;
mod pen_unequal_handles;
mod preflight;
mod print_queue_copies;
mod repeater;
mod repeater_symbol_set;
mod retype_rtl_point;
mod ruler_guide_nodes;
mod ruler_guide_perf;
mod ruler_origin;
mod scissors_snap;
mod script_host_vs_scriptcheck;
mod selection_commands;
mod several_handles;
mod shared_points;
mod stroke_visibility;
mod svg_encoding;
mod text_stroke_scale;
mod three_d_light_color;
mod type_over_artboard_edge;
