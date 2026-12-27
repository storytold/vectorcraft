use crate::doc_windows;
use craft::behavior::CanvasView;
use craft_geom::Rect;
use serde_json::json;
use vectorcraft_ui_egui::{InvertTriangles, VectorcraftApp};

pub(crate) use vectorcraft_ui_egui::{
    canvas::*,
    testing::steps::canvas::{canvas_id, show},
};

mod alternates_bar;
mod drops;
pub(crate) mod marks;
pub(crate) mod panes;
pub(crate) mod rulers;
pub(crate) mod selection;
mod tests;
mod tests_edge_scroll;
mod tests_path_ends;
mod tests_ui_scaling;
pub(crate) mod tool_adapter;
pub(crate) mod value_box;
mod widgets;
