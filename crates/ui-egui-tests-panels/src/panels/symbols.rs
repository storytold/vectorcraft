use std::sync::Arc;

use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId, NodeKind};
use vectorcraft_ui_egui::{VectorcraftApp, testing::steps::panel_drag::PanelDrag};

pub(crate) use vectorcraft_ui_egui::panels::symbols::*;

mod tests;
