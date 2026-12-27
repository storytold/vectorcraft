//! Fixtures the Actions panel's test files share. The sets live in one [`ActionList`]: set `i` is
//! `i` in [`ActionList::sets`] and its actions are its members in list order ([`model::members`]),
//! the order of the indices the commands take.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::automation::actions::{Action, ActionList, ActionStep};
use craft::host::ScriptedFiles;
use craft::ui::dialog::{DialogHost, HeldOk, StackDialog};
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::{INSERT_MENU_ITEM, INSERT_STOP, model, playback_drawn, tick_playback};
use crate::VectorcraftApp;

include!("../../../../ui-egui/src/tests/support/panels/actions/tests_support.rs");

pub(crate) fn left_of(app: &VectorcraftApp, id: u64) -> f64 {
    app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().x0
}
