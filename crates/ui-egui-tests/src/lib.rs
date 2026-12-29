//! The tests of vectorcraft-ui-egui that use only its public API and its test harness, `vectorcraft_ui_egui::testing`, which the
//! crate has only with its `testing` feature.
//!
//! A test that needs a private item stays in `crates/ui-egui/src`, beside the code it tests.
//!
//! The modules have the paths and names of the interface modules whose tests they hold. Where the test modules take items through
//! `super`, as they did in the interface, the module above them imports those from the interface. A helper that the tests here and
//! the tests left in the interface both use is in `crates/ui-egui/src/tests/support`, under the same path, and both sides include it.
#![cfg(test)]

use tests::{removeanchors as tests_removeanchors, sysclip as tests_sysclip};
use vectorcraft_ui_egui::Services;
use vectorcraft_ui_egui::state::UiState;
use vectorcraft_ui_egui::testing::{folder as tests_folder, labels as tests_labels, picks as tests_picks, synthetic as tests_synthetic};
use vectorcraft_ui_egui::*;

mod addons;
mod app;
mod application_frame;
mod artcraft_account;
mod canvas;
mod chrome;
mod community;
mod control;
mod credits;
mod cursors;
mod custom_toolbars;
mod dialogs;
mod display_profile;
mod doc_windows;
mod edit_toolbar;
mod find_font;
mod font_menu;
mod font_studio;
mod graphics;
mod hang_beacon;
mod i18n;
mod io;
mod layout_migration;
mod menus;
mod os_window;
mod panels;
mod prefs_dialog;
mod screen_color;
mod shortcut_sheet;
mod shortcuts;
mod state;
mod stylus;
mod tests;
mod theme;
mod thumb_worker;
mod troubleshooting;
mod ui_fonts;
mod unsaved;
mod workspaces;
