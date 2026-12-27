//! The tests of vectorcraft-ui-egui's canvas and window that use only its public API and its test harness,
//! `vectorcraft_ui_egui::testing`, which the crate has only with its `testing` feature: the canvas, tools, toolbars, Control bar,
//! shortcuts, add-ons, placing, opening, the clipboard and the document windows. `crates/ui-egui-tests-dialogs` and
//! `crates/ui-egui-tests-panels` hold those of the dialogs, menus and saving, and of the panels.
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

use tests::sysclip as tests_sysclip;
use vectorcraft_ui_egui::CacheKey;
use vectorcraft_ui_egui::Perf;
use vectorcraft_ui_egui::PlacedKey;
use vectorcraft_ui_egui::Services;
use vectorcraft_ui_egui::state::UiState;
use vectorcraft_ui_egui::testing::{
    background as tests_background, control_bar as tests_removeanchors, folder as tests_folder, labels as tests_labels, synthetic as tests_synthetic,
};
use vectorcraft_ui_egui::*;

mod addons;
mod app;
mod application_frame;
mod artcraft_account;
mod canvas;
mod chrome;
mod community;
mod control;
mod cursors;
mod custom_toolbars;
mod display_profile;
mod doc_windows;
mod edit_toolbar;
mod font_menu;
mod graphics;
mod hang_beacon;
mod i18n;
mod opening;
mod os_window;
mod placing;
mod retype_runs;
mod screen_color;
mod shortcuts;
mod state;
mod stylus;
mod tests;
mod theme;
mod thumb_worker;
mod toolbar;
mod ui_fonts;

/// The dialogs these tests open, with the private steps they take in them.
mod dialogs {
    pub(crate) use vectorcraft_ui_egui::{
        dialogs::*,
        testing::steps::dialogs::{host, simplify_slider, smooth_slider, transform_each},
    };

    pub(crate) mod confirm {
        pub(crate) use vectorcraft_ui_egui::{dialogs::confirm::*, testing::steps::dialogs::confirm::open_question};
    }

    pub(crate) mod swatch_conflict {
        pub(crate) use vectorcraft_ui_egui::{dialogs::swatch_conflict::*, testing::steps::dialogs::swatch_conflict::id};
    }
}

mod menus {
    pub(crate) use craft::menu::Node;
    pub(crate) use vectorcraft_ui_egui::menus::*;
}

mod panel_docking {
    pub(crate) use vectorcraft_ui_egui::testing::steps::panel_docking::{PANEL_MIN_WIDTH, layout_of, showing, visible};
}

mod panel_drag {
    pub(crate) use vectorcraft_ui_egui::testing::steps::panel_drag::PanelDrag;
}

/// The panels these tests show and act on, with the private steps they take in them.
mod panels {
    pub(crate) use vectorcraft_ui_egui::{panels::*, testing::steps::panels::current_paints};

    pub(crate) mod actions {
        pub(crate) use vectorcraft_ui_egui::{panels::actions::*, testing::steps::panels::actions::model};

        pub(crate) use crate::testing::actions as tests_support;
    }

    pub(crate) mod artboards {
        pub(crate) use vectorcraft_ui_egui::testing::steps::panels::artboards::{picked, select, selected};
    }

    pub(crate) mod character {
        pub(crate) use vectorcraft_ui_egui::testing::steps::panels::character::{intercept_text_command, text_editing};
    }
}

mod prefs_dialog {
    pub(crate) use vectorcraft_ui_egui::{
        prefs_dialog::*,
        testing::steps::prefs_dialog::{fields, is_open},
    };
}
