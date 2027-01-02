//! The one test harness of Recolor Artwork: an app whose window shows its dialog host in a framework
//! fixture, each frame the host's pass and then the app's dialog pump, as the app runs them. Controls
//! are found by their accessible names; the dialog's fields are read and set as automation does.

use std::cell::{RefCell, RefMut};
use std::rc::Rc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::ui::dialog::{DialogHost, DialogId, dialog_id};
use craft::ui::runtime::access::Role;
use craft::ui::testing::{Fixture, Room, Target};
use egui::{Event, Modifiers, PointerButton, Rect};
use serde_json::Value;

use super::KIND;
use crate::VectorcraftApp;

include!("../../../../ui-egui/src/tests/support/dialogs/recolor/fixture.rs");

impl Recolor {
    /// The rect of the one open dialog named `name` in the access tree; `None` when no dialog or
    /// more than one has that name.
    pub(crate) fn dialog_rect(&self, name: &str) -> Option<Rect> {
        let tree = self.fixture.tree();
        let mut named = self.fixture.by_role(Role::DIALOG).into_iter().filter(|t| tree.name_of(t.node) == Some(name));
        match (named.next(), named.next()) {
            (Some(only), None) => Some(only.rect),
            _ => None,
        }
    }
}
