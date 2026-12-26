use craft::behavior::CanvasView;
use craft_geom::Rect;
use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::canvas::*;

pub(crate) mod marks;
pub(crate) mod panes;
mod tests;
pub(crate) mod value_box;
mod widgets;
