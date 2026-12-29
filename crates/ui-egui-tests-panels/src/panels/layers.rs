use std::sync::Arc;

use egui::Ui;
use serde_json::json;
use vectorcraft_doc::{Document, Node, NodeId};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::layers::*;

mod tests;
mod tests_columns;
mod tests_drop;
mod tests_opacity;
mod tests_reveal;
