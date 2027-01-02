//! Window › Toolbars › New Toolbar (#1759): toolbars the user makes and names. Each toolbar is a
//! `toolbar:<id>` panel of the dock layout that floats when it is made; the dock draws it, moves it,
//! docks it into columns and floats it again (`panel_docking`, `toolbar::rail_view`). This module is
//! what the dock does not know: the toolbars' records (`CustomToolbar`, kept with the workspace they
//! were made in), their names, the commands that make, copy, rename, delete, show and list them, the
//! Add Tool… menu in a toolbar's footer, and the New Toolbar and Manage Toolbars dialogs.
//!
//! The ••• button at a toolbar's foot opens the All Tools drawer beside it, and tools dragged from the
//! drawer fill it (`edit_toolbar`, with the `toolbar` param of its commands). The + button above it
//! opens Add Tool…, a menu of every tool where a click adds the tool at the end, and whose Remove Tool
//! items take tools out: VectorCraft's own way to fill a toolbar without a drag. The same menu's Add
//! Command submenu searches the Command Palette's results and the menu bar's items, and its Add Menu
//! Item submenu lists the menu bar ([`items`]); both add a command button after the tools, which runs
//! what the command's menu item runs (`toolbar.addCommand`, `toolbar.removeCommand`). With User Interface › Add
//! Tool… Menu in Submenus on, as it is by default, the menu has an Add Tool submenu with a submenu of tools for each
//! heading; off, it lists every tool itself (VectorCraft's own). A button shows
//! its command's icon where it has one, and its Rename Button… gives it a label of its own
//! (`toolbar.renameCommand`); command buttons are VectorCraft's own. Each toolbar is listed under
//! Window › Toolbars, where its item shows or hides it. Window › Toolbars › Manage Toolbars (also in
//! the drawer's menu) renames, copies and deletes them.
//!
//! Behavior from the public documentation:
//! <https://helpx.adobe.com/illustrator/using/tools.html> (Create and manage toolbars: New Toolbar
//! from Window › Toolbars or the drawer's flyout menu, a name and OK make a blank toolbar, its Edit
//! Toolbar button opens the drawer to add tools, and a toolbar stays in the workspace it is made in.
//! Manage toolbars: Manage Toolbars from Window › Toolbars or the drawer's flyout menu; a new name
//! typed for the selected toolbar renames it, + copies the selected toolbar or, with none selected,
//! makes a new one, and Delete deletes it).

use std::collections::BTreeSet;

use craft::behavior::IconId;
use craft::behavior::dock::{Action, DockEdge, DockPlacement, Target};
use craft::behavior::overlay::Side;
use craft::ui::buttons::{Arrangement, Button, IconButton};
use craft::ui::contract::overlay::Anchor;
use craft::ui::contract::{Bind, Gap, PopupKind, Props as _, Show as _, ShowContainer as _, Sizing, TooltipSpec, Trigger};
use craft::ui::dialog::DialogResult;
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::layout_components::Row;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::patterns::form_dialogs::{
    DialogFields, FieldValue, HostedListManager, HostedParamDialog, ListManagerAction, ListManagerChoice, ListManagerEntry, ListManagerWords, Param,
    ParamDialog, ParamKind, ParamResult,
};
use craft::ui::runtime::commands::{self, CommandRef};
use craft::ui::runtime::env::with_env;
use craft::ui::text::TextField;
use egui::pos2;
use serde_json::{Value, json};
use vectorcraft_tools::{ToolInfo, tool_info};

use crate::state::{CustomToolbar, UiState};
use crate::toolbar::Owner;
use crate::{VectorcraftApp, panel_docking};

pub(crate) mod icons;
pub(crate) mod items;

/// The most toolbars a workspace keeps.
pub(crate) const MAX: usize = 64;
/// The most characters a toolbar's name has.
const MAX_NAME: usize = 200;
/// The most command buttons a toolbar holds.
const MAX_COMMANDS: usize = 200;
/// The most characters a command button's own label has (Rename Button…).
const MAX_LABEL: usize = 64;
/// Where the first toolbar made floats, right of the Tools panel; the next ones go lower.
const NEW_AT: [f32; 2] = [96.0, 120.0];
/// The kind every Manage Toolbars entry has: all of them rename in place.
const ENTRY_KIND: u32 = 0;
/// The key of New Toolbar's dialog.
const NEW_KEY: &str = "window.toolbar.new";
/// The key of Manage Toolbars' dialog.
const MANAGE_KEY: &str = "window.toolbar.manage";
/// The key of Rename Button's dialog.
const RENAME_KEY: &str = "toolbar.renameCommand";
/// The id of Manage Toolbars' copy action.
const DUPLICATE: &str = "duplicate";
/// The id the framework gives the delete action ([`ListManagerAction::delete`]).
const DELETE: &str = "delete";

/// A toolbar's name without leading and trailing spaces, in lowercase. Names with the same key are
/// the same name: lookups, the check that a name is free and sanitizing compare keys.
pub(crate) fn key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// The dock panel of the toolbar with id `id`.
pub(crate) fn panel_id(id: u32) -> String {
    format!("toolbar:{id}")
}

/// Whether `bar` is on, as Window › Toolbars checks it: its panel is in the layout, though Tab may hide it for now.
pub(crate) fn is_on(ui: &UiState, bar: &CustomToolbar) -> bool {
    panel_docking::layout_of(ui).contains(&panel_id(bar.id))
}

/// The toolbar named `name`, whatever its case.
pub(crate) fn find<'a>(ui: &'a UiState, name: &str) -> Option<&'a CustomToolbar> {
    let k = key(name);
    ui.custom_toolbars.iter().find(|b| key(&b.name) == k)
}

pub(crate) fn find_mut<'a>(ui: &'a mut UiState, name: &str) -> Option<&'a mut CustomToolbar> {
    let k = key(name);
    ui.custom_toolbars.iter_mut().find(|b| key(&b.name) == k)
}

/// The `toolbar` param: the name of a toolbar made with New Toolbar, as it was given (none or
/// null: the Tools panel's toolbar).
pub(crate) fn target(ui: &UiState, p: &Value) -> Result<Option<String>, String> {
    match p.get("toolbar") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let name = v.as_str().ok_or("toolbar (a toolbar's name) must be a string")?;
            find(ui, name).map(|b| Some(b.name.clone())).ok_or_else(|| format!("no toolbar named `{name}`"))
        }
    }
}

/// The toolbar the open All Tools drawer edits: one made with New Toolbar, or none for the Tools
/// panel's toolbar (and while the drawer is closed).
pub(crate) fn drawer_target(ui: &UiState) -> Option<&str> {
    ui.drawer_toolbar.as_deref().filter(|_| ui.tools_drawer)
}

/// The lowest id from 1 that `taken` does not hold.
fn lowest_free(taken: impl Fn(u32) -> bool) -> u32 {
    (1..).find(|id| !taken(*id)).unwrap_or(1)
}

/// The id a toolbar made now gets: the lowest that no toolbar has and that names no panel of the current workspace's
/// saved layout, where Reset would open the new toolbar in the place of a deleted one.
fn next_id(ui: &UiState) -> u32 {
    let set = &ui.workspaces.set;
    let saved = set.saved.iter().find(|w| w.id == set.current).map(|w| &w.layout);
    lowest_free(|id| {
        ui.custom_toolbars.iter().any(|b| b.id == id)
            || saved.is_some_and(|ws| {
                let panel = panel_id(id);
                ws.layout().contains(&panel) || ws.hidden().iter().any(|(hidden, _)| hidden == &panel)
            })
    })
}

/// `name` as a toolbar's name: trimmed, not empty, at most [`MAX_NAME`] characters and not the name
/// of any toolbar but the one at `except`.
fn valid_name(ui: &UiState, name: &str, except: Option<usize>) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("toolbar name can't be empty".into());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!("a toolbar name has at most {MAX_NAME} characters"));
    }
    if ui.custom_toolbars.iter().enumerate().any(|(i, b)| Some(i) != except && key(&b.name) == key(name)) {
        return Err(format!("there is already a toolbar named `{name}`"));
    }
    Ok(name.to_string())
}

/// The first free "Toolbar N".
fn blank_name(ui: &UiState) -> String {
    (1..).map(|i| format!("Toolbar {i}")).find(|n| find(ui, n).is_none()).unwrap_or_default()
}

/// Floats the panel of toolbar `id` `width` points wide (the dock's float width for it when `width` is
/// not positive), at the first step from `first` of the cascade
/// from `from` (16 right and 24 down a step) where no other toolbar's window sits, and brings it into
/// view, which ends a Tab hide.
fn float_new(app: &mut VectorcraftApp, id: u32, from: [f32; 2], first: u32, width: f32) -> Result<(), String> {
    let layout = panel_docking::layout_of(&app.ui);
    let at = |n: u32| pos2(from[0] + 16.0 * n as f32, from[1] + 24.0 * n as f32);
    let sits = |p: egui::Pos2| {
        let others = app.ui.custom_toolbars.iter().filter(|b| b.id != id);
        others.filter_map(|b| panel_docking::floating_window(layout, &panel_id(b.id))).any(|w| w.rect.min.distance(p) < 0.5)
    };
    let n = (first..=first + MAX as u32).find(|&n| !sits(at(n))).unwrap_or(first);
    let panel = panel_id(id);
    panel_docking::place_floating(app, &panel, at(n), width)?;
    panel_docking::show_panels_for(app, &panel);
    Ok(())
}

/// Make a blank toolbar named `name`, floating and shown; returns its name.
pub(crate) fn create(app: &mut VectorcraftApp, name: &str) -> Result<String, String> {
    let name = valid_name(&app.ui, name, None)?;
    if app.ui.custom_toolbars.len() >= MAX {
        return Err(format!("a workspace keeps at most {MAX} toolbars"));
    }
    let id = next_id(&app.ui);
    app.ui.custom_toolbars.push(blank(id, name.clone()));
    float_new(app, id, NEW_AT, 0, 0.0)?;
    Ok(name)
}

/// A toolbar with no tools, called `name`, whose panel is `toolbar:<id>`.
fn blank(id: u32, name: String) -> CustomToolbar {
    CustomToolbar {
        id,
        name,
        slots: Vec::new(),
        last_used: Default::default(),
        shown: true,
        pos: [0.0; 2],
        dock: None,
        dock_right: false,
        slot_tool: Default::default(),
        double: false,
        floating: Vec::new(),
        commands: Vec::new(),
        labels: Default::default(),
    }
}

/// Where the toolbar named `name` is in the list, whatever its case.
fn index(ui: &UiState, name: &str) -> Result<usize, String> {
    let k = key(name);
    ui.custom_toolbars.iter().position(|b| key(&b.name) == k).ok_or_else(|| format!("no toolbar named `{name}`"))
}

/// The All Tools drawer beside the toolbar named `old` closes when it is deleted or hidden (`new` is
/// `None`) or renamed; a new name that changes only the case leaves it open on the new name.
fn close_drawer(ui: &mut UiState, old: &str, new: Option<&str>) {
    if drawer_target(ui).map(key) != Some(key(old)) {
        return;
    }
    match new.filter(|n| key(n) == key(old)) {
        Some(same) => ui.drawer_toolbar = Some(same.to_string()),
        None => {
            ui.tools_drawer = false;
            ui.drawer_toolbar = None;
        }
    }
}

/// Closes the panels `panels`. One that is hidden is not in the layout, which is the state closing
/// asks for, so a refusal is not an error.
fn close_panels(app: &mut VectorcraftApp, panels: Vec<String>) {
    let ctx = app.ui_ctx.clone();
    for panel in panels {
        panel_docking::apply(app, ctx.as_ref(), vec![Action::close(panel)]).ok();
    }
}

/// Give the toolbar named `name` the name `to`; returns the new name. Its panel keeps its id, so the
/// window and anything dragging it stay.
pub(crate) fn rename(ui: &mut UiState, name: &str, to: &str) -> Result<String, String> {
    let k = index(ui, name);
    let to = valid_name(ui, to, k.as_ref().ok().copied())?;
    let k = k?;
    let old = ui.custom_toolbars.get(k).map(|b| b.name.clone()).unwrap_or_default();
    close_drawer(ui, &old, Some(&to));
    if let Some(b) = ui.custom_toolbars.get_mut(k) {
        b.name.clone_from(&to);
    }
    Ok(to)
}

/// A copy of the toolbar named `name`, with its tools, floating a little below its window (further
/// down while an earlier copy is there) and called "`name` Copy" (then "`name` Copy 2"…); without
/// `name`, a blank toolbar called "Toolbar N". Returns the new toolbar's name.
pub(crate) fn duplicate(app: &mut VectorcraftApp, name: Option<&str>) -> Result<String, String> {
    let Some(name) = name else {
        let name = blank_name(&app.ui);
        return create(app, &name);
    };
    let k = index(&app.ui, name)?;
    if app.ui.custom_toolbars.len() >= MAX {
        return Err(format!("a workspace keeps at most {MAX} toolbars"));
    }
    let Some(mut copy) = app.ui.custom_toolbars.get(k).cloned() else { return Err(format!("no toolbar named `{name}`")) };
    // A long name is shortened so that "Copy" and its number fit in MAX_NAME characters.
    let stem: String = copy.name.chars().take(MAX_NAME - " Copy 64".len()).collect();
    let base = format!("{} Copy", stem.trim_end());
    let ui = &app.ui;
    copy.name = std::iter::once(base.clone()).chain((2..).map(|i| format!("{base} {i}"))).find(|n| find(ui, n).is_none()).unwrap_or_default();
    let source = panel_docking::floating_window(panel_docking::layout_of(&app.ui), &panel_id(copy.id)).map(|w| w.rect);
    copy.id = next_id(&app.ui);
    let (id, name) = (copy.id, copy.name.clone());
    icons::register_for(copy.commands.iter().map(String::as_str));
    app.ui.custom_toolbars.push(copy);
    match source {
        Some(r) => float_new(app, id, [r.min.x, r.min.y], 1, r.width())?,
        None => float_new(app, id, NEW_AT, 0, 0.0)?,
    }
    Ok(name)
}

/// Delete the toolbar named `name`, with the groups torn off it.
pub(crate) fn delete(app: &mut VectorcraftApp, name: &str) -> Result<(), String> {
    let k = index(&app.ui, name)?;
    let Some(bar) = app.ui.custom_toolbars.get(k) else { return Err(format!("no toolbar named `{name}`")) };
    let (id, bar_name) = (bar.id, bar.name.clone());
    let mut panels = crate::toolbar::open_strips(app, &Owner::Toolbar(id));
    panels.push(panel_id(id));
    close_drawer(&mut app.ui, &bar_name, None);
    close_panels(app, panels);
    app.ui.custom_toolbars.remove(k);
    Ok(())
}

/// Keep named toolbars, each name once whatever its case and at most [`MAX_NAME`] characters, of
/// known tools, each once in its toolbar, each group's tool chosen last only when the group holds it,
/// at most [`MAX_COMMANDS`] command buttons, each command once and none for a tool or a command
/// toolbars hold no more ([`items::retired`]), and each with an
/// id of its own: one saved without an id or repeating an earlier toolbar's gets the lowest id nobody
/// holds (a hand-edited preferences file or workspace). A command that is not known now stays: it may
/// be an uninstalled plug-in's. A button's own label loses the spaces at its ends, and stays only while
/// the toolbar holds its command and [`check_label`] takes it and it is not empty. The saved
/// preferences and a workspace switched to read their toolbars back through here, and the command
/// icon set is registered when a kept toolbar holds one of its commands ([`icons::register_for`]).
/// A button for a command that a click can't run without values becomes the button of the command
/// that asks for them, when a toolbar can hold that one ([`items::saved_id`]), and keeps its own
/// label. When several saved buttons become one, the first of their labels that can stay is its label.
pub(crate) fn sanitize(bars: &mut Vec<CustomToolbar>) {
    let mut names = BTreeSet::new();
    bars.retain_mut(|b| {
        b.name = b.name.trim().to_string();
        let mut seen = BTreeSet::new();
        for s in &mut b.slots {
            s.retain(|id| vectorcraft_tools::plugin_tool::kept_in_toolbars(id) && seen.insert(id.clone()));
        }
        b.slots.retain(|s| !s.is_empty());
        let labels = std::mem::take(&mut b.labels);
        let label = |id: &String| labels.get(id).and_then(|label| check_label(label).ok()).filter(|label| !label.is_empty());
        let mut commands = BTreeSet::new();
        b.commands.retain_mut(|id| {
            let now = items::saved_id(id);
            if now.trim().is_empty() || now.starts_with("tool:") || items::retired(&now) {
                return false;
            }
            if let Some(label) = label(id) {
                b.labels.entry(now.clone()).or_insert_with(|| label.to_string());
            }
            if !commands.insert(now.clone()) {
                return false;
            }
            *id = now;
            true
        });
        b.commands.truncate(MAX_COMMANDS);
        let held = &b.commands;
        b.labels.retain(|id, _| held.contains(id));
        // A canonical label left over from an older save is a fallback.
        for id in held {
            if let Some(label) = label(id) {
                b.labels.entry(id.clone()).or_insert_with(|| label.to_string());
            }
        }
        let old = std::mem::take(&mut b.last_used);
        for slot in &b.slots {
            // The tools of plug-ins at the start of a group lead it only while they are installed, so each of them
            // and the first built-in tool may be the one the group's memory is kept under.
            let built_in = slot.iter().position(|id| vectorcraft_tools::plugin_tool::plugin_id(id).is_none());
            for first in slot.iter().take(built_in.map_or(slot.len(), |at| at + 1)) {
                let at = crate::toolbar::slot_id(first);
                if let Some(tool) = old.get(at).filter(|t| slot.contains(t)) {
                    b.last_used.set(at, tool.clone());
                }
            }
        }
        !b.name.is_empty() && b.name.chars().count() <= MAX_NAME && names.insert(key(&b.name))
    });
    bars.truncate(MAX);
    let mut held = BTreeSet::new();
    let needy: Vec<usize> = bars.iter().enumerate().filter(|(_, b)| b.id == 0 || !held.insert(b.id)).map(|(k, _)| k).collect();
    for k in needy {
        let id = lowest_free(|id| held.contains(&id));
        held.insert(id);
        if let Some(b) = bars.get_mut(k) {
            b.id = id;
        }
    }
    icons::register_for(bars.iter().flat_map(|b| b.commands.iter().map(String::as_str)));
}

/// Close the strips torn off toolbar `id` whose group it no longer holds (a group that is gone, now
/// starts with another tool or holds one tool alone goes back); the others show the group's tools as
/// they are, since a strip reads them from the toolbar's slot.
pub(crate) fn keep_strips(app: &mut VectorcraftApp, id: u32) {
    if app.ui.custom_toolbars.iter().any(|b| b.id == id) {
        crate::toolbar::close_gone_strips(app, &Owner::Toolbar(id));
    }
}

/// Shows or hides the panel of toolbar `name` (none: toggles); returns whether it shows. Showing ends
/// a Tab hide; hiding closes the drawer that edits it.
fn set_shown(app: &mut VectorcraftApp, name: &str, show: Option<bool>) -> Result<bool, String> {
    let bar = find(&app.ui, name).ok_or_else(|| format!("no toolbar named `{name}`"))?;
    let (id, name) = (bar.id, bar.name.clone());
    let panel = panel_id(id);
    // Shown whether or not Tab hides the panels now: showing one then ends the hide.
    let shown = panel_docking::showing(&app.ui, &panel);
    let show = show.unwrap_or(!shown);
    if !show {
        crate::toolbar::strips_follow(app, &Owner::Toolbar(id), false);
        close_panels(app, vec![panel]);
        close_drawer(&mut app.ui, &name, None);
        return Ok(false);
    }
    if !shown {
        // A hidden panel comes back where it was.
        app.run("window.panel.dock", json!({ "panel": panel }))?;
        crate::toolbar::strips_follow(app, &Owner::Toolbar(id), true);
    }
    panel_docking::show_panels_for(app, &panel);
    Ok(true)
}

// ---------- docking and floating ----------

/// The window edge and column index from that edge where `panel` docks; none while it floats or is hidden.
fn docked_at(ui: &UiState, panel: &str) -> Option<(DockEdge, usize)> {
    panel_docking::column_of(panel_docking::layout_of(ui), panel).and_then(|(slot, _)| slot)
}

/// The window edge toolbar panel `panel` docks at: while docked, its edge; while it floats or is
/// hidden, the edge of the docked panel the dock records it left; else the left edge.
fn last_edge(ui: &UiState, panel: &str) -> DockEdge {
    let ws = &ui.dock_workspace;
    let left = ws.floated().iter().chain(ws.hidden()).find(|(p, _)| p == panel).and_then(|(_, at)| at.anchor.as_deref());
    docked_at(ui, panel).or_else(|| left.and_then(|anchor| docked_at(ui, anchor))).map_or(DockEdge::Start, |(edge, _)| edge)
}

/// The `side` param's name of `edge`.
fn side_name(edge: DockEdge) -> &'static str {
    if edge == DockEdge::End { "right" } else { "left" }
}

/// Where toolbar `bar` is: `{toolbar, floating, side, order, pos}`, as `window.toolbar.dock` and
/// `window.toolbar.float` return it.
fn placement(app: &VectorcraftApp, bar: &str) -> Result<Value, String> {
    let b = find(&app.ui, bar).ok_or_else(|| format!("no toolbar named `{bar}`"))?;
    let panel = panel_id(b.id);
    let docked = docked_at(&app.ui, &panel);
    let pos = panel_docking::floating_window(panel_docking::layout_of(&app.ui), &panel).map(|w| [w.rect.min.x, w.rect.min.y]);
    Ok(json!({
        "toolbar": b.name,
        "floating": docked.is_none(),
        "side": side_name(last_edge(&app.ui, &panel)),
        "order": docked.map(|(_, n)| n),
        "pos": pos,
    }))
}

/// `window.toolbar.dock`: docks the toolbar named `name` as a column of the dock on the `side` edge
/// (omitted: [`last_edge`]), at column `order` from the window edge (omitted: the innermost, or where it
/// is when it docks at that edge already). Bad params are errors and change nothing.
fn dock(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let name = p.get("name").and_then(Value::as_str).ok_or("name (a toolbar's name) is required")?;
    let bar = find(&app.ui, name).ok_or_else(|| format!("no toolbar named `{name}`"))?;
    let (id, panel, name) = (bar.id, panel_id(bar.id), bar.name.clone());
    let edge = match p.get("side") {
        None | Some(Value::Null) => last_edge(&app.ui, &panel),
        // `Start` and `End`, as panels take them, too.
        Some(Value::String(s)) if s.eq_ignore_ascii_case("left") || s.eq_ignore_ascii_case("start") => DockEdge::Start,
        Some(Value::String(s)) if s.eq_ignore_ascii_case("right") || s.eq_ignore_ascii_case("end") => DockEdge::End,
        Some(Value::String(s)) => return Err(format!("side is left or right, not `{s}`")),
        Some(v) => return Err(format!("side is left or right, not `{v}`")),
    };
    // A panel of each other column of that edge's dock, from the window edge inwards.
    let others: Vec<String> = panel_docking::edge_columns(panel_docking::layout_of(&app.ui), edge)
        .iter()
        .filter(|c| !c.panels().any(|q| *q == panel))
        .filter_map(|c| c.panels().next().cloned())
        .collect();
    let order = match p.get("order") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_u64().and_then(|n| usize::try_from(n).ok()).filter(|&n| n <= others.len()) {
            Some(n) => Some(n),
            None => return Err(format!("order is a whole number from 0 to {}, not `{v}`", others.len())),
        },
    };
    let here = docked_at(&app.ui, &panel).filter(|(e, _)| *e == edge).map(|(_, n)| n);
    if here.is_none() {
        // A new innermost column of that edge's dock; a hidden toolbar shows.
        let hidden = !panel_docking::layout_of(&app.ui).contains(&panel);
        app.run("window.panel.dock", json!({ "panel": panel, "side": if edge == DockEdge::End { "End" } else { "Start" } }))?;
        shown_again(app, id, hidden);
    }
    let now = docked_at(&app.ui, &panel).map(|(_, n)| n);
    if let Some(n) = order.filter(|n| Some(*n) != now) {
        let to = match others.get(n) {
            Some(anchor) => Target::at(anchor.clone(), DockPlacement::column(false)),
            None => match others.last() {
                Some(last) => Target::at(last.clone(), DockPlacement::column(true)),
                None => return placement(app, &name),
            },
        };
        let ctx = app.ui_ctx.clone();
        panel_docking::apply(app, ctx.as_ref(), vec![Action::move_panel(panel.clone(), to)])?;
    }
    // A toolbar where it was asked to go shows too, which ends a Tab hide.
    panel_docking::show_panels_for(app, &panel);
    placement(app, &name)
}

/// `window.toolbar.float`: floats the toolbar named `name` with its top-left corner at `x`, `y` in
/// window points (both or neither; neither: where the dock floats a panel, and a floating toolbar
/// stays where it is).
fn float(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let name = p.get("name").and_then(Value::as_str).ok_or("name (a toolbar's name) is required")?;
    let bar = find(&app.ui, name).ok_or_else(|| format!("no toolbar named `{name}`"))?;
    let (id, panel, name) = (bar.id, panel_id(bar.id), bar.name.clone());
    let coord = |k: &str| match p.get(k) {
        None | Some(Value::Null) => Some(None),
        Some(v) => v.as_f64().filter(|f| f.abs() <= 1e6).map(|f| Some(f as f32)),
    };
    let at = match (coord("x"), coord("y")) {
        (Some(Some(x)), Some(Some(y))) => Some(pos2(x, y)),
        (Some(None), Some(None)) => None,
        _ => return Err("x and y must both be numbers from -1000000 to 1000000".into()),
    };
    let window = panel_docking::floating_window(panel_docking::layout_of(&app.ui), &panel).map(|w| w.rect);
    let hidden = !panel_docking::layout_of(&app.ui).contains(&panel);
    match (at, window) {
        (Some(at), _) => panel_docking::place_floating(app, &panel, at, window.map_or(0.0, |r| r.width()))?,
        (None, None) => {
            app.run("window.panel.float", json!({ "panel": panel }))?;
        }
        (None, Some(_)) => {}
    }
    shown_again(app, id, hidden);
    // A toolbar floating already shows too, which ends a Tab hide.
    panel_docking::show_panels_for(app, &panel);
    placement(app, &name)
}

/// After a command showed toolbar `id`, which was `hidden`, the groups torn off it show again, as
/// Show Toolbar brings them back.
fn shown_again(app: &mut VectorcraftApp, id: u32, hidden: bool) {
    if hidden && panel_docking::layout_of(&app.ui).contains(&panel_id(id)) {
        crate::toolbar::strips_follow(app, &Owner::Toolbar(id), true);
    }
}

/// Opens New Toolbar: a name box whose OK is held while the name is refused, the refusal shown under
/// the row.
fn open_new(app: &mut VectorcraftApp) -> Result<(), String> {
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let fields = DialogFields::from_pairs([("name", blank_name(&app.ui))]);
    let dialog = HostedParamDialog::new(&ctx, NEW_KEY, fields, |fields| {
        ParamDialog::new(NEW_KEY, tl!("New Toolbar"), vec![Param::new("name", tl!("Name:"), ParamKind::text(""))]).values(Bind::bound(fields))
    });
    crate::dialogs::host::open_held(app, dialog, |app, answer: &ParamResult| {
        let name = match answer.fields.get("name") {
            Some(FieldValue::Text(name)) => name.clone(),
            _ => String::new(),
        };
        create(app, &name).map(|_| ())
    })
    .ok_or("no window")?;
    Ok(())
}

/// The id Manage Toolbars' dialog has on the host.
fn manage_id() -> craft::ui::dialog::DialogId {
    craft::ui::dialog::dialog_id(MANAGE_KEY)
}

/// Opens Manage Toolbars; one already open stays.
fn open_manage(app: &mut VectorcraftApp) -> Result<(), String> {
    let dialogs = app.dialogs().ok_or("no window")?;
    let words = ListManagerWords::default();
    // Copy is a row action that takes the selected entry like Edit does, so it starts from it.
    let mut copy = ListManagerAction::edit(&words);
    copy.id = DUPLICATE.into();
    copy.label = tl!("Duplicate Toolbar").into();
    let actions = vec![copy.keeps_open(), ListManagerAction::delete(&words), ListManagerAction::create(&words).keeps_open()];
    let dialog = HostedListManager::new(MANAGE_KEY, tl!("Manage Toolbars"), tl!("Name:"), actions).entries(entries(&app.ui)).renames(ENTRY_KIND);
    dialogs.with(|host| {
        if host.get_by_id::<HostedListManager>(manage_id()).is_none() {
            host.open(dialog);
        }
    });
    Ok(())
}

/// The rows of Manage Toolbars: one per toolbar, by id.
fn entries(ui: &UiState) -> Vec<ListManagerEntry> {
    ui.custom_toolbars.iter().map(|b| ListManagerEntry::new(b.id.to_string(), b.name.clone()).kind(ENTRY_KIND)).collect()
}

/// Once per frame: Manage Toolbars shows the toolbars as they are now, and the action pressed in it
/// runs as the command of the same name.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(dialogs) = app.dialogs() else { return };
    let rows = entries(&app.ui);
    // A choice that kept the dialog open waits on it; the one that closed it is its answer.
    let choices = dialogs.with(|host| {
        let kept = host.get_mut_by_id::<HostedListManager>(manage_id()).and_then(|d| {
            d.set_entries(rows);
            d.take_choice()
        });
        [kept, host.take_by_id::<HostedListManager>(manage_id()).and_then(DialogResult::ok)]
    });
    for choice in choices.into_iter().flatten() {
        run_choice(app, &choice);
    }
}

/// Runs the Manage Toolbars action `choice` as the command of the same name.
fn run_choice(app: &mut VectorcraftApp, choice: &ListManagerChoice) {
    let name = choice
        .entry
        .as_deref()
        .and_then(|id| id.parse::<u32>().ok())
        .and_then(|id| app.ui.custom_toolbars.iter().find(|b| b.id == id))
        .map(|b| b.name.clone());
    let (command, params) = if choice.is_rename() {
        ("window.toolbar.rename", json!({ "name": name, "to": choice.name }))
    } else {
        match choice.action.as_str() {
            DUPLICATE => ("window.toolbar.duplicate", json!({ "name": name })),
            DELETE => ("window.toolbar.delete", json!({ "name": name })),
            _ => ("window.toolbar.new", json!({ "name": choice.name })),
        }
    };
    if let Err(e) = app.run(command, params) {
        app.status(e);
    }
}

/// The toolbar the `toolbar` param of `toolbar.addCommand`, `toolbar.renameCommand` and
/// `toolbar.removeCommand` names, which must be one made with New Toolbar: the Tools panel's
/// toolbar holds tools only.
fn command_target(ui: &UiState, p: &Value) -> Result<usize, String> {
    let name = target(ui, p)?.ok_or("toolbar (a toolbar's name) is required: only toolbars made with New Toolbar hold commands")?;
    index(ui, &name)
}

/// The id of the button the `command` param of those commands names ([`items::current_id`]).
fn command_param(p: &Value) -> Result<String, String> {
    let id = p.get("command").and_then(Value::as_str).ok_or("command (a command's id) is required")?;
    Ok(items::current_id(id))
}

/// Put the command button for the Command Palette result or menu bar item `id` ([`items::can_hold`])
/// in `bar`, moving it if it is there already: at place `at` among its command buttons (0 = the
/// first; none: at the end). A command that is gone (an uninstalled plug-in's) can still move, but
/// not be added. A tool, and a UI command that fails without params, can't be added. A command that
/// shows an icon of the command icon set registers the set ([`icons::register_for`]).
pub(crate) fn add_command(bar: &mut CustomToolbar, id: &str, at: Option<usize>) -> Result<(), String> {
    if id.starts_with("tool:") {
        return Err(format!("`{id}` is a tool: toolbar.addTool adds tools"));
    }
    if crate::shortcut_editor::ui_command_needs_params(id) {
        return Err(format!("`{id}` needs params, which a click on a button does not give"));
    }
    if !bar.commands.iter().any(|c| c == id) && !items::can_hold(id) {
        return Err(format!("unknown command `{id}`"));
    }
    let mut list: Vec<String> = bar.commands.iter().filter(|c| *c != id).cloned().collect();
    if list.len() >= MAX_COMMANDS {
        return Err(format!("a toolbar holds at most {MAX_COMMANDS} commands"));
    }
    let at = match at {
        None => list.len(),
        Some(n) if n <= list.len() => n,
        Some(n) => return Err(format!("`at` must be a whole number from 0 to {} (got {n})", list.len())),
    };
    list.insert(at, id.to_string());
    bar.commands = list;
    icons::register_for([id]);
    Ok(())
}

/// `label` as a command button keeps it: without leading and trailing spaces, at most
/// [`MAX_LABEL`] characters; empty means the command's own label.
fn check_label(label: &str) -> Result<&str, String> {
    let label = label.trim();
    if label.chars().count() > MAX_LABEL {
        return Err(format!("a button label has at most {MAX_LABEL} characters"));
    }
    Ok(label)
}

/// Give the button for `id` on `bar` the label `label` (Rename Button…); an empty one gives it back
/// its command's label.
pub(crate) fn set_label(bar: &mut CustomToolbar, id: &str, label: &str) -> Result<(), String> {
    let label = check_label(label)?;
    if !bar.commands.iter().any(|c| c == id) {
        return Err(format!("the toolbar `{}` has no button for `{id}`", bar.name));
    }
    if label.is_empty() {
        bar.labels.remove(id);
    } else {
        bar.labels.insert(id.to_string(), label.to_string());
    }
    Ok(())
}

/// The `label` param of `toolbar.addCommand` and `toolbar.renameCommand`: `None` while it is left
/// out.
fn label_param(p: &Value) -> Result<Option<&str>, String> {
    match p.get("label") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => check_label(s).map(|_| Some(s.as_str())),
        Some(v) => Err(format!("label must be a string (got {v})")),
    }
}

/// A button's own `label` as it is shown: control characters and the characters that change the
/// direction text is laid out in are written as `\u{…}` escapes, as other names from outside are.
/// The limit leaves room for every character of a label as an escape (at most 10 characters each),
/// so the escapes do not cut a label short.
fn shown_label(label: &str) -> String {
    vectorcraft_plugins::permissions::display_text(label, MAX_LABEL * 10)
}

/// Opens Rename Button for the button of `command` on the toolbar named `toolbar`: a Label box
/// holding the button's label as it is now (empty: the command's own), whose OK is held while the
/// label is refused, the refusal shown under the row. An OK after the workspace changed is refused,
/// since the toolbar it names belongs to the workspace left.
fn open_rename(app: &mut VectorcraftApp, toolbar: String, command: String, now: String) -> Result<(), String> {
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let workspace = app.ui.workspaces.set.current.clone();
    let fields = DialogFields::from_pairs([("label", now)]);
    let dialog = HostedParamDialog::new(&ctx, RENAME_KEY, fields, |fields| {
        ParamDialog::new(RENAME_KEY, tl!("Rename Button"), vec![Param::new("label", tl!("Label:"), ParamKind::text(""))]).values(Bind::bound(fields))
    });
    crate::dialogs::host::open_held(app, dialog, move |app, answer: &ParamResult| {
        if app.ui.workspaces.set.current != workspace {
            return Err(format!("the toolbar `{toolbar}` is in another workspace"));
        }
        let label = match answer.fields.get("label") {
            Some(FieldValue::Text(label)) => label.clone(),
            _ => String::new(),
        };
        app.run("toolbar.renameCommand", json!({ "toolbar": toolbar, "command": command, "label": label })).map(|_| ())
    })
    .ok_or("no window")?;
    Ok(())
}

/// The commands of the toolbars made with New Toolbar; `None` for other ids.
pub(crate) fn command(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    Some(match id {
        "window.toolbar.new" => match p.get("name").filter(|v| !v.is_null()) {
            Some(name) => match name.as_str() {
                Some(name) => create(app, name).map(|name| json!({ "toolbar": name })),
                None => Err("name (a toolbar's name) must be a string".into()),
            },
            None => open_new(app).map(|()| Value::Null),
        },
        "window.toolbar.custom" => (|| {
            let show = crate::menus::opt_bool(p, "show")?;
            let name = p.get("name").and_then(Value::as_str).ok_or("name (a toolbar's name) is required")?;
            set_shown(app, name, show).map(|shown| json!(shown))
        })(),
        "window.toolbar.manage" => open_manage(app).map(|()| Value::Null),
        "window.toolbar.rename" => (|| {
            let name = p.get("name").and_then(Value::as_str).ok_or("name (a toolbar's name) is required")?;
            let to = p.get("to").and_then(Value::as_str).ok_or("to (the new name) is required")?;
            rename(&mut app.ui, name, to).map(|name| json!({ "toolbar": name }))
        })(),
        "window.toolbar.duplicate" => (|| {
            let name = match p.get("name").filter(|v| !v.is_null()) {
                Some(v) => Some(v.as_str().ok_or("name must be a toolbar's name")?),
                None => None,
            };
            duplicate(app, name).map(|name| json!({ "toolbar": name }))
        })(),
        "window.toolbar.delete" => (|| {
            let name = p.get("name").and_then(Value::as_str).ok_or("name (a toolbar's name) is required")?;
            delete(app, name).map(|_| Value::Null)
        })(),
        "toolbar.addCommand" => (|| {
            let k = command_target(&app.ui, p)?;
            let id = &command_param(p)?;
            let at = match p.get("at") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(|| format!("`at` must be 0 or a larger whole number (got {v})"))?,
                ),
            };
            let label = label_param(p)?;
            let bar = app.ui.custom_toolbars.get_mut(k).ok_or("no such toolbar")?;
            add_command(bar, id, at)?;
            if let Some(label) = label {
                set_label(bar, id, label)?;
            }
            Ok(json!(bar.commands))
        })(),
        "toolbar.renameCommand" => (|| {
            let k = command_target(&app.ui, p)?;
            let id = &command_param(p)?;
            let label = label_param(p)?;
            let bar = app.ui.custom_toolbars.get_mut(k).ok_or("no such toolbar")?;
            let Some(label) = label else {
                // Without `label`: the Rename Button dialog, with the button's label as it is now.
                if !bar.commands.iter().any(|c| c == id) {
                    return Err(format!("the toolbar `{}` has no button for `{id}`", bar.name));
                }
                let (name, now) = (bar.name.clone(), bar.labels.get(id).cloned().unwrap_or_default());
                return open_rename(app, name, id.to_string(), now).map(|()| Value::Null);
            };
            set_label(bar, id, label)?;
            Ok(json!({ "command": id, "label": bar.labels.get(id) }))
        })(),
        "toolbar.removeCommand" => (|| {
            let k = command_target(&app.ui, p)?;
            let id = &command_param(p)?;
            let bar = app.ui.custom_toolbars.get_mut(k).ok_or("no such toolbar")?;
            bar.commands.retain(|c| c != id);
            bar.labels.remove(id);
            Ok(json!(bar.commands))
        })(),
        "window.toolbar.dock" => dock(app, p),
        "window.toolbar.float" => float(app, p),
        "window.toolbar.list" => {
            let layout = panel_docking::layout_of(&app.ui);
            Ok(json!(
                app.ui
                    .custom_toolbars
                    .iter()
                    .map(|b| {
                        let panel = panel_id(b.id);
                        let place = panel_docking::column_of(layout, &panel);
                        let docked = place.as_ref().and_then(|(at, _)| at.as_ref());
                        let double = place.as_ref().is_some_and(|(_, column)| column.steps == Some(2));
                        json!({
                            "name": b.name,
                            "shown": panel_docking::visible(app, &panel),
                            "double": double,
                            "slots": crate::edit_toolbar::known_slots(&b.slots),
                            "commands": b.commands,
                            "labels": b.labels,
                            "floating": docked.is_none(),
                            "side": side_name(last_edge(&app.ui, &panel)),
                            "order": docked.map(|(_, n)| *n),
                        })
                    })
                    .collect::<Vec<_>>()
            ))
        }
        _ => return None,
    })
}

// ---------- the menu ----------

/// Window › Toolbars: Advanced, Double Column and Compact Tools, the toolbars made with New
/// Toolbar (`names`, each checked while it shows), New Toolbar… and Manage Toolbars….
pub fn menu_items(names: &[String]) -> Vec<crate::menus::Node> {
    use crate::menus::{Sep, c, named};
    let mut v =
        vec![c("Advanced", "window.toolbarAdvanced"), c("Double Column", "window.toolbarColumns"), c("Compact Tools", "window.toolbarCompact"), Sep];
    if !names.is_empty() {
        v.extend(names.iter().map(|n| named(n.as_str(), "window.toolbar.custom", json!({ "name": n }))));
        v.push(Sep);
    }
    v.push(c("New Toolbar…", "window.toolbar.new"));
    v.push(c("Manage Toolbars…", "window.toolbar.manage"));
    v
}

// ---------- the toolbars ----------

/// The tool a slot's button on `bar` shows, of the slot's known `tools`: the active tool when the
/// slot holds it, else the one chosen last from the slot's group, else its first; none for a slot
/// with no known tool.
pub(crate) fn shown_tool(bar: &CustomToolbar, active: &'static str, tools: &[&'static str]) -> Option<&'static str> {
    let &first = tools.first()?;
    if tools.contains(&active) {
        return Some(active);
    }
    Some(bar.last_used.get(crate::toolbar::slot_id(first)).and_then(|id| tools.iter().copied().find(|t| *t == id.as_str())).unwrap_or(first))
}

/// What a command button shows, worked out before its toolbar's footer is drawn.
#[derive(Clone, Debug)]
pub(crate) struct CommandLook {
    /// The Command Palette result or menu bar item it runs.
    id: String,
    /// Its label, name and command; none while nothing has its id (an uninstalled plug-in's
    /// command).
    text: Option<crate::palette::ButtonText>,
    /// The label given to it with Rename Button…, as it is shown ([`shown_label`]).
    own: Option<String>,
    /// The icon it shows in place of its label; none for a command with no icon yet, and for a
    /// button with a label of its own.
    icon: Option<&'static str>,
    /// The slot number it shows under its icon, for a command of a numbered family
    /// ([`icons::SLOT_ICONS`]): `3` for Saved Selection 3. None for every other button.
    slot: Option<String>,
}

impl CommandLook {
    /// Whether it is an item that is not built yet, which is never enabled.
    fn unbuilt(&self) -> bool {
        self.text.as_ref().is_some_and(|t| t.command.id == crate::menus::TODO)
    }

    /// Whether a click opens the list of snapping presets: the command with no preset named only reports the preset in
    /// use.
    fn opens_presets(&self) -> bool {
        self.text.is_some() && self.id == crate::menus::snapping_presets::COMMAND
    }

    /// Whether the button is an icon alone, as large as the rail's own buttons, so it takes one cell of the rail.
    fn is_cell(&self) -> bool {
        self.icon.is_some() && self.slot.is_none()
    }

    /// The label the button shows: its own, else the command's, or its id while the command is gone.
    fn label(&self) -> &str {
        self.own.as_deref().unwrap_or_else(|| self.text.as_ref().map_or(self.id.as_str(), |t| t.label.as_str()))
    }

    /// The name a screen reader says for the button: its label, followed by the command's full name
    /// when the button has a label of its own that is neither the command's label nor its name. A
    /// button that shows a slot number says the number first, then its label.
    fn said(&self) -> String {
        match (&self.own, &self.slot) {
            (Some(own), _) if own != self.name() && self.text.as_ref().is_none_or(|t| &t.label != own) => format!("{own}, {}", self.name()),
            (None, Some(slot)) => format!("{slot}, {}", self.label()),
            _ => self.label().to_owned(),
        }
    }

    /// Its full name, with the menu path that tells it apart from a command of the same label, or
    /// its id while the command is gone.
    fn name(&self) -> &str {
        self.text.as_ref().map_or(self.id.as_str(), |t| t.name.as_str())
    }
}

/// How each command button of the toolbar with id `id` looks now.
pub(crate) fn command_looks(app: &mut VectorcraftApp, ui: &egui::Ui, id: u32) -> Vec<CommandLook> {
    let bar = app.ui.custom_toolbars.iter().find(|b| b.id == id);
    let commands = bar.map(|b| b.commands.clone()).unwrap_or_default();
    let labels = bar.map(|b| b.labels.clone()).unwrap_or_default();
    let texts = crate::palette::button_texts(app, ui, &commands);
    let tools = crate::icons::ToolIcons::of(&app.session.prefs);
    let one_list = app.session.prefs.window_panels_in_one_list;
    commands
        .into_iter()
        .zip(texts)
        .map(|(id, listed)| {
            let own = labels.get(&id).map(|l| shown_label(l));
            let text = items::button_text(&id, listed, one_list);
            let icon = if own.is_none() && text.is_some() { items::icon(&id, tools) } else { None };
            let slot = icons::slot(&id).filter(|(family, _)| icon == Some(*family)).map(|(_, n)| n.to_owned());
            CommandLook { id, text, own, icon, slot }
        })
        .collect()
}

/// How many cells of the rail the footer of a toolbar with the command buttons `looks` takes: its icon buttons and the
/// `+` button. The second value is whether the footer holds nothing else, so it can stand in one row with the tools; a
/// button that shows text or a slot number takes a line of its own.
pub(crate) fn footer_cells(looks: &[CommandLook]) -> (usize, bool) {
    let icons = looks.iter().filter(|look| look.is_cell()).count();
    (icons + 1, icons == looks.len())
}

/// Each command button of the toolbar named `name`: (the label it shows, the name a screen reader
/// says).
#[cfg(test)]
pub(crate) fn button_texts(app: &mut VectorcraftApp, ui: &egui::Ui, name: &str) -> Vec<(String, String)> {
    let Some(id) = find(&app.ui, name).map(|b| b.id) else { return vec![] };
    command_looks(app, ui, id).iter().map(|l| (l.label().to_owned(), l.said())).collect()
}

/// A command button on the toolbar named `bar`: the command's icon (with the slot number under it
/// for a command of a numbered family, [`icons::SLOT_ICONS`], whose name then starts with that
/// number), or its own label or the
/// command's, cut short with … when it is longer than the toolbar is wide, and the command's full
/// name and shortcuts in its tooltip (never the button's own label), with the reason under it while
/// the command can't run; a screen reader says [`CommandLook::said`]. A click runs what the
/// command's menu item runs, or opens the list of presets for Snapping Preset
/// ([`CommandLook::opens_presets`]), and the button is dimmed while that item is dimmed and pressed while
/// it is checked, or, for a Show or Hide item, while the setting its label follows is on
/// ([`crate::menus::flip_state`]). An item that is not built yet is dimmed and its tooltip says so. A command that is
/// gone shows its own label or its id, dimmed. Its context menu moves it up or down among the
/// toolbar's command buttons (`place`: its place and how many there are), gives it a label of its
/// own (Rename Button…) and takes it out; `measuring`: the rail measures its footer, which draws the
/// button alone.
fn command_button(app: &VectorcraftApp, ui: &mut egui::Ui, bar: &str, look: &CommandLook, place: (usize, usize), measuring: bool) {
    // The button's tooltip ends with its command's own shortcuts; a panel's item runs a command of its own, which has
    // none, so the panel's shortcuts go in the text.
    // A button that opens a list runs no command of its own either.
    let opens_presets = look.opens_presets();
    let shown = !opens_presets && look.text.as_ref().is_some_and(|t| commands::chord(ui.ctx(), &t.command).is_some());
    let tip = match &look.text {
        Some(t) if look.unbuilt() => {
            TooltipSpec::new(t.name.clone()).disabled_text(format!("{}\n{}", t.name, tl!(crate::menus::model::TODO_TOOLTIP)))
        }
        None => {
            let reason = crate::i18n::msg(&format!("command `{}` is not available right now", look.id));
            TooltipSpec::new(look.id.clone()).disabled_text(format!("{}\n{reason}", look.id))
        }
        Some(t) if shown => TooltipSpec::new(t.name.clone()),
        Some(t) => TooltipSpec::new(crate::keymap::with_keys(&t.name, &items::shortcuts(app, &look.id))),
    };
    let mut response = None;
    // A menu owned by a dimmed button takes no clicks, so the row around the button owns the menu and a right
    // click on the button opens it: Rename Button… and the rest work while the command is dimmed.
    let row = if look.icon.is_none() { Row::new().fill_width() } else { Row::new() };
    let row = row
        .show(ui, |ui, _| {
            let command = look.text.as_ref().filter(|_| !look.unbuilt()).map(|t| t.command.clone());
            // A Show or Hide command reports no checked state, so its button reads the state its label follows.
            let shown = command.as_ref().and_then(|c| crate::menus::flip_state(app, &c.id));
            if let (Some(icon), Some(slot)) = (look.icon.map(IconId::new), &look.slot) {
                // The family's icon is every slot's, so the face paints the slot number under it, which keeps the
                // button about as narrow as an icon.
                let button = match command {
                    Some(command) => Button::command(command).label(look.said()),
                    None => Button::new(look.said()).enabled(false),
                };
                let button = button.icon(icon).painted(slot.clone()).arrangement(Arrangement::Stacked).tight();
                let button = match shown {
                    Some(on) => button.selected(on),
                    None => button,
                };
                response = Some(button.tooltip(tip.clone()).show(ui).response);
                return;
            }
            if let Some(icon) = look.icon.map(IconId::new) {
                let button = match command {
                    Some(_) if opens_presets => IconButton::new(icon).label(look.said()).popup(PopupKind::Menu),
                    Some(command) => IconButton::command(icon, command).label(look.said()),
                    None => IconButton::new(icon).label(look.said()).enabled(false),
                };
                let button = match shown {
                    Some(on) => button.selected(on),
                    None => button,
                };
                response = Some(crate::toolbar::with_cell_size(ui, |ui| button.tooltip(tip.clone()).show(ui).response));
                return;
            }
            let button = match command {
                Some(_) if opens_presets => Button::new(look.said()).popup(PopupKind::Menu),
                Some(command) => Button::command(command).label(look.said()),
                None => Button::new(look.said()).enabled(false),
            };
            let button = match shown {
                Some(on) => button.selected(on),
                None => button,
            };
            // The face paints the label; the accessible name stays `said`.
            let button = if look.own.is_some() { button.painted(look.label().to_string()) } else { button };
            // A text button occupies its assigned rail line, so the face elides the label within the line.
            let button = button.sizing(Sizing::FillWidth);
            response = Some(button.tooltip(tip.clone()).show(ui).response);
        })
        .output;
    if measuring {
        return;
    }
    let Some(response) = response else { return };
    if opens_presets {
        Menu::new(tl!("Presets")).opened_by(&response, Trigger::Click).side(Side::End).show(ui, |ui, _| {
            for node in crate::menus::snapping_presets::menu_items() {
                let crate::menus::Node::Item(item) = node else { continue };
                let label = crate::menus::shown_label(app, &item.command.id, &item.command.params, &item.label);
                MenuItem::command(item.command).label(label).show(ui);
            }
        });
    }
    let (i, n) = place;
    let moved = |at: usize| CommandRef::with_params("toolbar.addCommand", json!({ "command": look.id, "toolbar": bar, "at": at }));
    let removed = CommandRef::with_params("toolbar.removeCommand", json!({ "command": look.id, "toolbar": bar }));
    let renamed = CommandRef::with_params("toolbar.renameCommand", json!({ "command": look.id, "toolbar": bar }));
    Menu::context(look.name().to_string(), &row).opened_by(&response, Trigger::Context).show(ui, |ui, _| {
        MenuItem::command(moved(i.saturating_sub(1))).label(tl!("Move Up")).enabled(i > 0).show(ui);
        MenuItem::command(moved(i + 1)).label(tl!("Move Down")).enabled(i + 1 < n).show(ui);
        MenuItem::command(renamed.clone()).label(tl!("Rename Button…")).show(ui);
        MenuItem::command(removed.clone()).label(tl!("Remove from Toolbar")).show(ui);
    });
}

/// The command buttons `looks` of the toolbar named `bar`, whose rail has `columns` columns, and the + button after
/// them: each in a line of its own, and the icons that follow each other side by side in a rail of more columns, the +
/// button among them. A button that shows a slot number under its icon takes a line of its own. Returns the + button's
/// response.
fn footer_buttons(
    app: &VectorcraftApp,
    ui: &mut egui::Ui,
    bar: &str,
    looks: &[CommandLook],
    columns: usize,
    measuring: bool,
) -> Option<egui::Response> {
    let mut plus = None;
    // Each button's ids come from its command, so it keeps the keyboard focus when it moves to another line.
    let footer = ui.scope_id();
    // The + button stands at the place after the last command button.
    let mut button = |ui: &mut egui::Ui, at: usize| {
        let scope = footer.with(("toolbar-button", looks.get(at).map(|look| look.id.as_str())));
        with_env(
            ui,
            |env| env.scope_id = Some(scope),
            |ui| match looks.get(at) {
                Some(look) => command_button(app, ui, bar, look, (at, looks.len()), measuring),
                None => {
                    let add = IconButton::new(IconId::new("plus")).label(tl!("Add Tool…")).popup(PopupKind::Menu);
                    plus = Some(crate::toolbar::with_cell_size(ui, |ui| add.show(ui).response));
                }
            },
        );
    };
    let mut at = 0;
    while at <= looks.len() {
        let icons = looks.iter().skip(at).take_while(|look| look.is_cell()).count();
        let cells = icons + usize::from(at + icons == looks.len());
        let line = cells.min(columns);
        if line < 2 {
            button(ui, at);
            at += 1;
            continue;
        }
        Row::new().gap(Gap::Tight).id_salt(("toolbar-command-icons", at)).show(ui, |ui, _| {
            for i in at..at + line {
                button(ui, i);
            }
        });
        at += line;
    }
    plus
}

/// The rows of Add Menu Item under one menu: the items of the menu bar in their submenus, with the menu bar's dividers
/// between their groups, where a click adds the item at the end of the toolbar named `bar` (dimmed: on the toolbar
/// already).
fn menu_item_rows(ui: &mut egui::Ui, rows: &[items::Row], all: &items::MenuBarItems, held: &BTreeSet<&str>, bar: &str) {
    let lang = crate::i18n::current();
    for row in rows {
        match row {
            items::Row::Menu(title, inner) => {
                Menu::submenu_row(ui, all.shown_title(title, inner, lang), |ui, _| menu_item_rows(ui, inner, all, held, bar));
            }
            items::Row::Item(at, label) => {
                let Some(item) = all.items.get(*at) else { continue };
                let shown = if *label == item.label { item.shown_label(lang) } else { crate::i18n::tr(lang, label).to_string() };
                let added = CommandRef::with_params("toolbar.addCommand", json!({ "command": item.id, "toolbar": bar }));
                MenuItem::command(added).label(shown).enabled(!held.contains(item.id.as_str())).show(ui);
            }
            items::Row::Divider => {
                Divider::horizontal().show(ui);
            }
            items::Row::Heading(label) => {
                MenuItem::heading(crate::i18n::tr(lang, label).to_string()).show(ui);
            }
        }
    }
}

/// The most commands the Add Command submenu lists for a search.
const COMMAND_RESULTS: usize = 30;

/// Where the Add Command submenu of the toolbar with id `id` keeps the text of its search field.
pub(crate) fn command_query_id(id: u32) -> egui::Id {
    egui::Id::unique(("custom-toolbar-command-query", id))
}

/// Add Tool…, in the footer of the toolbar with id `id`, after the toolbar's command buttons
/// ([`command_button`]). With `addToolSubmenus` off, the + button opens a menu where, under Remove Tool, a click takes
/// one of the toolbar's tools out; then every tool under the All Tools drawer's headings, where a click adds one
/// at the end (dimmed: in the toolbar already); then, under Remove Command, the toolbar's command
/// buttons by their full names, which a click takes out, and the Add Command submenu: a search field
/// over the Command Palette's results other than tools and the menu bar's items, whose first
/// [`COMMAND_RESULTS`] matches a click adds at the end (dimmed: on the toolbar already), and the Add
/// Menu Item submenu: the menu bar's items in their menus ([`menu_item_rows`]). With `addToolSubmenus` on, as it is by
/// default, Remove Tool and Remove Command come first, followed by the Add Tool, Add Command and Add Menu Item
/// submenus, and Add Tool has a submenu for each heading. The menu opens beside `placed`,
/// level with the + button, after the toolbar in reading order, or before it when it does not fit after it and there is
/// more room before, or under or over the + button's row when it fits on neither side. `looks`: the
/// toolbar's command buttons ([`command_looks`]); `columns`: the rail's columns; `measured`: the rail
/// measures its footer, which draws the buttons alone; `placed`: where the dock shows the toolbar, none while it measures.
pub(crate) fn add_menu(
    app: &mut VectorcraftApp,
    ui: &mut egui::Ui,
    id: u32,
    looks: &[CommandLook],
    columns: usize,
    measured: bool,
    placed: Option<egui::Rect>,
) {
    let Some(bar) = app.ui.custom_toolbars.iter().find(|b| b.id == id) else { return };
    let held: Vec<&'static str> = bar.slots.iter().flatten().filter_map(|id| tool_info(id).map(|t| t.id)).collect();
    let name = bar.name.clone();
    let measuring = measured || craft::ui::runtime::measure::active(ui.ctx());
    let plus = footer_buttons(app, ui, &name, looks, columns, measuring);
    // The rail measures its footer too: the menu opens from the button the rail shows.
    let Some(plus) = plus.filter(|_| !measuring) else { return };
    let command = |verb: &str, tool: &str| CommandRef::with_params(verb, json!({ "tool": tool, "toolbar": name }));
    let query_id = command_query_id(id);
    let mut query: String = ui.data(|d| d.get_temp(query_id)).unwrap_or_default();
    let submenus = app.session.prefs.add_tool_submenus;
    let mut menu = Menu::new(tl!("Add Tool…")).opened_by(&plus, Trigger::Click);
    if let Some(bar) = placed {
        // The anchor spans the toolbar's width, so the menu clears every column of it, not only the + button's. A menu
        // that fits on neither side opens below or above the anchor instead, as every side-placed menu does.
        let beside = egui::Rect::from_x_y_ranges(bar.x_range(), plus.rect.y_range());
        menu = menu.anchor(Anchor::Rect(beside)).side(Side::End);
    }
    let lang = crate::i18n::current();
    menu.show(ui, |ui, _| {
        if !held.is_empty() {
            MenuItem::heading(crate::i18n::colon(tl!("Remove Tool"))).show(ui);
            for tool in held.iter().filter_map(|id| tool_info(id)) {
                MenuItem::command(command("toolbar.removeTool", tool.id)).label(crate::i18n::tool_name(lang, tool).into_owned()).show(ui);
            }
            Divider::horizontal().show(ui);
        }
        let tool_rows = |ui: &mut egui::Ui, tools: &[&'static ToolInfo]| {
            for tool in tools {
                MenuItem::command(command("toolbar.addTool", tool.id))
                    .label(crate::i18n::tool_name(lang, tool).into_owned())
                    .enabled(!held.contains(&tool.id))
                    .show(ui);
            }
        };
        let remove_command_rows = |ui: &mut egui::Ui| {
            if !looks.is_empty() {
                MenuItem::heading(crate::i18n::colon(tl!("Remove Command"))).show(ui);
                for look in looks {
                    let removed = CommandRef::with_params("toolbar.removeCommand", json!({ "command": look.id, "toolbar": name }));
                    MenuItem::command(removed).label(look.name().to_string()).show(ui);
                }
                Divider::horizontal().show(ui);
            }
        };
        if submenus {
            remove_command_rows(ui);
            Menu::submenu_row(ui, tl!("Add Tool"), |ui, _| {
                for (cat, tools) in crate::edit_toolbar::sections() {
                    Menu::submenu_row(ui, tl!(cat), |ui, _| tool_rows(ui, &tools));
                }
            });
        } else {
            for (cat, tools) in crate::edit_toolbar::sections() {
                MenuItem::heading(crate::i18n::colon(tl!(cat))).show(ui);
                tool_rows(ui, &tools);
            }
            Divider::horizontal().show(ui);
            remove_command_rows(ui);
        }
        Menu::submenu_row(ui, tl!("Add Command"), |ui, cx| {
            // The field drives the submenu: Up and Down move its active row and Enter runs it, while
            // typing stays in the field.
            TextField::search(tl!("Search Commands"), Bind::bound(&mut query)).placeholder(tl!("Search Commands")).drives(cx.resolved.id).show(ui);
            if query.trim().is_empty() {
                Text::new(tl!("Type to find a command")).shade(Shade::Muted).show(ui);
                return;
            }
            let found = crate::palette::command_matches(app, ui, &query, COMMAND_RESULTS);
            if found.is_empty() {
                Text::new(tl!("No matching commands")).shade(Shade::Muted).show(ui);
            }
            for (command, shown) in found {
                let on = !looks.iter().any(|l| l.id == command);
                let added = CommandRef::with_params("toolbar.addCommand", json!({ "command": command, "toolbar": name }));
                MenuItem::command(added).label(shown).enabled(on).show(ui);
            }
        });
        Menu::submenu_row(ui, tl!("Add Menu Item"), |ui, _| {
            let all = items::menu_bar_items_with_panels(app.session.prefs.window_panels_in_one_list);
            let held = looks.iter().map(|l| l.id.as_str()).collect();
            menu_item_rows(ui, &all.rows, &all, &held, &name);
        });
    });
    ui.data_mut(|d| d.insert_temp(query_id, query));
}

#[cfg(test)]
mod tests {
    use vectorcraft_engine::Session;

    use super::*;
    use crate::menus::Node;
    use crate::toolbar::strip_id;

    fn app() -> VectorcraftApp {
        VectorcraftApp::new(Session::new(), Default::default())
    }

    #[test]
    fn the_new_toolbar_dialog_creates_and_retries_the_typed_name() {
        use crate::tests::panel_harness::Panel;
        use crate::tests::picks::open_dialogs;
        use egui::{Key, Modifiers};

        fn type_name(panel: &mut Panel, name: &str) {
            panel.click("Name");
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text(name);
            panel.key(Key::Tab, Modifiers::NONE);
        }

        let mut panel = Panel::new(crate::testing::windowed(app()), crate::tests::picks::dialogs);
        panel.room(egui::vec2(800.0, 600.0));
        panel.app().run(NEW_KEY, json!({})).unwrap();
        panel.frame();
        let suggested = blank_name(&panel.app().ui);
        assert_eq!(panel.value("Name").as_deref(), Some(suggested.as_str()), "the dialog opens with the suggested name");
        type_name(&mut panel, "Drawing tools");
        panel.click("OK");
        panel.frame();
        assert!(find(&panel.app().ui, "Drawing tools").is_some(), "the typed name replaces the suggestion");
        assert_eq!(panel.app().ui.custom_toolbars.len(), 1);
        assert!(open_dialogs(&panel.app()).is_empty());

        panel.app().run(NEW_KEY, json!({})).unwrap();
        type_name(&mut panel, "drawing TOOLS");
        panel.click("OK");
        panel.frame();
        assert_eq!(panel.app().ui.custom_toolbars.len(), 1, "a duplicate name creates nothing");
        assert_eq!(open_dialogs(&panel.app()).len(), 1, "refusal keeps the editable dialog");
        assert_eq!(panel.value("Name").as_deref(), Some("drawing TOOLS"));
        type_name(&mut panel, "Retried tools");
        panel.click("OK");
        panel.frame();
        assert!(find(&panel.app().ui, "Retried tools").is_some(), "a corrected name can be retried");
        assert_eq!(panel.app().ui.custom_toolbars.len(), 2);
        assert!(open_dialogs(&panel.app()).is_empty());

        panel.app().run(NEW_KEY, json!({})).unwrap();
        type_name(&mut panel, "Discarded tools");
        panel.click("Cancel");
        panel.frame();
        assert!(find(&panel.app().ui, "Discarded tools").is_none());
        assert_eq!(panel.app().ui.custom_toolbars.len(), 2);
        assert!(open_dialogs(&panel.app()).is_empty());
    }

    /// The items of Window › Toolbars: (label, command id, params).
    fn toolbars_menu(app: &VectorcraftApp) -> Vec<(String, String, Value)> {
        let window = crate::menus::menu_tree_named(true, &crate::menus::Listed::of(app))
            .into_iter()
            .find(|(m, _)| *m == "Window")
            .map(|(_, items)| items)
            .unwrap();
        let Some(items) = window.into_iter().find_map(|n| match n {
            Node::Submenu { label, children, .. } if label == "Toolbars" => Some(children),
            _ => None,
        }) else {
            panic!("no Toolbars submenu")
        };
        items.into_iter().filter_map(|n| if let Node::Item(i) = n { Some((i.label, i.command.id, i.command.params)) } else { None }).collect()
    }

    /// One frame of the whole window, `height` points tall, with `events` as its input.
    fn window_frame_with(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, height: f32, events: Vec<egui::Event>) {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, height));
        let raw = egui::RawInput { time: Some(time), screen_rect: Some(screen), events, ..Default::default() };
        crate::testing::app_frame(app, ctx, raw);
    }

    /// One frame of the whole window, `height` points tall.
    fn window_frame(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, height: f32) {
        window_frame_with(app, ctx, time, height, vec![]);
    }

    /// A press of Tab, which hides and shows the panels, over three frames from `time`.
    fn tab(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64) {
        for (k, pressed) in [true, false].into_iter().enumerate() {
            let key = egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
            window_frame_with(app, ctx, time + 0.1 * k as f64, 800.0, vec![key]);
        }
        window_frame(app, ctx, time + 0.3, 800.0);
    }

    fn shown(app: &VectorcraftApp, name: &str) -> bool {
        panel_docking::visible(app, &panel_id(find(&app.ui, name).unwrap().id))
    }

    /// New Toolbar named "Mine" is listed under Window › Toolbars, checked while it shows; its item
    /// hides and shows it. Without a name, a dialog asks for one.
    #[test]
    fn a_new_toolbar_is_listed_under_window_toolbars() {
        let mut app = app();
        let ctx = crate::testing::ui_context();
        let menu = toolbars_menu(&app);
        let last: Vec<_> = menu.iter().rev().take(2).map(|(l, id, _)| (l.as_str(), id.as_str())).collect();
        assert_eq!(last, [("Manage Toolbars…", "window.toolbar.manage"), ("New Toolbar…", "window.toolbar.new")]);
        assert_eq!(app.run("window.toolbar.new", json!({"name": " Mine "})).unwrap(), json!({"toolbar": "Mine"}));
        let menu = toolbars_menu(&app);
        let item = menu.iter().find(|(l, ..)| l == "Mine").expect("Mine is listed");
        assert_eq!((item.1.as_str(), &item.2), ("window.toolbar.custom", &json!({"name": "Mine"})));
        assert_eq!(crate::menus::checked(&app, &item.1, &item.2), Some(true));
        assert_eq!(crate::menus::display_label(&app, &item.1, &item.0), "Mine", "listed by its own name");
        // A blank toolbar, floating, shown.
        assert!(find(&app.ui, "mine").unwrap().slots.is_empty() && shown(&app, "Mine"));
        // Its item hides it and shows it again.
        assert_eq!(app.run("window.toolbar.custom", json!({"name": "Mine"})).unwrap(), json!(false));
        assert!(!shown(&app, "Mine"));
        assert_eq!(crate::menus::checked(&app, &item.1, &item.2), Some(false));
        assert_eq!(app.run("window.toolbar.custom", json!({"name": "MINE", "show": true})).unwrap(), json!(true));
        assert!(shown(&app, "Mine"));
        // Names: not empty, not taken whatever the case.
        assert!(app.run("window.toolbar.new", json!({"name": "  "})).unwrap_err().contains("empty"));
        assert!(app.run("window.toolbar.new", json!({"name": "mine"})).unwrap_err().contains("already"));
        // Whatever the case outside ASCII too: one name, one toolbar.
        app.run("window.toolbar.new", json!({"name": "É"})).unwrap();
        assert!(app.run("window.toolbar.new", json!({"name": "é"})).unwrap_err().contains("already"));
        assert!(app.run("window.toolbar.custom", json!({"name": "é", "show": true})).is_ok());
        app.run("window.toolbar.delete", json!({"name": "É"})).unwrap();
        assert!(app.run("window.toolbar.custom", json!({"name": "Nope"})).unwrap_err().contains("Nope"));
        // A name is looked up without its leading and trailing spaces, as it was made.
        assert_eq!(app.run("window.toolbar.custom", json!({"name": " Mine ", "show": true})).unwrap(), json!(true));
        assert!(app.run("toolbar.addTool", json!({"tool": "pen", "toolbar": "Mine "})).is_ok());
        assert!(app.run("toolbar.removeTool", json!({"tool": "pen", "toolbar": "Mine"})).is_ok());
        // A name that is not a string is reported as one.
        assert!(app.run("window.toolbar.new", json!({"name": 5})).unwrap_err().contains("must be a string"));
        assert!(app.run("toolbar.addTool", json!({"tool": "pen", "toolbar": 5})).unwrap_err().contains("must be a string"));
        // Without a name: New Toolbar opens on the dialog host, and makes no toolbar by itself.
        window_frame(&mut app, &ctx, 0.0, 800.0);
        assert_eq!(app.run("window.toolbar.new", json!({})).unwrap(), Value::Null);
        let new_open =
            |d: craft::ui::shell::WindowDialogs| d.with(|h| h.get_by_id::<HostedParamDialog>(craft::ui::dialog::dialog_id(NEW_KEY)).is_some());
        assert!(app.dialogs().is_some_and(new_open));
        assert_eq!(app.ui.custom_toolbars.len(), 1);
        app.run("window.toolbar.new", json!({"name": "Toolbar 1"})).unwrap();
        let names: Vec<String> = toolbars_menu(&app).into_iter().filter(|(_, id, _)| *id == "window.toolbar.custom").map(|(l, ..)| l).collect();
        assert_eq!(names, ["Mine", "Toolbar 1"]);
        let list = app.run("window.toolbar.list", json!({})).unwrap();
        let blank = |name: &str| json!({"name": name, "shown": true, "double": false, "slots": [], "commands": [], "labels": {}, "floating": true, "side": "left", "order": null});
        assert_eq!(list, json!([blank("Mine"), blank("Toolbar 1")]));
    }

    /// Switching workspaces while the drawer edits a toolbar of the workspace left closes the
    /// drawer, so it names no toolbar that the new workspace lacks.
    #[test]
    fn switching_workspaces_closes_the_drawer_on_a_toolbar_left() {
        let mut app = app();
        app.run("window.workspace.new", json!({"name": "Drawing"})).unwrap();
        app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
        app.run("window.editToolbar", json!({"toolbar": "Mine", "open": true})).unwrap();
        assert_eq!(drawer_target(&app.ui), Some("Mine"));
        app.run("window.workspace", json!({"name": "Essentials"})).unwrap();
        assert!(!app.ui.tools_drawer && app.ui.drawer_toolbar.is_none());
        assert!(app.run("toolbar.addTool", json!({"tool": "pen", "toolbar": "Mine"})).is_err(), "Mine is not in Essentials");
    }

    /// An app that loaded `app`'s saved state, as after a restart.
    fn reloaded(app: &VectorcraftApp) -> VectorcraftApp {
        let prefs: UiState = serde_json::from_slice(&serde_json::to_vec(&app.ui).unwrap()).unwrap();
        let mut again = self::app();
        again.ui = prefs.sanitized();
        again
    }

    /// Whether the icon of the button for `id` is registered.
    fn button_icon_registered(id: &str) -> bool {
        let icon = items::icon(id, crate::icons::ToolIcons::Current);
        icon.is_some_and(|name| craft::ui::primitives::has_icon(&IconId::new(name)))
    }

    /// Whether the command icon set is registered: both of its drawings resolve.
    fn command_icon_registered() -> bool {
        let registered = button_icon_registered("object.arrange.bringToFront");
        assert_eq!(registered, button_icon_registered("object.arrange.sendToBack"), "the set's icons register together");
        registered
    }

    /// The toolbar Mine of `app`, holding `commands`, set without `toolbar.addCommand`.
    fn holding(app: &mut VectorcraftApp, commands: &[&str]) {
        app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
        find_mut(&mut app.ui, "Mine").unwrap().commands = commands.iter().map(|c| c.to_string()).collect();
    }

    // The command icon set's registration is the whole process's, so each of these tests runs alone in
    // a child process.

    /// The command icon set is not registered when the app starts, when a toolbar adds a command
    /// without one of its icons, or when adding Bring to Front is refused. Adding Bring to Front
    /// registers it, and the button's icon resolves.
    #[test]
    fn adding_a_command_registers_the_command_icon_set() {
        if !crate::testing::in_own_process("custom_toolbars::tests::adding_a_command_registers_the_command_icon_set") {
            return;
        }
        let mut app = app();
        app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
        app.run("toolbar.addCommand", json!({"command": "object.group", "toolbar": "Mine"})).unwrap();
        assert!(!command_icon_registered(), "the set is registered before a toolbar holds one of its commands");
        let refused = app.run("toolbar.addCommand", json!({"command": "object.arrange.bringToFront", "toolbar": "Mine", "at": 9}));
        assert!(refused.is_err() && !command_icon_registered(), "a refused addition registers the set: {refused:?}");
        app.run("toolbar.addCommand", json!({"command": "object.arrange.bringToFront", "toolbar": "Mine"})).unwrap();
        assert!(command_icon_registered(), "adding Bring to Front leaves the set unregistered");
    }

    /// Adding a saved-selection slot, whose numbered family has an icon of the command icon set,
    /// registers the set, and the slot's button icon resolves.
    #[test]
    fn adding_a_numbered_command_registers_the_command_icon_set() {
        if !crate::testing::in_own_process("custom_toolbars::tests::adding_a_numbered_command_registers_the_command_icon_set") {
            return;
        }
        let mut app = app();
        app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
        assert!(!button_icon_registered("select.recall3"), "the set is registered before a toolbar holds one of its commands");
        app.run("toolbar.addCommand", json!({"command": "select.recall3", "toolbar": "Mine"})).unwrap();
        assert!(button_icon_registered("select.recall3"), "adding Saved Selection 3 leaves the set unregistered");
        assert!(command_icon_registered(), "the set's other icons do not resolve");
    }

    /// A saved toolbar that holds Send to Back registers the command icon set when it loads; one that
    /// holds only other commands does not.
    #[test]
    fn loading_a_toolbar_registers_the_command_icon_set() {
        if !crate::testing::in_own_process("custom_toolbars::tests::loading_a_toolbar_registers_the_command_icon_set") {
            return;
        }
        let mut app = app();
        holding(&mut app, &["object.group"]);
        let _ = reloaded(&app);
        assert!(!command_icon_registered(), "a toolbar without its commands registers the set");
        find_mut(&mut app.ui, "Mine").unwrap().commands.push("object.arrange.sendToBack".into());
        let again = reloaded(&app);
        assert_eq!(find(&again.ui, "Mine").unwrap().commands, ["object.group", "object.arrange.sendToBack"]);
        assert!(command_icon_registered(), "loading Send to Back leaves the set unregistered");
    }

    /// Switching to a workspace whose toolbar holds Send to Back registers the command icon set.
    #[test]
    fn switching_to_a_workspace_registers_the_command_icon_set() {
        if !crate::testing::in_own_process("custom_toolbars::tests::switching_to_a_workspace_registers_the_command_icon_set") {
            return;
        }
        let mut app = app();
        app.run("window.workspace.new", json!({"name": "Drawing"})).unwrap();
        holding(&mut app, &["object.arrange.sendToBack"]);
        app.run("window.workspace", json!({"name": "Essentials"})).unwrap();
        assert!(!command_icon_registered(), "the set is registered before a toolbar holding one of its commands is read back");
        app.run("window.workspace", json!({"name": "Drawing"})).unwrap();
        assert_eq!(find(&app.ui, "Mine").unwrap().commands, ["object.arrange.sendToBack"]);
        assert!(command_icon_registered(), "switching to Drawing leaves the set unregistered");
    }

    /// Copying a toolbar that holds Bring to Front registers the command icon set.
    #[test]
    fn copying_a_toolbar_registers_the_command_icon_set() {
        if !crate::testing::in_own_process("custom_toolbars::tests::copying_a_toolbar_registers_the_command_icon_set") {
            return;
        }
        let mut app = app();
        holding(&mut app, &["object.arrange.bringToFront"]);
        assert!(!command_icon_registered(), "the set is registered before a toolbar is copied");
        let copy = app.run("window.toolbar.duplicate", json!({"name": "Mine"})).unwrap();
        assert_eq!(copy, json!({"toolbar": "Mine Copy"}));
        assert!(command_icon_registered(), "copying Mine leaves the set unregistered");
    }

    /// Tools added to a toolbar made with New Toolbar leave the Tools panel's toolbar as it was, and
    /// the toolbar comes back with them after switching workspaces and after a restart.
    #[test]
    fn tools_added_to_a_new_toolbar_survive_a_workspace_reload() {
        let mut app = app();
        let shipped = crate::toolbar::slots(&app);
        app.run("window.workspace.new", json!({"name": "Drawing"})).unwrap();
        app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
        app.run("toolbar.addTool", json!({"tool": "pen", "toolbar": "Mine"})).unwrap();
        let r = app.run("toolbar.addTool", json!({"tool": "curvature", "toolbar": "mine", "slot": 0, "place": "group"})).unwrap();
        assert_eq!(r, json!([["pen", "curvature"]]));
        let r = app.run("toolbar.addTool", json!({"tool": "artboard", "toolbar": "Mine", "slot": 0})).unwrap();
        assert_eq!(r, json!([["artboard"], ["pen", "curvature"]]));
        assert_eq!(crate::toolbar::slots(&app), shipped, "the Tools panel's toolbar is untouched");
        assert!(app.ui.toolbar_edits.basic.is_none());
        assert!(app.run("toolbar.addTool", json!({"tool": "pen", "toolbar": "Nope"})).is_err());
        let r = app.run("toolbar.removeTool", json!({"tool": "artboard", "toolbar": "Mine"})).unwrap();
        assert_eq!(r, json!([["pen", "curvature"]]));
        // Its command buttons go with it.
        app.run("toolbar.addCommand", json!({"command": "object.group", "toolbar": "Mine"})).unwrap();
        let mine = find(&app.ui, "Mine").cloned().unwrap();
        assert_eq!(mine.commands, ["object.group"]);
        // Another workspace has its own toolbars (none); coming back brings Mine back.
        app.run("window.workspace", json!({"name": "Essentials"})).unwrap();
        assert!(app.ui.custom_toolbars.is_empty());
        assert!(toolbars_menu(&app).iter().all(|(l, ..)| *l != "Mine"));
        app.run("window.workspace", json!({"name": "Drawing"})).unwrap();
        assert_eq!(find(&app.ui, "Mine"), Some(&mine));
        // Saved under a workspace and in the preferences, it loads again.
        app.run("window.workspace.new", json!({"name": "Drawing"})).unwrap();
        let mut again = reloaded(&app);
        assert_eq!(find(&again.ui, "Mine"), Some(&mine));
        crate::workspaces::switch(&mut again, "Essentials").unwrap();
        crate::workspaces::switch(&mut again, "Drawing").unwrap();
        assert_eq!(find(&again.ui, "Mine"), Some(&mine));
        // Reset makes it blank again.
        assert_eq!(app.run("toolbar.reset", json!({"toolbar": "Mine"})).unwrap(), json!([]));
        // Workspaces saved before New Toolbar load without toolbars.
        let mut old = serde_json::to_value(crate::workspaces::WorkspaceRecord::default()).unwrap();
        old.as_object_mut().unwrap().remove("toolbars");
        assert!(serde_json::from_value::<crate::workspaces::WorkspaceRecord>(old).unwrap().toolbars.is_empty());
    }

    /// What hides a toolbar: Window › Tools hides the Tools panel alone and a toolbar still shows, with
    /// the drawer open for it; a strip torn off a toolbar follows the toolbar and one torn off Tools
    /// follows Tools; Tab hides the toolbar and a second Tab shows it; making, copying, showing,
    /// docking or floating a toolbar while Tab hides the panels shows them again, with the other
    /// toolbars as they were
    /// (VectorCraft's own rule: showing one does not turn the others off).
    #[test]
    fn a_new_toolbar_shows_without_the_tools_panel_until_tab() {
        let mut app = app();
        let ctx = crate::testing::ui_context();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
        app.run("toolbar.addTool", json!({"tool": "pen", "toolbar": "Mine"})).unwrap();
        app.run("toolbar.addTool", json!({"tool": "curvature", "toolbar": "Mine", "slot": 0, "place": "group"})).unwrap();
        app.run("window.floatTools", json!({"tool": "pen", "toolbar": "Mine"})).unwrap();
        app.run("window.floatTools", json!({"tool": "pen"})).unwrap();
        window_frame(&mut app, &ctx, 0.0, 800.0);
        window_frame(&mut app, &ctx, 0.1, 800.0);
        let mine = panel_id(find(&app.ui, "Mine").unwrap().id);
        let (mine_strip, tools_strip) = (strip_id(&Owner::Toolbar(find(&app.ui, "Mine").unwrap().id), "pen"), strip_id(&Owner::Tools, "pen"));
        assert!(panel_docking::visible(&app, &mine) && panel_docking::visible(&app, &mine_strip) && panel_docking::visible(&app, &tools_strip));
        // Window › Tools hides the Tools panel and its strip alone.
        app.run("window.toolbar", json!({})).unwrap();
        window_frame(&mut app, &ctx, 0.2, 800.0);
        assert!(!crate::toolbar::shown(&app.ui));
        assert!(!panel_docking::visible(&app, &tools_strip), "a strip torn off Tools stays hidden with Tools");
        assert!(panel_docking::visible(&app, &mine) && panel_docking::visible(&app, &mine_strip));
        app.run("window.editToolbar", json!({"toolbar": "Mine", "open": true})).unwrap();
        assert_eq!(drawer_target(&app.ui), Some("Mine"));
        // Hiding the toolbar takes its strip with it.
        app.run("window.toolbar.custom", json!({"name": "Mine", "show": false})).unwrap();
        assert!(!panel_docking::visible(&app, &mine_strip), "a strip follows its toolbar");
        assert_eq!(drawer_target(&app.ui), None, "the drawer beside a hidden toolbar closes");
        app.run("window.toolbar.custom", json!({"name": "Mine", "show": true})).unwrap();
        // Tab hides it and a second Tab shows it.
        tab(&mut app, &ctx, 1.0);
        assert!(!panel_docking::panels_shown(&app));
        tab(&mut app, &ctx, 2.0);
        assert!(panel_docking::panels_shown(&app) && shown(&app, "Mine"));
        // Made, copied, shown, docked or floated while Tab hides the panels, a toolbar ends the hide.
        for (k, (command, params)) in [
            ("window.toolbar.new", json!({"name": "Other"})),
            ("window.toolbar.duplicate", json!({"name": "Mine"})),
            ("window.toolbar.custom", json!({"name": "Other", "show": true})),
            // Floating already, docked, then docked where it is already.
            ("window.toolbar.float", json!({"name": "Mine"})),
            ("window.toolbar.dock", json!({"name": "Mine"})),
            ("window.toolbar.dock", json!({"name": "Mine"})),
        ]
        .into_iter()
        .enumerate()
        {
            tab(&mut app, &ctx, 3.0 + k as f64);
            assert!(!panel_docking::panels_shown(&app), "{command}: hidden by Tab");
            app.run(command, params).unwrap_or_else(|e| panic!("{command}: {e}"));
            // The shell takes the toggle that shows the panels in its next pass (contract ch.K4).
            window_frame(&mut app, &ctx, 3.5 + k as f64, 800.0);
            assert!(panel_docking::panels_shown(&app), "{command} ends the hide");
            assert!(shown(&app, "Mine"), "{command}: the other toolbars stay on");
        }
    }

    /// Shift+Tab hides the panels and leaves the toolbars. Making, copying, showing, floating or docking a toolbar leaves the
    /// panels hidden, and the toolbars count as shown.
    #[test]
    fn a_toolbar_shows_while_shift_tab_hides_the_panels() {
        let mut app = app();
        let ctx = crate::testing::ui_context();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        for name in ["Mine", "Other"] {
            app.run("window.toolbar.new", json!({"name": name})).unwrap();
        }
        app.run("window.toolbar.custom", json!({"name": "Other", "show": false})).unwrap();
        window_frame(&mut app, &ctx, 0.0, 800.0);
        window_frame(&mut app, &ctx, 0.1, 800.0);
        app.run("window.panels", json!({})).unwrap();
        for (k, (command, params)) in [
            ("window.toolbar.new", json!({"name": "Third"})),
            ("window.toolbar.duplicate", json!({"name": "Mine"})),
            ("window.toolbar.custom", json!({"name": "Other", "show": true})),
            ("window.toolbar.dock", json!({"name": "Mine"})),
            ("window.toolbar.float", json!({"name": "Mine"})),
        ]
        .into_iter()
        .enumerate()
        {
            window_frame(&mut app, &ctx, 1.0 + k as f64, 800.0);
            app.run(command, params).unwrap_or_else(|e| panic!("{command}: {e}"));
            window_frame(&mut app, &ctx, 1.5 + k as f64, 800.0);
            assert!(!panel_docking::panels_shown(&app) && !panel_docking::tab_hidden(&app), "{command}: the panels stay hidden");
            assert!(shown(&app, "Mine"), "{command}");
        }
        let list = app.run("window.toolbar.list", json!({})).unwrap();
        let toolbars: Vec<_> = list.as_array().unwrap().iter().map(|bar| (bar["name"].as_str().unwrap(), &bar["shown"])).collect();
        assert_eq!(toolbars, [("Mine", &json!(true)), ("Other", &json!(true)), ("Third", &json!(true)), ("Mine Copy", &json!(true))]);

        app.run("window.panels", json!({})).unwrap();
        window_frame(&mut app, &ctx, 7.0, 800.0);
        assert!(panel_docking::panels_shown(&app));
        app.run("window.panels", json!({})).unwrap();
        app.run("window.toolbar.custom", json!({"name": "Other", "show": true})).unwrap();
        window_frame(&mut app, &ctx, 7.1, 800.0);
        window_frame(&mut app, &ctx, 7.2, 800.0);
        assert!(!panel_docking::panels_shown(&app));
        assert!(shown(&app, "Other"));
    }

    /// Showing a visible toolbar keeps it and the panels in view when Tab is queued by automation or the menu.
    #[test]
    fn showing_a_toolbar_cancels_a_queued_tab() {
        use craft::ui::runtime::commands::{ChromeCommand, CommandSet as _, FireSource};

        for from_menu in [false, true] {
            let mut app = app();
            let ctx = crate::testing::ui_context();
            app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
            app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
            window_frame(&mut app, &ctx, 0.0, 800.0);
            window_frame(&mut app, &ctx, 0.1, 800.0);
            if from_menu {
                let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0)));
                let raw = egui::RawInput { time: Some(0.2), screen_rect, ..Default::default() };
                crate::testing::part_frame(&mut app, &ctx, raw, |app, ui| {
                    commands::fire(ui.ctx(), CommandRef::new(ChromeCommand::TogglePanels.id()), FireSource::Menu);
                    app.tick(ui.ctx());
                    app.ui(ui);
                });
            } else {
                assert_eq!(app.run("window.dock", json!({})).unwrap(), json!(false), "the panels are to hide");
            }
            assert!(panel_docking::panels_shown(&app) && shown(&app, "Mine"), "Tab takes effect in the next frame");
            app.run("window.toolbar.custom", json!({"name": "Mine", "show": true})).unwrap();
            window_frame(&mut app, &ctx, 0.3, 800.0);
            window_frame(&mut app, &ctx, 0.4, 800.0);
            assert!(panel_docking::panels_shown(&app) && shown(&app, "Mine"), "The toolbar and panels stay visible (from_menu: {from_menu}).");
        }
    }

    /// A strip torn off a toolbar goes back when the group it was torn from goes.
    #[test]
    fn groups_torn_off_follow_the_toolbars_tools() {
        let mut app = app();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
        app.run("toolbar.addTool", json!({"tool": "pen", "toolbar": "Mine"})).unwrap();
        for tool in ["curvature", "rectangle"] {
            app.run("toolbar.addTool", json!({"tool": tool, "toolbar": "Mine", "slot": 0, "place": "group"})).unwrap();
        }
        app.run("window.floatTools", json!({"tool": "pen", "toolbar": "Mine"})).unwrap();
        assert!(crate::toolbar::is_floating(&app, Some("Mine"), "pen"));
        app.run("toolbar.removeTool", json!({"tool": "curvature", "toolbar": "Mine"})).unwrap();
        assert!(crate::toolbar::is_floating(&app, Some("Mine"), "pen"), "the group is still there");
        app.run("toolbar.reset", json!({"toolbar": "Mine"})).unwrap();
        assert!(!crate::toolbar::is_floating(&app, Some("Mine"), "pen"));
    }

    /// The touch preference switches to the Touch workspace the way choosing the Touch
    /// Workspace does: the toolbars made in the workspace left come back with it.
    #[test]
    fn the_touch_workspace_brings_the_toolbars_back() {
        let mut app = app();
        app.run("window.workspace", json!({"name": "Typography"})).unwrap();
        app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
        app.session.prefs.touch_workspace = true;
        crate::workspaces::sync_touch_workspace(&mut app, true);
        assert!(crate::workspaces::is_current(&app.ui, crate::workspaces::TOUCH));
        assert!(app.ui.custom_toolbars.is_empty());
        app.session.prefs.touch_workspace = false;
        crate::workspaces::sync_touch_workspace(&mut app, true);
        assert!(crate::workspaces::is_current(&app.ui, "Typography"));
        assert!(find(&app.ui, "Mine").is_some(), "back with Typography");
    }

    /// Reset Workspace keeps the toolbars made in the workspace, in a built-in one too, and New
    /// Workspace leaves the workspace it starts from with its toolbars: the new one starts with a
    /// copy, and switching back brings the first workspace's own back.
    #[test]
    fn toolbars_stay_in_their_workspace_through_reset_and_new_workspace() {
        let mut app = app();
        app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
        app.run("toolbar.addTool", json!({"tool": "pen", "toolbar": "Mine"})).unwrap();
        app.run("window.toolbar", json!({})).unwrap();
        app.run("window.workspace.reset", json!({})).unwrap();
        assert!(crate::toolbar::shown(&app.ui), "the layout is reset");
        assert_eq!(find(&app.ui, "Mine").map(|b| b.slots.clone()), Some(vec![vec!["pen".to_string()]]), "Mine stays in Essentials");
        let mine = find(&app.ui, "Mine").cloned().unwrap();
        // The layout changes go into the new workspace; Essentials keeps only its toolbars.
        app.run("window.toolbar", json!({})).unwrap();
        app.run("window.workspace.new", json!({"name": "Drawing"})).unwrap();
        assert_eq!(find(&app.ui, "Mine"), Some(&mine), "Drawing starts with a copy");
        app.run("window.toolbar.new", json!({"name": "Only in Drawing"})).unwrap();
        app.run("window.workspace", json!({"name": "Essentials"})).unwrap();
        assert!(crate::toolbar::shown(&app.ui), "Essentials as saved");
        assert_eq!(app.ui.custom_toolbars, std::slice::from_ref(&mine), "with its own toolbars");
        app.run("window.workspace", json!({"name": "Drawing"})).unwrap();
        assert_eq!(app.ui.custom_toolbars.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["Mine", "Only in Drawing"]);
    }

    fn listed(app: &VectorcraftApp) -> Vec<String> {
        toolbars_menu(app).into_iter().filter(|(_, id, _)| *id == "window.toolbar.custom").map(|(l, ..)| l).collect()
    }

    /// Manage Toolbars renames, copies and deletes the toolbars made with New Toolbar: each change
    /// shows under Window › Toolbars and stays in the workspace after switching away and back.
    #[test]
    fn manage_toolbars_renames_duplicates_and_deletes() {
        let mut app = app();
        let menu = toolbars_menu(&app);
        assert_eq!(menu.last().map(|(l, id, _)| (l.as_str(), id.as_str())), Some(("Manage Toolbars…", "window.toolbar.manage")));
        app.run("window.workspace.new", json!({"name": "Drawing"})).unwrap();
        app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
        app.run("toolbar.addTool", json!({"tool": "pen", "toolbar": "Mine"})).unwrap();
        app.run("window.toolbar.new", json!({"name": "Other"})).unwrap();
        let back = |app: &mut VectorcraftApp| {
            app.run("window.workspace", json!({"name": "Essentials"})).unwrap();
            app.run("window.workspace", json!({"name": "Drawing"})).unwrap();
        };
        // Rename.
        assert_eq!(app.run("window.toolbar.rename", json!({"name": "mine", "to": " Pens "})).unwrap(), json!({"toolbar": "Pens"}));
        assert_eq!(listed(&app), ["Pens", "Other"]);
        back(&mut app);
        assert_eq!(listed(&app), ["Pens", "Other"]);
        assert_eq!(find(&app.ui, "Pens").unwrap().slots, [["pen"]]);
        assert!(app.run("window.toolbar.rename", json!({"name": "Pens", "to": "other"})).unwrap_err().contains("already"));
        assert!(app.run("window.toolbar.rename", json!({"name": "Pens", "to": " "})).unwrap_err().contains("empty"));
        assert!(app.run("window.toolbar.rename", json!({"name": "Nope", "to": "X"})).unwrap_err().contains("Nope"));
        // Only the case changes.
        app.run("window.toolbar.rename", json!({"name": "Pens", "to": "PENS"})).unwrap();
        app.run("window.toolbar.rename", json!({"name": "pens", "to": "Pens"})).unwrap();
        // Duplicate: a copy with its tools, shown; without a name, a blank toolbar.
        app.run("window.toolbar.custom", json!({"name": "Pens", "show": false})).unwrap();
        assert_eq!(app.run("window.toolbar.duplicate", json!({"name": "pens"})).unwrap(), json!({"toolbar": "Pens Copy"}));
        assert_eq!(app.run("window.toolbar.duplicate", json!({"name": "Pens"})).unwrap(), json!({"toolbar": "Pens Copy 2"}));
        assert_eq!(app.run("window.toolbar.duplicate", json!({})).unwrap(), json!({"toolbar": "Toolbar 1"}));
        let copy = find(&app.ui, "Pens Copy").unwrap();
        assert!(shown(&app, "Pens Copy") && copy.slots == [["pen"]]);
        let layout = panel_docking::layout_of(&app.ui);
        let window = |name: &str| panel_docking::floating_window(layout, &panel_id(find(&app.ui, name).unwrap().id)).map(|w| w.rect.min);
        assert!(window("Pens Copy").is_some(), "a copy floats");
        assert_ne!(window("Pens Copy"), window("Pens"), "not on top of the toolbar it copies");
        assert_ne!(window("Pens Copy"), window("Pens Copy 2"), "nor on top of an earlier copy");
        assert!(find(&app.ui, "Toolbar 1").unwrap().slots.is_empty());
        assert_eq!(listed(&app), ["Pens", "Other", "Pens Copy", "Pens Copy 2", "Toolbar 1"]);
        // The copy is a toolbar of its own.
        app.run("toolbar.addTool", json!({"tool": "rectangle", "toolbar": "Pens Copy"})).unwrap();
        assert_eq!(find(&app.ui, "Pens").unwrap().slots, [["pen"]]);
        back(&mut app);
        assert_eq!(listed(&app), ["Pens", "Other", "Pens Copy", "Pens Copy 2", "Toolbar 1"]);
        assert!(app.run("window.toolbar.duplicate", json!({"name": "Nope"})).is_err());
        // Delete.
        app.run("window.toolbar.delete", json!({"name": "pens copy 2"})).unwrap();
        app.run("window.toolbar.delete", json!({"name": "Toolbar 1"})).unwrap();
        assert_eq!(listed(&app), ["Pens", "Other", "Pens Copy"]);
        back(&mut app);
        assert_eq!(listed(&app), ["Pens", "Other", "Pens Copy"]);
        assert!(app.run("window.toolbar.delete", json!({"name": "Toolbar 1"})).unwrap_err().contains("Toolbar 1"));
        // Kept in the saved workspace and the preferences.
        app.run("window.workspace.new", json!({"name": "Drawing"})).unwrap();
        let mut again = reloaded(&app);
        crate::workspaces::switch(&mut again, "Essentials").unwrap();
        crate::workspaces::switch(&mut again, "Drawing").unwrap();
        assert_eq!(again.ui.custom_toolbars.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["Pens", "Other", "Pens Copy"]);
    }

    /// Renaming or deleting the toolbar the All Tools drawer edits closes the drawer; a new name
    /// that changes only the case leaves it open.
    #[test]
    fn renaming_or_deleting_the_toolbar_being_edited_closes_the_drawer() {
        let mut app = app();
        app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
        app.run("window.toolbar.new", json!({"name": "Other"})).unwrap();
        app.run("window.editToolbar", json!({"toolbar": "Mine", "open": true})).unwrap();
        app.run("window.toolbar.rename", json!({"name": "Other", "to": "Second"})).unwrap();
        assert_eq!(drawer_target(&app.ui), Some("Mine"), "another toolbar's rename leaves it open");
        app.run("window.toolbar.rename", json!({"name": "Mine", "to": "MINE"})).unwrap();
        assert_eq!(drawer_target(&app.ui), Some("MINE"), "a change of case leaves it open");
        app.run("window.toolbar.rename", json!({"name": "MINE", "to": "Mine"})).unwrap();
        app.run("window.toolbar.rename", json!({"name": "Mine", "to": "Pens"})).unwrap();
        assert_eq!(drawer_target(&app.ui), None);
        app.run("window.editToolbar", json!({"toolbar": "Pens", "open": true})).unwrap();
        app.run("window.toolbar.delete", json!({"name": "Pens"})).unwrap();
        assert!(!app.ui.tools_drawer && app.ui.drawer_toolbar.is_none());
    }

    /// A renamed or copied toolbar's name keeps within [`MAX_NAME`] characters, so it is not dropped
    /// when the preferences load again.
    #[test]
    fn renamed_and_copied_toolbars_keep_names_short_enough_to_load() {
        let mut app = app();
        let long = "x".repeat(MAX_NAME);
        app.run("window.toolbar.new", json!({"name": long})).unwrap();
        assert!(app.run("window.toolbar.rename", json!({"name": long, "to": "y".repeat(MAX_NAME + 1)})).unwrap_err().contains("at most"));
        let copy = app.run("window.toolbar.duplicate", json!({"name": long})).unwrap();
        let copy = copy["toolbar"].as_str().unwrap().to_string();
        assert!(copy.ends_with(" Copy") && copy.chars().count() <= MAX_NAME, "{copy}");
        let second = app.run("window.toolbar.duplicate", json!({"name": long})).unwrap();
        assert!(second["toolbar"].as_str().unwrap().ends_with(" Copy 2"));
        let mut bars = app.ui.custom_toolbars.clone();
        sanitize(&mut bars);
        assert_eq!(bars.len(), 3);
    }

    /// A hand-edited file: unnamed toolbars and repeated names go, unknown tools go, each tool once,
    /// a group shows a tool chosen last only when the group holds it, ids are unique and the list is
    /// cut at [`MAX`].
    #[test]
    fn toolbars_load_sanitized() {
        let bar = |id: u32, name: &str, slots: &[&[&str]]| CustomToolbar {
            slots: slots.iter().map(|s| s.iter().map(|id| id.to_string()).collect()).collect(),
            ..blank(id, name.into())
        };
        let slot = crate::toolbar::slot_id;
        let long = "x".repeat(MAX_NAME + 1);
        let mut bars = vec![
            bar(0, "A", &[&["pen", "nope", "curvature"], &["pen"], &["nope"]]),
            bar(3, "a", &[]),
            bar(3, " ", &[]),
            bar(3, &long, &[]),
            bar(3, "B", &[]),
            bar(3, "C", &[&["pen"]]),
        ];
        // The tool a group shows: kept only for a group the toolbar holds, and a tool in it.
        bars[0].last_used.set(slot("pen"), "curvature".into());
        bars[0].last_used.set(slot("rectangle"), "pen".into());
        bars[4].last_used.set(slot("pen"), "curvature".into());
        bars[5].last_used.set(slot("pen"), "curvature".into());
        // Command buttons: each once, none for a tool or a blank id; one not known now stays.
        bars[4].commands = ["object.group", "tool:pen", " ", "object.group", "plugin:gone"].map(String::from).to_vec();
        bars[5].commands = (0..MAX_COMMANDS + 5).map(|i| format!("plugin:p{i}")).collect();
        sanitize(&mut bars);
        assert_eq!(bars[1].commands, ["object.group", "plugin:gone"]);
        assert_eq!(bars[2].commands.len(), MAX_COMMANDS);
        assert_eq!(bars.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["A", "B", "C"], "a name past {MAX_NAME} characters goes too");
        assert_eq!(bars.iter().map(|b| b.id).collect::<Vec<_>>(), [1, 3, 2], "the first has none, the third repeats the second's");
        assert_eq!(bars[0].last_used.get(slot("pen")), Some(&"curvature".to_string()));
        assert!(bars[0].last_used.get(slot("rectangle")).is_none(), "the toolbar holds no such group");
        assert!(bars[1].last_used.get(slot("pen")).is_none() && bars[2].last_used.get(slot("pen")).is_none());
        assert_eq!(bars[0].slots, [["pen", "curvature"]]);
        let mut many: Vec<CustomToolbar> = (0..MAX + 3).map(|i| bar(0, &format!("T{i}"), &[])).collect();
        sanitize(&mut many);
        assert_eq!(many.len(), MAX);
        assert_eq!(many.iter().map(|b| b.id).collect::<BTreeSet<_>>().len(), MAX, "every toolbar has an id of its own");
    }

    /// A group that starts with the tools of plug-ins that aren't installed shows its first built-in
    /// tool, whose memory loads with it, as does the memory of each of those tools.
    #[test]
    fn a_group_led_by_an_absent_plugin_tool_keeps_its_last_tool() {
        let (gone, slot) = ("plugin.test.ui.toolbar.gone", crate::toolbar::slot_id);
        let mut bars = vec![CustomToolbar { slots: vec![[gone, "pen", "curvature"].map(String::from).to_vec()], ..blank(1, "A".into()) }];
        for (at, tool) in [("pen", "curvature"), (gone, gone), ("curvature", "pen")] {
            bars[0].last_used.set(slot(at), tool.into());
        }
        sanitize(&mut bars);
        let kept = |at: &str| bars[0].last_used.get(slot(at)).map(String::as_str);
        assert_eq!((kept("pen"), kept(gone)), (Some("curvature"), Some(gone)));
        assert_eq!(kept("curvature"), None, "a built-in tool after the first never leads the group");
    }

    /// A saved button for a command that a click can't run without values becomes the button of the
    /// command that asks for them, with its own label: Save Swatch Library… saved as
    /// `swatch.library.save` opens the Save Swatch Library dialog. Align, which needs a direction and
    /// has no such command, keeps its button, as does Eyedropper Options, whose command no toolbar
    /// holds.
    #[test]
    fn saved_buttons_for_commands_that_need_values_hold_the_commands_that_ask_for_them() {
        let mut bars = vec![CustomToolbar {
            commands: ["swatch.library.save", "object.align", "eyedropper.setOptions", "object.group"].map(String::from).to_vec(),
            ..blank(1, "Mine".into())
        }];
        bars[0].labels.insert("swatch.library.save".into(), "Save Swatches".into());
        sanitize(&mut bars);
        assert_eq!(bars[0].commands, ["ui.saveSwatchLibrary", "object.align", "eyedropper.setOptions", "object.group"]);
        assert_eq!(bars[0].labels.get("ui.saveSwatchLibrary").map(String::as_str), Some("Save Swatches"));
        assert!(!bars[0].labels.contains_key("swatch.library.save"));

        let old = ("swatch.library.save", "Save Swatches");
        let current = ("ui.saveSwatchLibrary", "Save Library");
        for buttons in [[old, current], [current, old]] {
            let mut bars = vec![CustomToolbar {
                commands: buttons.map(|(id, _)| id.to_owned()).to_vec(),
                labels: buttons.into_iter().map(|(id, label)| (id.to_owned(), label.to_owned())).collect(),
                ..blank(1, "Mine".into())
            }];
            sanitize(&mut bars);
            assert_eq!(bars[0].commands, [current.0]);
            assert_eq!(bars[0].labels.get(current.0).map(String::as_str), Some(buttons[0].1));
        }

        // Only one of the two has a label that can stay: the button keeps it, whichever comes first.
        for (buttons, blank_label, labeled) in
            [([old.0, current.0], None, current), ([current.0, old.0], None, old), ([old.0, current.0], Some(old.0), current)]
        {
            let mut bars = vec![CustomToolbar {
                commands: buttons.map(String::from).to_vec(),
                labels: blank_label.map(|id| (id, " ")).into_iter().chain([labeled]).map(|(id, label)| (id.to_owned(), label.to_owned())).collect(),
                ..blank(1, "Mine".into())
            }];
            sanitize(&mut bars);
            assert_eq!(bars[0].commands, [current.0]);
            assert_eq!(bars[0].labels.get(current.0).map(String::as_str), Some(labeled.1));
        }

        let canonical = "file.exportForScreens";
        let menu_alias = "menu:File › Export › Export for Screens…";
        let mut bars = vec![CustomToolbar {
            commands: ["document.exportForScreens", menu_alias, canonical].map(String::from).to_vec(),
            labels: [(menu_alias.into(), "Export Assets".into()), (canonical.into(), "Export Screens".into())].into(),
            ..blank(1, "Mine".into())
        }];
        sanitize(&mut bars);
        assert_eq!(bars[0].commands, [canonical]);
        assert_eq!(bars[0].labels.get(canonical).map(String::as_str), Some("Export Assets"));
    }

    /// A hidden toolbar that `window.toolbar.dock` or `window.toolbar.float` shows brings back the
    /// group torn off it, as Show Toolbar does.
    #[test]
    fn docking_or_floating_a_hidden_toolbar_brings_back_its_torn_off_group() {
        let mut app = app();
        app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
        app.run("toolbar.addTool", json!({"tool": "pen", "toolbar": "Mine"})).unwrap();
        app.run("toolbar.addTool", json!({"tool": "curvature", "toolbar": "Mine", "slot": 0, "place": "group"})).unwrap();
        app.run("window.floatTools", json!({"tool": "pen", "toolbar": "Mine"})).unwrap();
        let id = find(&app.ui, "Mine").unwrap().id;
        let strip = strip_id(&Owner::Toolbar(id), "pen");
        let on = |app: &VectorcraftApp| panel_docking::layout_of(&app.ui).contains(&strip);
        assert!(on(&app));
        for (command, params) in [
            ("window.toolbar.dock", json!({"name": "Mine"})),
            ("window.toolbar.float", json!({"name": "Mine"})),
            ("window.toolbar.float", json!({"name": "Mine", "x": 40, "y": 50})),
        ] {
            app.run("window.toolbar.custom", json!({"name": "Mine", "show": false})).unwrap();
            assert!(!on(&app), "the strip hides with its toolbar");
            app.run(command, params.clone()).unwrap();
            assert!(panel_docking::layout_of(&app.ui).contains(&panel_id(id)), "{command} {params} shows the toolbar");
            assert!(on(&app), "{command} {params} brings the strip back");
        }
    }

    /// The dock layout, to compare.
    fn layout(app: &VectorcraftApp) -> Value {
        serde_json::to_value(panel_docking::layout_of(&app.ui)).unwrap()
    }

    /// Where the toolbar named `name` docks: its edge and column from that edge (none: floating).
    fn dock_place(app: &VectorcraftApp, name: &str) -> Option<(DockEdge, usize)> {
        docked_at(&app.ui, &panel_id(find(&app.ui, name).unwrap().id))
    }

    /// `window.toolbar.dock` docks a toolbar at an edge, innermost or at the column asked for, and
    /// `window.toolbar.float` floats it, at x, y when given; bad params and a toolbar already where
    /// it is asked to go change nothing, and `window.toolbar.list` reports the same places.
    #[test]
    fn toolbars_dock_and_float_by_their_commands() {
        let mut app = app();
        for name in ["A", "B", "C"] {
            app.run("window.toolbar.new", json!({ "name": name })).unwrap();
        }
        assert_eq!(dock_place(&app, "A"), None, "New Toolbar floats");
        let undo = app.session.doc().map_or(0, |d| d.history.undo.len());
        let r = app.run("window.toolbar.dock", json!({"name": "a"})).unwrap();
        assert_eq!((&r["toolbar"], &r["floating"], &r["side"], &r["pos"]), (&json!("A"), &json!(false), &json!("left"), &Value::Null));
        let (edge, a) = dock_place(&app, "A").unwrap();
        assert_eq!(edge, DockEdge::Start);
        assert_eq!(r["order"], json!(a));
        // Each one docked after it goes inside it; one asked to go at A's column goes outside it.
        app.run("window.toolbar.dock", json!({"name": "B", "side": "left"})).unwrap();
        let b = dock_place(&app, "B").unwrap().1;
        assert!(b > dock_place(&app, "A").unwrap().1, "B docks inside A");
        let at_a = dock_place(&app, "A").unwrap().1;
        app.run("window.toolbar.dock", json!({"name": "C", "side": "start", "order": at_a})).unwrap();
        let [c, a, b] = ["C", "A", "B"].map(|n| dock_place(&app, n).unwrap().1);
        assert!(c < a && a < b, "C goes outside A: {c} {a} {b}");
        // Docked again at the edge it docks at, with no column asked for, nothing changes.
        let before = layout(&app);
        app.run("window.toolbar.dock", json!({"name": "A"})).unwrap();
        app.run("window.toolbar.dock", json!({"name": "A", "side": "left", "order": a})).unwrap();
        assert_eq!(layout(&app), before);
        // Bad params are errors and change nothing.
        let columns = panel_docking::edge_columns(panel_docking::layout_of(&app.ui), DockEdge::Start).len();
        for p in [
            json!({"name": "A", "side": "top"}),
            json!({"name": "A", "side": 1}),
            json!({"name": "A", "order": columns}),
            json!({"name": "A", "order": -1}),
            json!({"name": "A", "order": 0.5}),
            json!({"name": "A", "order": "1"}),
            json!({"name": "Nope"}),
            json!({}),
        ] {
            assert!(app.run("window.toolbar.dock", p.clone()).is_err(), "{p}");
        }
        for p in [
            json!({"name": "A", "x": 10}),
            json!({"name": "A", "x": 1e7, "y": 0}),
            json!({"name": "A", "x": "1", "y": 2}),
            json!({"name": "Nope"}),
            json!({}),
        ] {
            assert!(app.run("window.toolbar.float", p.clone()).is_err(), "{p}");
        }
        assert_eq!(layout(&app), before);
        // The innermost column asked for: A moves inside B.
        app.run("window.toolbar.dock", json!({"name": "A", "order": columns - 1})).unwrap();
        assert!(dock_place(&app, "A").unwrap().1 > dock_place(&app, "B").unwrap().1);
        // At the right edge.
        let r = app.run("window.toolbar.dock", json!({"name": "A", "side": "RIGHT"})).unwrap();
        assert_eq!(r["side"], json!("right"));
        assert_eq!(dock_place(&app, "A").map(|(e, _)| e), Some(DockEdge::End));
        // Floated, it remembers the right edge, and docks there again.
        let r = app.run("window.toolbar.float", json!({"name": "A"})).unwrap();
        assert_eq!((&r["floating"], &r["side"], &r["order"]), (&json!(true), &json!("right"), &Value::Null));
        assert!(r["pos"].is_array());
        let listed = app.run("window.toolbar.list", json!({})).unwrap();
        let a_row = listed.as_array().unwrap().iter().find(|t| t["name"] == "A").unwrap().clone();
        assert_eq!((&a_row["floating"], &a_row["side"]), (&json!(true), &json!("right")));
        // Floating already, with no x, y: it stays where it is.
        let before = layout(&app);
        app.run("window.toolbar.float", json!({"name": "A"})).unwrap();
        assert_eq!(layout(&app), before);
        let r = app.run("window.toolbar.float", json!({"name": "A", "x": 300, "y": 200})).unwrap();
        assert_eq!(r["pos"], json!([300.0, 200.0]));
        assert_eq!(app.run("window.toolbar.dock", json!({"name": "A"})).unwrap()["side"], json!("right"));
        // A hidden toolbar shows where it is docked or floated to.
        app.run("window.toolbar.custom", json!({"name": "B", "show": false})).unwrap();
        app.run("window.toolbar.float", json!({"name": "B", "x": 50, "y": 60})).unwrap();
        assert!(panel_docking::floating_window(panel_docking::layout_of(&app.ui), &panel_id(find(&app.ui, "B").unwrap().id)).is_some());
        // Neither command records an undo step.
        assert_eq!(app.session.doc().map_or(0, |d| d.history.undo.len()), undo);
    }
}
