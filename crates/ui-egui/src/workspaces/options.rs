//! Window ▸ Workspace ▸ Workspace Options…: the settings beside the units that a workspace can set for itself: the
//! Keyboard Increment, Smart Guides and the snapping switches of the View menu, Show Grid and the keyboard shortcut set.
//!
//! A setting that the workspace does not set is shared by the workspaces that do not set it either. While a workspace
//! that sets a View switch or the shortcut set is current, that value is the one in use and
//! [`UiState::shared_options`] keeps the shared one, which comes back when a workspace that does not set it becomes
//! current. A View switch or a shortcut set chosen meanwhile changes the current workspace alone, as the rulers do.

use std::collections::HashMap;

use craft::keymap::Profiles;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use vectorcraft_engine::cmd::prefscmds;
use vectorcraft_engine::doc::Unit;
use vectorcraft_engine::units::{Measure, UnitOverrides};

use crate::VectorcraftApp;
use crate::shortcut_editor::{self, BUILTINS, PRESETS};
use crate::state::{UiState, ViewFlags};

/// The units' params: their keys and what they measure.
pub const UNIT_KEYS: [(&str, Measure); 3] = [("general", Measure::General), ("stroke", Measure::Stroke), ("type", Measure::Type)];

/// The param and preference of the Keyboard Increment.
pub const KEYBOARD_INCREMENT: &str = "keyboardIncrement";

/// The param of the shortcut set.
pub const SHORTCUT_SET: &str = "shortcutSet";

/// The param that keeps a change until Reset only, when false.
const SAVE: &str = "save";

/// The command that sets the options.
const SET_OPTIONS: &str = "window.workspace.setOptions";

/// The view commands whose settings a workspace keeps or can set. A held shortcut that inverts one ends before a
/// workspace is left, saved, reset or given other options.
pub(crate) const KEPT_VIEWS: [&str; 7] =
    ["view.rulers", "view.grid", "view.smartGuides", "view.snapToGrid", "view.snapToPoint", "view.snapToPixel", "view.snapToGlyph"];

/// The settings beside the units that a workspace sets for itself. Each is `None` to follow the shared setting. A saved
/// value that the setting does not take reads as `None`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WorkspaceOptions {
    /// Preferences ▸ General ▸ Keyboard Increment, in points.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "read_increment")]
    pub keyboard_increment: Option<f64>,
    /// View ▸ Show Grid.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "read_switch")]
    pub grid: Option<bool>,
    /// View ▸ Smart Guides.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "read_switch")]
    pub smart_guides: Option<bool>,
    /// View ▸ Snap to Grid.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "read_switch")]
    pub snap_to_grid: Option<bool>,
    /// View ▸ Snap to Point.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "read_switch")]
    pub snap_to_point: Option<bool>,
    /// View ▸ Snap to Pixel.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "read_switch")]
    pub snap_to_pixel: Option<bool>,
    /// View ▸ Snap to Glyph.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "read_switch")]
    pub snap_to_glyph: Option<bool>,
    /// The name of the keyboard shortcut set. While no set has the name, the shared set is in use.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "read_name")]
    pub shortcut_set: Option<String>,
}

impl WorkspaceOptions {
    /// Whether every setting follows the shared one.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

fn read_increment<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    Ok(increment(&Value::deserialize(d)?).ok())
}

fn read_switch<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    Ok(Value::deserialize(d)?.as_bool())
}

fn read_name<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Value::deserialize(d)?.as_str().map(str::to_owned))
}

/// The Keyboard Increment `value` gives, in points, or why the preference does not take it.
fn increment(value: &Value) -> Result<f64, String> {
    let checked = prefscmds::validate(KEYBOARD_INCREMENT, value)?;
    checked.as_f64().ok_or_else(|| format!("`{KEYBOARD_INCREMENT}` must be a number"))
}

/// A switch of the View menu that a workspace can set.
pub struct ViewOption {
    /// Its param and its key in a saved workspace.
    pub key: &'static str,
    option: fn(&mut WorkspaceOptions) -> &mut Option<bool>,
    view: fn(&mut ViewFlags) -> &mut bool,
}

/// The switches of the View menu that a workspace can set.
pub static VIEW_OPTIONS: [ViewOption; 6] = [
    ViewOption { key: "smartGuides", option: |o| &mut o.smart_guides, view: |v| &mut v.smart_guides },
    ViewOption { key: "snapToGrid", option: |o| &mut o.snap_to_grid, view: |v| &mut v.snap_to_grid },
    ViewOption { key: "snapToPoint", option: |o| &mut o.snap_to_point, view: |v| &mut v.snap_to_point },
    ViewOption { key: "snapToPixel", option: |o| &mut o.snap_to_pixel, view: |v| &mut v.snap_to_pixel },
    ViewOption { key: "snapToGlyph", option: |o| &mut o.snap_to_glyph, view: |v| &mut v.snap_to_glyph },
    ViewOption { key: "grid", option: |o| &mut o.grid, view: |v| &mut v.grid },
];

/// The options of the current workspace, with the View switches and the shortcut set it sets as they are now.
pub fn current(ui: &UiState) -> WorkspaceOptions {
    let (mut options, mut shared, mut view) = (ui.workspace_options.clone(), ui.shared_options.clone(), ui.view.clone());
    for row in &VIEW_OPTIONS {
        let option = (row.option)(&mut options);
        if option.is_some() && (row.option)(&mut shared).is_some() {
            *option = Some(*(row.view)(&mut view));
        }
    }
    if let (Some(name), Some(shared)) = (&mut options.shortcut_set, &shared.shortcut_set)
        && !ui.shortcut_set_pending
    {
        let active = ui.shortcut_sets.active_name(&BUILTINS);
        // While no set has the workspace's name, the shared set stands in for it.
        if active != shared || ui.shortcut_sets.get(name, &BUILTINS).is_some() {
            active.clone_into(name);
        }
    }
    options
}

/// The shortcut sets named beside the one in use: the current workspace's own and the shared one.
#[derive(Clone, Debug, PartialEq)]
struct SetNames {
    workspace: Option<String>,
    shared: Option<String>,
}

impl SetNames {
    fn of(ui: &UiState) -> Self {
        Self { workspace: ui.workspace_options.shortcut_set.clone(), shared: ui.shared_options.shortcut_set.clone() }
    }

    fn put(self, ui: &mut UiState) {
        (ui.workspace_options.shortcut_set, ui.shared_options.shortcut_set) = (self.workspace, self.shared);
    }

    /// The set `name` was selected in place of `previous`. It becomes the workspace's if that sets its own, else the
    /// shared one, whose name is kept here while a switch to it waits.
    fn select(&mut self, name: &str, previous: &str) {
        if let Some(own) = &mut self.workspace {
            self.shared.get_or_insert_with(|| previous.to_owned());
            name.clone_into(own);
        } else if let Some(shared) = &mut self.shared {
            name.clone_into(shared);
        }
    }
}

/// Keep the selected shortcut set: until Reset if the current workspace sets its own, else as the shared one.
pub(crate) fn keep_selected_set(ui: &mut UiState, previous: &str) {
    let mut names = SetNames::of(ui);
    names.select(ui.shortcut_sets.active_name(&BUILTINS), previous);
    names.put(ui);
}

/// What Cancel in Keyboard Shortcuts goes back to: the sets as the dialog opened or as its last Save left them, and
/// the names of the workspace's set and the shared one then. A name that changed outside the dialog since, as another
/// workspace became current, is the one to go back to.
pub(crate) struct CancelPoint {
    sets: Profiles,
    names: SetNames,
    /// The current workspace and the names as the dialog's last pass left them.
    workspace: String,
    seen: SetNames,
    /// For each workspace left since that point: the name to go back to and the one it was left with.
    left: HashMap<String, (Option<String>, Option<String>)>,
    /// The sets renamed since that point, old name and new.
    renamed: Vec<(String, String)>,
}

impl CancelPoint {
    /// The point of a dialog that opens now.
    pub(crate) fn new(ui: &UiState) -> Self {
        let names = SetNames::of(ui);
        let workspace = ui.workspaces.set.current.clone();
        Self { sets: ui.shortcut_sets.clone(), names: names.clone(), workspace, seen: names, left: HashMap::new(), renamed: Vec::new() }
    }

    /// Whether `sets` differ from those to go back to, as they do after a Save. An edited shortcut alone is in no set.
    pub(crate) fn sets_changed(&self, sets: &Profiles) -> bool {
        self.sets != *sets
    }

    /// Take the names that changed since the dialog's last pass. Run before each pass.
    pub(crate) fn refresh(&mut self, ui: &UiState) {
        let now = SetNames::of(ui);
        let current = &ui.workspaces.set.current;
        if self.workspace != *current {
            let left = std::mem::replace(&mut self.workspace, current.clone());
            self.left.insert(left, (self.names.workspace.take(), self.seen.workspace.take()));
            // A workspace that comes back as it was left still goes back to its earlier name.
            let earlier = self.left.remove(current).filter(|(_, seen)| *seen == now.workspace);
            self.names.workspace = earlier.map_or_else(|| now.workspace.clone(), |(name, _)| name);
        } else if self.seen.workspace != now.workspace {
            self.names.workspace.clone_from(&now.workspace);
        }
        if self.seen.shared != now.shared {
            self.names.shared.clone_from(&now.shared);
        }
        self.seen = now;
    }

    /// Cancel closed the dialog: put the names back, those of renamed sets in every workspace.
    pub(crate) fn restore(&mut self, ui: &mut UiState) {
        self.names.clone().put(ui);
        for (from, to) in self.renamed.drain(..).rev() {
            rename_in_workspaces(ui, &to, &from);
        }
        self.names = SetNames::of(ui);
        self.seen = self.names.clone();
    }

    /// A pass that Cancel did not end, before which the sets had the names `before`: follow a set it renamed and keep
    /// the one it `selected` in place of `previous`. `on_cancel` are the sets that Cancel would bring back now, when
    /// they can be others: others than before mean that the pass saved.
    pub(crate) fn keep(&mut self, ui: &mut UiState, before: &[String], selected: bool, previous: &str, on_cancel: Option<Profiles>) {
        if let Some((from, to)) = follow_renamed_set(ui, before) {
            for (_, seen) in self.left.values_mut().filter(|(_, seen)| seen.as_ref() == Some(&from)) {
                *seen = Some(to.clone());
            }
            self.renamed.push((from, to));
        }
        if selected {
            keep_selected_set(ui, previous);
        }
        if let Some(sets) = on_cancel.filter(|sets| *sets != self.sets) {
            // Save Changes saves the set that was in use and then selects another. A built-in set's edits become a copy.
            self.names = self.seen.clone();
            let saved = sets.active_name(&BUILTINS);
            if saved != previous {
                self.names.select(saved, previous);
            }
            self.sets = sets;
            self.left.clear();
            self.renamed.clear();
        }
        self.seen = SetNames::of(ui);
    }
}

/// The names of the shortcut sets were `before`, and Keyboard Shortcuts has run since: when it renamed a set, the
/// workspaces that use it and the shared set follow to its new name. Gives the old name and the new one.
fn follow_renamed_set(ui: &mut UiState, before: &[String]) -> Option<(String, String)> {
    let after = ui.shortcut_sets.names(&BUILTINS);
    let mut gone = before.iter().filter(|name| !after.contains(name));
    let mut new = after.iter().filter(|name| !before.contains(name));
    let (Some(from), Some(to), None, None) = (gone.next(), new.next(), gone.next(), new.next()) else { return None };
    rename_in_workspaces(ui, from, to);
    Some((from.clone(), to.clone()))
}

/// Name the shortcut set `to` in every workspace that names `from`, and as the shared set.
fn rename_in_workspaces(ui: &mut UiState, from: &str, to: &str) {
    let records = ui.workspaces.records.values_mut().chain(ui.workspaces.edited.values_mut()).map(|record| &mut record.options);
    for options in records.chain([&mut ui.workspace_options, &mut ui.shared_options]) {
        if options.shortcut_set.as_deref() == Some(from) {
            options.shortcut_set = Some(to.to_owned());
        }
    }
}

/// Make `options` the current workspace's. A View switch it sets takes its value and one it no longer sets takes the
/// shared value back; the shortcut set follows in [`settle_shortcut_set`].
pub(super) fn apply(ui: &mut UiState, mut options: WorkspaceOptions) {
    let another_set = options.shortcut_set != current(ui).shortcut_set;
    let left_set = options.shortcut_set.is_none() && ui.shared_options.shortcut_set.is_some();
    ui.shortcut_set_pending |= another_set || left_set;
    for row in &VIEW_OPTIONS {
        let shared = (row.option)(&mut ui.shared_options);
        let live = (row.view)(&mut ui.view);
        if let Some(on) = *(row.option)(&mut options) {
            shared.get_or_insert(*live);
            *live = on;
        } else if let Some(on) = shared.take() {
            *live = on;
        }
    }
    ui.workspace_options = options;
}

/// Save the current workspace's options and put the shared values in the usual settings fields.
pub(crate) fn prepare_save(ui: &mut UiState) {
    ui.workspace_options = current(ui);
    let mut shared = std::mem::take(&mut ui.shared_options);
    for row in &VIEW_OPTIONS {
        if let Some(on) = *(row.option)(&mut shared) {
            *(row.view)(&mut ui.view) = on;
        }
    }
    if let Some(name) = shared.shortcut_set
        && ui.shortcut_sets.select(&name, &BUILTINS).is_err()
    {
        let _ = ui.shortcut_sets.select(PRESETS[0], &BUILTINS);
    }
    ui.shortcut_set_pending = false;
}

/// Apply the workspace's options to saved settings and keep any shared values already held in a live state.
pub(crate) fn restore(ui: &mut UiState) {
    let options = current(ui);
    ui.shortcut_set_pending |= options.shortcut_set.is_some() && ui.shared_options.shortcut_set.is_none();
    apply(ui, options);
}

/// The shared value of the View switch `key`, which Preferences shows, also while the current workspace sets its own.
pub(crate) fn shared_switch(ui: &UiState, key: &str) -> bool {
    let (mut shared, mut view) = (ui.shared_options.clone(), ui.view.clone());
    let row = VIEW_OPTIONS.iter().find(|row| row.key == key);
    row.is_some_and(|row| (row.option)(&mut shared).unwrap_or(*(row.view)(&mut view)))
}

/// Set the shared value of the View switch `key`. A workspace that sets its own keeps it.
pub(crate) fn set_shared_switch(ui: &mut UiState, key: &str, on: bool) {
    let Some(row) = VIEW_OPTIONS.iter().find(|row| row.key == key) else { return };
    match (row.option)(&mut ui.shared_options) {
        Some(shared) => *shared = on,
        None => *(row.view)(&mut ui.view) = on,
    }
}

/// Put the shortcut set of the current workspace in use, or the shared one, when [`apply`] asked for it. While the
/// Keyboard Shortcuts dialog is open, which edits the set in use, it waits.
pub(super) fn settle_shortcut_set(app: &mut VectorcraftApp) {
    if !app.ui.shortcut_set_pending || app.shortcuts_dialog.is_some() {
        return;
    }
    let ui = &mut app.ui;
    ui.shortcut_set_pending = false;
    let shared = ui.shared_options.shortcut_set.take().unwrap_or_else(|| ui.shortcut_sets.active_name(&BUILTINS).to_owned());
    // A set deleted meanwhile leaves the default one, as deleting the set in use does.
    let shared = if ui.shortcut_sets.get(&shared, &BUILTINS).is_some() { shared } else { PRESETS[0].to_owned() };
    let workspace = ui.workspace_options.shortcut_set.as_deref();
    let missing = workspace.filter(|name| ui.shortcut_sets.get(name, &BUILTINS).is_none()).map(str::to_owned);
    let target = workspace.filter(|_| missing.is_none()).unwrap_or(&shared);
    let selected = ui.shortcut_sets.select(target, &BUILTINS).is_ok();
    ui.shared_options.shortcut_set = workspace.map(|_| shared);
    // Loaded settings can already name the target while the key stage still has the previous bindings.
    if selected {
        shortcut_editor::use_active_set(app);
    }
    if let Some(name) = missing {
        app.status(format!("Shortcut set “{name}” is missing. The shared set is in use."));
    }
}

/// The name of the current workspace's shortcut set when it is missing.
pub(crate) fn missing_shortcut_set(ui: &UiState) -> Option<String> {
    current(ui).shortcut_set.filter(|name| ui.shortcut_sets.get(name, &BUILTINS).is_none())
}

/// The current workspace's units and options as one object, without those that follow the shared settings.
pub fn listed(ui: &UiState) -> Value {
    let mut all = json!(ui.workspace_units);
    if let (Some(all), Value::Object(options)) = (all.as_object_mut(), json!(current(ui))) {
        all.extend(options);
    }
    all
}

/// Sets the option or unit named by `key`. Null follows the shared setting. With `ui`, a shortcut set must exist.
fn set_one(ui: Option<&UiState>, units: &mut UnitOverrides, options: &mut WorkspaceOptions, key: &str, value: &Value) -> Result<(), String> {
    if let Some(&(_, measure)) = UNIT_KEYS.iter().find(|(k, _)| *k == key) {
        let name = match value {
            Value::Null => None,
            Value::String(s) => Some(s.as_str()),
            _ => return Err(format!("`{key}` must be a unit name or null")),
        };
        return units.set(measure, name).map_err(|e| format!("`{key}`: {e}"));
    }
    if let Some(row) = VIEW_OPTIONS.iter().find(|row| row.key == key) {
        *(row.option)(options) = match value {
            Value::Null => None,
            Value::Bool(on) => Some(*on),
            _ => return Err(format!("`{key}` must be true, false or null")),
        };
        return Ok(());
    }
    match key {
        KEYBOARD_INCREMENT => options.keyboard_increment = if value.is_null() { None } else { Some(increment(value)?) },
        SHORTCUT_SET => {
            options.shortcut_set = match value {
                Value::Null => None,
                Value::String(name) => {
                    if let Some(ui) = ui
                        && ui.shortcut_sets.get(name, &BUILTINS).is_none()
                    {
                        return Err(format!("no shortcut set `{name}` (one of {})", ui.shortcut_sets.names(&BUILTINS).join(", ")));
                    }
                    Some(name.clone())
                }
                _ => return Err(format!("`{SHORTCUT_SET}` must be the name of a shortcut set or null")),
            }
        }
        _ => {
            let units = UNIT_KEYS.iter().map(|(k, _)| *k);
            let keys: Vec<_> = units.chain([KEYBOARD_INCREMENT]).chain(VIEW_OPTIONS.iter().map(|row| row.key)).chain([SHORTCUT_SET]).collect();
            return Err(format!("unknown key `{key}` (one of {})", keys.join(", ")));
        }
    }
    Ok(())
}

/// Check the known units and options in a workspace file before deserializing its record.
pub(super) fn validate_file_options(record: &Value) -> Result<(), String> {
    for key in ["units", "options"] {
        if record.get(key).is_some_and(|value| !value.is_object()) {
            return Err(format!("`{key}` must be an object"));
        }
    }
    let mut units = UnitOverrides::default();
    let mut options = WorkspaceOptions::default();
    let unit_fields = UNIT_KEYS.iter().filter_map(|(key, _)| record["units"].get(*key).map(|value| (*key, value)));
    let option_fields = VIEW_OPTIONS
        .iter()
        .map(|row| row.key)
        .chain([KEYBOARD_INCREMENT, SHORTCUT_SET])
        .filter_map(|key| record["options"].get(key).map(|value| (key, value)));
    for (key, value) in unit_fields.chain(option_fields) {
        set_one(None, &mut units, &mut options, key, value)?;
    }
    Ok(())
}

/// `window.workspace.setOptions`: set the current workspace's units and options from `p`. A key left out keeps its
/// setting and null follows the shared one. A user workspace also saves them, so Reset keeps them; in a built-in
/// workspace they are a change that Reset drops. An unknown key or a value the setting does not take is an error, and
/// nothing changes. With `save` false a user workspace does not save them, and Reset drops them there too.
pub fn set(app: &mut VectorcraftApp, p: &Value) -> Result<(), String> {
    let Some(fields) = p.as_object() else { return Err("params must be an object".into()) };
    let save = match fields.get(SAVE) {
        None => true,
        Some(save) => save.as_bool().ok_or_else(|| format!("`{SAVE}` must be true or false"))?,
    };
    if fields.contains_key(SHORTCUT_SET) {
        shortcut_editor::dialog_closed(app)?;
    }
    let ui = &mut app.ui;
    let id = ui.workspaces.set.current.clone();
    let opening = (ui.workspace_units, current(ui));
    let (mut units, mut options) = opening.clone();
    let record = ui.workspaces.records.get(&id).filter(|_| save).map(|r| (r.units, r.options.clone()));
    let mut saved = record.clone();
    for (key, value) in fields.iter().filter(|(key, _)| *key != SAVE) {
        set_one(Some(ui), &mut units, &mut options, key, value)?;
        if let Some((units, options)) = &mut saved {
            set_one(Some(ui), units, options, key, value)?;
        }
    }
    if (units, &options) == (opening.0, &opening.1) && saved == record {
        return Ok(());
    }
    ui.workspace_units = units;
    apply(ui, options);
    if let (Some(record), Some((units, options))) = (ui.workspaces.records.get_mut(&id), saved) {
        (record.units, record.options) = (units, options);
    }
    // A built-in workspace too: a script's reset would drop its options.
    ui.workspace_saves.mark_options(&id);
    super::sync_options(app);
    Ok(())
}

/// Make `unit` the General unit from a ruler's menu or the Properties panel: the current workspace's, until Reset, when it
/// sets one, else the document's, in one undo step.
pub(crate) fn pick_general_unit(app: &mut VectorcraftApp, unit: Unit) -> Result<(), String> {
    if app.ui.workspace_units.general.is_some() {
        return app.run(SET_OPTIONS, json!({ "general": unit.key(), SAVE: false })).map(drop);
    }
    app.run("document.setUnits", json!({ "units": unit.label() })).map(drop)
}

/// Set the Keyboard Increment from the Properties panel, in points: the current workspace's, until Reset, when it sets
/// one, else the preference.
pub(crate) fn pick_keyboard_increment(app: &mut VectorcraftApp, points: f64) -> Result<(), String> {
    if app.ui.workspace_options.keyboard_increment.is_some() {
        return app.run(SET_OPTIONS, json!({ KEYBOARD_INCREMENT: points, SAVE: false })).map(drop);
    }
    app.run("prefs.set", json!({ "key": KEYBOARD_INCREMENT, "value": points })).map(drop)
}

/// Switch Units (`document.switchUnits`) while the current workspace sets the General unit: the workspace's unit becomes
/// the next one until Reset, and the document keeps its units. `None` when the command changes the document's units.
pub(super) fn switch_units(app: &mut VectorcraftApp) -> Option<Result<Value, String>> {
    let now = app.ui.workspace_units.general.filter(|_| app.session.active().is_some())?;
    let at = Unit::ALL.iter().position(|u| *u == now)?;
    let next = Unit::ALL.into_iter().cycle().nth(at + 1)?;
    Some(set(app, &json!({ "general": next.key(), SAVE: false })).map(|()| json!({ "units": next.label() })))
}

#[cfg(test)]
mod tests {
    use craft::keymap::Overrides;

    use super::*;
    use crate::workspaces::{ESSENTIALS, WorkspaceRecord, find, reset, save_as, switch};

    fn app() -> VectorcraftApp {
        VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default())
    }

    /// The app after its window's first frame, which `shortcuts.set` takes the commands from.
    fn drawn_app() -> VectorcraftApp {
        let mut app = crate::testing::windowed(app());
        let ctx = app.ui_ctx.clone().unwrap();
        crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
        app
    }

    fn views(app: &VectorcraftApp) -> [bool; 6] {
        let mut view = app.ui.view.clone();
        VIEW_OPTIONS.each_ref().map(|row| *(row.view)(&mut view))
    }

    fn active_set(app: &VectorcraftApp) -> &str {
        app.ui.shortcut_sets.active_name(&BUILTINS)
    }

    /// Each View switch a workspace sets is in use there alone: the shared value comes back in a workspace that does not
    /// set it, and Follow brings it back at once.
    #[test]
    fn a_workspace_with_view_switches_leaves_the_shared_ones() {
        for (at, row) in VIEW_OPTIONS.iter().enumerate() {
            let mut app = app();
            let shared = views(&app);
            save_as(&mut app.ui, "Mine").unwrap();
            set(&mut app, &json!({ (row.key): !shared[at] })).unwrap();
            let mut own = shared;
            own[at] = !shared[at];
            assert_eq!(views(&app), own, "{}", row.key);
            switch(&mut app, ESSENTIALS).unwrap();
            assert_eq!(views(&app), shared, "{}: Essentials", row.key);
            switch(&mut app, "Mine").unwrap();
            assert_eq!(views(&app), own, "{}: switched back", row.key);
            set(&mut app, &json!({ (row.key): null })).unwrap();
            assert_eq!((views(&app), listed(&app.ui)), (shared, json!({})), "{}: Follow", row.key);
        }
    }

    /// A switch toggled from the View menu while the workspace sets it changes that workspace until Reset, and one it does
    /// not set changes every workspace, as before.
    #[test]
    fn a_view_switch_toggled_in_a_workspace_that_sets_it_stays_there() {
        let mut app = app();
        assert!(app.ui.view.smart_guides && !app.ui.view.snap_to_grid);
        save_as(&mut app.ui, "Mine").unwrap();
        set(&mut app, &json!({"snapToGrid": true})).unwrap();
        app.run("view.snapToGrid", json!({})).unwrap();
        app.run("view.smartGuides", json!({})).unwrap();
        assert_eq!(listed(&app.ui), json!({"snapToGrid": false}));
        switch(&mut app, ESSENTIALS).unwrap();
        app.run("view.snapToGrid", json!({})).unwrap();
        assert!(app.ui.view.snap_to_grid && !app.ui.view.smart_guides);
        switch(&mut app, "Mine").unwrap();
        assert!(!app.ui.view.snap_to_grid && !app.ui.view.smart_guides);
        reset(&mut app);
        assert!(app.ui.view.snap_to_grid, "Reset brings the saved value back");
        assert_eq!(listed(&app.ui), json!({"snapToGrid": true}));
    }

    /// The options are saved with the workspace and the shared values with the interface, so both are there after a
    /// restart; a workspace saved without options sets none.
    #[test]
    fn workspace_options_and_the_shared_values_survive_a_restart() {
        let mut app = app();
        save_as(&mut app.ui, "Mine").unwrap();
        let all = json!({"general": "millimeters", "keyboardIncrement": 5.0, "grid": true, "smartGuides": false, "shortcutSet": PRESETS[1]});
        set(&mut app, &all).unwrap();
        assert_eq!((listed(&app.ui), app.session.keyboard_increment()), (all.clone(), 5.0));
        let id = find(&app.ui, "Mine").unwrap().id.clone();
        let saved = serde_json::to_value(crate::settings::from_app(&app).ui).unwrap();
        assert_eq!(saved.get("shared_options"), None);
        assert_eq!(saved.get("shortcut_set_pending"), None);
        assert_eq!(
            saved["workspaces"]["records"][id.as_str()]["options"],
            json!({"keyboardIncrement": 5.0, "grid": true, "smartGuides": false, "shortcutSet": PRESETS[1]})
        );
        let mut later = self::app();
        let restored = serde_json::from_value::<UiState>(saved.clone()).unwrap().sanitized();
        assert_eq!(
            (restored.shared_options.grid, restored.shared_options.smart_guides, restored.shortcut_set_pending),
            (Some(false), Some(true), true)
        );
        *later.ui = restored.clone().sanitized();
        assert_eq!(*later.ui, restored);
        assert_eq!(later.ui.shared_options, restored.shared_options);
        assert_eq!(later.ui.shortcut_set_pending, restored.shortcut_set_pending);
        super::super::sync_options(&mut later);
        assert_eq!((listed(&later.ui), later.session.keyboard_increment(), active_set(&later)), (all, 5.0, PRESETS[1]));
        let live = later.ui.clone().sanitized();
        assert_eq!((current(&live), &live.shared_options, live.shortcut_set_pending), (current(&later.ui), &later.ui.shared_options, false));
        assert_eq!(later.session.general_unit(), Unit::Millimeters);
        switch(&mut later, ESSENTIALS).unwrap();
        assert!(!later.ui.view.grid && later.ui.view.smart_guides);
        assert_eq!((active_set(&later), later.session.keyboard_increment()), (PRESETS[0], later.session.prefs.keyboard_increment));
        assert_eq!(later.session.general_unit(), Unit::Points);
        assert!(later.ui.shared_options.is_empty(), "{:?}", later.ui.shared_options);
        let mut old = saved["workspaces"]["records"][id.as_str()].clone();
        assert!(old.as_object_mut().unwrap().remove("options").is_some());
        assert!(serde_json::from_value::<WorkspaceRecord>(old).unwrap().options.is_empty());
    }

    /// Independent saves keep both a workspace's Show Grid override and a change to the shared Show Grid setting.
    #[test]
    fn a_saved_view_switch_keeps_the_workspaces_value() {
        let mut app = app();
        save_as(&mut app.ui, "Mine").unwrap();
        let mut other = self::app();
        *other.ui = crate::settings::from_app(&app).ui.sanitized();
        set(&mut app, &json!({"grid": false, "snapToGrid": true})).unwrap();
        app.run("view.snapToGrid", json!({})).unwrap();
        let mut ui = crate::settings::from_app(&app).ui;
        assert_eq!((ui.workspace_options.grid, ui.view.grid), (Some(false), false));
        assert_eq!(ui.workspace_options.snap_to_grid, Some(false));
        other.run("view.grid", json!({})).unwrap();
        let shared = crate::settings::from_app(&other).ui;
        assert_eq!((shared.workspace_options.grid, shared.view.grid), (None, true));
        ui.view = shared.view;
        *app.ui = ui.sanitized();
        assert_eq!((app.ui.view.grid, shared_switch(&app.ui, "grid"), listed(&app.ui)), (false, true, json!({"grid": false, "snapToGrid": false})));
        reset(&mut app);
        assert_eq!((app.ui.view.grid, app.ui.view.snap_to_grid), (false, true));
        switch(&mut app, ESSENTIALS).unwrap();
        assert_eq!((app.ui.view.grid, app.ui.view.snap_to_grid), (true, false));
    }

    /// Preferences shows and sets the shared Smart Guides and Snap to Grid, and Reset Preferences sets them back, while
    /// the workspace keeps its own.
    #[test]
    fn preferences_sets_the_shared_switches() {
        let mut app = app();
        set(&mut app, &json!({"smartGuides": false})).unwrap();
        assert!(shared_switch(&app.ui, "smartGuides") && !shared_switch(&app.ui, "snapToGrid"));
        set_shared_switch(&mut app.ui, "smartGuides", false);
        set_shared_switch(&mut app.ui, "snapToGrid", true);
        assert!(app.ui.view.snap_to_grid, "one the workspace does not set");
        set(&mut app, &json!({"smartGuides": null})).unwrap();
        assert!(!app.ui.view.smart_guides, "the shared value set meanwhile");
        set(&mut app, &json!({"smartGuides": false})).unwrap();
        app.run("prefs.reset", json!({})).unwrap();
        crate::prefs_dialog::apply_prefs_resets(&mut app);
        assert_eq!((app.ui.view.smart_guides, shared_switch(&app.ui, "smartGuides")), (false, true));
    }

    /// A saved value that its setting does not take reads as following the shared one, and the others are kept.
    #[test]
    fn a_bad_saved_option_follows_the_shared_setting() {
        let read: WorkspaceOptions = serde_json::from_value(json!({
            "keyboardIncrement": -4, "grid": "yes", "smartGuides": null, "snapToGrid": true, "shortcutSet": 7
        }))
        .unwrap();
        assert_eq!(read, WorkspaceOptions { snap_to_grid: Some(true), ..Default::default() });
    }

    /// An unknown key or a value the setting does not take is refused, and the good ones before it are not set either.
    #[test]
    fn set_options_refuses_bad_requests_and_changes_nothing() {
        let mut app = app();
        save_as(&mut app.ui, "Mine").unwrap();
        set(&mut app, &json!({"keyboardIncrement": 2, "grid": true})).unwrap();
        let before = serde_json::to_value(crate::settings::from_app(&app).ui).unwrap();
        for bad in [
            json!({"general": "inches", "zoom": 2}),
            json!({"general": "furlongs"}),
            json!({"general": "inches", "keyboardIncrement": 0}),
            json!({"general": "inches", "keyboardIncrement": "far"}),
            json!({"general": "inches", "snapToGrid": "on"}),
            json!({"general": "inches", "shortcutSet": "Missing"}),
            json!({"general": "inches", "shortcutSet": 1}),
            json!({"general": "inches", "save": "no"}),
            json!([]),
        ] {
            assert!(app.run("window.workspace.setOptions", bad.clone()).is_err(), "{bad}");
            assert_eq!(serde_json::to_value(crate::settings::from_app(&app).ui).unwrap()["workspaces"], before["workspaces"], "{bad}");
            assert_eq!(listed(&app.ui), json!({"keyboardIncrement": 2.0, "grid": true}), "{bad}");
        }
        let answer = app.run("window.workspace.setOptions", json!({"keyboardIncrement": "1 in"})).unwrap();
        assert_eq!(answer, json!({"workspace": "Mine", "options": {"keyboardIncrement": 72.0, "grid": true}}));
        assert_eq!(app.run("window.workspace.list", json!({})).unwrap()["options"], answer["options"]);
    }

    #[test]
    fn saving_one_option_leaves_another_temporary_until_reset() {
        let mut app = app();
        save_as(&mut app.ui, "Mine").unwrap();
        app.run(SET_OPTIONS, json!({"grid": false})).unwrap();
        app.run(SET_OPTIONS, json!({"grid": true, "save": false})).unwrap();
        app.run(SET_OPTIONS, json!({"keyboardIncrement": 8})).unwrap();
        assert_eq!(listed(&app.ui), json!({"grid": true, "keyboardIncrement": 8.0}));
        assert_eq!(app.run("window.workspace.reset", json!({})).unwrap(), json!({"workspace": "Mine"}));
        assert_eq!(listed(&app.ui), json!({"grid": false, "keyboardIncrement": 8.0}));
        assert_eq!((app.ui.view.grid, app.session.keyboard_increment()), (false, 8.0));
    }

    /// Options set in a built-in workspace stay with it until Reset drops them.
    #[test]
    fn reset_drops_options_set_in_a_built_in_workspace() {
        let mut app = app();
        set(&mut app, &json!({"grid": true, "keyboardIncrement": 9, "shortcutSet": PRESETS[1]})).unwrap();
        switch(&mut app, "Painting").unwrap();
        assert!(listed(&app.ui) == json!({}) && !app.ui.view.grid);
        switch(&mut app, ESSENTIALS).unwrap();
        assert_eq!((app.ui.view.grid, app.session.keyboard_increment(), active_set(&app)), (true, 9.0, PRESETS[1]));
        reset(&mut app);
        assert_eq!((app.ui.view.grid, active_set(&app), listed(&app.ui)), (false, PRESETS[0], json!({})));
        assert_eq!(app.session.keyboard_increment(), app.session.prefs.keyboard_increment);
    }

    /// The keys of a workspace's shortcut set work in it, a set chosen there is that workspace's, and the set of the
    /// others is in use again after a switch.
    #[test]
    fn a_workspaces_shortcut_set_is_in_use_only_there() {
        let mut app = drawn_app();
        app.ui.shortcut_sets.save_as("Drawing", Overrides::new(), &BUILTINS).unwrap();
        app.run("shortcuts.set", json!({"id": "object.group", "shortcut": "Cmd+Alt+Shift+F10", "force": true})).unwrap();
        let drawing = app.shortcut_overrides.clone();
        app.run("shortcuts.preset", json!({"name": PRESETS[0]})).unwrap();
        let shared = app.shortcut_overrides.clone();
        assert_ne!(drawing, shared);
        save_as(&mut app.ui, "Mine").unwrap();
        set(&mut app, &json!({"shortcutSet": "Drawing"})).unwrap();
        assert_eq!((active_set(&app), &app.shortcut_overrides), ("Drawing", &drawing));
        app.run("shortcuts.preset", json!({"name": PRESETS[1]})).unwrap();
        assert_eq!(listed(&app.ui), json!({"shortcutSet": PRESETS[1]}));
        switch(&mut app, ESSENTIALS).unwrap();
        assert_eq!((active_set(&app), &app.shortcut_overrides), (PRESETS[0], &shared));
        switch(&mut app, "Mine").unwrap();
        assert_eq!(active_set(&app), PRESETS[1]);
        reset(&mut app);
        assert_eq!((active_set(&app), &app.shortcut_overrides), ("Drawing", &drawing));
    }

    /// A window adopting settings uses the saved keys even when the workspace and shared sets have the same name.
    #[test]
    fn adopted_settings_refresh_the_shortcut_set_in_use() {
        let mut other = drawn_app();
        other.ui.shortcut_sets.save_as("Shared", Overrides::new(), &BUILTINS).unwrap();
        other.run("shortcuts.set", json!({"id": "object.group", "shortcut": "Cmd+Alt+Shift+F10", "force": true})).unwrap();
        set(&mut other, &json!({"shortcutSet": "Shared"})).unwrap();
        let mut running = app();
        running.run("shortcuts.preset", json!({"name": PRESETS[0]})).unwrap();
        assert_ne!(running.shortcut_overrides, other.shortcut_overrides);
        *running.ui = crate::settings::from_app(&other).ui.sanitized();
        super::super::sync_options(&mut running);
        assert_eq!((active_set(&running), &running.shortcut_overrides), ("Shared", &other.shortcut_overrides));
    }

    /// While no set has the name a workspace gives, the shared set stays in use and the name is kept. A shared set
    /// deleted meanwhile leaves the default one.
    #[test]
    fn a_missing_shortcut_set_leaves_the_shared_one_in_use() {
        let mut app = app();
        app.ui.shortcut_sets.save_as("Shared", Overrides::new(), &BUILTINS).unwrap();
        app.ui.shortcut_sets.save_as("Gone", Overrides::new(), &BUILTINS).unwrap();
        app.ui.shortcut_sets.select("Shared", &BUILTINS).unwrap();
        save_as(&mut app.ui, "Mine").unwrap();
        set(&mut app, &json!({"shortcutSet": "Gone"})).unwrap();
        switch(&mut app, ESSENTIALS).unwrap();
        app.ui.shortcut_sets.delete("Gone", &BUILTINS).unwrap();
        assert_eq!(app.run("window.workspace", json!({"name": "Mine"})).unwrap(), json!({"workspace": "Mine", "missingShortcutSet": "Gone"}));
        assert_eq!((active_set(&app), listed(&app.ui)), ("Shared", json!({"shortcutSet": "Gone"})));
        assert_eq!(app.ui.status, "Shortcut set “Gone” is missing. The shared set is in use.");
        let list = app.run("window.workspace.list", json!({})).unwrap();
        assert_eq!((&list["options"], &list["missingShortcutSet"]), (&json!({"shortcutSet": "Gone"}), &json!("Gone")));
        assert_eq!(
            app.run("window.workspace.setOptions", json!({})).unwrap(),
            json!({"workspace": "Mine", "options": {"shortcutSet": "Gone"}, "missingShortcutSet": "Gone"})
        );
        assert_eq!(app.run("shortcuts.preset", json!({"name": "Shared"})).unwrap_err(), format!("unknown preset (one of {})", PRESETS.join(", ")));
        app.run("shortcuts.preset", json!({"name": PRESETS[1]})).unwrap();
        assert_eq!(listed(&app.ui), json!({"shortcutSet": PRESETS[1]}), "a set chosen here is this workspace's");
        assert_eq!(app.run("window.workspace.list", json!({})).unwrap().get("missingShortcutSet"), None);
        assert_eq!(app.run("window.workspace.reset", json!({})).unwrap(), json!({"workspace": "Mine", "missingShortcutSet": "Gone"}));
        assert_eq!(app.ui.status, "Shortcut set “Gone” is missing. The shared set is in use.");
        switch(&mut app, ESSENTIALS).unwrap();
        assert_eq!(active_set(&app), "Shared");
        set(&mut app, &json!({"shortcutSet": PRESETS[1]})).unwrap();
        app.ui.shortcut_sets.delete("Shared", &BUILTINS).unwrap();
        let saved = crate::settings::from_app(&app).ui;
        assert_eq!(saved.shortcut_sets.active_name(&BUILTINS), PRESETS[0]);
        set(&mut app, &json!({"shortcutSet": null})).unwrap();
        assert_eq!(active_set(&app), PRESETS[0]);
    }

    /// Choosing the shared set explicitly replaces a missing set, including after choosing another preset.
    #[test]
    fn choosing_the_shared_shortcut_set_replaces_a_missing_set() {
        let mut app = app();
        app.ui.shortcut_sets.save_as("Missing", Overrides::new(), &BUILTINS).unwrap();
        app.run("shortcuts.preset", json!({"name": PRESETS[0]})).unwrap();
        save_as(&mut app.ui, "Mine").unwrap();
        set(&mut app, &json!({"shortcutSet": "Missing"})).unwrap();
        switch(&mut app, ESSENTIALS).unwrap();
        app.ui.shortcut_sets.delete("Missing", &BUILTINS).unwrap();
        switch(&mut app, "Mine").unwrap();
        for choices in [
            &[("shortcuts.preset", PRESETS[0])][..],
            &[("shortcuts.preset", PRESETS[1]), ("shortcuts.preset", PRESETS[0])],
            &[("shortcuts.reset", PRESETS[0])],
        ] {
            assert_eq!(reset(&mut app), "Mine");
            assert_eq!(missing_shortcut_set(&app.ui).as_deref(), Some("Missing"));
            assert_eq!(active_set(&app), PRESETS[0]);
            for &(command, name) in choices {
                let params = if command == "shortcuts.reset" { json!({}) } else { json!({"name": name}) };
                assert_eq!(app.run(command, params).unwrap(), Value::Null);
                assert_eq!(active_set(&app), name);
                assert_eq!(listed(&app.ui), json!({"shortcutSet": name}));
            }
            let after = app.run("window.workspace.list", json!({})).unwrap();
            assert_eq!(after["options"], json!({"shortcutSet": PRESETS[0]}));
            assert_eq!(after.get("missingShortcutSet"), None);
        }
    }

    /// A set renamed in Keyboard Shortcuts keeps its workspaces, those saved, those left with changes and the current
    /// one, and a set only deleted or added renames none.
    #[test]
    fn a_renamed_shortcut_set_keeps_its_workspaces() {
        let mut app = app();
        app.ui.shortcut_sets.save_as("Old", Overrides::new(), &BUILTINS).unwrap();
        app.ui.shortcut_sets.select(PRESETS[0], &BUILTINS).unwrap();
        save_as(&mut app.ui, "Mine").unwrap();
        set(&mut app, &json!({"shortcutSet": "Old"})).unwrap();
        switch(&mut app, ESSENTIALS).unwrap();
        set(&mut app, &json!({"shortcutSet": "Old"})).unwrap();
        let before = app.ui.shortcut_sets.names(&BUILTINS);
        app.ui.shortcut_sets.rename("Old", "New", &BUILTINS).unwrap();
        follow_renamed_set(&mut app.ui, &before);
        assert_eq!((active_set(&app), listed(&app.ui)), ("New", json!({"shortcutSet": "New"})));
        switch(&mut app, "Mine").unwrap();
        assert_eq!(active_set(&app), "New", "as it was left");
        reset(&mut app);
        assert_eq!(active_set(&app), "New", "as saved");
        switch(&mut app, "Painting").unwrap();
        let before = app.ui.shortcut_sets.names(&BUILTINS);
        app.ui.shortcut_sets.delete("New", &BUILTINS).unwrap();
        follow_renamed_set(&mut app.ui, &before);
        switch(&mut app, "Mine").unwrap();
        assert_eq!((active_set(&app), listed(&app.ui)), (PRESETS[0], json!({"shortcutSet": "New"})));
    }

    /// Keyboard Shortcuts edits the set in use: it refuses another set, and a workspace switch while it is open puts its
    /// set in use once the dialog closes.
    #[test]
    fn a_shortcut_set_waits_for_keyboard_shortcuts_to_close() {
        let mut app = app();
        app.ui.shortcut_sets.save_as("Other", Overrides::new(), &BUILTINS).unwrap();
        app.run("shortcuts.preset", json!({"name": PRESETS[0]})).unwrap();
        save_as(&mut app.ui, "Mine").unwrap();
        set(&mut app, &json!({"shortcutSet": PRESETS[1]})).unwrap();
        switch(&mut app, ESSENTIALS).unwrap();
        set(&mut app, &json!({"shortcutSet": "Other"})).unwrap();
        shortcut_editor::open(&mut app);
        assert!(set(&mut app, &json!({"grid": true, "shortcutSet": PRESETS[1]})).is_err());
        assert!(!app.ui.view.grid);
        set(&mut app, &json!({"grid": true})).unwrap();
        switch(&mut app, "Mine").unwrap();
        assert_eq!((active_set(&app), listed(&app.ui)), ("Other", json!({"shortcutSet": PRESETS[1]})));
        let saved = crate::settings::from_app(&app).ui;
        assert_eq!(saved.workspace_options.shortcut_set.as_deref(), Some(PRESETS[1]));
        assert_eq!(saved.shortcut_sets.active_name(&BUILTINS), PRESETS[0]);
        assert_eq!((saved.shared_options, saved.shortcut_set_pending), (WorkspaceOptions::default(), false));
        app.shortcuts_dialog = None;
        super::super::sync_options(&mut app);
        assert_eq!((active_set(&app), app.ui.shortcut_set_pending), (PRESETS[1], false));
    }

    /// Switch Units and a unit picked on a ruler or in Properties change the workspace's General unit while it sets one,
    /// with no undo step in the document, and the document's units otherwise.
    #[test]
    fn a_picked_unit_changes_the_general_unit_in_use() {
        let mut app = app();
        app.run("file.new", json!({"width": 100, "height": 100, "units": "Points"})).unwrap();
        let document = |app: &VectorcraftApp| {
            let state = app.session.active().unwrap();
            (state.doc.units, state.history.undo.len())
        };
        let opening = document(&app);
        set(&mut app, &json!({"general": "yards"})).unwrap();
        pick_general_unit(&mut app, Unit::Feet).unwrap();
        assert_eq!((app.session.general_unit(), document(&app)), (Unit::Feet, opening));
        save_as(&mut app.ui, "Mine").unwrap();
        pick_general_unit(&mut app, Unit::Meters).unwrap();
        reset(&mut app);
        assert_eq!(app.session.general_unit(), Unit::Feet, "Reset brings the saved unit back");
        let last = Unit::ALL[Unit::ALL.len() - 1];
        set(&mut app, &json!({ "general": last.key() })).unwrap();
        assert_eq!(app.run("document.switchUnits", json!({})).unwrap(), json!({"units": Unit::ALL[0].label()}));
        assert_eq!((app.session.general_unit(), document(&app)), (Unit::ALL[0], opening));
        set(&mut app, &json!({"general": null})).unwrap();
        pick_general_unit(&mut app, Unit::Inches).unwrap();
        assert_eq!(document(&app), (Unit::Inches, opening.1 + 1));
        app.run("document.switchUnits", json!({})).unwrap();
        assert_ne!(document(&app).0, Unit::Inches);
        assert_eq!(listed(&app.ui), json!({}));
    }

    /// The increment typed in Properties is the workspace's while it sets one, else the preference.
    #[test]
    fn a_picked_keyboard_increment_changes_the_one_in_use() {
        let mut app = app();
        pick_keyboard_increment(&mut app, 4.0).unwrap();
        set(&mut app, &json!({"keyboardIncrement": 6})).unwrap();
        pick_keyboard_increment(&mut app, 7.0).unwrap();
        assert_eq!((app.session.keyboard_increment(), app.session.prefs.keyboard_increment), (7.0, 4.0));
    }
}
