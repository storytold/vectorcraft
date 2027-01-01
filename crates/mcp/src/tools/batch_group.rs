//! The undo group of an atomic `command_batch`.

use serde_json::{Value, json};

use crate::backend::{Backend, never_ran};

const BEGIN: &str = "edit.undoGroup.begin";
const END: &str = "edit.undoGroup.end";

/// The undo group that the edits of an atomic batch share.
pub(super) struct BatchGroup {
    /// The name that the group was begun with, so that its end closes no other group. `None` for an app whose undo groups
    /// take no owner.
    owner: Option<String>,
    /// Whether the app began the group, as it said. It begins none while another group is open or a step is being made, and
    /// the batch's edits belong to that one then. `None` for an app that does not say.
    began: Option<bool>,
}

impl BatchGroup {
    /// Begins the group; its undo step is named `label`, or after its first edit for null. When an error leaves open
    /// whether the app began the group, as a cancel does, the group is ended again.
    pub(super) fn begin(b: &mut dyn Backend, label: &Value) -> Result<Self, String> {
        let params = json!({"label": label});
        let mut group = Self { owner: Some(new_owner()?), began: None };
        let mut begun = group.run(b, BEGIN, params.clone());
        if begun.as_ref().is_err_and(|error| error.contains("unknown parameter `owner`")) {
            group.owner = None;
            begun = group.run(b, BEGIN, params);
        }
        match begun {
            Ok(reply) => {
                group.began = reply["began"].as_bool();
                Ok(group)
            }
            Err(error) if never_ran(&error) => Err(error),
            // An end that names no owner could end a group that the batch did not begin.
            Err(error) if group.owner.is_none() => Err(group.left_open(&error)),
            Err(error) => Err(if group.run(b, END, json!({})).is_ok() { error } else { group.left_open(&error) }),
        }
    }

    /// Ends the group, if the app began one: the edits of the batch's `steps`, which gave `results`, stay as one undo step.
    /// The error says that the group may still be open, or that the app ended it before the batch did, when no step ended an
    /// undo group.
    pub(super) fn end(&self, b: &mut dyn Backend, steps: &[Value], results: &[Value]) -> Result<(), String> {
        if self.began == Some(false) {
            return Ok(());
        }
        let reply = self.run(b, END, json!({})).map_err(|error| self.left_open(&error))?;
        let by_a_step = steps
            .iter()
            .zip(results)
            .any(|(step, result)| result["ok"] == true && ended_undo_group(step["id"].as_str(), &step["params"], &result["result"]));
        if self.began == Some(true) && reply["ended"] == false && !by_a_step {
            return Err("the app ended the batch's undo step before the batch did. Edits made after that are not in it".into());
        }
        Ok(())
    }

    /// Runs an undo group command with `params`, and with the group's owner when it has one.
    fn run(&self, b: &mut dyn Backend, command: &str, mut params: Value) -> Result<Value, String> {
        if let Some(owner) = &self.owner {
            params["owner"] = json!(owner);
        }
        b.call("engine.execute", json!({"command": command, "params": params}))
    }

    /// The error of a batch when `error` leaves open whether the app still holds the group: what becomes of later edits.
    fn left_open(&self, error: &str) -> String {
        let until = match self.owner {
            Some(_) => "the app ends it, a minute after the last request",
            None => "edit.undoGroup.end runs",
        };
        format!("the batch's undo step may still be open: {error}. Later edits join it until {until}")
    }
}

/// Whether the command `id` with `params`, which gave `result`, ended an undo group. For a `command.batch`, whether one of
/// its steps did.
fn ended_undo_group(id: Option<&str>, params: &Value, result: &Value) -> bool {
    match id {
        Some(END) => result["ended"] != false,
        Some("command.batch") => params["commands"].as_array().zip(result["results"].as_array()).is_some_and(|(steps, results)| {
            steps.iter().zip(results).any(|(step, result)| ended_undo_group(step["command"].as_str(), &step["params"], result))
        }),
        _ => false,
    }
}

/// An owner that no other batch has, of this server or of another one that uses the same app. It is an error when the
/// system gives no random numbers.
fn new_owner() -> Result<String, String> {
    let name = getrandom::u64().map_err(|error| format!("the batch's undo step can't be named: no random numbers ({error})"))?;
    Ok(format!("command_batch {name:016x}"))
}
