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

include!("../../tests/support/dialogs/three_d/tests_support.rs");

impl ThreeD {
    /// The surfaces Map Art lists, while its page shows.
    pub(crate) fn surfaces(&self) -> Option<std::sync::Arc<Vec<vectorcraft_effects::MapSurface>>> {
        three_d::read(&self.app().three_d_dialog.as_ref()?.data).surfaces.clone()
    }
}
