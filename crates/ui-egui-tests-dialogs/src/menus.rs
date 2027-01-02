use craft::keymap::CommandRef;
use serde_json::{Value, json};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use craft::menu::Node;
pub(crate) use vectorcraft_ui_egui::{menus::*, testing::steps::menus::PLACEHOLDER};

mod invoke;
mod menu_access_keys;
mod menu_on_second_monitor;
pub(crate) mod model;
mod tests;
