//! What the dialogs and panels of this crate use of the app's `menus`.

pub mod entries;
pub mod run;
pub mod smart_guides;
pub mod snapping_presets;
pub mod state;

pub use crate::menus::entries::{plays_from_window_menu, plays_in_app};
pub use crate::menus::run::{opt_bool, opt_text};
pub(crate) use crate::menus::state::enabled;
pub(crate) use craft::menu::Node;

use craft::keymap::CommandRef;
use serde_json::Value;

/// An item that runs command `id` with `params`, labelled `label` (the English source label for
/// tree rows, the shown name for rows that list names).
pub fn named(label: impl Into<String>, id: &str, params: Value) -> Node {
    Node::Item(craft::menu::Item::new(CommandRef::with_params(id, params), label))
}

/// A menu row that runs command `id`.
pub fn c(label: &'static str, id: &'static str) -> Node {
    named(label, id, Value::Null)
}

/// A menu row that runs command `id` with `params`.
pub fn cp(label: &'static str, id: &'static str, params: Value) -> Node {
    named(label, id, params)
}
