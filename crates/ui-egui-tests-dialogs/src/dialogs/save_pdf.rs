use std::sync::Arc;

use crate::io;
use vectorcraft_engine::cmd::{FlattenOptions, fileio::SaveMode};
use vectorcraft_pdf::APP;
use vectorcraft_ui_egui::{VectorcraftApp, dialogs::open_pdf_preset as open_preset, testing::steps::dialogs::save_pdf::SAVE_SUMMARY};

mod tests;
