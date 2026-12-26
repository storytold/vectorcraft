//! Window → Workspace: saved panel/bar layouts (Essentials, Essentials Classic, Painting, …),
//! Reset, New Workspace…, Manage Workspaces…. A workspace is a panel layout kept by the
//! framework's [`WorkspaceSet`] plus a [`WorkspaceRecord`] of the bar flags the layout does not
//! hold; UI brightness and everything else is untouched when switching.
//!
//! A workspace remembers the changes made in it: switching to another one keeps the layout and
//! flags as they were left, switching back brings them back, and Reset <name> returns to the
//! workspace as saved. New Workspace… with the name of a user workspace saves the current layout
//! as it.
//!
//! A workspace may also set its own Stroke and Type units (Workspace Options…),
//! used in place of Preferences ▸ Units while it is current: type sizes can show in millimeters in
//! one workspace and in points in another.
//!
//! Every `key` below is a workspace name (any case) or its id.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use craft::behavior::dock::{NamedWorkspace, Workspace as DockWorkspace, WorkspaceChrome, WorkspaceError, WorkspaceKeeps, WorkspaceSet};
use craft::host::{FileFilter, PickRequest, Picked};
use craft::keymap::CommandRef;
use craft::ui::dialog::{DialogResult, dialog_id};
use craft::ui::patterns::dock::{HostedNewWorkspace, NewWorkspace, WorkspaceSwitcher};
use craft::ui::patterns::form_dialogs::{ActionEnabled, HostedListManager, ListManagerAction, ListManagerChoice, ListManagerEntry};
use craft::ui::pickers::SelectLook;
use craft::ui::rails::LastUsed;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vectorcraft_engine::script::workspaces::{ScriptWorkspaces, WorkspaceCall, WorkspaceChange};
use vectorcraft_engine::units::{Measure, UnitOverrides};

use crate::VectorcraftApp;
use crate::edit_toolbar;
use crate::file_asks::{self, Owner};
use crate::io::save::{WriteContext, write_named_in};
use crate::layout_migration::Outcome;
use crate::state::{CustomToolbar, DockTab, UiState};

/// The most workspaces whose changes are remembered; the oldest go first.
const MAX_REMEMBERED: usize = 64;

/// What a workspace keeps beside its panel layout: the bars and their options. The layout itself
/// (panel places, Tools visibility, torn-off strips) lives in [`WorkspaceSet`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WorkspaceRecord {
    pub control_bar: bool,
    /// The Control bar is docked to the bottom of the window (built-in workspaces, and workspaces
    /// saved without this field: the top).
    pub control_bar_bottom: bool,
    /// The Control bar floats at `control_bar_float_pos` (built-in workspaces, and workspaces saved
    /// without this field: docked at the edge `control_bar_bottom` names).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub control_bar_floating: bool,
    /// Where the Control bar floats, or last floated (built-in workspaces: none, the first position).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub control_bar_float_pos: Option<[f32; 2]>,
    /// The groups of the Control bar's options its panel menu has off (built-in workspaces, and
    /// workspaces saved without this field: none).
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty", deserialize_with = "crate::chrome::read_hidden_groups")]
    pub control_bar_hidden_groups: BTreeSet<String>,
    pub rulers: bool,
    /// Compact main Tools spacing (built-in and older workspaces: regular).
    pub toolbar_compact: bool,
    pub toolbar_advanced: bool,
    pub task_bar: bool,
    /// The Contextual Task Bar's actions and chips its Bar Actions has off (built-in workspaces, and
    /// workspaces saved without this field: none).
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty", deserialize_with = "crate::canvas::read_hidden_task_bar_actions")]
    pub task_bar_hidden_actions: BTreeSet<String>,
    pub status_bar: bool,
    pub help_bar: bool,
    /// Whether the Document Bar shows (built-in workspaces, and workspaces saved without this field: none, which is on
    /// in Touch and off elsewhere, [`document_bar_on`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document_bar: Option<bool>,
    /// Tabs closed together by a panel shortcut.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub docking_hidden_groups: Vec<Vec<String>>,
    /// The panel open from a column collapsed to icons (built-in workspaces: the panel the
    /// workspace is for; workspaces saved without this field: none).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_panel: Option<String>,
    /// The tool each flyout group of the main Tools shows (built-in workspaces: the first).
    pub tools_last_used: LastUsed<String>,
    /// The toolbars made with New Toolbar in this workspace (built-in workspaces: none).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub toolbars: Vec<CustomToolbar>,
    /// The Stroke and Type units used in place of Preferences ▸ Units while the
    /// workspace is current (Workspace Options…; built-in workspaces, and workspaces saved without
    /// this field: none, so every unit follows Preferences).
    #[serde(skip_serializing_if = "UnitOverrides::is_empty")]
    pub units: UnitOverrides,
}

impl Default for WorkspaceRecord {
    fn default() -> Self {
        Self {
            control_bar: false,
            control_bar_bottom: false,
            control_bar_floating: false,
            control_bar_float_pos: None,
            control_bar_hidden_groups: BTreeSet::new(),
            rulers: false,
            toolbar_compact: false,
            toolbar_advanced: false,
            task_bar: true,
            task_bar_hidden_actions: BTreeSet::new(),
            status_bar: true,
            help_bar: true,
            document_bar: None,
            docking_hidden_groups: Vec::new(),
            open_panel: None,
            tools_last_used: LastUsed::default(),
            toolbars: Vec::new(),
            units: UnitOverrides::default(),
        }
    }
}

/// The workspaces of a [`UiState`]: the framework's set (layouts, current workspace) and the
/// [`WorkspaceRecord`] kept for each workspace beside it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspaces {
    /// Built-in and saved workspaces with their layouts, and the current one.
    pub set: WorkspaceSet<String>,
    /// The record each saved workspace was saved with, by id; a built-in's comes from [`builtins`].
    pub records: BTreeMap<String, WorkspaceRecord>,
    /// The record each workspace was left with, by id, beside the layout `set.edited` keeps.
    pub edited: BTreeMap<String, WorkspaceRecord>,
    /// The ids in `edited`, the one left longest ago first.
    pub edit_order: Vec<String>,
}

impl Default for Workspaces {
    fn default() -> Self {
        let mut set = WorkspaceSet::new(builtin_set());
        set.current = ESSENTIALS_ID.into();
        Self { set, records: BTreeMap::new(), edited: BTreeMap::new(), edit_order: Vec::new() }
    }
}

impl Workspaces {
    /// Make a state read from a file consistent: the built-ins (code, not stored) are supplied
    /// again, only workspaces that exist keep records and remembered changes, no more than
    /// [`MAX_REMEMBERED`] are remembered, and an unknown current workspace becomes Essentials.
    pub fn sanitize(&mut self) {
        self.set.builtin = builtin_set();
        if self.set.find(&self.set.current).is_none() {
            self.set.current = ESSENTIALS_ID.into();
        }
        let set = &self.set;
        self.records.retain(|id, _| set.saved.iter().any(|w| w.id == *id));
        let mut seen = BTreeSet::new();
        self.edit_order.retain(|id| set.find(id).is_some() && seen.insert(id.clone()));
        let order = &self.edit_order;
        self.edited.retain(|id, _| order.contains(id));
        self.set.edited.retain(|id, _| order.contains(id));
        self.trim();
    }

    /// Forget the changes of the oldest workspaces beyond the cap.
    fn trim(&mut self) {
        while self.edit_order.len() > MAX_REMEMBERED {
            let oldest = self.edit_order.remove(0);
            self.edited.remove(&oldest);
            self.set.edited.remove(&oldest);
        }
    }

    /// Forget the record `id` was left with.
    fn forget(&mut self, id: &str) {
        self.edited.remove(id);
        self.edit_order.retain(|x| x != id);
    }

    /// Remember `record` as how `id` was left, as the newest.
    fn remember(&mut self, id: &str, record: WorkspaceRecord) {
        self.edited.insert(id.to_string(), record);
        self.edit_order.retain(|x| x != id);
        self.edit_order.push(id.to_string());
        self.trim();
    }

    /// Read the workspaces of a file saved before [`WorkspaceSet`]: `saved` holds the keys
    /// `workspace` (the current name), `custom_workspaces` and `workspace_changes`. A saved name
    /// that is a built-in's is refused and reported; a remembered layout whose name no workspace
    /// has is dropped, and one per workspace is kept whatever the case.
    pub(crate) fn from_legacy(saved: &Value, order: &[DockTab]) -> (Workspaces, Outcome) {
        let mut out = Workspaces::default();
        let mut outcome = Outcome { intact: true, converted: false };
        let list = |key: &str| saved.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
        let name_of = |v: &Value| v.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
        let read = |v: &Value, outcome: &mut Outcome| -> (WorkspaceRecord, Option<DockWorkspace<String>>) {
            let mut record = serde_json::from_value::<WorkspaceRecord>(v.clone()).unwrap_or_else(|_| {
                outcome.intact = false;
                WorkspaceRecord::default()
            });
            crate::layout_migration::assign_toolbar_ids(&mut record.toolbars);
            let (layout, converted) = crate::layout_migration::legacy_layout(v, order);
            *outcome = outcome.and(converted);
            // A record with nothing to convert keeps no layout of its own.
            (record, converted.converted.then_some(layout))
        };
        for v in list("custom_workspaces") {
            let (record, layout) = read(v, &mut outcome);
            let layout = layout.unwrap_or_else(|| crate::panel_docking::default_workspace(&[]));
            match out.set.save(&name_of(v), layout, chrome_of(&record), WorkspaceKeeps::NONE) {
                Ok(id) => {
                    out.records.insert(id, record);
                }
                Err(_) => outcome.intact = false,
            }
        }
        for v in list("workspace_changes") {
            let Some((id, own)) = resolve(&out.set, &name_of(v)).map(|w| (w.id.clone(), w.layout.clone())) else { continue };
            if out.edited.contains_key(&id) {
                continue;
            }
            let (record, layout) = read(v, &mut outcome);
            out.set.edited.insert(id.clone(), layout.unwrap_or(own));
            out.remember(&id, record);
        }
        let current = saved.get("workspace").and_then(Value::as_str).and_then(|n| resolve(&out.set, n)).map(|w| w.id.clone());
        out.set.current = current.unwrap_or_else(|| ESSENTIALS_ID.into());
        (out, outcome)
    }
}

pub const ESSENTIALS: &str = "Essentials";
/// Touch workspace (Window → Workspace → Touch; Preferences › Devices › Enable Touch Workspace).
pub const TOUCH: &str = "Touch";
/// The id of [`ESSENTIALS`].
const ESSENTIALS_ID: &str = "essentials";

/// A built-in workspace: its name, the panels it brings to the front of their groups, the number
/// of columns its Tools panel lays the tools out in, and its record.
pub struct Builtin {
    pub name: &'static str,
    pub fronts: &'static [&'static str],
    pub tools_steps: u16,
    pub record: WorkspaceRecord,
}

impl Builtin {
    /// The workspace with its Tools panel in two columns (Window › Toolbars › Double Column on).
    fn double_tools(mut self) -> Self {
        self.tools_steps = 2;
        self
    }
}

/// The id of a built-in workspace: its lower-case name with dashes.
fn builtin_id(name: &str) -> String {
    name.to_lowercase().replace(' ', "-")
}

/// Built-in workspaces, in menu order (Essentials first).
pub fn builtins() -> Vec<Builtin> {
    let w = |name: &'static str, fronts: &'static [&'static str], f: &dyn Fn(&mut WorkspaceRecord)| {
        let mut record = WorkspaceRecord::default();
        f(&mut record);
        Builtin { name, fronts, tools_steps: 1, record }
    };
    vec![
        w(ESSENTIALS, &[], &|_| {}),
        w("Essentials Classic", &["color"], &|x| {
            x.control_bar = true;
            x.toolbar_advanced = true;
            x.task_bar = false;
            x.open_panel = Some("color".into());
        }),
        w("Automation", &["layers", "actions"], &|x| {
            x.control_bar = true;
            x.toolbar_advanced = true;
            x.open_panel = Some("actions".into());
        }),
        w("Layout", &["layers", "align"], &|x| {
            x.control_bar = true;
            x.rulers = true;
            x.toolbar_advanced = true;
            x.open_panel = Some("align".into());
        }),
        w("Painting", &["brushes"], &|x| {
            x.control_bar = true;
            x.toolbar_advanced = true;
            x.open_panel = Some("brushes".into());
        })
        .double_tools(),
        w("Printing and Proofing", &["info"], &|x| {
            x.control_bar = true;
            x.rulers = true;
            x.toolbar_advanced = true;
            x.open_panel = Some("info".into());
        }),
        w("Tracing", &["layers"], &|x| {
            x.control_bar = true;
            x.toolbar_advanced = true;
            x.task_bar = false;
        }),
        w("Typography", &["character"], &|x| {
            x.control_bar = true;
            x.rulers = true;
            x.toolbar_advanced = true;
            x.open_panel = Some("character".into());
        }),
        w("Web", &["symbols"], &|x| {
            x.control_bar = true;
            x.rulers = true;
            x.toolbar_advanced = true;
            x.open_panel = Some("symbols".into());
        }),
        w(TOUCH, &["align"], &|x| {
            x.control_bar = true;
            x.toolbar_advanced = true;
            x.task_bar = true;
            x.open_panel = Some("align".into());
        }),
    ]
}

/// The built-ins as the framework's named workspaces.
fn builtin_set() -> Vec<NamedWorkspace<String>> {
    builtins()
        .into_iter()
        .map(|b| NamedWorkspace::new(builtin_id(b.name), b.name, crate::panel_docking::builtin_workspace(b.fronts, b.tools_steps)))
        .collect()
}

/// The chrome the set stores beside a layout, from `record`. Never read back: the record is the truth.
fn chrome_of(record: &WorkspaceRecord) -> WorkspaceChrome {
    let mut chrome = WorkspaceChrome::default();
    chrome.options_bar = record.control_bar;
    chrome.status_bar = record.status_bar;
    chrome
}

/// Whether [`sync_touch_workspace`] with `touch_screen` switches to the Touch workspace.
pub fn enters_touch(app: &VectorcraftApp, touch_screen: bool) -> bool {
    app.session.prefs.touch_workspace && touch_screen && !is_current(&app.ui, TOUCH)
}

/// Whether the current workspace was saved with the Contextual Task Bar on.
pub(crate) fn saved_task_bar(ui: &UiState) -> bool {
    saved_record(&ui.workspaces, &ui.workspaces.set.current).task_bar
}

/// Whether Window › Document Bar is on: as it was set in the current workspace, else on in Touch and off elsewhere.
pub(crate) fn document_bar_on(ui: &UiState) -> bool {
    ui.document_bar.unwrap_or_else(|| is_current(ui, TOUCH))
}

/// Preferences › Devices › Enable Touch Workspace (#394): on, a touch screen switches to the Touch
/// workspace; off, or when no touch screen is reported, the workspace before that switch is
/// restored if Touch was entered automatically. Each switch keeps the layout it leaves and brings
/// back the one it returns to as it was left, as Window › Workspace does.
pub fn sync_touch_workspace(app: &mut VectorcraftApp, touch_screen: bool) {
    // A pending `prefs.reset` applies to the workspace it was run in.
    crate::prefs_dialog::apply_prefs_resets(app);
    let auto = app.session.prefs.touch_workspace && touch_screen;
    if auto {
        if !is_current(&app.ui, TOUCH) {
            if app.ui.touch_workspace_restore.is_none() {
                app.ui.touch_workspace_restore = Some(current_name(&app.ui).to_string());
            }
            // Touch is built in, so the switch finds it.
            let _ = switch(app, TOUCH);
        }
    } else if app.ui.touch_workspace_restore.is_some() && is_current(&app.ui, TOUCH) {
        let back = app.ui.touch_workspace_restore.take().filter(|n| find(&app.ui, n).is_some()).unwrap_or_else(|| ESSENTIALS.to_string());
        // `back` names a workspace that exists (or Essentials), so the switch finds it.
        let _ = switch(app, &back);
    } else if !auto {
        app.ui.touch_workspace_restore = None;
    }
}

/// The workspace `key` names, built-ins first.
fn resolve<'a>(set: &'a WorkspaceSet<String>, key: &str) -> Option<&'a NamedWorkspace<String>> {
    let key = key.trim().to_lowercase();
    set.builtin.iter().chain(&set.saved).find(|w| w.id.to_lowercase() == key || w.name.to_lowercase() == key)
}

/// The workspace `key` names.
pub fn find<'a>(ui: &'a UiState, key: &str) -> Option<&'a NamedWorkspace<String>> {
    resolve(&ui.workspaces.set, key)
}

/// Whether `key` names a built-in workspace.
pub fn is_builtin(ui: &UiState, key: &str) -> bool {
    let key = key.trim().to_lowercase();
    ui.workspaces.set.builtin.iter().any(|w| w.id.to_lowercase() == key || w.name.to_lowercase() == key)
}

/// Whether `key` names the current workspace.
pub fn is_current(ui: &UiState, key: &str) -> bool {
    find(ui, key).is_some_and(|w| w.id == ui.workspaces.set.current)
}

/// The current workspace's name.
pub fn current_name(ui: &UiState) -> &str {
    ui.workspaces.set.current().map_or(ESSENTIALS, |w| w.name.as_str())
}

/// Every workspace name: built-ins then user workspaces.
pub fn names(ui: &UiState) -> Vec<String> {
    ui.workspaces.set.builtin.iter().chain(&ui.workspaces.set.saved).map(|w| w.name.clone()).collect()
}

/// Snapshot the bar flags of `ui` as a workspace record.
pub fn record(ui: &UiState) -> WorkspaceRecord {
    WorkspaceRecord {
        control_bar: ui.control_bar,
        control_bar_bottom: ui.control_bar_bottom,
        control_bar_floating: ui.control_bar_floating,
        control_bar_float_pos: ui.control_bar_float_pos,
        control_bar_hidden_groups: ui.control_bar_hidden_groups.clone(),
        rulers: ui.view.rulers,
        toolbar_compact: ui.toolbar_compact,
        toolbar_advanced: ui.toolbar_advanced,
        task_bar: ui.task_bar,
        task_bar_hidden_actions: ui.task_bar_hidden_actions.clone(),
        status_bar: ui.status_bar,
        help_bar: ui.help_bar,
        document_bar: ui.document_bar,
        docking_hidden_groups: ui.docking_hidden_groups.clone(),
        open_panel: ui.open_panel.clone(),
        tools_last_used: ui.tools_last_used.clone(),
        toolbars: ui.custom_toolbars.clone(),
        units: ui.workspace_units,
    }
}

/// Hand the session the current workspace's units ([`UiState::workspace_units`]), which it uses in
/// place of Preferences ▸ Units. Run after each change of workspace and once per frame.
pub fn sync_units(app: &mut VectorcraftApp) {
    app.session.unit_overrides = app.ui.workspace_units;
}

/// Apply a record's flags and units (brightness, prefs, shortcuts and the panel layout untouched).
fn apply_record(ui: &mut UiState, w: &WorkspaceRecord) {
    ui.control_bar = w.control_bar;
    ui.control_bar_bottom = w.control_bar_bottom;
    ui.control_bar_floating = w.control_bar_floating;
    // A floating workspace floats the bar where it was saved (none: the first position); a docked
    // one without a floating position keeps the one the bar last floated at.
    if w.control_bar_floating || w.control_bar_float_pos.is_some() {
        ui.control_bar_float_pos = w.control_bar_float_pos;
        crate::state::sanitize_toolbar_pos(&mut ui.control_bar_float_pos);
    }
    ui.control_bar_hidden_groups = w.control_bar_hidden_groups.clone();
    ui.view.rulers = w.rulers;
    ui.toolbar_compact = w.toolbar_compact;
    ui.toolbar_advanced = w.toolbar_advanced;
    ui.task_bar = w.task_bar;
    ui.task_bar_hidden_actions = w.task_bar_hidden_actions.clone();
    ui.status_bar = w.status_bar;
    ui.help_bar = w.help_bar;
    ui.document_bar = w.document_bar;
    ui.docking_hidden_groups = w.docking_hidden_groups.clone();
    ui.open_panel = w.open_panel.clone();
    ui.tools_last_used = w.tools_last_used.clone();
    ui.custom_toolbars = w.toolbars.clone();
    ui.workspace_units = w.units;
    crate::custom_toolbars::sanitize(&mut ui.custom_toolbars);
    // The drawer edits a toolbar of the workspace left: it closes.
    if ui.drawer_toolbar.take().is_some() {
        ui.tools_drawer = false;
    }
}

/// The record `id` was saved with (a built-in's, or the user's).
fn saved_record(w: &Workspaces, id: &str) -> WorkspaceRecord {
    w.records.get(id).cloned().or_else(|| builtins().into_iter().find(|b| builtin_id(b.name) == id).map(|b| b.record)).unwrap_or_default()
}

/// The text the user reads for a refused name.
fn refusal(e: WorkspaceError, name: &str) -> String {
    match e {
        WorkspaceError::EmptyName => "workspace name can't be empty".into(),
        WorkspaceError::NameTaken => format!("`{name}` is a built-in workspace; choose another name"),
        WorkspaceError::CurrentCannotBeDeleted => "the current workspace can't be deleted".into(),
        WorkspaceError::UnknownId => format!("no workspace `{name}`"),
        _ => format!("`{name}` is not an available name"),
    }
}

/// Switch to workspace `key` as it was left (its changes since it was saved), else as saved.
pub fn switch(app: &mut VectorcraftApp, key: &str) -> Result<String, String> {
    crate::panel_docking::keeping_artcraft_library_shut(app, false, |app| switch_layout(app, key))
}

fn switch_layout(app: &mut VectorcraftApp, key: &str) -> Result<String, String> {
    let ui = &mut app.ui;
    let (id, name) =
        find(ui, key).map(|w| (w.id.clone(), w.name.clone())).ok_or_else(|| format!("unknown workspace (one of {})", names(ui).join(", ")))?;
    let current = ui.workspaces.set.current.clone();
    let left = record(ui);
    ui.workspaces.remember(&current, left);
    // Keeps the live layout under the old id and replaces it with the target's.
    ui.workspaces.set.select(&id, Arc::make_mut(&mut ui.dock_workspace)).map_err(|e| refusal(e, key))?;
    if id != current {
        ui.workspace_transition = Arc::new(());
    }
    let w = ui.workspaces.edited.get(&id).cloned().unwrap_or_else(|| saved_record(&ui.workspaces, &id));
    apply_record(ui, &w);
    crate::panel_docking::reconcile(&mut ui.dock_workspace);
    close_stale_flyout(ui);
    if id != current {
        crate::panel_docking::end_float_growth(app);
    }
    sync_units(app);
    crate::panel_docking::show_panels(app);
    Ok(name)
}

/// Close the open panel when the layout now in use does not show it from a column collapsed to
/// icons (it was moved, expanded or closed).
fn close_stale_flyout(ui: &mut UiState) {
    if ui.open_panel.as_ref().is_some_and(|panel| !crate::panel_docking::layout_of(ui).opens_in_flyout(panel)) {
        ui.open_panel = None;
    }
}

/// Reset the current workspace to the way it was saved, dropping its changes.
pub fn reset(app: &mut VectorcraftApp) -> String {
    crate::panel_docking::keeping_artcraft_library_shut(app, false, reset_layout)
}

fn reset_layout(app: &mut VectorcraftApp) -> String {
    let ui = &mut app.ui;
    let id = ui.workspaces.set.current.clone();
    // The current workspace is always one the set has (`sanitize`); an unknown one has nothing to reset.
    let _ = ui.workspaces.set.reset(Arc::make_mut(&mut ui.dock_workspace));
    ui.workspaces.forget(&id);
    let w = saved_record(&ui.workspaces, &id);
    // The toolbars made with New Toolbar stay in the workspace they were made in.
    let toolbars = std::mem::take(&mut ui.custom_toolbars);
    apply_record(ui, &w);
    ui.custom_toolbars = toolbars;
    crate::panel_docking::reconcile(&mut ui.dock_workspace);
    close_stale_flyout(ui);
    crate::panel_docking::end_float_growth(app);
    sync_units(app);
    crate::panel_docking::show_panels(app);
    current_name(&app.ui).to_string()
}

/// Set the current workspace's units from `p` (`stroke`, `type`: a unit name, or null to follow
/// Preferences ▸ Units; a key left out keeps its unit). A user workspace also saves
/// them, so Reset keeps them; in a built-in workspace they are a change that Reset drops. An
/// unknown key, a value that is not a string or null, or a unit the preference does not offer is
/// an error, and nothing changes.
pub fn set_units(app: &mut VectorcraftApp, p: &Value) -> Result<UnitOverrides, String> {
    let Some(fields) = p.as_object() else { return Err("params must be an object".into()) };
    let mut units = app.ui.workspace_units;
    for (key, value) in fields {
        let m = match key.as_str() {
            "stroke" => Measure::Stroke,
            "type" => Measure::Type,
            _ => return Err(format!("unknown key `{key}` (one of stroke, type)")),
        };
        let name = match value {
            Value::Null => None,
            Value::String(s) => Some(s.as_str()),
            _ => return Err(format!("`{key}` must be a unit name or null")),
        };
        units.set(m, name).map_err(|e| format!("`{key}`: {e}"))?;
    }
    if units == app.ui.workspace_units {
        return Ok(units);
    }
    app.ui.workspace_units = units;
    let id = app.ui.workspaces.set.current.clone();
    if let Some(saved) = app.ui.workspaces.records.get_mut(&id) {
        saved.units = units;
    }
    // A built-in workspace too: a script's reset would drop its units.
    app.ui.workspace_saves.mark_units(&id);
    sync_units(app);
    Ok(units)
}

/// Keep the toolbars made with New Toolbar, the live units and the Document Bar's setting in the current workspace's
/// changes, and nothing else that its changes do not already hold.
fn keep_toolbars_units_and_document_bar(ui: &mut UiState) {
    let id = ui.workspaces.set.current.clone();
    let toolbars = ui.custom_toolbars.clone();
    let units = ui.workspace_units;
    let document_bar = ui.document_bar;
    let w = &mut ui.workspaces;
    if let Some(left) = w.edited.get_mut(&id) {
        left.toolbars = toolbars;
        left.units = units;
        left.document_bar = document_bar;
        return;
    }
    let saved = saved_record(w, &id);
    if saved.toolbars != toolbars || saved.units != units || saved.document_bar != document_bar {
        w.remember(&id, WorkspaceRecord { toolbars, units, document_bar, ..saved });
    }
}

/// The name a workspace saved as `name` in `set` gets, the id of the user workspace it would replace
/// and the id it gets, or why `set` refuses the name.
fn savable(set: &WorkspaceSet<String>, name: &str) -> Result<(String, Option<String>, String), String> {
    let (name, existing) = set.check_name(name).map(|(n, e)| (n.to_owned(), e.map(str::to_owned))).map_err(|e| refusal(e, name.trim()))?;
    if resolve(set, &name).is_some_and(|w| Some(w.id.as_str()) != existing.as_deref()) {
        return Err("This workspace name is not available".into());
    }
    // Preview the actual allocator rather than duplicating its slug and suffix rules.
    let id = set.clone().save(&name, DockWorkspace::default(), WorkspaceChrome::default(), WorkspaceKeeps::NONE).map_err(|e| refusal(e, &name))?;
    if resolve(set, &id).is_some_and(|w| w.id != id) {
        return Err("This workspace name is not available".into());
    }
    Ok((name, existing, id))
}

/// Save the current layout as `name` (replacing a user workspace of that name) and make it current.
pub fn save_as(ui: &mut UiState, name: &str) -> Result<(), String> {
    let (name, existing, _) = savable(&ui.workspaces.set, name)?;
    // The workspace left keeps its toolbars, its units and its Document Bar setting, which the one saved starts with a
    // copy of.
    if existing.as_deref() != Some(ui.workspaces.set.current.as_str()) {
        keep_toolbars_units_and_document_bar(ui);
    }
    // A bar that shows because the workspace left is Touch stays on in the one saved from it.
    ui.document_bar = ui.document_bar.or(document_bar_on(ui).then_some(true));
    let record = record(ui);
    let chrome = chrome_of(&record);
    let layout = DockWorkspace::clone(&ui.dock_workspace);
    let previous = ui.workspaces.set.current.clone();
    let id = ui.workspaces.set.save(&name, layout, chrome, WorkspaceKeeps::NONE).map_err(|e| refusal(e, &name))?;
    if id != previous {
        ui.workspace_transition = Arc::new(());
    }
    ui.workspaces.forget(&id);
    ui.workspace_saves.mark(&id);
    ui.workspaces.records.insert(id, record);
    Ok(())
}

const WORKSPACE_EXT: &str = "vcworkspace";
const WORKSPACE_FORMAT: &str = "vectorcraft-workspace";
const WORKSPACE_FILE_LIMIT: usize = 2 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct WorkspaceFile {
    format: String,
    version: u32,
    /// [`edit_toolbar::EDITS_VERSION`] when the file was written; 0 in files from before the field.
    #[serde(default)]
    toolbar_version: u32,
    name: String,
    layout: DockWorkspace<String>,
    record: WorkspaceRecord,
}

fn export_workspace(app: &mut VectorcraftApp, key: &str, path: Option<String>) -> Result<Value, String> {
    let saved = find(&app.ui, key).filter(|w| !is_builtin(&app.ui, &w.id)).ok_or_else(|| format!("no user workspace `{key}`"))?;
    let file = WorkspaceFile {
        format: WORKSPACE_FORMAT.to_owned(),
        version: 1,
        toolbar_version: edit_toolbar::EDITS_VERSION,
        name: saved.name.clone(),
        layout: saved.layout.clone(),
        record: saved_record(&app.ui.workspaces, &saved.id),
    };
    let bytes = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
    if bytes.len() > WORKSPACE_FILE_LIMIT {
        return Err("This workspace is too large to export".into());
    }
    let filters = vec![FileFilter::new(tl!("VectorCraft Workspace"), &[WORKSPACE_EXT])];
    let context = WriteContext { owner: Owner::Free, over: None };
    let filename = crate::io::dated_settings_filename("Workspace", WORKSPACE_EXT);
    write_named_in(app, context, path, &filename, filters, bytes, |app, path| {
        app.status("Workspace exported");
        Ok(json!({"path": path}))
    })
}

fn import_workspace_bytes(ui: &mut UiState, bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > WORKSPACE_FILE_LIMIT {
        return Err("This workspace file is too large".into());
    }
    let mut file: WorkspaceFile = serde_json::from_slice(bytes).map_err(|_| "Invalid VectorCraft workspace file".to_string())?;
    if file.format != WORKSPACE_FORMAT {
        return Err("Invalid VectorCraft workspace file".into());
    }
    if file.version != 1 {
        return Err("Unsupported VectorCraft workspace file version".into());
    }
    file.layout.validate().map_err(|_| "Invalid VectorCraft workspace layout".to_string())?;
    let base = file.name.trim();
    if base.is_empty() {
        return Err("The workspace file has no name".into());
    }
    if file.toolbar_version < edit_toolbar::EDITS_VERSION {
        if let Some((from, to)) = edit_toolbar::circle_strip_move(&ui.toolbar_edits) {
            edit_toolbar::rename_strip(&mut file.layout, &from, &to);
        }
        edit_toolbar::copy_circle_choice(&mut file.record.tools_last_used, &ui.toolbar_edits, file.record.toolbar_advanced);
    }
    let set = &mut ui.workspaces.set;
    // Each workspace reserves its name, title and ID, plus a name the generated ID might match.
    // A finite search also returns an error if future name validation rejects every suffix.
    let attempts = 4 * (set.builtin.len() + set.saved.len()) + 1;
    for suffix in 1..=attempts {
        let name = if suffix == 1 { base.to_owned() } else { format!("{base} {suffix}") };
        match set.check_name(&name) {
            Ok((_, None)) => {}
            Ok((_, Some(_))) | Err(WorkspaceError::NameTaken) => continue,
            Err(error) => return Err(refusal(error, &name)),
        }
        if resolve(set, &name).is_some() {
            continue;
        }
        // Save on a copy so rejected IDs cannot change the current workspace or its records.
        let mut next = set.clone();
        let id = next.save(&name, file.layout.clone(), chrome_of(&file.record), WorkspaceKeeps::NONE).map_err(|e| refusal(e, &name))?;
        if resolve(set, &id).is_some() {
            continue;
        }
        next.current = set.current.clone();
        *set = next;
        ui.workspace_saves.mark(&id);
        ui.workspaces.records.insert(id, file.record);
        return Ok(name);
    }
    Err("No available workspace name".into())
}

fn import_workspace(app: &mut VectorcraftApp, path: Option<String>) -> Result<Value, String> {
    let finish = |app: &mut VectorcraftApp, bytes: Vec<u8>| {
        let name = import_workspace_bytes(&mut app.ui, &bytes)?;
        app.status(format!("Imported workspace {name}"));
        Ok(json!({"workspace": name}))
    };
    let read = move |app: &mut VectorcraftApp, path: &str| {
        let bytes = match (&app.services.read_head, &app.services.read) {
            (Some(read), _) => read(path, WORKSPACE_FILE_LIMIT + 1)?,
            (None, Some(read)) => read(path)?,
            _ => return Err("No file reader is available".into()),
        };
        finish(app, bytes)
    };
    if let Some(path) = path {
        return read(app, &path);
    }
    let request = PickRequest::open("workspace").filter(tl!("VectorCraft Workspace"), &[WORKSPACE_EXT]);
    Ok(file_asks::ask(app, request, Owner::Free, move |app, picked| match picked {
        Picked::Contents(files) => finish(app, files.into_iter().next().ok_or("cancelled")?.1),
        picked => read(app, &picked.first_path().ok_or("cancelled")?.to_string_lossy()),
    }))
}

/// Delete the saved workspace `key`; built-ins and the current workspace stay.
pub fn delete(ui: &mut UiState, key: &str) -> Result<(), String> {
    let Some(id) = find(ui, key).map(|w| w.id.clone()) else { return Err(format!("no workspace `{key}`")) };
    if is_builtin(ui, &id) {
        return Err(format!("`{key}` is built in and can't be deleted"));
    }
    ui.workspaces.set.delete(&id).map_err(|e| refusal(e, key))?;
    ui.workspaces.records.remove(&id);
    ui.workspaces.forget(&id);
    ui.workspace_saves.forget(&id);
    Ok(())
}

/// Rename the saved workspace `from` to `to`; its id, changes and layout stay.
pub fn rename(ui: &mut UiState, from: &str, to: &str) -> Result<(), String> {
    let id = find(ui, from).filter(|w| !is_builtin(ui, &w.id)).map(|w| w.id.clone()).ok_or_else(|| format!("no user workspace `{from}`"))?;
    let unavailable = || format!("`{}` is not an available name", to.trim());
    let (to, existing) = ui.workspaces.set.check_name(to).map(|(n, e)| (n.to_owned(), e.map(str::to_owned))).map_err(|_| unavailable())?;
    if existing.is_some_and(|other| other != id) || resolve(&ui.workspaces.set, &to).is_some_and(|w| w.id != id) {
        return Err(unavailable());
    }
    if let Some(w) = ui.workspaces.set.saved.iter_mut().find(|w| w.id == id && w.name != to) {
        w.name = to;
        ui.workspace_saves.mark(&id);
    }
    Ok(())
}

// ---------- scripts ----------

/// The saves, imports, renames and changes of units of the workspaces in this window, numbered from
/// 1: the number of the last one of each workspace, by id.
#[derive(Clone, Debug, Default)]
pub(crate) struct Saves {
    count: u64,
    /// The last save, import or rename.
    last: BTreeMap<String, u64>,
    /// The last change of units.
    units: BTreeMap<String, u64>,
}

impl Saves {
    fn mark(&mut self, id: &str) {
        self.count += 1;
        self.last.insert(id.to_owned(), self.count);
    }

    fn mark_units(&mut self, id: &str) {
        self.count += 1;
        self.units.insert(id.to_owned(), self.count);
    }

    fn forget(&mut self, id: &str) {
        self.last.remove(id);
        self.units.remove(id);
    }

    /// The number of the last of them for `id` that `call` could undo; 0 when this window made none.
    /// A switch keeps the units each workspace has, so a change of units does not count for it.
    fn of(&self, id: &str, call: &WorkspaceCall) -> u64 {
        let last = self.last.get(id).copied().unwrap_or(0);
        match call {
            WorkspaceCall::Switch(_) => last,
            WorkspaceCall::Save(_) | WorkspaceCall::Delete(_) | WorkspaceCall::Reset => last.max(self.units.get(id).copied().unwrap_or(0)),
        }
    }
}

/// The copy of the workspaces a script run changes.
struct ScriptCopy {
    /// Their names, ids and which is current, with empty layouts.
    set: WorkspaceSet<String>,
    /// Their last saves when the run started.
    saves: Saves,
    /// The ids of the workspaces the run saved.
    own: BTreeSet<String>,
}

impl ScriptWorkspaces for ScriptCopy {
    fn change(&mut self, call: WorkspaceCall) -> Option<WorkspaceChange> {
        let set = &mut self.set;
        let (id, new_id) = acts_on(set, &call).ok()?;
        let saved = id.as_ref().filter(|id| !self.own.contains(*id)).map(|id| self.saves.of(id, &call));
        match (&call, &id) {
            (WorkspaceCall::Save(name), _) => {
                self.own.insert(set.save(name, DockWorkspace::default(), WorkspaceChrome::default(), WorkspaceKeeps::NONE).ok()?);
            }
            (WorkspaceCall::Switch(_), Some(id)) => set.select(id, &mut DockWorkspace::default()).map(drop).ok()?,
            (WorkspaceCall::Delete(_), Some(id)) => set.delete(id).map(drop).ok()?,
            (WorkspaceCall::Switch(_) | WorkspaceCall::Delete(_), None) => return None,
            (WorkspaceCall::Reset, _) => {}
        }
        Some(WorkspaceChange { call, id, new_id, saved })
    }
}

/// The id of the workspace `call` acts on in `set`, `None` when there is none (a save under a new
/// name), and the id a new workspace of that save gets, or why `set` refuses the name to save.
fn acts_on(set: &WorkspaceSet<String>, call: &WorkspaceCall) -> Result<(Option<String>, Option<String>), String> {
    match call {
        WorkspaceCall::Save(name) => savable(set, name).map(|(_, existing, id)| if existing.is_some() { (existing, None) } else { (None, Some(id)) }),
        WorkspaceCall::Switch(key) | WorkspaceCall::Delete(key) => Ok((resolve(set, key).map(|w| w.id.clone()), None)),
        WorkspaceCall::Reset => Ok((Some(set.current.clone()), None)),
    }
}

/// The workspaces the next script run may change, for [`vectorcraft_engine::Session::script_workspaces`].
pub(crate) fn for_script(ui: &UiState) -> Box<dyn ScriptWorkspaces> {
    let set = &ui.workspaces.set;
    let bare = |list: &[NamedWorkspace<String>]| {
        list.iter().map(|w| NamedWorkspace::new(w.id.clone(), w.name.clone(), DockWorkspace::default()).titled(w.title())).collect()
    };
    let mut copy = WorkspaceSet::new(bare(&set.builtin));
    copy.saved = bare(&set.saved);
    copy.current.clone_from(&set.current);
    Box::new(ScriptCopy { set: copy, saves: ui.workspace_saves.clone(), own: BTreeSet::new() })
}

/// Makes the changes the run that ended made to its copy, in order. The workspaces can have changed
/// since the run started: the first change that can no longer be made, or that would act on another
/// workspace or on one the person saved again, renamed or, unless the change is a switch, gave other
/// units, or whose new workspace would get another id than in the copy, is left out with the ones
/// after it, which may rest on it. The status bar and the run's report then show why. → that error.
pub(crate) fn apply_script_changes(app: &mut VectorcraftApp) -> Option<String> {
    let changes = app.session.take_script_workspace_changes();
    // Every command comes here, also the person's.
    if changes.is_empty() {
        return None;
    }
    let error = crate::panel_docking::keeping_artcraft_library_shut(app, true, |app| {
        changes.iter().find_map(|change| apply_script_change(app, change).err())
    })?;
    app.session.report_script_workspace_error(&error);
    app.status(error.clone());
    Some(error)
}

fn apply_script_change(app: &mut VectorcraftApp, change: &WorkspaceChange) -> Result<(), String> {
    let (id, new_id) = acts_on(&app.ui.workspaces.set, &change.call)?;
    let saved_again = id.as_ref().zip(change.saved).is_some_and(|(id, saved)| app.ui.workspace_saves.of(id, &change.call) != saved);
    if id != change.id || new_id != change.new_id || saved_again {
        return Err("The workspaces changed while the script ran, so its other changes to them were left out".into());
    }
    match &change.call {
        WorkspaceCall::Save(name) => save_as(&mut app.ui, name),
        WorkspaceCall::Switch(key) => switch(app, key).map(drop),
        WorkspaceCall::Delete(key) => delete(&mut app.ui, key),
        WorkspaceCall::Reset => {
            reset(app);
            Ok(())
        }
    }
}

// ---------- the menu ----------

/// Window → Workspace submenu items: the built-in workspaces, the saved ones (`saved`) and the
/// workspace commands.
pub fn menu_items(saved: &[String]) -> Vec<crate::menus::Node> {
    use crate::menus::{Node, Sep, c, named};
    let mut v: Vec<Node> = builtins().into_iter().map(|b| named(b.name, "window.workspace", json!({"name": b.name}))).collect();
    if !saved.is_empty() {
        v.push(Sep);
        v.extend(saved.iter().map(|n| named(n.as_str(), "window.workspace", json!({"name": n}))));
    }
    v.push(Sep);
    v.push(c("Reset Essentials", "window.workspace.reset"));
    v.push(c("New Workspace…", "window.workspace.new"));
    v.push(c("Manage Workspaces…", "window.workspace.manage"));
    v.push(c("Workspace Options…", "window.workspace.options"));
    v
}

/// The app bar's workspace switcher. Its list rows are the commands Reset, New Workspace… and
/// Manage Workspaces…; picking a workspace runs `window.workspace`.
pub fn switcher(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    let rows = ["window.workspace.reset", "window.workspace.new", "window.workspace.manage"].map(CommandRef::new).to_vec();
    let shown = WorkspaceSwitcher::new(&app.ui.workspaces.set).commands(rows).look(SelectLook::Quiet).show(ui);
    if let Some(id) = shown.switched {
        crate::menus::invoke(app, "window.workspace", json!({"name": id}));
    }
}

// ---------- dialogs ----------

/// A built-in workspace in Manage Workspaces: listed, never renamed or deleted.
const BUILTIN: u32 = 0;
/// A user workspace in Manage Workspaces.
const SAVED: u32 = 1;
const NEW: &str = "new";
const DELETE: &str = "delete";
const IMPORT: &str = "import";
const EXPORT: &str = "export";
/// The key Manage Workspaces opens with, which names it on the dialog host.
const MANAGE: &str = "window.workspace.manage";

/// The rows of Manage Workspaces: built-ins (dim, fixed) then the user's.
fn manage_entries(ui: &UiState) -> Vec<ListManagerEntry> {
    let set = &ui.workspaces.set;
    let row = |w: &NamedWorkspace<String>, kind: u32| {
        ListManagerEntry::new(w.id.clone(), crate::panels::label_or_name(&w.name, kind == BUILTIN).to_string()).kind(kind)
    };
    set.builtin.iter().map(|w| row(w, BUILTIN)).chain(set.saved.iter().map(|w| row(w, SAVED))).collect()
}

/// Open Manage Workspaces; the dialog is left as it is when it is already open.
fn open_manage(app: &mut VectorcraftApp) {
    let Some(dialogs) = app.dialogs() else { return };
    let actions = vec![
        ListManagerAction::new("ok", tl!("OK"), ActionEnabled::Always),
        ListManagerAction::new(NEW, tl!("New"), ActionEnabled::Always).keeps_open(),
        ListManagerAction::new(DELETE, tl!("Delete"), ActionEnabled::Always).kind(SAVED),
        ListManagerAction::new(IMPORT, tl!("Import…"), ActionEnabled::Always).keeps_open(),
        ListManagerAction::new(EXPORT, tl!("Export…"), ActionEnabled::on_entry()).kind(SAVED).keeps_open(),
    ];
    let dialog = HostedListManager::new(MANAGE, tl!("Manage Workspaces"), tl!("Name:"), actions).entries(manage_entries(&app.ui)).renames(SAVED);
    dialogs.with(|host| {
        if host.get_by_id::<HostedListManager>(dialog_id(MANAGE)).is_none() {
            host.open(dialog);
        }
    });
}

/// Open New Workspace, offering a free "Workspace N"; it is left as it is when already open.
fn open_new(app: &mut VectorcraftApp) {
    let Some(dialogs) = app.dialogs() else { return };
    let name = (1..).map(|i| format!("Workspace {i}")).find(|n| find(&app.ui, n).is_none()).unwrap_or_default();
    let mut value = NewWorkspace::default();
    value.name = name;
    let dialog = HostedNewWorkspace::new(&app.ui.workspaces.set).offered(WorkspaceKeeps::NONE).value(value);
    // One already open keeps its input.
    let _ = dialogs.with(|host| host.open_unless_open(dialog).ok());
}

/// Run what the workspace dialogs answered since the last pass, and keep Manage Workspaces' rows
/// current. Called once per frame by the dialog host's `pump`.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(dialogs) = app.dialogs() else { return };
    if let Some(answer) = dialogs.with(|host| host.take::<HostedNewWorkspace<String>>()).and_then(DialogResult::ok)
        && let Err(e) = save_as(&mut app.ui, &answer.name)
    {
        app.status(e);
    }
    let id = dialog_id(MANAGE);
    let entries = manage_entries(&app.ui);
    // A choice that kept Manage Workspaces open waits on it; the one that closed it is its answer.
    let choices = dialogs.with(|host| {
        let kept = host.get_mut_by_id::<HostedListManager>(id).and_then(|manager| {
            manager.set_entries(entries);
            manager.take_choice()
        });
        [kept, host.take_by_id::<HostedListManager>(id).and_then(DialogResult::ok)]
    });
    for choice in choices.into_iter().flatten() {
        if let Err(e) = run_choice(app, &choice) {
            app.status(e);
        }
    }
}

/// Apply a Manage Workspaces action, keeping the dialog available during file selection.
fn run_choice(app: &mut VectorcraftApp, choice: &ListManagerChoice) -> Result<(), String> {
    let entry = choice.entry.as_deref().unwrap_or_default();
    if choice.is_rename() {
        return rename(&mut app.ui, entry, &choice.name);
    }
    match choice.action.as_str() {
        NEW => save_as(&mut app.ui, &choice.name),
        DELETE => delete(&mut app.ui, entry),
        IMPORT => import_workspace(app, None).map(drop),
        EXPORT => export_workspace(app, entry, None).map(drop),
        _ => Ok(()),
    }
}

// ---------- commands ----------

/// The saved workspaces as `window.workspace.list` reports them: the record's fields and the name.
fn listed(ui: &UiState) -> Vec<Value> {
    ui.workspaces
        .set
        .saved
        .iter()
        .map(|w| {
            let mut v = serde_json::to_value(saved_record(&ui.workspaces, &w.id)).unwrap_or(Value::Null);
            if let Some(fields) = v.as_object_mut() {
                fields.insert("name".into(), json!(w.name));
            }
            v
        })
        .collect()
}

pub fn run_command(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
    let path = || match p.get("path") {
        None => Ok(None),
        Some(value) => value.as_str().map(|path| Some(path.to_owned())).ok_or_else(|| "`path` must be a string".to_owned()),
    };
    let r = match id {
        "window.workspace" => switch(app, &s("name").unwrap_or_default()).map(|name| json!({"workspace": name})),
        "window.workspace.reset" => Ok(json!({"workspace": reset(app)})),
        "window.workspace.new" => match s("name") {
            Some(n) => save_as(&mut app.ui, &n).map(|_| json!({"workspace": n})),
            None => {
                open_new(app);
                Ok(Value::Null)
            }
        },
        "window.workspace.manage" => {
            open_manage(app);
            Ok(Value::Null)
        }
        "window.workspace.options" => {
            crate::dialogs::workspace_options::open(app).map(|_| json!({ "dialog": crate::dialogs::workspace_options::KIND }))
        }
        "window.workspace.setUnits" => set_units(app, p).map(|units| json!({"workspace": current_name(&app.ui), "units": units})),
        "window.workspace.delete" => delete(&mut app.ui, &s("name").unwrap_or_default()).map(|_| Value::Null),
        "window.workspace.rename" => rename(&mut app.ui, &s("name").unwrap_or_default(), &s("to").unwrap_or_default()).map(|_| Value::Null),
        "window.workspace.import" => path().and_then(|path| import_workspace(app, path)),
        "window.workspace.export" => path().and_then(|path| export_workspace(app, &s("name").unwrap_or_default(), path)),
        "window.workspace.list" => Ok(json!({
            "current": current_name(&app.ui),
            "units": app.ui.workspace_units,
            "workspaces": names(&app.ui),
            "custom": listed(&app.ui),
        })),
        _ => return None,
    };
    Some(r)
}

#[cfg(test)]
mod tests {
    use craft::behavior::dock::{Action, Permissions};

    use super::*;
    use crate::i18n::LangExt;

    fn app() -> VectorcraftApp {
        VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default())
    }

    #[test]
    fn workspace_import_returns_an_english_error_for_automation() {
        let mut editor = app();
        editor.services.read = Some(Box::new(|_| Ok(b"{}".to_vec())));
        let previous = crate::i18n::current();
        let swedish = crate::i18n::Lang::from_code("sv").expect("Swedish is bundled");
        crate::i18n::set_current(swedish);
        let result = run_command(&mut editor, "window.workspace.import", &json!({"path": "test.vcworkspace"}));
        crate::i18n::set_current(previous);
        let error = result.expect("workspace import command").expect_err("invalid workspace");
        assert_eq!(error, "Invalid VectorCraft workspace file");
        assert_ne!(crate::i18n::message(swedish, &error), error);
    }

    /// Whether `panel` is the one its group shows.
    fn front(ui: &UiState, panel: &str) -> bool {
        let layout = crate::panel_docking::layout_of(ui);
        crate::panel_docking::column_of(layout, panel)
            .is_some_and(|(_, column)| column.groups.iter().any(|g| g.panels.get(g.active).is_some_and(|p| p == panel)))
    }

    fn id_of(ui: &UiState, name: &str) -> String {
        find(ui, name).unwrap().id.clone()
    }

    #[test]
    fn workspace_file_import_preserves_the_saved_layout_and_live_workspace() {
        let mut editor = app();
        switch(&mut editor, "Painting").unwrap();
        editor.ui.control_bar = true;
        save_as(&mut editor.ui, "Studio").unwrap();
        set_units(&mut editor, &json!({"stroke": "millimeters", "type": "pixels"})).unwrap();
        let saved = find(&editor.ui, "Studio").unwrap();
        let file = WorkspaceFile {
            format: WORKSPACE_FORMAT.into(),
            version: 1,
            toolbar_version: edit_toolbar::EDITS_VERSION,
            name: saved.name.clone(),
            layout: saved.layout.clone(),
            record: saved_record(&editor.ui.workspaces, &saved.id),
        };
        switch(&mut editor, "Essentials").unwrap();
        let live_layout = editor.ui.dock_workspace.clone();
        let bytes = serde_json::to_vec(&file).unwrap();
        assert_eq!(import_workspace_bytes(&mut editor.ui, &bytes).unwrap(), "Studio 2");
        assert_eq!(current_name(&editor.ui), "Essentials");
        assert_eq!(editor.ui.dock_workspace, live_layout);
        let imported = find(&editor.ui, "Studio 2").unwrap();
        assert_eq!(imported.layout, file.layout);
        assert_eq!(saved_record(&editor.ui.workspaces, &imported.id), file.record);
        switch(&mut editor, "Studio 2").unwrap();
        assert!(editor.ui.control_bar);
        assert!(crate::panel_docking::showing(&editor.ui, "brushes"));
        assert_eq!(editor.ui.workspace_units, file.record.units);

        let before = editor.ui.workspaces.clone();
        let mut invalid_layout = serde_json::to_value(&file).unwrap();
        invalid_layout["layout"]["version"] = json!(u32::MAX);
        assert_eq!(
            import_workspace_bytes(&mut editor.ui, &serde_json::to_vec(&invalid_layout).unwrap()).unwrap_err(),
            "Invalid VectorCraft workspace layout"
        );
        let mut wrong_format = serde_json::to_value(&file).unwrap();
        wrong_format["format"] = json!("unsupported");
        assert!(import_workspace_bytes(&mut editor.ui, &serde_json::to_vec(&wrong_format).unwrap()).is_err());
        let future = WorkspaceFile { version: 2, ..file };
        assert!(import_workspace_bytes(&mut editor.ui, &serde_json::to_vec(&future).unwrap()).is_err());
        assert!(import_workspace_bytes(&mut editor.ui, b"{}").is_err());
        assert_eq!(editor.ui.workspaces, before);
    }

    #[test]
    fn an_old_workspace_import_moves_the_ellipse_strip_and_choice() {
        let mut editor = app();
        editor.run("window.floatTools", json!({"tool": "circle", "floating": true})).unwrap();
        let owner = crate::toolbar::Owner::Tools;
        let circle = crate::toolbar::strip_id(&owner, "circle");
        let ellipse = crate::toolbar::strip_id(&owner, "ellipse");
        let mut layout = DockWorkspace::clone(&editor.ui.dock_workspace);
        layout.rename(&circle, ellipse.clone()).unwrap();
        let mut record = record(&editor.ui);
        record.tools_last_used.set(crate::toolbar::slot_id("ellipse"), "curvatureCircle".into());
        let bytes = serde_json::to_vec(&json!({
            "format": WORKSPACE_FORMAT,
            "version": 1,
            "name": "Studio",
            "layout": layout,
            "record": record,
        }))
        .unwrap();
        let live = editor.ui.dock_workspace.clone();

        let name = import_workspace_bytes(&mut editor.ui, &bytes).unwrap();

        assert_eq!(editor.ui.dock_workspace, live);
        let imported = find(&editor.ui, &name).unwrap();
        assert!(imported.layout.layout().contains(&circle));
        assert!(!imported.layout.layout().contains(&ellipse));
        let imported = saved_record(&editor.ui.workspaces, &imported.id);
        assert_eq!(imported.tools_last_used.get(crate::toolbar::slot_id("circle")).map(String::as_str), Some("curvatureCircle"));
    }

    #[test]
    fn a_new_workspace_export_keeps_its_ellipse_strip_on_import() {
        let mut editor = app();
        editor.ui.toolbar_edits.basic =
            Some(vec![crate::state::ToolbarCategory { name: Some("Shapes".into()), slots: vec![vec!["ellipse".into(), "star".into()]] }]);
        editor.run("window.floatTools", json!({"tool": "ellipse", "floating": true})).unwrap();
        save_as(&mut editor.ui, "Studio").unwrap();
        let output = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let written = output.clone();
        editor.services.write = Some(Box::new(move |_, bytes| {
            *written.borrow_mut() = bytes.to_vec();
            Ok(())
        }));
        export_workspace(&mut editor, "Studio", Some("test.vcworkspace".into())).unwrap();
        let bytes = output.borrow();
        let file: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(file["version"], json!(1));
        assert_eq!(file["toolbar_version"], json!(edit_toolbar::EDITS_VERSION));
        editor.ui.toolbar_edits = Default::default();

        let name = import_workspace_bytes(&mut editor.ui, &bytes).unwrap();

        let imported = find(&editor.ui, &name).unwrap();
        let owner = crate::toolbar::Owner::Tools;
        assert!(imported.layout.layout().contains(&crate::toolbar::strip_id(&owner, "ellipse")));
        assert!(!imported.layout.layout().contains(&crate::toolbar::strip_id(&owner, "circle")));
    }

    #[test]
    fn workspace_file_import_avoids_names_that_resolve_to_existing_ids() {
        let mut editor = app();
        save_as(&mut editor.ui, "Studio").unwrap();
        let original_id = id_of(&editor.ui, "Studio");
        rename(&mut editor.ui, "Studio", "Renamed").unwrap();
        save_as(&mut editor.ui, "Studio 2").unwrap();
        let original = editor.ui.workspaces.clone();
        let live_layout = editor.ui.dock_workspace.clone();

        for (base, expected) in [(" STUDIO ", "STUDIO 3"), ("essentials-classic", "essentials-classic 2"), ("Fresh", "Fresh")] {
            let file = WorkspaceFile {
                format: WORKSPACE_FORMAT.into(),
                version: 1,
                toolbar_version: edit_toolbar::EDITS_VERSION,
                name: base.into(),
                layout: DockWorkspace::clone(&editor.ui.dock_workspace),
                record: record(&editor.ui),
            };
            let mut invalid = serde_json::to_value(&file).unwrap();
            invalid["layout"]["version"] = json!(u32::MAX);
            let before = editor.ui.workspaces.clone();
            assert!(import_workspace_bytes(&mut editor.ui, &serde_json::to_vec(&invalid).unwrap()).is_err());
            assert_eq!(editor.ui.workspaces, before);

            let name = import_workspace_bytes(&mut editor.ui, &serde_json::to_vec(&file).unwrap()).unwrap();
            assert_eq!(name, expected);
            let imported = find(&editor.ui, &name).unwrap();
            assert_eq!(imported.name, name);
            assert!(!original.set.saved.iter().chain(&original.set.builtin).any(|w| w.id == imported.id));
            assert_eq!(editor.ui.workspaces.set.current, original.set.current);
            assert_eq!(editor.ui.dock_workspace, live_layout);
            assert_eq!(find(&editor.ui, &original_id).unwrap().name, "Renamed");
        }
    }

    #[test]
    fn workspace_file_import_reserves_generated_ids_before_committing() {
        let mut editor = app();
        save_as(&mut editor.ui, "Seed").unwrap();
        rename(&mut editor.ui, "Seed", "a-b").unwrap();
        save_as(&mut editor.ui, "Second").unwrap();
        rename(&mut editor.ui, "Second", "A-B-2").unwrap();
        switch(&mut editor, "Essentials").unwrap();
        let before = editor.ui.workspaces.clone();
        let layout = editor.ui.dock_workspace.clone();
        for (base, expected) in [("A B", "A B 3"), ("Fresh", "Fresh")] {
            let file = WorkspaceFile {
                format: WORKSPACE_FORMAT.into(),
                version: 1,
                toolbar_version: edit_toolbar::EDITS_VERSION,
                name: base.into(),
                layout: DockWorkspace::clone(&layout),
                record: record(&editor.ui),
            };
            let name = import_workspace_bytes(&mut editor.ui, &serde_json::to_vec(&file).unwrap()).unwrap();
            assert_eq!(name, expected);
            let id = id_of(&editor.ui, &name);
            assert_eq!(find(&editor.ui, &id).unwrap().name, name);
            delete(&mut editor.ui, &id).unwrap();
            assert_eq!(editor.ui.workspaces, before);
            assert_eq!(editor.ui.dock_workspace, layout);
        }
    }

    #[test]
    fn workspace_name_save_refuses_generated_ids_that_match_other_names() {
        let mut editor = app();
        save_as(&mut editor.ui, "Seed").unwrap();
        rename(&mut editor.ui, "Seed", "a-b").unwrap();
        switch(&mut editor, "Essentials").unwrap();
        let before = editor.ui.clone();
        assert!(save_as(&mut editor.ui, "A B").is_err());
        assert_eq!(editor.ui.workspaces, before.workspaces);
        assert_eq!(editor.ui.dock_workspace, before.dock_workspace);
        save_as(&mut editor.ui, "Fresh").unwrap();
        let id = id_of(&editor.ui, "Fresh");
        save_as(&mut editor.ui, "Fresh").unwrap();
        assert_eq!(id_of(&editor.ui, "Fresh"), id);
    }

    #[test]
    fn workspace_file_import_handles_long_and_empty_names() {
        let mut editor = app();
        let mut file = WorkspaceFile {
            format: WORKSPACE_FORMAT.into(),
            version: 1,
            toolbar_version: edit_toolbar::EDITS_VERSION,
            name: " ".into(),
            layout: DockWorkspace::clone(&editor.ui.dock_workspace),
            record: record(&editor.ui),
        };
        let before = editor.ui.workspaces.clone();
        assert!(import_workspace_bytes(&mut editor.ui, &serde_json::to_vec(&file).unwrap()).is_err());
        assert_eq!(editor.ui.workspaces, before);
        file.name = "x".repeat(4096);
        assert_eq!(import_workspace_bytes(&mut editor.ui, &serde_json::to_vec(&file).unwrap()).unwrap(), file.name);
        assert_eq!(import_workspace_bytes(&mut editor.ui, &serde_json::to_vec(&file).unwrap()).unwrap(), format!("{} 2", file.name));
        file.name = "Essentials".into();
        assert_eq!(import_workspace_bytes(&mut editor.ui, &serde_json::to_vec(&file).unwrap()).unwrap(), "Essentials 2");
    }

    #[test]
    fn workspace_name_save_refuses_another_workspaces_id() {
        let mut editor = app();
        save_as(&mut editor.ui, "Studio").unwrap();
        let id = id_of(&editor.ui, "Studio");
        rename(&mut editor.ui, "Studio", "Renamed").unwrap();
        let before = editor.ui.workspaces.clone();
        assert!(save_as(&mut editor.ui, " STUDIO ").is_err());
        assert_eq!(editor.ui.workspaces, before);
        save_as(&mut editor.ui, "Renamed").unwrap();
        assert_eq!(id_of(&editor.ui, "Renamed"), id);
        save_as(&mut editor.ui, "Fresh").unwrap();
        assert_ne!(id_of(&editor.ui, "Fresh"), id);
    }

    #[test]
    fn workspace_name_rename_refuses_another_workspaces_id() {
        let mut editor = app();
        save_as(&mut editor.ui, "Studio").unwrap();
        rename(&mut editor.ui, "Studio", "Renamed").unwrap();
        save_as(&mut editor.ui, "Other").unwrap();
        let before = editor.ui.workspaces.clone();
        assert!(rename(&mut editor.ui, "Other", " STUDIO ").is_err());
        assert_eq!(editor.ui.workspaces, before);
        rename(&mut editor.ui, "Renamed", "Studio").unwrap();
        assert_eq!(find(&editor.ui, "Studio").unwrap().name, "Studio");
        rename(&mut editor.ui, "Other", "Fresh").unwrap();
        assert_eq!(find(&editor.ui, "Fresh").unwrap().name, "Fresh");
    }

    #[test]
    fn workspace_file_commands_round_trip_and_report_io_failures() {
        let mut editor = app();
        save_as(&mut editor.ui, "Studio").unwrap();
        switch(&mut editor, "Essentials").unwrap();
        let before = editor.ui.workspaces.clone();
        let output = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let written = output.clone();
        editor.services.write = Some(Box::new(move |_, bytes| {
            *written.borrow_mut() = bytes.to_vec();
            Ok(())
        }));
        let params = json!({"name": "Studio", "path": "test.vcworkspace"});
        run_command(&mut editor, "window.workspace.export", &params).unwrap().unwrap();
        let bytes = output.borrow().clone();
        let file: WorkspaceFile = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(file.name, "Studio");
        let input = bytes.clone();
        editor.services.read_head = Some(Box::new(move |_, limit| Ok(input.iter().copied().take(limit).collect())));
        editor.services.read = Some(Box::new(|_| Err("whole-file read should not run".into())));
        let imported = run_command(&mut editor, "window.workspace.import", &params).unwrap().unwrap();
        assert_eq!(imported["workspace"], "Studio 2");
        let id = id_of(&editor.ui, "Studio 2");
        run_command(&mut editor, "window.workspace.export", &json!({"name": id, "path": "test.vcworkspace"})).unwrap().unwrap();
        assert_eq!(serde_json::from_slice::<WorkspaceFile>(&output.borrow()).unwrap().name, "Studio 2");
        delete(&mut editor.ui, &id).unwrap();
        assert_eq!(editor.ui.workspaces, before);

        editor.services.read_head = None;
        assert!(run_command(&mut editor, "window.workspace.import", &params).unwrap().unwrap_err().contains("whole-file"));
        editor.services.read = Some(Box::new(move |_| Ok(bytes.clone())));
        run_command(&mut editor, "window.workspace.import", &params).unwrap().unwrap();
        delete(&mut editor.ui, "Studio 2").unwrap();
        editor.services.read = None;
        assert!(run_command(&mut editor, "window.workspace.import", &params).unwrap().is_err());
        editor.services.read_head = Some(Box::new(|_, limit| Ok(vec![b' '; limit])));
        assert!(run_command(&mut editor, "window.workspace.import", &params).unwrap().unwrap_err().contains("too large"));
        editor.services.read_head = Some(Box::new(|_, _| Err("read failed".into())));
        assert_eq!(run_command(&mut editor, "window.workspace.import", &params).unwrap().unwrap_err(), "read failed");
        let saved_name = editor.ui.workspaces.set.saved[0].name.clone();
        editor.ui.workspaces.set.saved[0].name = "x".repeat(WORKSPACE_FILE_LIMIT);
        assert!(run_command(&mut editor, "window.workspace.export", &params).unwrap().unwrap_err().contains("too large"));
        editor.ui.workspaces.set.saved[0].name = saved_name;
        editor.services.write = Some(Box::new(|_, _| Err("write failed".into())));
        assert_eq!(run_command(&mut editor, "window.workspace.export", &params).unwrap().unwrap_err(), "write failed");
        assert!(run_command(&mut editor, "window.workspace.export", &json!({"name": "Essentials", "path": "test.vcworkspace"})).unwrap().is_err());
        assert_eq!(editor.ui.workspaces, before);
    }

    #[test]
    fn workspace_file_commands_refuse_null_paths_without_opening_a_picker() {
        let mut editor = app();
        for command in ["window.workspace.import", "window.workspace.export"] {
            let error = run_command(&mut editor, command, &json!({"path": null})).unwrap().unwrap_err();
            assert_eq!(error, "`path` must be a string");
        }
    }

    /// What a workspace applies and what it leaves alone: a switch does not touch UI brightness.
    #[test]
    fn apply_classic_then_reset_to_essentials_keeps_brightness() {
        let mut app = app();
        app.ui.brightness = crate::theme::Brightness::Light;
        switch(&mut app, "Essentials Classic").unwrap();
        assert!(app.ui.control_bar && app.ui.toolbar_advanced);
        assert!(front(&app.ui, "color"));
        assert_eq!(app.ui.open_panel.as_deref(), Some("color"));
        assert_eq!(current_name(&app.ui), "Essentials Classic");
        switch(&mut app, "essentials").unwrap();
        assert!(!app.ui.control_bar && !app.ui.view.rulers && !app.ui.toolbar_advanced);
        assert_eq!(app.ui.open_panel, None);
        assert_eq!(app.ui.brightness, crate::theme::Brightness::Light);
    }

    /// Switching from another workspace to Essentials Classic hides the rulers when Essentials Classic has no
    /// remembered state.
    /// The test switches from Layout, which shows them, so the change is visible. Rulers turned on
    /// in Essentials Classic stay on when it is left and switched back to. Reset hides them again
    /// and forgets how it was left.
    #[test]
    fn essentials_classic_hides_the_rulers_when_first_switched_to_and_reset() {
        let mut app = app();
        switch(&mut app, "Layout").unwrap();
        assert!(app.ui.view.rulers, "Layout shows the rulers");
        switch(&mut app, "Essentials Classic").unwrap();
        assert!(!app.ui.view.rulers, "a fresh Essentials Classic hides the rulers");
        app.ui.view.rulers = true;
        switch(&mut app, ESSENTIALS).unwrap();
        assert!(!app.ui.view.rulers, "Essentials hides the rulers");
        switch(&mut app, "Essentials Classic").unwrap();
        assert!(app.ui.view.rulers, "Essentials Classic comes back with the rulers it was left with");
        reset(&mut app);
        assert_eq!(current_name(&app.ui), "Essentials Classic");
        assert!(!app.ui.view.rulers, "Reset Essentials Classic hides the rulers again");
        assert!(!app.ui.workspaces.edited.contains_key(&id_of(&app.ui, "Essentials Classic")), "Reset forgets how it was left");
    }

    /// A built-in workspace shows the panel it is for, from its collapsed column too: the second
    /// panel it brings forward (Automation's Actions) as well as the only one (Painting's
    /// Brushes). A panel closed there stays closed when the workspace is left and switched back
    /// to, and Reset opens it again.
    #[test]
    fn builtin_workspaces_show_their_panel_after_switch_and_reset() {
        let showing = crate::panel_docking::showing;
        let mut app = app();
        for (name, panel) in [("Painting", "brushes"), ("Automation", "actions"), ("Essentials Classic", "color")] {
            switch(&mut app, name).unwrap();
            assert!(showing(&app.ui, panel), "{name} shows {panel}");
        }
        assert!(crate::panel_docking::layout_of(&app.ui).opens_in_flyout(&"color".to_string()), "Classic's Color opens from its icon");
        app.ui.open_panel = None;
        switch(&mut app, ESSENTIALS).unwrap();
        assert!(!showing(&app.ui, "color"), "Essentials opens no panel");
        switch(&mut app, "Essentials Classic").unwrap();
        assert!(!showing(&app.ui, "color"), "Classic comes back as it was left");
        reset(&mut app);
        assert!(showing(&app.ui, "color"), "Reset Essentials Classic shows Color again");
    }

    /// A saved workspace keeps the panel open from its icons, through the preferences' JSON too; a
    /// workspace saved without that field opens none, and one naming a panel its layout does not
    /// show from icons opens none either.
    #[test]
    fn saved_workspaces_restore_the_open_panel() {
        let mut app = app();
        switch(&mut app, "Essentials Classic").unwrap();
        save_as(&mut app.ui, "Colors").unwrap();
        switch(&mut app, ESSENTIALS).unwrap();
        assert_eq!(app.ui.open_panel, None);
        switch(&mut app, "Colors").unwrap();
        assert_eq!(app.ui.open_panel.as_deref(), Some("color"));
        let id = id_of(&app.ui, "Colors");
        let back: UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
        assert_eq!(back.workspaces.records[&id].open_panel.as_deref(), Some("color"));
        let mut old = serde_json::to_value(&back.workspaces.records[&id]).unwrap();
        assert!(old.as_object_mut().unwrap().remove("openPanel").is_some());
        let old: WorkspaceRecord = serde_json::from_value(old).unwrap();
        assert_eq!(old.open_panel, None);
        switch(&mut app, ESSENTIALS).unwrap();
        app.ui.workspaces.edited.get_mut(&id).unwrap().open_panel = Some("no-such-panel".into());
        switch(&mut app, "Colors").unwrap();
        assert_eq!(app.ui.open_panel, None, "switching opens no panel the layout's icons lack");
        app.ui.workspaces.records.get_mut(&id).unwrap().open_panel = Some("no-such-panel".into());
        reset(&mut app);
        assert_eq!(app.ui.open_panel, None, "Reset opens no panel the layout's icons lack");
    }

    #[test]
    fn save_apply_round_trip() {
        let mut app = app();
        app.ui.control_bar = true;
        for panel in ["layers", "stroke"] {
            Arc::make_mut(&mut app.ui.dock_workspace).apply(Action::activate(panel.to_string()), false, |_: &String| Permissions::ALL).unwrap();
        }
        let layout = crate::panel_docking::layout_of(&app.ui).clone();
        save_as(&mut app.ui, "Mine").unwrap();
        switch(&mut app, ESSENTIALS).unwrap();
        assert!(!app.ui.control_bar);
        switch(&mut app, "Mine").unwrap();
        assert!(app.ui.control_bar);
        assert_eq!(crate::panel_docking::layout_of(&app.ui), &layout);
        // Survives the UiState JSON round trip.
        let back: UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
        let back = back.sanitized();
        assert_eq!(back.workspaces, app.ui.workspaces);
        assert_eq!(current_name(&back), "Mine");
    }

    /// With 64 layouts remembered, the oldest goes and the one just left is kept.
    #[test]
    fn a_full_list_of_remembered_layouts_drops_the_oldest_not_the_newest() {
        let mut app = app();
        let names: Vec<String> = (0..70).map(|i| format!("W{i}")).collect();
        for name in &names {
            save_as(&mut app.ui, name).unwrap();
        }
        for name in &names {
            switch(&mut app, name).unwrap();
            app.ui.control_bar = true;
        }
        switch(&mut app, ESSENTIALS).unwrap();
        assert_eq!(app.ui.workspaces.edit_order.len(), 64);
        assert_eq!(app.ui.workspaces.set.edited.len(), 64);
        let oldest = id_of(&app.ui, "W0");
        assert!(!app.ui.workspaces.edited.contains_key(&oldest) && !app.ui.workspaces.set.edited.contains_key(&oldest), "the oldest went");
        switch(&mut app, "W69").unwrap();
        assert!(app.ui.control_bar, "the layout just left is kept");
    }

    #[test]
    fn all_requested_workspaces_exist() {
        let ui = UiState::default();
        for n in ["Essentials", "Essentials Classic", "Painting", "Typography", "Layout", "Tracing", "Web", "Automation", TOUCH] {
            assert_eq!(find(&ui, n).map(|w| w.name.as_str()), Some(n));
        }
    }

    /// Painting lays the Tools panel out in two columns and Window › Toolbars › Double Column reads
    /// checked; every other built-in workspace has one column. Switching back to Essentials brings
    /// back its own column count, as it was left, and Reset Painting gives two columns again.
    #[test]
    fn painting_shows_tools_in_two_columns_and_essentials_keeps_its_own() {
        let steps = |app: &VectorcraftApp| {
            crate::panel_docking::column_of(crate::panel_docking::layout_of(&app.ui), crate::toolbar::TOOLS).and_then(|(_, column)| column.steps)
        };
        let double = |app: &VectorcraftApp| crate::menus::checked(app, "window.toolbarColumns", &json!({}));
        let mut app = app();
        assert_eq!((steps(&app), double(&app)), (Some(1), Some(false)), "Essentials starts with one column");
        for b in builtins() {
            switch(&mut app, b.name).unwrap();
            let painting = b.name == "Painting";
            assert_eq!(steps(&app), Some(if painting { 2 } else { 1 }), "{}", b.name);
            assert_eq!(double(&app), Some(painting), "Double Column in {}", b.name);
        }
        switch(&mut app, ESSENTIALS).unwrap();
        assert_eq!((steps(&app), double(&app)), (Some(1), Some(false)), "Essentials has one column again");
        app.run("window.toolbarColumns", json!({"double": true})).unwrap();
        switch(&mut app, "Painting").unwrap();
        app.run("window.toolbarColumns", json!({"double": false})).unwrap();
        switch(&mut app, ESSENTIALS).unwrap();
        assert_eq!(double(&app), Some(true), "Essentials keeps the two columns it was left with");
        switch(&mut app, "Painting").unwrap();
        assert_eq!(double(&app), Some(false), "Painting keeps the one column it was left with");
        reset(&mut app);
        assert_eq!((steps(&app), double(&app)), (Some(2), Some(true)), "Reset Painting gives two columns again");
    }

    /// A file saved before `WorkspaceSet` names workspaces in any case: the layout remembered under
    /// another spelling belongs to the saved workspace, once; a name no workspace has is dropped,
    /// and a saved name equal to a built-in's is refused and reported.
    #[test]
    fn legacy_remembered_layouts_map_to_their_workspace_in_any_case_once() {
        let file = json!({
            "workspace": "mine",
            "custom_workspaces": [{"name": "Mine"}, {"name": "painting"}],
            "workspace_changes": [{"name": "MINE", "controlBar": true}, {"name": "mine", "controlBar": false}, {"name": "Gone"}],
        });
        let (w, outcome) = Workspaces::from_legacy(&file, &[]);
        assert!(!outcome.intact, "the built-in's name was refused");
        assert_eq!(w.set.saved.len(), 1);
        let id = w.set.saved[0].id.clone();
        assert_eq!(w.edit_order, std::slice::from_ref(&id));
        assert!(w.edited[&id].control_bar, "the first spelling's layout is the one kept");
        assert_eq!(w.set.current, id);
        assert!(w.records.contains_key(&id));
    }

    #[test]
    fn touch_workspace_preference_switches_and_restores() {
        let mut app = app();
        switch(&mut app, "Typography").unwrap();
        app.session.prefs.touch_workspace = true;
        sync_touch_workspace(&mut app, true);
        assert!(is_current(&app.ui, TOUCH));
        assert_eq!(app.ui.touch_workspace_restore.as_deref(), Some("Typography"));
        assert!(app.ui.control_bar && front(&app.ui, "align"));
        app.session.prefs.touch_workspace = false;
        sync_touch_workspace(&mut app, true);
        assert!(is_current(&app.ui, "Typography"));
        assert!(app.ui.touch_workspace_restore.is_none());
    }

    /// A workspace keeps the edge the Control bar is docked to, and one saved without it docks the
    /// bar at the top.
    #[test]
    fn saved_workspaces_restore_the_control_bar_edge() {
        let mut app = app();
        app.ui.control_bar = true;
        app.ui.control_bar_bottom = true;
        save_as(&mut app.ui, "Bottom").unwrap();
        switch(&mut app, ESSENTIALS).unwrap();
        assert!(!app.ui.control_bar_bottom, "Essentials docks the bar at the top");
        switch(&mut app, "Bottom").unwrap();
        assert!(app.ui.control_bar_bottom, "the saved workspace docks it at the bottom");
        let id = id_of(&app.ui, "Bottom");
        let back: UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
        assert!(back.control_bar_bottom && back.workspaces.records[&id].control_bar_bottom, "both survive the preferences' JSON");
        let mut old = serde_json::to_value(&back.workspaces.records[&id]).unwrap();
        assert!(old.as_object_mut().unwrap().remove("controlBarBottom").is_some());
        let old: WorkspaceRecord = serde_json::from_value(old).unwrap();
        apply_record(&mut app.ui, &old);
        assert!(app.ui.control_bar && !app.ui.control_bar_bottom, "an older workspace docks the bar at the top");
    }

    /// A workspace keeps a floating Control bar and where it floats, through the preferences' JSON
    /// too; switching to a docked workspace docks it and keeps that position for the next float.
    /// Reset floats the bar where the workspace was saved floating. A workspace or preferences saved
    /// before floating keep their top or bottom edge, and a position that is not a number is
    /// dropped.
    #[test]
    fn saved_workspaces_restore_floating_control_bar_position() {
        let mut app = app();
        app.ui.control_bar = true;
        app.ui.control_bar_floating = true;
        app.ui.control_bar_float_pos = Some([220.0, 140.0]);
        save_as(&mut app.ui, "Floating").unwrap();
        switch(&mut app, ESSENTIALS).unwrap();
        assert!(!app.ui.control_bar_floating && !app.ui.control_bar_bottom, "Essentials docks the bar at the top");
        assert_eq!(app.ui.control_bar_float_pos, Some([220.0, 140.0]), "the last floating position is kept while docked");
        switch(&mut app, "Floating").unwrap();
        assert!(app.ui.control_bar_floating, "the saved workspace floats the bar again");
        assert_eq!(app.ui.control_bar_float_pos, Some([220.0, 140.0]));
        let id = id_of(&app.ui, "Floating");
        let back: UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
        assert!(back.control_bar_floating && back.workspaces.records[&id].control_bar_floating, "both survive the preferences' JSON");
        assert_eq!(back.workspaces.records[&id].control_bar_float_pos, Some([220.0, 140.0]));
        // Saved before the bar floated: the edge it was docked to, top or bottom.
        for bottom in [false, true] {
            let old: WorkspaceRecord = serde_json::from_value(json!({"controlBar": true, "controlBarBottom": bottom})).unwrap();
            apply_record(&mut app.ui, &old);
            assert!(
                !app.ui.control_bar_floating && app.ui.control_bar_bottom == bottom,
                "an older workspace docks the bar at its edge, bottom: {bottom}"
            );
            let old: UiState = serde_json::from_value(json!({"control_bar": true, "control_bar_bottom": bottom})).unwrap();
            assert!(!old.control_bar_floating && old.control_bar_bottom == bottom, "older preferences dock it at their edge, bottom: {bottom}");
        }
        // Saved floating at the first position: Reset after a move floats it there again.
        let mut app = self::app();
        app.ui.control_bar = true;
        app.ui.control_bar_floating = true;
        save_as(&mut app.ui, "First").unwrap();
        app.ui.control_bar_float_pos = Some([300.0, 90.0]);
        reset(&mut app);
        assert!(app.ui.control_bar_floating, "Reset floats the bar");
        assert_eq!(app.ui.control_bar_float_pos, None, "at the first position, as the workspace was saved");
        let odd: UiState = serde_json::from_value(json!({"control_bar_floating": true, "control_bar_float_pos": [1e39, 5.0]})).unwrap();
        assert_eq!(odd.sanitized().control_bar_float_pos, None, "a position out of range is dropped");
    }

    /// A workspace keeps the groups of Control bar options its panel menu has off: switching
    /// brings each workspace's back, Reset turns a built-in workspace's on again, and they survive
    /// the preferences' JSON. A workspace or preferences saved without them, or with groups the bar
    /// does not have, show every group, or the ones they name that it has.
    #[test]
    fn saved_workspaces_restore_the_control_bar_groups() {
        let hidden = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<BTreeSet<String>>();
        let mut app = app();
        app.ui.control_bar = true;
        app.ui.control_bar_hidden_groups = hidden(&["opacity", "transform"]);
        save_as(&mut app.ui, "Lean").unwrap();
        switch(&mut app, ESSENTIALS).unwrap();
        assert!(app.ui.control_bar_hidden_groups.is_empty(), "Essentials shows every group");
        app.ui.control_bar_hidden_groups = hidden(&["snapping"]);
        switch(&mut app, "Lean").unwrap();
        assert_eq!(app.ui.control_bar_hidden_groups, hidden(&["opacity", "transform"]), "the saved workspace's groups");
        switch(&mut app, ESSENTIALS).unwrap();
        assert_eq!(app.ui.control_bar_hidden_groups, hidden(&["snapping"]), "Essentials as it was left");
        reset(&mut app);
        assert!(app.ui.control_bar_hidden_groups.is_empty(), "Reset Essentials shows every group again");
        switch(&mut app, "Lean").unwrap();
        let id = id_of(&app.ui, "Lean");
        let json = serde_json::to_value(&app.ui).unwrap();
        assert_eq!(json["workspaces"]["records"][id.as_str()]["controlBarHiddenGroups"], json!(["opacity", "transform"]));
        let back: UiState = serde_json::from_value(json).unwrap();
        assert_eq!(back.control_bar_hidden_groups, hidden(&["opacity", "transform"]), "kept in the preferences");
        assert_eq!(back.workspaces.records[&id].control_bar_hidden_groups, hidden(&["opacity", "transform"]), "kept with the workspace");
        let mut old = serde_json::to_value(&back.workspaces.records[&id]).unwrap();
        assert!(old.as_object_mut().unwrap().remove("controlBarHiddenGroups").is_some());
        let old: WorkspaceRecord = serde_json::from_value(old).unwrap();
        apply_record(&mut app.ui, &old);
        assert!(app.ui.control_bar_hidden_groups.is_empty(), "an older workspace shows every group");
        let mut prefs = serde_json::to_value(&back).unwrap();
        prefs["control_bar_hidden_groups"] = json!(["opacity", "stroke", 3, "paragraph"]);
        prefs["workspaces"]["records"][id.as_str()]["controlBarHiddenGroups"] = json!("opacity");
        let read: UiState = serde_json::from_value(prefs.clone()).unwrap();
        assert_eq!(read.control_bar_hidden_groups, hidden(&["opacity", "paragraph"]), "groups the bar does not have are dropped");
        assert!(read.workspaces.records[&id].control_bar_hidden_groups.is_empty(), "a value that is not a list shows every group");
        prefs.as_object_mut().unwrap().remove("control_bar_hidden_groups");
        let read: UiState = serde_json::from_value(prefs).unwrap();
        assert!(read.control_bar_hidden_groups.is_empty(), "older preferences show every group");
    }

    /// A workspace keeps the Contextual Task Bar's actions its Bar Actions has off: switching
    /// brings each workspace's back, Reset turns a built-in workspace's on again, and they survive
    /// the preferences' JSON. A workspace saved without them, or with ids the bar does not have,
    /// shows every action, or the ones it names that the bar has.
    #[test]
    fn saved_workspaces_restore_the_task_bar_actions() {
        let hidden = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<BTreeSet<String>>();
        let mut app = app();
        app.ui.task_bar_hidden_actions = hidden(&["duplicate", "fill"]);
        save_as(&mut app.ui, "Lean").unwrap();
        switch(&mut app, ESSENTIALS).unwrap();
        assert!(app.ui.task_bar_hidden_actions.is_empty(), "Essentials shows every action");
        app.ui.task_bar_hidden_actions = hidden(&["simplify"]);
        switch(&mut app, "Lean").unwrap();
        assert_eq!(app.ui.task_bar_hidden_actions, hidden(&["duplicate", "fill"]), "the saved workspace's actions");
        switch(&mut app, ESSENTIALS).unwrap();
        assert_eq!(app.ui.task_bar_hidden_actions, hidden(&["simplify"]), "Essentials as it was left");
        reset(&mut app);
        assert!(app.ui.task_bar_hidden_actions.is_empty(), "Reset Essentials shows every action again");
        switch(&mut app, "Lean").unwrap();
        let id = id_of(&app.ui, "Lean");
        let json = serde_json::to_value(&app.ui).unwrap();
        assert_eq!(json["workspaces"]["records"][id.as_str()]["taskBarHiddenActions"], json!(["duplicate", "fill"]));
        let back: UiState = serde_json::from_value(json).unwrap();
        assert_eq!(back.task_bar_hidden_actions, hidden(&["duplicate", "fill"]), "kept in the preferences");
        assert_eq!(back.workspaces.records[&id].task_bar_hidden_actions, hidden(&["duplicate", "fill"]), "kept with the workspace");
        let mut old = serde_json::to_value(&back.workspaces.records[&id]).unwrap();
        assert!(old.as_object_mut().unwrap().remove("taskBarHiddenActions").is_some());
        let old: WorkspaceRecord = serde_json::from_value(old).unwrap();
        apply_record(&mut app.ui, &old);
        assert!(app.ui.task_bar_hidden_actions.is_empty(), "an older workspace shows every action");
        let mut prefs = serde_json::to_value(&back).unwrap();
        prefs["workspaces"]["records"][id.as_str()]["taskBarHiddenActions"] = json!(["fill", "teleport", 3]);
        let read: UiState = serde_json::from_value(prefs.clone()).unwrap();
        assert_eq!(read.workspaces.records[&id].task_bar_hidden_actions, hidden(&["fill"]), "ids the bar does not have are dropped");
        prefs["workspaces"]["records"][id.as_str()]["taskBarHiddenActions"] = json!("fill");
        let read: UiState = serde_json::from_value(prefs).unwrap();
        assert!(read.workspaces.records[&id].task_bar_hidden_actions.is_empty(), "a value that is not a list shows every action");
    }

    fn units(app: &VectorcraftApp) -> UnitOverrides {
        app.ui.workspace_units
    }

    fn mm_type() -> UnitOverrides {
        UnitOverrides { type_size: Some(vectorcraft_doc::Unit::Millimeters), ..UnitOverrides::default() }
    }

    /// A user workspace saves its units: switching away follows Preferences again, switching back
    /// and Reset bring them back, New Workspace starts with a copy, and they are kept in the
    /// preferences' JSON. A workspace saved without them follows Preferences.
    #[test]
    fn a_saved_workspace_keeps_its_units_through_switch_reset_and_a_reload() {
        let mut app = app();
        save_as(&mut app.ui, "Metric").unwrap();
        set_units(&mut app, &json!({"type": "millimeters"})).unwrap();
        assert_eq!(app.session.type_unit(), vectorcraft_doc::Unit::Millimeters);
        switch(&mut app, ESSENTIALS).unwrap();
        assert!(units(&app).is_empty() && app.session.unit_overrides.is_empty(), "Essentials follows Preferences");
        assert_eq!(app.session.type_unit(), vectorcraft_doc::Unit::Points);
        switch(&mut app, "Metric").unwrap();
        assert_eq!(app.session.unit_overrides, mm_type());
        reset(&mut app);
        assert_eq!(units(&app), mm_type(), "Reset keeps the units a user workspace saved");
        save_as(&mut app.ui, "Metric copy").unwrap();
        assert_eq!(app.ui.workspaces.records[&id_of(&app.ui, "Metric copy")].units, mm_type(), "New Workspace starts with a copy");
        let id = id_of(&app.ui, "Metric");
        let json = serde_json::to_value(&app.ui).unwrap();
        assert_eq!(json["workspaces"]["records"][id.as_str()]["units"], json!({"type": "millimeters"}));
        let back: UiState = serde_json::from_value(json).unwrap();
        assert_eq!(back.workspaces.records[&id].units, mm_type());
        let mut old = serde_json::to_value(&back.workspaces.records[&id]).unwrap();
        assert!(old.as_object_mut().unwrap().remove("units").is_some());
        let old: WorkspaceRecord = serde_json::from_value(old).unwrap();
        assert!(old.units.is_empty(), "a workspace saved without units follows Preferences");
    }

    /// New Workspace copies the units and leaves them with the workspace it was made from.
    #[test]
    fn new_workspace_leaves_the_units_with_the_workspace_it_was_made_from() {
        let mut app = app();
        set_units(&mut app, &json!({"type": "millimeters"})).unwrap();
        save_as(&mut app.ui, "Copy").unwrap();
        switch(&mut app, ESSENTIALS).unwrap();
        assert_eq!(app.ui.workspace_units, mm_type());
        assert_eq!(app.session.unit_overrides, mm_type());
        switch(&mut app, "Copy").unwrap();
        assert_eq!(app.ui.workspace_units, mm_type());
        assert_eq!(app.session.unit_overrides, mm_type());
    }

    /// Units set in a built-in workspace are a change to it: kept across a switch away and back,
    /// dropped by Reset, which leaves the built-in's (none).
    #[test]
    fn reset_drops_units_set_in_a_built_in_workspace() {
        let mut app = app();
        switch(&mut app, "Typography").unwrap();
        set_units(&mut app, &json!({"type": "millimeters", "stroke": "Inches"})).unwrap();
        assert!(app.ui.workspaces.records.is_empty(), "a built-in saves nothing");
        switch(&mut app, ESSENTIALS).unwrap();
        switch(&mut app, "Typography").unwrap();
        assert_eq!(units(&app).stroke, Some(vectorcraft_doc::Unit::Inches), "as it was left");
        reset(&mut app);
        assert!(units(&app).is_empty() && app.session.unit_overrides.is_empty(), "{:?}", units(&app));
    }

    /// Null follows Preferences again, a key left out keeps its unit, and a bad request changes
    /// nothing, even when an earlier key in it was good.
    #[test]
    fn set_units_refuses_bad_requests_and_changes_nothing() {
        let mut app = app();
        set_units(&mut app, &json!({"type": "millimeters", "stroke": "picas"})).unwrap();
        let before = units(&app);
        for bad in [
            json!({"stroke": "inches", "general": "points"}),
            json!({"stroke": "inches", "asianType": "q"}),
            json!({"stroke": "inches", "type": "ha"}),
            json!({"stroke": "furlongs"}),
            json!({"stroke": 3}),
            json!([]),
        ] {
            assert!(set_units(&mut app, &bad).is_err(), "{bad}");
            assert_eq!((units(&app), app.session.unit_overrides), (before, before), "{bad}");
        }
        set_units(&mut app, &json!({"type": null})).unwrap();
        assert_eq!(units(&app).type_size, None);
        assert_eq!(units(&app).stroke, Some(vectorcraft_doc::Unit::Picas), "a key left out keeps its unit");
        let listed = app.run("window.workspace.list", json!({})).unwrap();
        assert_eq!(listed["units"], json!({"stroke": "picas"}));
    }

    /// Workspace Options shows the current units, and OK sets the ones picked; Follow Preferences
    /// clears one.
    #[test]
    fn workspace_options_shows_and_sets_the_current_workspaces_units() {
        use crate::tests::{panel_harness::Panel, picks::dialogs};
        use craft::ui::contract::Role;
        let mut app = app();
        set_units(&mut app, &json!({"stroke": "picas"})).unwrap();
        let mut panel = Panel::new(app, dialogs);
        panel.app().run("window.workspace.options", json!({})).unwrap();
        panel.frame();
        assert_eq!(panel.value_role("Stroke", Role::COMBO_BOX).as_deref(), Some("Picas"));
        assert_eq!(panel.value_role("Type", Role::COMBO_BOX).as_deref(), Some("Follow Preferences"));
        panel.click_role("Type", Role::COMBO_BOX);
        assert!(!panel.shows("Ha"));
        panel.click("Q");
        panel.click_role("Stroke", Role::COMBO_BOX);
        assert!(!panel.shows("Q") && !panel.shows("Ha"));
        panel.click("Follow Preferences");
        panel.click("OK");
        assert_eq!(units(&panel.app()), UnitOverrides { type_size: Some(vectorcraft_doc::Unit::Q), stroke: None });
    }

    /// OK in Workspace Options sets nothing once another workspace has become current, and the
    /// dialog stays open; without a window the command is an error.
    #[test]
    fn workspace_options_does_not_set_another_workspaces_units() {
        use crate::tests::{panel_harness::Panel, picks::dialogs};
        use craft::ui::contract::Role;
        assert!(app().run("window.workspace.options", json!({})).is_err(), "no window");
        let mut panel = Panel::new(app(), dialogs);
        panel.app().run("window.workspace.options", json!({})).unwrap();
        panel.frame();
        panel.click_role("Type", Role::COMBO_BOX);
        panel.click("Millimeters");
        panel.app().run("window.workspace", json!({"name": "Painting"})).unwrap();
        panel.frame();
        panel.click("OK");
        assert!(units(&panel.app()).is_empty(), "{:?}", units(&panel.app()));
        assert!(panel.value_role("Type", Role::COMBO_BOX).is_some(), "the dialog stays open");
        panel.app().run("window.workspace", json!({"name": ESSENTIALS})).unwrap();
        assert!(units(&panel.app()).is_empty(), "Essentials was not changed either");
    }

    /// OK sets only changed rows, preserving units updated by automation while the dialog is open.
    #[test]
    fn workspace_options_sets_only_the_rows_changed() {
        use crate::tests::{panel_harness::Panel, picks::dialogs};
        use craft::ui::contract::Role;
        let mut panel = Panel::new(app(), dialogs);
        panel.app().run("window.workspace.options", json!({})).unwrap();
        panel.frame();
        panel.click_role("Type", Role::COMBO_BOX);
        panel.click("Millimeters");
        panel.app().run("window.workspace.setUnits", json!({"stroke": "inches"})).unwrap();
        panel.frame();
        panel.click("OK");
        assert_eq!(
            units(&panel.app()),
            UnitOverrides { stroke: Some(vectorcraft_doc::Unit::Inches), type_size: Some(vectorcraft_doc::Unit::Millimeters) }
        );
    }

    /// Switching away and back before the next frame cannot revive an old opening, including
    /// when New Workspace made the other workspace current. Canceling and reopening starts fresh.
    #[test]
    fn workspace_options_stays_invalid_after_returning_to_its_workspace() {
        use crate::tests::{panel_harness::Panel, picks::dialogs};
        use craft::ui::contract::Role;
        for (command, name) in [("window.workspace", "Painting"), ("window.workspace.new", "Copy")] {
            let mut app = app();
            save_as(&mut app.ui, "Custom").unwrap();
            let mut panel = Panel::new(app, dialogs);
            panel.app().run("window.workspace.options", json!({})).unwrap();
            panel.frame();
            panel.click_role("Type", Role::COMBO_BOX);
            panel.click("Millimeters");
            panel.app().run(command, json!({"name": name})).unwrap();
            panel.app().run(command, json!({"name": "Custom"})).unwrap();
            panel.click("OK");
            assert!(units(&panel.app()).is_empty(), "{command} must invalidate the old opening");
            assert!(panel.value_role("Type", Role::COMBO_BOX).is_some(), "the refused dialog stays open");
            panel.click("Cancel");
            panel.app().run("window.workspace.options", json!({})).unwrap();
            panel.frame();
            panel.click_role("Type", Role::COMBO_BOX);
            panel.click("Millimeters");
            panel.click("OK");
            assert_eq!(units(&panel.app()), mm_type(), "a fresh opening can be confirmed");
        }
    }

    /// Failed transitions and selecting or saving the current workspace leave the opening valid.
    #[test]
    fn workspace_options_accepts_without_a_successful_transition() {
        use crate::tests::{panel_harness::Panel, picks::dialogs};
        use craft::ui::contract::Role;
        let mut app = app();
        save_as(&mut app.ui, "Custom").unwrap();
        let mut panel = Panel::new(app, dialogs);
        panel.app().run("window.workspace.options", json!({})).unwrap();
        panel.frame();
        panel.click_role("Type", Role::COMBO_BOX);
        panel.click("Millimeters");
        assert!(panel.app().run("window.workspace", json!({"name": "Missing"})).is_err());
        assert!(panel.app().run("window.workspace.new", json!({"name": ""})).is_err());
        panel.app().run("window.workspace", json!({"name": "Custom"})).unwrap();
        panel.app().run("window.workspace.new", json!({"name": "Custom"})).unwrap();
        panel.click("OK");
        assert_eq!(units(&panel.app()), mm_type());
        let closed = panel.app().dialogs().unwrap().with(|host| host.open_serial(dialog_id(crate::dialogs::workspace_options::KIND)).is_none());
        assert!(closed, "the accepted dialog closes");
    }

    /// Reloading preferences cannot revive a dialog invalidated by a workspace round trip.
    #[test]
    fn workspace_options_stays_invalid_after_interface_state_is_reloaded() {
        use crate::tests::{panel_harness::Panel, picks::dialogs};
        use craft::ui::contract::Role;
        let mut panel = Panel::new(app(), dialogs);
        panel.app().run("window.workspace.options", json!({})).unwrap();
        panel.frame();
        panel.click_role("Type", Role::COMBO_BOX);
        panel.click("Millimeters");
        panel.app().run("window.workspace", json!({"name": "Painting"})).unwrap();
        panel.app().run("window.workspace", json!({"name": ESSENTIALS})).unwrap();
        let saved = serde_json::to_value(&panel.app().ui).unwrap();
        panel.app().ui = serde_json::from_value::<UiState>(saved).unwrap().sanitized();
        panel.click("OK");
        assert!(units(&panel.app()).is_empty(), "reloading must not validate the old opening");
        assert!(panel.value_role("Type", Role::COMBO_BOX).is_some(), "the refused dialog stays open");
    }
}
