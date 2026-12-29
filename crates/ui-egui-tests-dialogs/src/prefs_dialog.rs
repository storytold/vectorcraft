use serde_json::{Value, json};
use vectorcraft_engine::{Prefs, cmd::prefscmds::spec};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::{
    prefs_dialog::*,
    testing::steps::prefs_dialog::{fields, is_open, set_field},
};

mod tests;
