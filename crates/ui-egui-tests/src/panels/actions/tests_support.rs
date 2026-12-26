//! Fixtures the Actions panel's test files share. The sets live in one [`ActionList`]: set `i` is
//! `i` in [`ActionList::sets`] and its actions are its members in list order ([`model::members`]),
//! the order of the indices the commands take.

use craft::automation::actions::{Action, ActionList, ActionStep};
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::{INSERT_STOP, playback_drawn, tick_playback};
use crate::VectorcraftApp;

include!("../../../../ui-egui/src/tests/support/panels/actions/tests_support.rs");
