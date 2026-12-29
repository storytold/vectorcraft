//! The tests of vectorcraft-ui-egui's dialogs and menus that use only its public API and its test harness,
//! `vectorcraft_ui_egui::testing`, which the crate has only with its `testing` feature: the dialogs, Preferences, the menus, the
//! command palette, the shortcut editor, saving, exporting and printing, and scripts. `crates/ui-egui-tests-canvas` and
//! `crates/ui-egui-tests-panels` hold the other tests.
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

use tests::svg as tests_svg;
use vectorcraft_ui_egui::Services;
use vectorcraft_ui_egui::state::UiState;
use vectorcraft_ui_egui::testing::{
    background as tests_background, clipboard as tests_sysclip, folder as tests_folder, labels as tests_labels, picks as tests_picks,
    synthetic as tests_synthetic,
};
use vectorcraft_ui_egui::*;

mod closed_docs;
mod credits;
mod dialogs;
mod find_font;
mod font_studio;
mod io;
mod menus;
mod palette;
mod prefs_dialog;
mod scripts_menu;
mod services;
mod settings;
mod shortcut_editor;
mod shortcut_sheet;
mod tests;
mod troubleshooting;
mod unsaved;
mod updates_ui;

mod canvas {
    pub(crate) use vectorcraft_ui_egui::{canvas::*, testing::steps::canvas::show};
}

mod panel_docking {
    pub(crate) use vectorcraft_ui_egui::testing::steps::panel_docking::{showing, visible};
}

/// The panels these tests show and act on, with the private steps they take in them.
mod panels {
    pub(crate) use vectorcraft_ui_egui::{
        panels::*,
        testing::steps::panels::{current_paints, released_live_run},
    };

    pub(crate) mod actions {
        pub(crate) use vectorcraft_ui_egui::panels::actions::*;

        pub(crate) use crate::testing::actions as tests_support;
    }

    pub(crate) mod artboards {
        pub(crate) use vectorcraft_ui_egui::{
            panels::artboards::*,
            testing::steps::panels::artboards::{picked, select},
        };
    }

    pub(crate) mod character {
        pub(crate) use vectorcraft_ui_egui::testing::steps::panels::character::text_editing;
    }

    pub(crate) mod pattern_options {
        pub(crate) use vectorcraft_ui_egui::testing::steps::panels::pattern_options::repeat_fields;
    }
}

mod shortcuts {
    pub(crate) use vectorcraft_ui_egui::testing::steps::shortcuts::run_fired;
}
