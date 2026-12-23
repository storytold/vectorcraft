//! The web has no font store, so the Retype panel lists no fonts to download there.

use egui::Ui;
use serde_json::{Value, json};

use crate::VectorcraftApp;

pub(super) fn reset(_: &mut VectorcraftApp) {}

pub(super) fn look(_: &mut VectorcraftApp, _: Option<craft_geom::Rect>, _: &[craft_geom::Rect]) {}

pub(crate) fn poll(_: &mut VectorcraftApp) {}

pub(crate) fn busy(_: &VectorcraftApp) -> bool {
    false
}

pub(super) fn command(_: &mut VectorcraftApp, _: &str, _: &Value) -> Result<(), String> {
    Err("Fonts can't be downloaded on the web".into())
}

pub(super) fn list(_: &VectorcraftApp) -> Value {
    json!({ "searching": false, "truncated": false, "fonts": [], "downloadAccess": "", "downloading": false, "downloadProgress": null, "error": null })
}

pub(super) fn shown(_: &VectorcraftApp) -> bool {
    false
}

pub(super) fn show(_: &mut VectorcraftApp, _: &mut Ui) {}
