//! Action set files: the Actions panel menu's Save Actions…, Load Actions… and Replace Actions….
//!
//! An action set file (`.vcactions`) is JSON: `{"format": "vcactions", "version": 1 to 15, "name",
//! "actions": [{"name", "steps": [{"command", "params", "excluded"?, "dialog"?}], "key"?, "color"?, "automaticAlignTo"?}]}`. Each step is a
//! command id and its params, as `command.batch` takes them, or a stop: the command `action.stop`
//! with `{"message", "allowContinue"}`. A Select Object step is the command `select.byNote` with
//! `{"note", "caseSensitive", "wholeWord"}`, and a Select Path step is the command `select.storedPath`
//! with `{"id", "fingerprint"}`. `key` is the action's function key
//! (`{"key": 1 to 15, "cmd", "shift"}`) and `color` its Button Mode color; an action without them,
//! or with a value that is not one, has none, and loading reports such a value. `excluded: true` keeps a step but skips it during
//! playback. Sets with exclusions use version 2 so older builds refuse them rather than replay
//! excluded steps, sets with stops use version 3 so older builds refuse them rather than fail at a
//! stop, sets with Select Object steps use version 4, sets with Select Path steps use version 5 and
//! sets with View menu steps ([`crate::menus::plays_in_app`]), whose params are an object, use
//! version 6 so older builds refuse them rather than fail at that step. Other sets use version 1, and
//! earlier files still work. Automatic Align playback, whether the action enables it or
//! a stored step explicitly uses `object.align` with `to: "auto"`, requires version 7, including in
//! excluded steps, recorded batches and recorded Batch runs, so older builds cannot silently lose that choice.
//! An `edit.clear` step with `meshPoints`, including in those same steps and batches, uses version
//! 9. A step with nonempty `points` uses version 8 and only removes top object envelope anchors.
//! A `paint.editGradient` step with `typePath: true`, which edits the type path of the selected type,
//! uses version 8 in the same places, and a step with `recordedTypePath: true` uses version 10 or 14
//! ([`type_path_version`]), since older builds would edit something else. A step with `typePaths: true` for named
//! targets requires version 14.
//! An `object.repeater.make` step with non-null `data` uses version 10, also in excluded steps
//! and recorded batches. `dialog: true` keeps a step whose dialog playback shows, and a set with one
//! uses version 11, so older builds refuse it rather than play the step without its dialog. A step
//! that says whether a Repeater's copy count follows its size ([`names_a_resize_choice`]) uses version
//! 12, also in excluded steps and recorded batches, since older builds would ignore the choice. So does
//! a Window menu step ([`crate::menus::plays_from_window_menu`]), whose params are an object, null or
//! left out. An `object.repeater.make` step with non-null `createMode` uses version 13, also in excluded
//! steps and recorded batches, since older builds would fill another object. A step that paints or fades
//! art and has `meshPoints` ([`names_painted_points`]) uses version 14 in the same places, since older
//! builds don't read that list. So does a step from Action Studio with an SVG filter's origin, or with
//! the pivot of a transform beside a line ([`names_a_four_number_origin`]), which older builds would
//! leave out or refuse. A step that applies a Pucker & Bloat with an amount past 100% either way, or an
//! effect edit whose angle or amount counts as it does now ([`effect_values::needs_current_values`]),
//! uses version 15 in the same places, since older builds would play it another way. So does a
//! `text.setFormat` step that puts an indent marker at a place on the ruler
//! ([`names_a_marker_position`]), which older builds don't read.
//! The file holds a new Scribble's angle clockwise and a new Pucker & Bloat's amount doubled, as
//! earlier builds play them, and says how the angle and the amount of an effect edit count
//! ([`super::effect_values`]).
//! Load Actions… also reads the action sets another app saves as text (`.aia`, through
//! `actionSet.read`): steps with no values by their labels, and the steps recorded with values that
//! [`super::recorded`] describes.

use craft::automation::actions::{Action, ActionColor, ActionList, ActionStep, ActionsFile};
use craft::host::{PickKind, PickRequest, Picked}; // PLAN: assumed path of the host's picker types in the app's `craft` facade
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::keys::FunctionKey;
use super::{effect_values, model};
use crate::VectorcraftApp;
use crate::file_asks::{self, Owner}; // PLAN: assumed home of fl.A3 and fl.A6

/// The command that saves an action set to a file ([`save_set`]).
pub const SAVE_SET: &str = "ui.actionSet.save";

/// The command that loads an action set from a file ([`load_set`]).
pub const LOAD_SET: &str = "ui.actionSet.load";

/// The command that replaces every action set with the one from a file ([`replace_set`]).
pub const REPLACE_SET: &str = "ui.actionSet.replace";

/// The extension of an action set file ([`write_set`]).
pub const ACTIONS_EXT: &str = "vcactions";

/// The largest action set file [`read_set`] reads.
pub(super) const MAX_SET_FILE: usize = 8 << 20;

/// The newest version of an action set file that [`read_set`] reads.
pub(super) const MAX_SET_VERSION: u32 = 15;

/// The most actions [`read_set`] reads from one file.
pub(super) const MAX_SET_ACTIONS: usize = 1000;

/// The most steps [`read_set`] reads in one action.
pub(super) const MAX_ACTION_STEPS: usize = 10_000;

/// The most left-out steps that Load Actions… lists for an action set another app saved, and the
/// most steps with an unknown command, and unknown function keys and colors, it lists for an action
/// set file.
const MAX_SKIPPED: usize = 1000;

/// An action set file: a header, the set's name and its actions.
#[derive(Serialize, Deserialize)]
struct SetFile {
    format: String,
    version: u32,
    name: String,
    actions: Vec<FileAction>,
}

/// An action in an action set file.
#[derive(Serialize, Deserialize)]
struct FileAction {
    name: String,
    steps: Vec<FileStep>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_key")]
    key: Option<Saved<FunctionKey>>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_color")]
    color: Option<Saved<String>>,
    #[serde(default, rename = "automaticAlignTo", skip_serializing_if = "is_false")]
    automatic_align_to: bool,
}

/// An action's function key or color in an action set file.
#[derive(Serialize)]
#[serde(untagged)]
enum Saved<T> {
    Known(T),
    /// A value that is not a function key or not a color name, as [`Saved::unknown`] shows it.
    Unknown(String),
}

impl<T> Saved<T> {
    /// An unknown `value`: a text as it is and another value as JSON, cut at 80 characters
    /// ([`super::shown_text`]).
    fn unknown(value: &Value) -> Self {
        Self::Unknown(match value {
            Value::String(text) => super::shown_text(text),
            other => super::shown_text(&other.to_string()),
        })
    }

    /// The known value; what [`Saved::unknown`] shows of an unknown one goes to `report`.
    fn known(self, report: impl FnOnce(String)) -> Option<T> {
        match self {
            Self::Known(value) => Some(value),
            Self::Unknown(value) => {
                report(value);
                None
            }
        }
    }
}

/// A step of an action in an action set file: a command id and its params, as `command.batch`
/// takes them.
#[derive(Serialize, Deserialize)]
struct FileStep {
    command: String,
    #[serde(default)]
    params: Value,
    #[serde(default, skip_serializing_if = "is_false")]
    excluded: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    dialog: bool,
}

pub(super) fn is_false(value: &bool) -> bool {
    !value
}

/// Serde reader for a saved function key: `null` is none. Function keys can be objects or positional
/// arrays. An invalid key or an object with a field besides `key`, `cmd` and `shift` is [`Saved::Unknown`].
fn deserialize_key<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Saved<FunctionKey>>, D::Error> {
    let v = <Value as Deserialize>::deserialize(d)?;
    if v.is_null() {
        return Ok(None);
    }
    // Another field, such as a modifier that function keys do not have, makes it another shortcut.
    let fields_known = v.as_object().is_none_or(|key| key.keys().all(|k| matches!(k.as_str(), "key" | "cmd" | "shift")));
    let key = model::function_key_from(&v).filter(|_| fields_known);
    Ok(Some(key.map_or_else(|| Saved::unknown(&v), Saved::Known)))
}

/// Serde reader for a saved Button Mode color: `null` and an empty name are none, and another value
/// that is not one of the color names is [`Saved::Unknown`].
fn deserialize_color<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Saved<String>>, D::Error> {
    let v = <Value as Deserialize>::deserialize(d)?;
    Ok(match v {
        Value::Null => None,
        Value::String(name) if name.is_empty() => None,
        Value::String(name) if ActionColor::from_name(&name) != ActionColor::None => Some(Saved::Known(name)),
        unknown => Some(Saved::unknown(&unknown)),
    })
}

/// A step as [`write_set`] writes it when it is included and plays without its dialog: [`FileStep`] without `excluded`
/// and `dialog`.
#[derive(Serialize)]
struct IncludedStep<'a> {
    command: &'a str,
    params: &'a Value,
}

/// The bytes that excluding one step adds to the text [`write_set`] writes: a comma, a line
/// break, the indent and `"excluded": true`.
pub(super) const EXCLUDED_BYTES: usize = 28;

/// The bytes more that a step adds to the text [`write_set`] writes as an action's first step than
/// [`step_bytes`] counts: a line break on each side of the step and the indent of the closing
/// bracket, in place of a comma and a line break.
pub(super) const FIRST_STEP_BYTES: usize = 6;

/// The bytes that the included step `(command, params)` adds to the text [`write_set`] writes when
/// it goes after the last step of an action. As the action's first step it adds
/// [`FIRST_STEP_BYTES`] more.
pub(super) fn step_bytes(command: &str, params: &Value) -> usize {
    /// Counts the bytes and the line breaks written to it.
    #[derive(Default)]
    struct Count {
        bytes: usize,
        breaks: usize,
    }
    impl std::io::Write for Count {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.bytes += buf.len();
            self.breaks += buf.iter().filter(|&&b| b == b'\n').count();
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count::default();
    let params = &*effect_values::converted(command, params, effect_values::Way::Save);
    if serde_json::to_writer_pretty(&mut count, &IncludedStep { command, params }).is_err() {
        return MAX_SET_FILE + 1;
    }
    // In the file every line of the step is indented by 8 more spaces, and a comma and a line break
    // come before it.
    count.bytes + 8 * (count.breaks + 1) + 2
}

/// The params of the stops in a step: a stop's own, or those of the stops a `command.batch` step
/// holds, which playback runs as its own steps.
fn stops_in<'a>(command: &str, params: &'a Value) -> Vec<&'a Value> {
    steps_in(super::STOP_STEP, command, params)
}

/// The params of the Select Object steps in a step, as [`stops_in`] finds stops.
fn select_objects_in<'a>(command: &str, params: &'a Value) -> Vec<&'a Value> {
    steps_in(super::SELECT_OBJECT_STEP, command, params)
}

/// The params of the steps that run command `kind` in a step: the step's own, or those of the
/// steps a `command.batch` step holds, which playback runs as its own steps.
fn steps_in<'a>(kind: &str, command: &str, params: &'a Value) -> Vec<&'a Value> {
    if command == kind {
        return vec![params];
    }
    if command != "command.batch" {
        return vec![];
    }
    let steps = params.get("commands").and_then(Value::as_array).into_iter().flatten();
    steps.filter(|step| step.get("command").and_then(Value::as_str) == Some(kind)).map(|step| step.get("params").unwrap_or(&Value::Null)).collect()
}

/// The params of the Select Path steps in a step, as [`stops_in`] finds stops.
fn select_paths_in<'a>(command: &str, params: &'a Value) -> Vec<&'a Value> {
    steps_in(super::SELECT_PATH_STEP, command, params)
}

/// The command and params of the View and Window menu steps ([`crate::menus::plays_in_app`]) in a
/// step, as [`stops_in`] finds stops.
fn ui_steps_in<'a>(command: &'a str, params: &'a Value) -> Vec<(&'a str, &'a Value)> {
    if crate::menus::plays_in_app(command) {
        return vec![(command, params)];
    }
    if command != "command.batch" {
        return vec![];
    }
    let steps = params.get("commands").and_then(Value::as_array).into_iter().flatten();
    steps
        .filter_map(|step| {
            let id = step.get("command").and_then(Value::as_str).filter(|id| crate::menus::plays_in_app(id))?;
            Some((id, step.get("params").unwrap_or(&Value::Null)))
        })
        .collect()
}

/// A folder preference whose value in a step running `command` with `params` names a folder
/// ([`vectorcraft_engine::cmd::prefscmds::names_a_folder`]): in a `prefs.set` step, given as
/// `{key, value}` or in `values`, and in a `command.batch` step, in any of its commands at any depth.
/// Every such value is found, also one under `values` that `{key, value}` replaces when the step runs,
/// because [`write_set`] writes the params as they are.
fn folder_pref_in(command: &str, params: &Value) -> Option<String> {
    use vectorcraft_engine::cmd::prefscmds::names_a_folder;
    match command {
        "prefs.set" => {
            let names = |key: &str, value: &Value| value.as_str().is_some_and(|v| names_a_folder(key, v));
            let pair = params.get("key").and_then(Value::as_str).filter(|key| params.get("value").is_some_and(|v| names(key, v)));
            let values = params.get("values").and_then(Value::as_object).into_iter().flatten();
            pair.map(str::to_string).or_else(|| values.filter(|(key, v)| names(key, v)).map(|(key, _)| key.clone()).next())
        }
        "command.batch" => {
            let mut steps = params.get("commands").and_then(Value::as_array).into_iter().flatten();
            steps.find_map(|step| {
                folder_pref_in(step.get("command").and_then(Value::as_str).unwrap_or_default(), step.get("params").unwrap_or(&Value::Null))
            })
        }
        _ => None,
    }
}

/// Whether a step holds a Repeater's Resize Changes Copy Count choice, on or off: the option itself, the value for a
/// Repeater that has none (`repeaterExtentDefault` of the transform commands, which a `repeaterExtent` overrides, and
/// `resizeChangesCountDefault` of the Repeater commands), or the option in the Repeater geometry in `data`. Playback in
/// a build from before the option ignores them all.
fn names_a_resize_choice(command: &str, params: &Value) -> bool {
    let holds = |pointer: &str| params.pointer(pointer).is_some_and(|value| !value.is_null());
    command.starts_with("object.")
        && (holds("/repeaterExtentDefault") && !holds("/repeaterExtent")
            || ["/resizeChangesCount", "/resizeChangesCountDefault", "/data/geometry/resizeChangesCount"].into_iter().any(holds))
}

/// Whether a step that paints or fades art says which gradient mesh points take it (`meshPoints`), an empty list for
/// none included.
fn names_painted_points(command: &str, params: &Value) -> bool {
    vectorcraft_engine::action_art::PAINTS_MESH_POINTS.contains(&command) && params.get("meshPoints").is_some_and(|points| !points.is_null())
}

/// Whether an effect step gives an SVG filter's origin, or a transform its pivot, in the four numbers that Action Studio
/// records. Earlier builds read two: they leave another origin out, or refuse the step.
fn names_a_four_number_origin(params: &Value) -> bool {
    let four = |at: &str| params.pointer(at).and_then(Value::as_array).is_some_and(|numbers| numbers.len() == 4);
    four("/params/originRel") || four("/originRel")
}

/// Whether a `text.setFormat` step puts an indent marker at a place on the ruler, which earlier builds don't read.
fn names_a_marker_position(command: &str, params: &Value) -> bool {
    let given = |key: &str| params.get(key).is_some_and(|at| !at.is_null());
    command == "text.setFormat" && (given("leftIndentPosition") || given("firstLinePosition"))
}

/// Returns the version that reads a step's type path mark. Version 14 is the first version whose builds all read
/// `typePaths: true` for named targets. For selected type, the version depends on the command and whether it uses
/// `typePath` or `recordedTypePath`. A step without a type path mark returns `None`.
fn type_path_version(command: &str, params: &Value) -> Option<u32> {
    let marked = |key: &str| params.get(key).and_then(Value::as_bool) == Some(true);
    match command {
        _ if marked("typePaths") => Some(14),
        "paint.editGradient" | "attributes.set" | "object.setOverprint" if marked("recordedTypePath") => Some(14),
        "paint.editGradient" if marked("typePath") => Some(8),
        _ if marked("recordedTypePath") => Some(10),
        _ => None,
    }
}

/// The version a step requires, including steps in recorded batches and recorded Batch runs (`action.batch`).
fn step_version(command: &str, params: &Value) -> u32 {
    let own = own_version(command, params);
    type_path_version(command, params).map_or(own, |version| version.max(own))
}

/// [`step_version`] without the mark that [`type_path_version`] reads.
fn own_version(command: &str, params: &Value) -> u32 {
    match command {
        _ if effect_values::needs_current_values(command, params) || names_a_marker_position(command, params) => 15,
        _ if names_painted_points(command, params) || names_a_four_number_origin(params) => 14,
        "object.repeater.make" if params.get("createMode").is_some_and(|mode| !mode.is_null()) => 13,
        _ if names_a_resize_choice(command, params) => 12,
        "object.align" if params.get("to").and_then(Value::as_str) == Some("auto") => 7,
        "object.repeater.make" if params.get("data").is_some_and(|data| !data.is_null()) => 10,
        "edit.clear" if params.get("meshPoints").is_some() => 9,
        "edit.clear" if params.get("points").and_then(Value::as_array).is_some_and(|points| !points.is_empty()) => 8,
        "command.batch" | "action.batch" => params
            .get("commands")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .chain(params.get("preview"))
            .map(|step| step_version(step.get("command").and_then(Value::as_str).unwrap_or_default(), step.get("params").unwrap_or(&Value::Null)))
            .max()
            .unwrap_or(1),
        id if crate::menus::plays_from_window_menu(id) => 12,
        _ => 1,
    }
}

/// The most bytes that added steps give the file's version: one, when it goes from one digit to two.
pub(super) const VERSION_GROWTH_BYTES: usize = 1;

/// The bytes that the step `(command, params)` gives the version of a file whose version is `version` without it.
pub(super) fn version_growth(version: u32, command: &str, params: &Value) -> usize {
    if version < 10 && step_version(command, params) >= 10 { VERSION_GROWTH_BYTES } else { 0 }
}

/// The version of the action set file that holds `actions`: the lowest that every build able to play them reads.
pub(super) fn set_version(actions: &[Action]) -> u32 {
    let steps = || actions.iter().flat_map(|a| &a.steps);
    let has_select_object = steps().any(|s| !select_objects_in(&s.command, &s.params).is_empty());
    let has_select_path = steps().any(|s| !select_paths_in(&s.command, &s.params).is_empty());
    let has_stop = steps().any(|s| !stops_in(&s.command, &s.params).is_empty());
    let has_ui_step = steps().any(|s| !ui_steps_in(&s.command, &s.params).is_empty());
    let step_version = steps().map(|s| step_version(&s.command, &s.params)).max().unwrap_or(1);
    match (has_select_path, has_select_object, has_stop, actions.iter().any(|a| !a.disabled.is_empty())) {
        _ if step_version >= 12 => step_version,
        _ if actions.iter().any(|a| !a.dialogs.is_empty()) => 11,
        _ if step_version == 10 => 10,
        _ if step_version == 9 => 9,
        _ if step_version == 8 => 8,
        _ if step_version == 7 || actions.iter().any(model::automatic_align_to) => 7,
        _ if has_ui_step => 6,
        (true, ..) => 5,
        (false, true, ..) => 4,
        (false, false, true, _) => 3,
        (false, false, false, true) => 2,
        (false, false, false, false) => 1,
    }
}

/// The set `name` with `actions` as the text of an action set file.
pub fn write_set(name: &str, actions: &[Action]) -> String {
    let file_actions = actions
        .iter()
        .map(|a| FileAction {
            name: a.name.clone(),
            steps: a
                .steps
                .iter()
                .enumerate()
                .map(|(i, s)| FileStep {
                    command: s.command.clone(),
                    params: effect_values::converted(&s.command, &s.params, effect_values::Way::Save).into_owned(),
                    excluded: a.disabled.contains(&i),
                    dialog: a.dialogs.contains(&i),
                })
                .collect(),
            key: model::function_key(a).map(Saved::Known),
            color: (a.color != ActionColor::None).then(|| Saved::Known(a.color.name().to_string())),
            automatic_align_to: model::automatic_align_to(a),
        })
        .collect();
    let file = SetFile { format: ACTIONS_EXT.into(), version: set_version(actions), name: name.to_string(), actions: file_actions };
    serde_json::to_string_pretty(&file).unwrap_or_default()
}

/// A function key or color in an action set file that is not one, so its action has none.
struct UnknownOption {
    /// The index of the action in the file.
    action: usize,
    /// The option's name in the file: `key` or `color`.
    option: &'static str,
    /// What the file holds, as [`Saved::unknown`] shows it.
    value: String,
}

/// The set in the text of an action set file: its name (`name` when the file gives none) and its
/// actions, which are in no set yet: the caller places them.
/// An action with an unknown function key or color comes back without that value.
/// [`read_set_file`] also returns the unknown values.
pub fn read_set(text: &str, name: &str) -> Result<(String, Vec<Action>), String> {
    read_set_file(text, name).map(|(name, actions, _)| (name, actions))
}

/// The set [`read_set`] reads, with the function keys and colors it left out, in file order.
fn read_set_file(text: &str, name: &str) -> Result<(String, Vec<Action>, Vec<UnknownOption>), String> {
    if text.len() > MAX_SET_FILE {
        return Err("the action set file is larger than 8 MiB".into());
    }
    let f: SetFile = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("not an action set file ({e})"))?;
    if f.format != ACTIONS_EXT {
        return Err("not an action set file".into());
    }
    if !matches!(f.version, 1..=MAX_SET_VERSION) {
        return Err("the action set file needs a later version of VectorCraft".into());
    }
    if f.actions.len() > MAX_SET_ACTIONS {
        return Err("the action set file holds more than 1,000 actions".into());
    }
    if f.actions.iter().any(|a| a.steps.len() > MAX_ACTION_STEPS) {
        return Err("an action in the action set file has more than 10,000 steps".into());
    }
    let mut stops = f.actions.iter().flat_map(|a| &a.steps).flat_map(|s| stops_in(&s.command, &s.params));
    if stops.any(|p| super::stop_params(p).is_err()) {
        return Err("not an action set file".into());
    }
    let mut select_paths = f.actions.iter().flat_map(|a| &a.steps).flat_map(|s| select_paths_in(&s.command, &s.params));
    if select_paths.any(|p| vectorcraft_engine::stored_path_params(p).is_err()) {
        return Err("not an action set file".into());
    }
    let mut select_objects = f.actions.iter().flat_map(|a| &a.steps).flat_map(|s| select_objects_in(&s.command, &s.params));
    if select_objects.any(|p| super::select_object_params(p).is_err()) {
        return Err("not an action set file".into());
    }
    let mut ui_steps = f.actions.iter().flat_map(|a| &a.steps).flat_map(|s| ui_steps_in(&s.command, &s.params));
    // Files from before Window menu steps can hold such a command with no params, which play as `{}`.
    if ui_steps.any(|(id, p)| !p.is_object() && !(p.is_null() && crate::menus::plays_from_window_menu(id))) {
        return Err("not an action set file".into());
    }
    let mut unknown = vec![];
    let actions = f
        .actions
        .into_iter()
        .enumerate()
        .map(|(i, a)| {
            let disabled = a.steps.iter().enumerate().filter_map(|(i, step)| step.excluded.then_some(i)).collect();
            let dialogs = a.steps.iter().enumerate().filter_map(|(i, step)| step.dialog.then_some(i)).collect();
            let step = |s: FileStep| {
                let params = effect_values::converted(&s.command, &s.params, effect_values::Way::Read).into_owned();
                ActionStep::new(s.command, params)
            };
            let steps = a.steps.into_iter().map(step).collect();
            let mut report = |option: &'static str, value: String| unknown.push(UnknownOption { action: i, option, value });
            let key = a.key.and_then(|key| key.known(|value| report("key", value)));
            let color = a.color.and_then(|color| color.known(|value| report("color", value)));
            let color = color.as_deref().map(ActionColor::from_name).unwrap_or_default();
            let mut action = Action { disabled, dialogs, color, ..Action::new(a.name, steps) };
            model::set_function_key(&mut action, key);
            model::set_automatic_align_to(&mut action, a.automatic_align_to);
            action
        })
        .collect();
    let set_name = if f.name.trim().is_empty() { name.to_string() } else { f.name };
    Ok((set_name, actions, unknown))
}

/// `name` as a file name: the characters file systems refuse become `-`, and a Windows device name
/// before the first period (`CON`, `PRN`, `AUX`, `NUL`, `COM1` to `COM9`, `LPT1` to `LPT9`, also
/// with `¹`, `²` or `³`, in any case) gets `-` after it, on every platform.
pub(super) fn set_file_stem(name: &str) -> String {
    let stem: String = name.chars().map(|c| if c.is_control() || r#"/\:*?"<>|"#.contains(c) { '-' } else { c }).collect();
    let stem = stem.trim_matches(['.', ' ']);
    if stem.is_empty() {
        return "Actions".into();
    }
    let (base, rest) = stem.split_at(stem.find('.').unwrap_or(stem.len()));
    let base = base.trim_end_matches(' ');
    let upper = base.to_ascii_uppercase();
    let numbered = |n: &str| n.chars().count() == 1 && n.chars().all(|c| matches!(c, '1'..='9' | '¹' | '²' | '³'));
    let device = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || upper.strip_prefix("COM").or_else(|| upper.strip_prefix("LPT")).is_some_and(numbered);
    if device { format!("{base}-{rest}") } else { stem.to_string() }
}

/// `ui.actionSet.save {name?, set?: index, path?}`: writes the action set named `name`, else the one
/// at `set` (an index into the panel's sets; default: the current set), with its actions to an
/// action set file at `path`, else a picked file named after the set (the web downloads it) →
/// `{path}`. The panel menu passes `name`: the set is addressed by its name, which survives the
/// wait for the file dialog. A set that [`read_set`] would refuse (larger than 8 MiB as a
/// file, more than 1,000 actions, an action with more than 10,000 steps) is not written, nor is a set
/// with a step that sets a folder preference to a folder ([`folder_pref_in`]), which names a folder
/// on this computer: the error names the action and the preference.
pub fn save_set(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let sets = app.ui.actions.sets();
    let set: String = match (p.get("name"), p.get("set")) {
        (Some(name), _) if !name.is_null() => name.as_str().filter(|n| sets.contains(n)).ok_or("no such action set")?.to_string(),
        (_, None | Some(Value::Null)) => app.ui.action_set.clone().filter(|s| sets.contains(&s.as_str())).ok_or("no action set to save")?,
        (_, Some(v)) => v.as_u64().and_then(|i| usize::try_from(i).ok()).and_then(|i| sets.get(i)).ok_or("no such action set")?.to_string(),
    };
    let actions = model::stored_actions(&app.ui.actions, &set);
    let folder = actions.iter().find_map(|a| a.steps.iter().find_map(|s| folder_pref_in(&s.command, &s.params)).map(|key| (&a.name, key)));
    if let Some((action, key)) = folder {
        return Err(format!("the action “{}” sets the folder preference {}; delete that step to save the set", action, key));
    }
    let text = write_set(&set, &actions);
    // What Save Actions… writes, Load Actions… reads back.
    read_set(&text, "")?;
    let name = format!("{}.{ACTIONS_EXT}", set_file_stem(&set));
    let path = p.get("path").and_then(Value::as_str).map(str::to_string);
    crate::io::write_named(app, path, &name, text.into_bytes(), |app, path| {
        app.status(format!("Saved {path}"));
        Ok(json!({ "path": path }))
    })
}

/// Whether Load Actions… can ask for a file: not where there is no open dialog (the web).
pub(crate) fn can_load(app: &VectorcraftApp) -> bool {
    file_asks::can(app, PickKind::Open)
}

/// The bytes start with `/version`, as the action sets another app saves as text (`.aia`) do.
fn is_aia(bytes: &[u8]) -> bool {
    bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes).trim_ascii_start().starts_with(b"/version")
}

/// `label` in any case, without a final `…` or `...`.
fn bare_label(label: &str) -> String {
    label.trim().trim_end_matches("...").trim_end_matches('…').trim().to_lowercase()
}

/// Whether a step of another app's action set may stand for command `id`. `command.batch` runs a
/// step without the app's handling of it, so a file or document command would close, revert or write
/// documents without asking, and a Paste would skip the view's center and the swatch conflict
/// question. Undo and Redo would act on the action's own undo step, and an add-on command with a
/// label a file also uses is not what the file recorded.
fn may_stand_for(id: &str) -> bool {
    !(id.starts_with("file.")
        || id.starts_with("document.")
        || id.starts_with("addon.")
        || id.starts_with("edit.paste")
        || matches!(id, "edit.undo" | "edit.redo"))
}

/// The name a step of `actionSet.read`'s answer is listed by when it is left out: the label of the
/// menu item it was recorded as ([`super::recorded::menu_item_label`]), else its label, else its
/// internal name.
fn step_name(step: &Value) -> String {
    let field = |key: &str| step.get(key).and_then(Value::as_str);
    super::recorded::menu_item_label(step).or_else(|| field("label")).or_else(|| field("name")).unwrap_or_default().to_string()
}

/// The step that `step`, a step of `actionSet.read`'s answer, stands for. A step recorded with values
/// goes by its internal name and its values ([`super::recorded::recorded_step`]), and a menu item among
/// them by its menu command string or its label. A Set Selection step goes by its internal name with or
/// without values. Another step recorded without values goes by its label. A step that opens its dialog
/// during playback ([`super::recorded::opens_dialog`]) stands for nothing: its command would run
/// without asking. `commands` is [`step_commands`].
fn aia_step(step: &Value, commands: &std::collections::HashMap<String, Option<&'static str>>) -> Option<ActionStep> {
    if super::recorded::opens_dialog(step) {
        return None;
    }
    let command = |label: &str| commands.get(&bare_label(label)).copied().flatten();
    let set_selection = step.get("name").and_then(Value::as_str) == Some(super::recorded::SET_SELECTION);
    if set_selection || step.get("params").and_then(Value::as_u64) != Some(0) {
        let may_run = |id: &str| may_stand_for(id) && vectorcraft_engine::find_command(id).is_some_and(crate::shortcut_editor::runs_with_no_values);
        return super::recorded::recorded_step(step, command, may_run);
    }
    command(step.get("label").and_then(Value::as_str)?).map(|id| ActionStep::new(id, json!({})))
}

/// The commands a step of another app's action set can stand for, by label, in English and in the
/// interface language ([`bare_label`]). A label stands for a command when no other menu command has
/// it, and the command is recordable, is run by a menu bar item with no params
/// ([`runs_with_no_values`](crate::shortcut_editor::runs_with_no_values)), has no `…` in its label,
/// sits directly in a top menu and is one [`may_stand_for`] allows. The
/// label of a submenu's item does not say which command it is: Select › Same › Opacity is "Opacity".
fn step_commands() -> std::collections::HashMap<String, Option<&'static str>> {
    let mut by_label = std::collections::HashMap::new();
    for c in vectorcraft_engine::command_specs().iter().filter(|c| !c.menu.is_empty()) {
        let can_stand =
            may_stand_for(c.id) && c.journal && c.menu.len() == 1 && !c.label.contains('…') && crate::shortcut_editor::runs_with_no_values(c);
        let mut labels = vec![bare_label(c.label), bare_label(crate::i18n::t_id(c.id, c.label))];
        labels.dedup();
        for label in labels.into_iter().filter(|l| !l.is_empty()) {
            by_label
                .entry(label)
                .and_modify(|id: &mut Option<&'static str>| *id = id.filter(|id| can_stand && *id == c.id))
                .or_insert(can_stand.then_some(c.id));
        }
    }
    by_label
}

/// The command a step of another app's action set stands for ([`step_commands`]).
#[cfg(test)]
pub(super) fn step_command(label: &str) -> Option<&'static str> {
    step_commands().get(&bare_label(label)).copied().flatten()
}

/// What Load Actions… made of an action set another app saved as text.
struct AiaLoad {
    name: String,
    actions: Vec<Action>,
    /// The first [`MAX_SKIPPED`] steps left out: the index of the action in `actions`, and the step.
    skipped: Vec<(usize, String)>,
    /// How many steps were left out.
    left_out: usize,
}

/// The set of `read`, `actionSet.read`'s answer, named `name` when the file gives none. A step comes
/// in as the one it stands for ([`aia_step`]), and excluded from playback when it is off in the file.
/// An action with no name is called `Action N`.
fn aia_set(read: &Value, name: &str) -> AiaLoad {
    let (mut skipped, mut left_out) = (vec![], 0usize);
    let commands = step_commands();
    let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let actions = read
        .get("actions")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let action = Some(text(a, "name")).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| format!("Action {}", i + 1));
            let (mut steps, mut excluded_steps) = (vec![], std::collections::BTreeSet::new());
            for s in a.get("steps").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default() {
                let Some(step) = aia_step(s, &commands) else {
                    left_out += 1;
                    if skipped.len() < MAX_SKIPPED {
                        skipped.push((i, step_name(s)));
                    }
                    continue;
                };
                if s.get("on").and_then(Value::as_bool) == Some(false) {
                    excluded_steps.insert(steps.len());
                }
                steps.push(step);
            }
            Action { disabled: excluded_steps, ..Action::new(action, steps) }
        })
        .collect();
    let set = text(read, "set");
    AiaLoad { name: if set.trim().is_empty() { name.to_string() } else { set }, actions, skipped, left_out }
}

/// What [`read_file`] left out of a file's set.
enum LeftOut {
    /// The steps of an action set another app saved as text: the first [`MAX_SKIPPED`], each with
    /// the index of its action, and how many there are.
    Steps(Vec<(usize, String)>, usize),
    /// The function keys and colors of an action set file.
    Options(Vec<UnknownOption>),
}

/// A set a file holds, with what was left out of it.
struct FileRead {
    name: String,
    actions: Vec<Action>,
    left_out: LeftOut,
}

/// The set of an action set file's text ([`read_set_file`]).
fn read_vcactions(text: &str, name: &str) -> Result<FileRead, String> {
    let (name, actions, unknown) = read_set_file(text, name)?;
    Ok(FileRead { name, actions, left_out: LeftOut::Options(unknown) })
}

/// The set of an action set another app saved as text, which `actionSet.read` reads with `params`,
/// with its left-out steps.
fn read_aia(app: &mut VectorcraftApp, params: Value) -> Result<FileRead, String> {
    // Text that starts `/version` and no number is not an action set either.
    let read = app.run("actionSet.read", params).map_err(|_| "not an action set file")?;
    // A set read only in part would play actions that differ from the file's.
    if read.get("truncated").and_then(Value::as_bool).unwrap_or(false) {
        return Err("the action set file can't be read in full".into());
    }
    let AiaLoad { name, actions, skipped, left_out } = aia_set(&read, "Actions");
    Ok(FileRead { name, actions, left_out: LeftOut::Steps(skipped, left_out) })
}

/// The set of the file's text `data`.
fn read_data(app: &mut VectorcraftApp, data: &str) -> Result<FileRead, String> {
    // Checked before the copy: `read_set` checks it again.
    if data.len() > MAX_SET_FILE {
        return Err("the action set file is larger than 8 MiB".into());
    }
    if is_aia(data.as_bytes()) {
        return read_aia(app, json!({ "data": data }));
    }
    read_vcactions(data, "Actions")
}

/// The set of the file at `path`.
fn read_path(app: &mut VectorcraftApp, path: &str) -> Result<FileRead, String> {
    // One byte past the limit tells a larger file apart without reading all of it.
    let bytes = match (&app.services.read_head, &app.services.read) {
        (Some(read_head), _) => read_head(path, MAX_SET_FILE + 1)?,
        (None, Some(read)) => read(path)?,
        (None, None) => return Err("no file reader".into()),
    };
    read_bytes(app, path, &bytes)
}

/// A desktop or browser file's contents, with its name used only as the unnamed set's fallback.
fn read_bytes(app: &mut VectorcraftApp, name: &str, bytes: &[u8]) -> Result<FileRead, String> {
    if bytes.len() > MAX_SET_FILE {
        return Err("the action set file is larger than 8 MiB".into());
    }
    if is_aia(bytes) {
        return read_aia(app, json!({ "name": name, "dataBase64": vectorcraft_format::base64_encode(bytes) }));
    }
    let stem = std::path::Path::new(name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let text = std::str::from_utf8(bytes).map_err(|_| "not an action set file")?;
    read_vcactions(text, if stem.is_empty() { "Actions" } else { &stem })
}

/// Reads the set of the action set file at `p`'s `path` (else a picked one), or of the file's text
/// `data`, as [`load_set`] reads it, and hands it to `then`, at once or when the file dialog
/// answers. Nothing in `app` changes but its status before `then` runs, and an error leaves the
/// sets as they are.
fn read_file(
    app: &mut VectorcraftApp,
    p: &Value,
    then: impl FnOnce(&mut VectorcraftApp, FileRead) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    match p.get("data") {
        Some(Value::String(data)) => {
            let read = read_data(app, data)?;
            return then(app, read);
        }
        Some(_) => return Err("not an action set file".into()),
        None => {}
    }
    if let Some(path) = p.get("path").and_then(Value::as_str) {
        let read = read_path(app, path)?;
        return then(app, read);
    }
    let exts = [&[ACTIONS_EXT], vectorcraft_engine::cmd::actionset::EXTS].concat();
    let request = PickRequest::open("actions").filter(file_asks::filter_name(crate::i18n::current(), "Action sets"), &exts);
    Ok(file_asks::ask(app, request, Owner::Free, move |app, picked| {
        let read = match picked {
            Picked::Contents(files) => {
                let (name, bytes) = files.into_iter().next().ok_or("cancelled")?;
                read_bytes(app, &name, &bytes)?
            }
            other => {
                let path = other.first_path().ok_or("cancelled")?;
                read_path(app, &path.to_string_lossy())?
            }
        };
        then(app, read)
    }))
}

/// The file `name` with `actions` as an [`ActionsFile`]: the actions go in the set, which is kept
/// by name when it has none.
fn file_of(name: &str, actions: Vec<Action>) -> ActionsFile {
    let sets = if actions.is_empty() { vec![name.to_string()] } else { vec![] };
    let actions = actions.into_iter().map(|a| Action { set: Some(name.to_string()), ..a }).collect();
    ActionsFile::new(actions, sets)
}

/// The answer of [`load_set`] and [`replace_set`] for the set `name` with `actions`, which goes at
/// index `at`, with what was left out of it ([`read_file`]); the status bar names what was left out
/// or kept.
fn loaded(app: &mut VectorcraftApp, name: &str, actions: &[Action], at: usize, left_out: LeftOut) -> Value {
    match left_out {
        LeftOut::Steps(skipped, left_out) => loaded_aia(app, name, actions, at, &skipped, left_out),
        LeftOut::Options(unknown) => loaded_vcactions(app, name, actions, at, &unknown),
    }
}

/// [`loaded`] for an action set another app saved as text, of which `left_out` steps were left out,
/// the first of them `skipped`.
fn loaded_aia(app: &mut VectorcraftApp, name: &str, actions: &[Action], at: usize, skipped: &[(usize, String)], left_out: usize) -> Value {
    if left_out > 0 {
        app.status(crate::i18n::msg_n(
            left_out as u64,
            "Loaded “{name}”: {n} step was left out",
            "Loaded “{name}”: {n} steps were left out",
            &[("name", name)],
        ));
    }
    // Listed here, after the actions got the names they are stored under.
    let action = |i: usize| actions.get(i).map(|action| action.name.as_str());
    let skipped: Vec<Value> = skipped.iter().map(|(i, step)| json!({ "action": action(*i), "step": step })).collect();
    json!({ "set": at, "name": name, "actions": actions.len(), "skipped": skipped, "leftOut": left_out })
}

/// [`loaded`] for an action set file, whose function keys and colors `options` were left out.
fn loaded_vcactions(app: &mut VectorcraftApp, name: &str, actions: &[Action], at: usize, options: &[UnknownOption]) -> Value {
    let (unknown, unknown_count, first) = unknown_commands(actions);
    let mut answer = json!({ "set": at, "name": name, "actions": actions.len() });
    let mut notes = vec![];
    if let Some((action, step, command)) = first {
        notes.push(crate::i18n::msg_n(
            unknown_count as u64,
            "Loaded “{name}”: {n} step has an unknown command and was kept: “{action}”, step {step}, `{command}`",
            "Loaded “{name}”: {n} steps have unknown commands and were kept; the first: “{action}”, step {step}, `{command}`",
            &[
                ("name", &super::shown_text(name)),
                ("action", &super::shown_text(&action)),
                ("step", &step),
                ("command", &super::shown_text(&command)),
            ],
        ));
        answer["unknownCommands"] = json!(unknown);
        answer["unknownCount"] = json!(unknown_count);
    }
    // The name the action is stored under.
    let action = |option: &UnknownOption| actions.get(option.action).map(|action| action.name.as_str()).unwrap_or_default();
    if let Some(first) = options.first() {
        notes.push(crate::i18n::msg_n(
            options.len() as u64,
            "Loaded “{name}”: {n} unknown function key or color was left out: “{action}”",
            "Loaded “{name}”: {n} unknown function keys and colors were left out; the first: “{action}”",
            &[("name", &super::shown_text(name)), ("action", &super::shown_text(action(first)))],
        ));
        let entry = |o: &UnknownOption| json!({ "action": action(o), "actionIndex": o.action, "option": o.option, "value": o.value });
        answer["unknownOptions"] = options.iter().take(MAX_SKIPPED).map(entry).collect();
        answer["unknownOptionCount"] = json!(options.len());
    }
    if !notes.is_empty() {
        app.status_with_command_warnings(&notes.iter().map(String::as_str).collect::<Vec<_>>());
    }
    answer
}

/// `ui.actionSet.load {path? | data?}`: reads the action set file at `path` (else a picked one), or
/// the file's text `data`, and adds its set after the others, with its actions. A set with the
/// same name as one in the panel gets the next free number (`Print 2`). Loaded actions keep their
/// function keys. The current set and the other sets stay as they are →
/// `{set: index, name, actions: n}`. Where the host can read part of a file (the desktop), a file
/// larger than 8 MiB is refused after its first 8 MiB and one byte are read. A set that Save
/// Actions… would write as a file Load Actions… refuses (larger than 8 MiB, as a file with less
/// white space or a name that gets a number can give) is refused too, and no set is added.
///
/// A step whose command is not known now ([`super::KnownCommands`]), excluded or not, and a command
/// of a `command.batch` step that is not, still loads as it is. The answer then also lists them,
/// and the status bar names the first and how many there are → `{…, unknownCommands: [{action,
/// actionIndex, step, stepIndex, batchStep?, command}] (at most 1,000), unknownCount: n}`.
///
/// An action whose `key` is not a function key, or whose `color` is not a color name, comes in
/// without it. The answer then also lists what the file holds, and the status bar names the first
/// such action and how many keys and colors there are → `{…, unknownOptions: [{action,
/// actionIndex, option: "key" or "color", value}] (at most 1,000), unknownOptionCount: n}`, where
/// `value` is a text ([`Saved::unknown`]).
///
/// An action set another app saved as text (`.aia`, read with `actionSet.read`) comes in with its
/// actions and the steps that stand for a VectorCraft command ([`aia_step`]); a step that is off in
/// the file is excluded from playback. A set with no name is called after the file, else `Actions`.
/// The other steps are left out and listed ([`step_name`]), and the status bar says how many →
/// `{set, name, actions, skipped: [{action, step}] (at most 1,000), leftOut: n}`.
/// Such a file that `actionSet.read` marks `truncated` is refused, and so is one whose set Save
/// Actions… would write larger than 8 MiB; then no set is added.
pub fn load_set(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    read_file(app, p, |app, mut read| {
        let name = model::free_set_name(&app.ui.actions, &read.name);
        model::give_free_action_names(&app.ui.actions, &mut read.actions);
        // A number added to a name can make a file at the limit larger than it, and the set of an
        // `.aia` file can save larger than the file read.
        model::edit_keeps_set_loadable(app, &name, &[], &read.actions)?;
        let answer = loaded(app, &name, &read.actions, app.ui.actions.sets().len(), read.left_out);
        app.ui.actions.merge_file(file_of(&name, read.actions), false, |_, _| {});
        Ok(answer)
    })
}

/// `ui.actionSet.replace {path? | data?}`: Replace Actions…. Reads an action set file as
/// [`load_set`] does, from `path`, a picked file or the file's text `data`, with the same formats,
/// limits and errors, and replaces every set in the panel with the file's set, which keeps its
/// name. The set becomes current and selected, and the panel clears what named the old sets as
/// [`super::reset`] does. When the panel already holds only a set that saves alike, shown that
/// way, nothing changes. Omitted params (`null`) count as `{}`. Params
/// of another type, another key or a `path` or `data` that is not a string is an error, and so is a replace
/// while an action records or plays (also while it waits at a stop). On any error, a canceled
/// pick included, nothing changes. No undo step is recorded → `{changed, set: 0, name, actions}`,
/// with what [`load_set`] reports of left-out steps, unknown commands, and unknown function keys and colors.
pub fn replace_set(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    match p {
        Value::Null => {}
        Value::Object(m) => {
            if let Some(key) = m.keys().find(|k| !matches!(k.as_str(), "path" | "data")) {
                let keys = "path, data";
                return Err(format!("unknown parameter `{key}`; the command takes: {keys}"));
            }
            if let Some(key) = ["path", "data"].into_iter().find(|k| m.get(*k).is_some_and(|v| !v.is_string())) {
                return Err(format!("`{key}` must be a string"));
            }
        }
        got => return Err(format!("the params must be an object, not {got}")),
    }
    if app.ui.recording.is_some() {
        return Err("an action is already recording".into());
    }
    if app.ui.action_playing.is_some() {
        return Err("an action is already playing".into());
    }
    read_file(app, p, |app, mut read| {
        model::give_free_action_names(&ActionList::new(), &mut read.actions);
        model::edit_keeps_set_loadable(app, &read.name, &[], &read.actions)?;
        let mut answer = loaded(app, &read.name, &read.actions, 0, read.left_out);
        let before = (app.ui.actions.actions().to_vec(), app.ui.actions.sets().into_iter().map(str::to_string).collect::<Vec<_>>());
        app.ui.actions.replace_all(file_of(&read.name, read.actions), |_, _| {});
        let after = (app.ui.actions.actions().to_vec(), app.ui.actions.sets().into_iter().map(str::to_string).collect::<Vec<_>>());
        let changed = before != after;
        if changed {
            super::edits::replace_sets(app); // PLAN: assumed menus-w18 `pub(super) fn replace_sets(&mut VectorcraftApp)`: the panel follow-up (selection, current set, dialogs)
        }
        answer["changed"] = json!(changed);
        Ok(answer)
    })
}

/// The steps of `actions` whose command is not known now ([`super::KnownCommands`]), excluded steps
/// included: the first [`MAX_SKIPPED`] as `[{action, actionIndex, step, stepIndex, batchStep?,
/// command}]` (`step` and `batchStep` count from 1, the indexes from 0), how many there are, and the
/// first one's action name, place ([`super::step_place`]) and command.
fn unknown_commands(actions: &[Action]) -> (Vec<Value>, usize, Option<(String, String, String)>) {
    let known = super::KnownCommands::now();
    let (mut listed, mut count, mut first) = (vec![], 0usize, None);
    for (a, action) in actions.iter().enumerate() {
        for (step, in_batch, command) in super::unknown_commands(action, &known, false) {
            count += 1;
            first.get_or_insert_with(|| (action.name.clone(), super::step_place(step, in_batch), command.to_string()));
            if listed.len() < MAX_SKIPPED {
                let mut entry = json!({ "action": action.name, "actionIndex": a, "step": step + 1, "stepIndex": step, "command": command });
                if let Some(j) = in_batch {
                    entry["batchStep"] = json!(j + 1);
                }
                listed.push(entry);
            }
        }
    }
    (listed, count, first)
}
