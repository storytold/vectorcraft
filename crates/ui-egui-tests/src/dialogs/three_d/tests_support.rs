//! The test driver of the 3D dialog: the whole app frame in a framework fixture, so the dialog host and the
//! canvas run once per frame after the shell pass, as in the app.

use std::{
    cell::{RefCell, RefMut},
    rc::Rc,
};

use craft::ui::dialog::StackDialog as _;
use craft::ui::runtime::frame::take_output;
use craft::ui::testing::{Fixture, Target};
use egui::vec2;
use serde_json::Value;

use super::super::three_d;
use crate::VectorcraftApp;

include!("../../../../ui-egui/src/tests/support/dialogs/three_d/tests_support.rs");
