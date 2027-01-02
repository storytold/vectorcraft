//! The undo group of an atomic `command_batch`.

use serde_json::{Value, json};

use crate::backend::{Backend, never_ran};

const BEGIN: &str = "edit.undoGroup.begin";
const END: &str = "edit.undoGroup.end";
/// The error of a batch whose undo step the app ended, when no step of the batch did.
pub(crate) const ENDED: &str = "the app ended the batch's undo step before the batch did. Edits made after that are not in it";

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
    /// The number of the group that the app began beside the step that the edits belong to, for the documents that the batch
    /// opens. `None` when it began none.
    beside: Option<u64>,
    /// The numbers of the groups and steps that steps of the batch ended ([`Self::note_ended`]).
    ended: Vec<u64>,
}

impl BatchGroup {
    /// Begins the group; its undo step is named `label`, or after its first edit for null. When an error leaves open
    /// whether the app began the group, as a cancel does, the group is ended again.
    pub(super) fn begin(b: &mut dyn Backend, label: &Value) -> Result<Self, String> {
        let params = json!({"label": label});
        let mut group = Self { owner: Some(new_owner()?), began: None, number: None, beside: None, ended: Vec::new() };
        let mut begun = group.run(b, BEGIN, params.clone());
        if begun.as_ref().is_err_and(|error| error.contains("unknown parameter `owner`")) {
            group.owner = None;
            begun = group.run(b, BEGIN, params);
        }
        match begun {
            Ok(reply) => {
                group.began = reply["began"].as_bool();
                group.number = reply["joined"].as_u64().or_else(|| reply["number"].as_u64());
                group.beside = reply["number"].as_u64().filter(|_| group.began == Some(false));
                Ok(group)
            }
            Err(error) if never_ran(&error) => Err(error),
            // An end that names no owner could end a group that the batch did not begin.
            Err(error) if group.owner.is_none() => Err(group.left_open(&error)),
            Err(error) => Err(if group.run(b, END, json!({})).is_ok() { error } else { group.left_open(&error) }),
        }
    }

    /// Ends the group, if the app began one that no step of the batch ended ([`Self::note_ended`]): the edits of the batch stay
    /// as one undo step. The error says that the group may still be open, or that the app ended it before the batch did, when
    /// no step ended it. When the batch's edits joined a step, the error says that this step is over, or that the group beside
    /// it was.
    pub(super) fn end(&self, b: &mut dyn Backend) -> Result<(), String> {
        let joined = self.began == Some(false);
        let by_a_step = self.number.is_some_and(|number| self.ended.contains(&number));
        // The end of a group that no document opened in closes nothing, so its reply does not tell whether the group was open.
        let beside = self.beside.filter(|number| !self.ended.contains(number)).map(|number| Self::is_open(b, number));
        if beside.is_some() || !(joined || by_a_step) {
            let reply = self.run(b, END, json!({})).map_err(|error| self.left_open(&error))?;
            if self.began == Some(true) && reply["ended"] == false {
                return Err(ENDED.into());
            }
        }
        if joined && !by_a_step {
            self.check_joined(b)?;
        }
        match beside {
            Some(Ok(false)) => Err(ENDED.into()),
            Some(Err(error)) => Err(format!("the batch's undo step may have ended before the batch did: {error}")),
            _ => Ok(()),
        }
    }

    /// Whether the app still holds the group or step with the number `number` open.
    fn is_open(b: &mut dyn Backend, number: u64) -> Result<bool, String> {
        Ok(b.call("engine.execute", json!({"command": BEGIN, "params": {"joined": number}}))?["open"] == true)
    }

    /// An error when the group or step that the edits of the batch joined is over, also when another one is open instead. The
    /// app is asked about the number of that group or step, so the answer is the same whichever document is active by now.
    /// An app that gave no number is asked for a new group: it begins one only when none is open, and that one ends again
    /// without an edit.
    fn check_joined(&self, b: &mut dyn Backend) -> Result<(), String> {
        let unknown = |error: String| format!("the undo step that the batch's edits joined may have ended before the batch did: {error}");
        let open = if let Some(number) = self.number {
            Self::is_open(b, number).map_err(unknown)?
        } else {
            let now = Self::begin(b, &Value::Null).map_err(unknown)?;
            if now.began == Some(true) {
                now.end(b)?;
            }
            now.began != Some(true)
        };
        if open {
            return Ok(());
        }
        Err("the undo step that the batch's edits joined ended before the batch did. Edits made after that are not in it".into())
    }

    /// Keeps the numbers of the groups and steps that the command `id` with `params`, a step of the batch, ended: those that
    /// the reply `result` of an end says it closed. For a `command.batch`, those that its steps ended. `params` are the ones
    /// that the app got, with the values of earlier steps in place of their references.
    pub(super) fn note_ended(&mut self, id: Option<&str>, params: &Value, result: &Value) {
        match id {
            Some(END) => self.ended.extend(result["closed"].as_array().into_iter().flatten().filter_map(Value::as_u64)),
            Some("command.batch") => {
                let (steps, results) = (params["commands"].as_array(), result["results"].as_array());
                for (step, result) in steps.into_iter().flatten().zip(results.into_iter().flatten()) {
                    self.note_ended(step["command"].as_str(), &step["params"], result);
                }
            }
            _ => {}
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
