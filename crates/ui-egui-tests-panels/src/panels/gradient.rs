use std::sync::Arc;

use craft::behavior::{CancelReason, EditEvent, EditEvents, GestureId, Mixed};
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_color::{Color, ContourDirection, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_ui_egui::{
    VectorcraftApp,
    testing::steps::panels::{
        active_paint,
        gradient::{apply_location, current, end_lost_location_scrub, percent},
    },
};

pub(crate) use vectorcraft_ui_egui::panels::gradient::*;

mod gradient_stop_color_mode_menu;
mod tests;
