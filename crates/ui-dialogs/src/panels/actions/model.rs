//! What the dialogs and panels of this crate use of the app's `panels::actions::model`.

use super::keys::FunctionKey;
use craft::automation::actions::{Action, ActionList};
use serde_json::Value;

/// The option holding an action's function key.
pub const KEY: &str = "key";

/// The option holding an action's Automatic Align To choice.
pub const AUTOMATIC_ALIGN_TO: &str = "automaticAlignTo";

/// The name of the set at position `set` of [`ActionList::sets`].
pub fn set_name(list: &ActionList, set: usize) -> Option<&str> {
    list.sets().get(set).copied()
}

/// Iterate the list indexes of the actions of `set`, in list order.
pub fn member_indices<'a>(list: &'a ActionList, set: &'a str) -> impl Iterator<Item = usize> + 'a {
    list.actions().iter().enumerate().filter(move |(_, a)| a.set.as_deref() == Some(set)).map(|(i, _)| i)
}

/// The list indexes of the actions of `set`, in list order.
pub fn members(list: &ActionList, set: &str) -> Vec<usize> {
    member_indices(list, set).collect()
}

/// The list index of the `action`-th action of the `set`-th set.
pub fn flat(list: &ActionList, set: usize, action: usize) -> Option<usize> {
    member_indices(list, set_name(list, set)?).nth(action)
}

/// The function key a saved value holds; a value that is not a function key is none.
pub fn function_key_from(value: &Value) -> Option<FunctionKey> {
    serde_json::from_value::<FunctionKey>(value.clone()).ok().filter(|k| k.chord().is_some())
}

/// The function key that plays the action.
pub fn function_key(action: &Action) -> Option<FunctionKey> {
    action.options.get(KEY).and_then(function_key_from)
}

/// Whether Align takes its reference from the live selection when the action plays.
pub fn automatic_align_to(action: &Action) -> bool {
    action.options.get(AUTOMATIC_ALIGN_TO).and_then(Value::as_bool).unwrap_or(false)
}
