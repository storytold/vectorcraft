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
    /// The number of the group or step that the edits belong to: the one that the app began, or the one that was open. `None`
    /// for an app that gives no number.
    number: Option<u64>,
}

impl BatchGroup {
    /// Begins the group; its undo step is named `label`, or after its first edit for null. When an error leaves open
    /// whether the app began the group, as a cancel does, the group is ended again.
    pub(super) fn begin(b: &mut dyn Backend, label: &Value) -> Result<Self, String> {
        let params = json!({"label": label});
        let mut group = Self { owner: Some(new_owner()?), began: None, number: None };
        let mut begun = group.run(b, BEGIN, params.clone());
        if begun.as_ref().is_err_and(|error| error.contains("unknown parameter `owner`")) {
            group.owner = None;
            begun = group.run(b, BEGIN, params);
        }
        match begun {
            Ok(reply) => {
                group.began = reply["began"].as_bool();
                group.number = reply["number"].as_u64().or_else(|| reply["joined"].as_u64());
                Ok(group)
            }
            Err(error) if never_ran(&error) => Err(error),
            // An end that names no owner could end a group that the batch did not begin.
            Err(error) if group.owner.is_none() => Err(group.left_open(&error)),
            Err(error) => Err(if group.run(b, END, json!({})).is_ok() { error } else { group.left_open(&error) }),
        }
    }

    /// Ends the group, if the app began one: the edits of the batch stay as one undo step. `by_a_step` says whether a step of
    /// the batch ended the group ([`Self::ended_by`]). The error says that the group may still be open, or that the app
    /// ended it before the batch did, when no step ended it. When the app began no group, the error says that the step that
    /// the batch's edits joined is over.
    pub(super) fn end(&self, b: &mut dyn Backend, by_a_step: bool) -> Result<(), String> {
        if self.began == Some(false) {
            return if by_a_step { Ok(()) } else { self.check_joined(b) };
        }
        let reply = self.run(b, END, json!({})).map_err(|error| self.left_open(&error))?;
        if self.began == Some(true) && reply["ended"] == false && !by_a_step {
            return Err("the app ended the batch's undo step before the batch did. Edits made after that are not in it".into());
        }
        Ok(())
    }

    /// An error when the group or step that the edits of the batch joined is over, also when another one is open instead. The
    /// app is asked about the number of that group or step, so the answer is the same whichever document is active by now.
    /// An app that gave no number is asked for a new group: it begins one only when none is open, and that one ends again
    /// without an edit.
    fn check_joined(&self, b: &mut dyn Backend) -> Result<(), String> {
        let unknown = |error: String| format!("the undo step that the batch's edits joined may have ended before the batch did: {error}");
        let open = if let Some(number) = self.number {
            let reply = b.call("engine.execute", json!({"command": BEGIN, "params": {"joined": number}})).map_err(unknown)?;
            reply["open"] == true
        } else {
            let now = Self::begin(b, &Value::Null).map_err(unknown)?;
            if now.began == Some(true) {
                now.end(b, false)?;
            }
            now.began != Some(true)
        };
        if open {
            return Ok(());
        }
        Err("the undo step that the batch's edits joined ended before the batch did. Edits made after that are not in it".into())
    }

    /// Whether the command `id` with `params`, which gave `result`, ended the group or step that the edits of the batch belong
    /// to: an end whose reply has its number among those it closed. An end that came after that group was over closed others
    /// at most. For a `command.batch`, whether one of its steps ended it. `params` are the ones that the app got, with the
    /// values of earlier steps in place of their references.
    pub(super) fn ended_by(&self, id: Option<&str>, params: &Value, result: &Value) -> bool {
        match id {
            Some(END) => self.number.zip(result["closed"].as_array()).is_some_and(|(number, closed)| closed.contains(&json!(number))),
            Some("command.batch") => params["commands"].as_array().zip(result["results"].as_array()).is_some_and(|(steps, results)| {
                steps.iter().zip(results).any(|(step, result)| self.ended_by(step["command"].as_str(), &step["params"], result))
            }),
            _ => false,
        }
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
            Some(_) => "the app ends it, after a minute without a request or a running script",
            None => "edit.undoGroup.end runs",
        };
        format!("the batch's undo step may still be open: {error}. Later edits join it until {until}")
    }
}

/// An owner that no other batch has, of this server or of another one that uses the same app. It is an error when the
/// system gives no random numbers.
fn new_owner() -> Result<String, String> {
    let name = getrandom::u64().map_err(|error| format!("the batch's undo step can't be named: no random numbers ({error})"))?;
    Ok(format!("command_batch {name:016x}"))
}
