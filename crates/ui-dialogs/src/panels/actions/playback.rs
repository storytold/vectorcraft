//! What the dialogs and panels of this crate use of the app's `panels::actions::playback`.

use super::model;
use craft::automation::actions::{Action, ActionStep};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vectorcraft_engine::action_art::{MADE_ART, share_marks};

/// The included steps of `action` as `command.batch` takes them. A recorded `command.batch` step
/// (an action played, or a panel operation that runs as one batch, while recording) gives its own
/// steps, since batches do not nest; each gets the marks of the batch's art ([`share_marks`]). With
/// Automatic Align To ([`model::automatic_align_to`]), each `object.align` copy, also one in a
/// recorded Batch run (`action.batch`), gets `to: "auto"` and loses any stored `artboard`; the stored
/// steps keep their recorded params.
pub(crate) fn included_commands(action: &Action) -> Vec<Value> {
    playback_steps(action).into_iter().map(|s| s.command).collect()
}

/// [`included_commands`], each with the index in the action's steps of the step it comes from: the
/// steps of a recorded `command.batch` share its index.
pub fn playback_steps(action: &Action) -> Vec<PlayStep> {
    let align = model::automatic_align_to(action);
    action
        .enabled_steps()
        .flat_map(|(row, step)| match step.params.get("commands").and_then(Value::as_array) {
            Some(steps) if step.command == "command.batch" => steps
                .iter()
                .enumerate()
                .map(|(at, c)| {
                    let mut command = c.clone();
                    if step.params.get(MADE_ART).is_some() && command.is_object() {
                        share_marks(&step.params, &mut command["params"], at);
                    }
                    for (key, restrictive) in [("fileAccess", Some(false)), ("requireSavePath", Some(true)), ("standalonePaints", None)] {
                        if let Some(value) = step.params.get(key)
                            && (restrictive.is_some_and(|restricted| value.as_bool() == Some(restricted))
                                || !(value.is_boolean() || (key == "fileAccess" && value.is_null())))
                            && command.get(key).is_none_or(|value| value.is_boolean() || (key == "fileAccess" && value.is_null()))
                            && let Some(options) = command.as_object_mut()
                        {
                            // Keep malformed batch and step options for preflight. Valid standalone paints remain a step option.
                            options.insert(key.into(), value.clone());
                        }
                    }
                    PlayStep { row, command }
                })
                .collect(),
            _ => vec![PlayStep { row, command: json!({"command": step.command, "params": step.params}) }],
        })
        .map(|mut play| {
            if align {
                automatic_align(&mut play.command);
                if play.command.get("command").and_then(Value::as_str) == Some("action.batch")
                    && let Some(Value::Array(steps)) = play.command.get_mut("params").and_then(|p| p.get_mut("commands"))
                {
                    steps.iter_mut().for_each(automatic_align);
                }
            }
            play
        })
        .collect()
}

/// A step that playback runs: a command as `command.batch` takes it, and the index in the action's
/// steps of the step it comes from, which an error names.
#[derive(Clone, Debug)]
pub struct PlayStep {
    /// The index of the step it comes from.
    pub row: usize,
    /// The command as `command.batch` takes it.
    pub command: Value,
}

impl PlayStep {
    /// The step as the playback's snapshot (`Playing::list`) holds it.
    pub fn into_step(self) -> ActionStep {
        let id = self.command.get("command").and_then(Value::as_str).unwrap_or_default().to_string();
        let params = self.command.get("params").cloned().unwrap_or(Value::Null);
        ActionStep::new(id, params)
    }
}

/// Gives `step`, a command as `command.batch` takes it, `to: "auto"` and no `artboard` when it is
/// an `object.align` step ([`model::automatic_align_to`]); other steps stay as they are.
fn automatic_align(step: &mut Value) {
    if step.get("command").and_then(Value::as_str) != Some("object.align") {
        return;
    }
    let Some(step) = step.as_object_mut() else { return };
    let params = step.entry("params").or_insert_with(|| json!({}));
    if params.is_null() {
        *params = json!({});
    }
    if let Some(params) = params.as_object_mut() {
        params.insert("to".into(), json!("auto"));
        params.remove("artboard");
    }
}

/// Whether a step as [`included_commands`] gives it is a View or Window menu command that the app runs
/// itself ([`crate::menus::plays_in_app`]), which `command.batch` does not run.
pub fn is_ui_step(step: &Value) -> bool {
    step.get("command").and_then(Value::as_str).is_some_and(crate::menus::plays_in_app)
}

/// The command id of a stop in an action's steps, with {message, allowContinue} as its params. No
/// command runs under this id: playback holds where the step is.
pub const STOP_STEP: &str = "action.stop";

/// Whether a step as [`included_commands`] gives it is a stop.
fn is_stop(step: &Value) -> bool {
    step.get("command").and_then(Value::as_str) == Some(STOP_STEP)
}

/// Whether one of the steps as [`included_commands`] gives them is a stop.
pub fn has_stop(commands: &[Value]) -> bool {
    commands.iter().any(is_stop)
}

/// The command that plays on from a stop (`continue_playback`).
pub const CONTINUE_PLAYBACK: &str = "ui.action.continue";

/// The speed actions play at (Actions panel menu › Playback Options…).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybackSpeed {
    /// Every included step at once.
    #[default]
    Accelerated,
    /// One step at a time, with the window drawn after each step before the next step runs.
    Step,
    /// [`PlaybackOptions::seconds`] between steps.
    Pause,
}

/// The pause between steps that Pause For takes, in whole seconds: VectorCraft's own range.
pub const PAUSE_SECONDS: std::ops::RangeInclusive<u32> = 1..=60;

/// How actions play, kept with the UI preferences.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackOptions {
    /// How fast the steps play.
    pub speed: PlaybackSpeed,
    /// The pause between steps with [`PlaybackSpeed::Pause`], within [`PAUSE_SECONDS`]. It is kept
    /// while another speed is chosen.
    pub seconds: u32,
}

impl Default for PlaybackOptions {
    fn default() -> Self {
        Self { speed: PlaybackSpeed::Accelerated, seconds: *PAUSE_SECONDS.start() }
    }
}

/// The command behind Playback Options… (`playback_options`).
pub const PLAYBACK_OPTIONS: &str = "ui.action.playbackOptions";

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{Action, Value};

    /// `included_commands` of this module.
    pub fn included_commands(action: &Action) -> Vec<Value> {
        super::included_commands(action)
    }
}
