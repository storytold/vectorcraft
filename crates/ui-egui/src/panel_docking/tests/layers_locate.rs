//! The Layers panel in the dock scrolls to the row a command asks for and opens the name field on it, docked and
//! floating: the dock runs a panel once to measure it before the run that shows it.

use egui::accesskit::Role;

use super::*;

include!("../../tests/support/panel_docking/tests/layers_locate.rs");
