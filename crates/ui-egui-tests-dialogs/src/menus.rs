use craft::keymap::CommandRef;
use serde_json::{Value, json};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use craft::menu::Node;
pub(crate) use vectorcraft_ui_egui::{menus::*, testing::steps::menus::PLACEHOLDER};

mod invoke;
pub(crate) mod model;
mod tests;
