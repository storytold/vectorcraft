use std::sync::Arc;

use craft::ui::{list::ThumbTarget, text::NumberField};
use serde_json::json;
use vectorcraft_color::Paint;
use vectorcraft_doc::{AppearanceItem, Node, NodeId};
use vectorcraft_ui_egui::{
    VectorcraftApp,
    testing::steps::{panel_drag::PanelDrag, panels::appearance::first_subject},
};

pub(crate) use vectorcraft_ui_egui::panels::appearance::*;

mod tests;
