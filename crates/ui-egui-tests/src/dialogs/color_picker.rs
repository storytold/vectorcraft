use craft::{
    theme::Srgba,
    ui::dialog::{DialogId, dialog_id},
};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint, cms};
use vectorcraft_doc::NodeId;
use vectorcraft_tools::params::color_json;
use vectorcraft_ui_egui::{VectorcraftApp, testing::steps::dialogs::color_picker::pump};

mod tests;
