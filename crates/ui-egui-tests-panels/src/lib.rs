//! The tests of vectorcraft-ui-egui's panels that use only its public API and its test harness, `vectorcraft_ui_egui::testing`,
//! which the crate has only with its `testing` feature: the panels, their docks, the workspaces and automation of the Actions panel.
//! `crates/ui-egui-tests-canvas` and `crates/ui-egui-tests-dialogs` hold the other tests.
//!
//! The private functions and constants that many tests need are in `vectorcraft_ui_egui::testing::steps`, under the paths they have
//! in the interface, and its methods on the app read private state. A test that needs another private item stays in
//! `crates/ui-egui/src`, beside the code it tests.
//!
//! The modules have the paths and names of the interface modules whose tests they hold. Where the test modules take items through
//! `super`, as they did in the interface, the module above them imports those from the interface. A helper that the tests here and
//! the tests left in the interface both use is in `crates/ui-egui/src/tests/support`, under the same path, and both sides include it.
//! One that more than one of the three crates uses is in `crates/ui-egui/src/testing`.
#![cfg(test)]

#[macro_use]
extern crate vectorcraft_ui_egui;

use vectorcraft_ui_egui::Services;
use vectorcraft_ui_egui::state::UiState;
use vectorcraft_ui_egui::testing::{control_bar as tests_removeanchors, labels as tests_labels, synthetic as tests_synthetic};
use vectorcraft_ui_egui::*;

mod dock;
mod layout_migration;
mod paint_preview;
mod panel_docking;
mod panel_drag;
mod panels;
mod tests;
mod workspaces;

/// The dialogs these tests open, with the private steps they take in them.
mod dialogs {
    pub(crate) use vectorcraft_ui_egui::{dialogs::*, testing::steps::dialogs::host};

    pub(crate) mod confirm {
        pub(crate) use vectorcraft_ui_egui::{
            dialogs::confirm::*,
            testing::steps::dialogs::confirm::{open_question, open_replace_files},
        };
    }
}

mod io {
    pub(crate) use vectorcraft_ui_egui::io::*;

    pub(crate) mod export {
        pub(crate) use vectorcraft_ui_egui::io::cancel_exports;
    }
}

mod menus {
    pub(crate) use craft::menu::Node;
    pub(crate) use vectorcraft_ui_egui::menus::*;
}

mod prefs_dialog {
    pub(crate) use vectorcraft_ui_egui::{
        prefs_dialog::*,
        testing::steps::prefs_dialog::{fields, is_open, set_field},
    };
}

mod shortcuts {
    pub(crate) use vectorcraft_ui_egui::testing::steps::shortcuts::run_fired;
}
