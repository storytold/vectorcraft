//! Actions and sets of them in the Actions panel's list.

use craft::automation::actions::{Action, ActionList, ActionStep};
use serde_json::Value;

use crate::VectorcraftApp;

/// An action named `name` with `steps`, each a command and its params, in no set yet.
pub fn action(name: &str, steps: &[(&str, Value)]) -> Action {
    Action::new(name, steps.iter().map(|(command, params)| ActionStep::new(*command, params.clone())).collect())
}

/// Adds the set `name` to `list` after the others, with `actions` in order.
pub fn push_into(list: &mut ActionList, name: &str, actions: Vec<Action>) {
    list.new_set(name).unwrap_or_else(|e| panic!("the set {name}: {e:?}"));
    for action in actions {
        let action = Action { set: Some(name.to_string()), ..action };
        let label = action.name.clone();
        list.push(action).unwrap_or_else(|e| panic!("the action {label}: {e:?}"));
    }
}

/// Adds the set `name` after the others, with `actions` in order.
pub fn push_set(app: &mut VectorcraftApp, name: &str, actions: Vec<Action>) {
    push_into(&mut app.ui.actions, name, actions);
}
