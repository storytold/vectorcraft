//! The menu tree (the full menu tree) and UI-level commands.
//!
//! Items bound to a command id run through [`VectorcraftApp::run`]. Items not implemented yet are
//! listed (disabled, with their shortcut) so the full surface is visible and discoverable; the
//! parity tracker drives them to "done".

use serde::Serialize;
use serde_json::{Value, json};

use vectorcraft_engine::cmd::fileio::SaveMode;

use crate::VectorcraftApp;
use crate::io;
use crate::panels::character::Face;
use crate::state::next_zoom;
use crate::theme::Brightness;

use craft::keymap::CommandRef;

pub(crate) use craft::menu::Node;
pub(crate) use craft::menu::Node::Separator as Sep;

/// The command id of an item that is not built yet; its state is always disabled.
pub(crate) const TODO: &str = "todo";

/// The command id of a placeholder row that stands for an empty list (File › Open With's "No
/// importer plug-ins installed"); it runs nothing and its state is always disabled.
pub(crate) const PLACEHOLDER: &str = "placeholder";

/// Whether a row bound to command `id` runs nothing: a Coming Soon row ([`TODO`]) or a placeholder
/// ([`PLACEHOLDER`]).
pub(crate) fn unbound(id: &str) -> bool {
    id == TODO || id == PLACEHOLDER
}

/// An item that runs command `id` with `params`, labelled `label` (the English source label for
/// tree rows, the shown name for rows that list names).
pub(crate) fn named(label: impl Into<String>, id: &str, params: Value) -> Node {
    Node::Item(craft::menu::Item::new(CommandRef::with_params(id, params), label))
}
pub(crate) fn c(label: &'static str, id: &'static str) -> Node {
    named(label, id, Value::Null)
}
pub(crate) fn cp(label: &'static str, id: &'static str, params: Value) -> Node {
    named(label, id, params)
}
/// An item not implemented yet; the model disables it and gives it its tooltip.
pub(crate) fn todo(label: &'static str) -> Node {
    named(label, TODO, json!({ "label": label }))
}
/// A disabled row that stands for an empty list, so its submenu stays in the menu: the layout
/// drops a heading with no item after it, and with it a submenu left empty.
pub(crate) fn placeholder(label: &'static str) -> Node {
    named(label, PLACEHOLDER, json!({ "label": label }))
}
pub(crate) fn sub(label: &'static str, children: Vec<Node>) -> Node {
    Node::submenu(label, children)
}
/// A section caption (a disabled label, e.g. "Vector Effects").
pub(crate) fn heading(label: &'static str) -> Node {
    Node::heading(label)
}

mod context;
mod entries;
pub(crate) mod grid_options;
mod invoke;
mod labels;
pub(crate) mod model;
pub mod native;
pub(crate) mod new_type_options;
pub(crate) mod point_options;
pub(crate) mod run;
pub(crate) use run::TRIM_VIEW_HIDES;
pub(crate) mod selection_options;
mod slots;
pub(crate) mod smart_guides;
pub(crate) mod snapping_presets;
mod state;
mod submenus;
pub(crate) mod tool_switches;
mod tree;
mod ui_commands;

pub use context::context_items;
pub(crate) use context::shown_labels;
#[cfg(test)]
use entries::flatten;
pub use entries::{
    InsertableItem, MenuEntry, app_step_label, context_entries, insertable, insertable_items, menu_entries, plays_from_window_menu, plays_in_app,
    shown_label,
};
pub use invoke::{click_target, invoke};
pub(crate) use invoke::{graph_dialog, snapping_options_opener, story_start};
#[cfg(test)]
pub(crate) use labels::effect_item_label;
pub use labels::{CONTEXT_LABELS, DYNAMIC_LABELS, display_label, dynamic_label, item_shortcut, menu_strings};
pub(crate) use labels::{action_state, actions, flip_state, shows_a_name};
pub(crate) use labels::{holds_plugin_commands, item_shortcut_in, listed_shortcut_in, lists_plugin};
pub(crate) use model::{MAC_LABELS, home_key, home_showing};
pub use run::{check_params, run_ui_command};
pub(crate) use run::{normalize_panel, only_params, opt_bool, opt_index, opt_number};
#[cfg(test)]
use slots::RECENT_FONT_IDS;
#[cfg(test)]
pub(crate) use state::WHY_OFF_ASKED;
pub use state::{checked, enabled, plugin_revision, shortcut_of, shown_state};
pub(crate) use state::{
    command_shortcuts, control_enabled, covered_document, hidden_by_home, home_covers_document, reveal_changed, reveal_covered_changes,
    shown_document, shown_state_with, toggle_on, why_off,
};
pub(crate) use submenus::PATH_EFFECTS;
pub use tree::{Listed, menu_tree, menu_tree_named};
pub use ui_commands::UI_COMMANDS;

#[cfg(test)]
mod tests;
