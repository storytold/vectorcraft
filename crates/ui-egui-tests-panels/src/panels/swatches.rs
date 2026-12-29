use craft::{behavior::Selection, color_ui::ui::SwatchKey};
use egui::{Rect, vec2};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::Document;
use vectorcraft_ui_egui::{VectorcraftApp, testing::steps::panels::swatches::selected};

pub(crate) use vectorcraft_ui_egui::panels::swatches::*;

mod tests;
