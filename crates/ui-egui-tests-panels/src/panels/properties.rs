use egui::Ui;
use serde_json::json;
use vectorcraft_doc::NodeKind;
use vectorcraft_ui_egui::{VectorcraftApp, testing::steps::panels::properties::tool_section::commit_tool_draft};

pub(crate) use vectorcraft_ui_egui::panels::properties::*;

mod artboard_sections;
mod dimension_extension_properties;
mod document_sections;
pub(crate) mod quick_actions;
mod tests;
