use std::sync::mpsc::channel;

use serde_json::{Value, json};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::{placing::*, testing::steps::placing::wait};

pub(crate) mod tests;
