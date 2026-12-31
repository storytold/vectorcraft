use std::sync::Arc;

use craft::{
    behavior::dock::{Action, Column, DockEdge, Group, Layout, Node, Workspace},
    ui::runtime::commands::CommandRef,
};
use serde_json::json;
use vectorcraft_ui_egui::{VectorcraftApp, testing::steps::panel_docking::window_viewport};

pub(crate) use vectorcraft_ui_egui::testing::steps::panel_docking::{PANEL_MIN_WIDTH, layout_of, showing, visible};

#[cfg(not(target_arch = "wasm32"))]
mod idle_textures;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod native_tests;
mod tests;
