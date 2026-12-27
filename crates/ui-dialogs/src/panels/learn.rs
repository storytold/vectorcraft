//! What the dialogs and panels of this crate use of the app's `panels::learn`.

pub mod catalog;
pub mod progress;
pub mod samples;

use craft::behavior::SelectionChange;
use craft::ui::contract::CollectionEvent;

/// The key a collection's last pick chose, if any: a click on a row or a tab, a click on the row or tab already
/// selected, or Enter on one.
pub fn picked<K, E>(events: Vec<CollectionEvent<K, E>>) -> Option<K> {
    events.into_iter().rev().find_map(|event| match event {
        CollectionEvent::Selection { change: SelectionChange::Set(keys), .. } => keys.into_iter().last(),
        CollectionEvent::Picked { key, .. } | CollectionEvent::Activate(key) => Some(key),
        _ => None,
    })
}
