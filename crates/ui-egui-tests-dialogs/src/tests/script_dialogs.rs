//! A script's `alert`, `confirm` and `prompt` in the app: the dialog the run waits at, its buttons,
//! Enter and Escape, Stop, another dialog in the way, quitting while it waits, and the same answers
//! given by a run with nobody to ask; and the Color Picker of `app.showColorPicker`. The helpers
//! over the dialog host are shared with the other script tests.

use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

include!("../../../ui-egui/src/tests/support/tests/script_dialogs.rs");
