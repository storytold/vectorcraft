use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_color::Color;
use vectorcraft_tools::params::color_json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::color::*;

mod color_working_components;
mod tests;
