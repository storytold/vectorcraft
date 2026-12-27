use craft::{behavior::press::MAX_CLICK_TIME, ui::list::TrailingPart};
use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::{
    panels::artboards::*,
    testing::steps::panels::artboards::{picked, run, select, selected},
};

mod tests;
