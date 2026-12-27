use craft_geom::{Point, Rect};
use egui::Ui;
use serde_json::json;
use vectorcraft_doc::{LiveShape, Node, NodeKind};
use vectorcraft_ui_egui::{VectorcraftApp, panels::first_selected};

pub(crate) use vectorcraft_ui_egui::panels::transform::*;

mod shape;
mod tests;
