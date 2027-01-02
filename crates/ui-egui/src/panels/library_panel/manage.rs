//! Managing the User Defined libraries of each kind: the Manage Libraries dialog
//! (`window.swatchLibrary.manage` and the same command of the other kinds), and Rename Library…,
//! Delete Library… and Show in Folder in the menu of a library panel (`ui.libraryPanel.rename`,
//! `.delete` and `.reveal`).
//!
//! The engine's commands change the files. [`follow`] then brings what refers to a library by its id
//! up to date: panels, their settings, the saved workspaces and the limit of the Color Guide.

use std::sync::Arc;

use craft::behavior::dock::{Permissions, Workspace};
use craft::ui::dialog::{DialogResult, dialog_id};
use craft::ui::patterns::form_dialogs::{ActionEnabled, HostedListManager, ListManagerAction, ListManagerChoice, ListManagerEntry, ListManagerWords};
use serde_json::{Value, json};
use vectorcraft_engine::cmd::swatchlib::{LibraryChange, UserLibraries};

use super::{Kind, close, is_open, kinds, library_pick_filters, panel_id, parse, pick_library_file, show_load_notes};
use crate::VectorcraftApp;
use crate::edit_toolbar::rename_strip;

/// The kind of the swatch libraries, which the limits name.
const SWATCHES: &str = "swatches";

/// The kind of every row: all of them rename in place.
const LIBRARY: u32 = 0;

/// The action ids of Open, Show in Folder and Import….
const OPEN: &str = "open";
const REVEAL: &str = "reveal";
const IMPORT: &str = "import";

/// The id `ListManagerAction::delete` gives its action.
const DELETE: &str = "delete";

/// The commands of a library panel's menu for the User Defined library it shows.
pub(super) const RENAME_COMMAND: &str = "ui.libraryPanel.rename";
pub(super) const DELETE_COMMAND: &str = "ui.libraryPanel.delete";
pub(super) const REVEAL_COMMAND: &str = "ui.libraryPanel.reveal";

/// The kind of library whose Manage Libraries dialog command `command` opens.
fn managed(command: &str) -> Option<Kind> {
    kinds().into_iter().find(|k| k.manage == command)
}

/// Whether Manage Libraries… command `command` is enabled: where there is a user library folder.
/// `None` for any other command.
pub(crate) fn enabled(app: &VectorcraftApp, command: &str) -> Option<bool> {
    managed(command).map(|k| (k.user)(app).folder().is_some())
}

/// Opens the Manage Libraries dialog that `command` is for, with the folder's libraries read again. One
/// already open stays.
pub(crate) fn open(app: &mut VectorcraftApp, command: &str) -> Result<Value, String> {
    let k = managed(command).ok_or_else(|| format!("`{command}` manages no libraries"))?;
    if (k.user)(app).folder().is_none() {
        return Err("no user library folder here".into());
    }
    let dialogs = app.dialogs().ok_or("no window")?;
    app.run(k.list, json!({}))?;
    let words = app.host.words().set::<ListManagerWords>();
    let mut reveal = ListManagerAction::new(REVEAL, tl!("Show in Folder"), ActionEnabled::on_entry()).keeps_open();
    if !crate::io::can_reveal(app) {
        reveal.enabled = ActionEnabled::Never;
    }
    let actions = vec![
        ListManagerAction::new(OPEN, tl!("Open"), ActionEnabled::on_entry()),
        ListManagerAction::rename(&words),
        reveal,
        ListManagerAction::new(IMPORT, tl!("Import…"), ActionEnabled::Always).keeps_open(),
        ListManagerAction::delete(&words),
    ];
    let dialog = HostedListManager::new(k.manage, tl!(k.manage_title), tl!("Name:"), actions)
        .entries(entries(app, k))
        .renames(LIBRARY)
        .independent_selection()
        .cancel_label(tl!("Close"))
        .empty(tl!("There are no User Defined libraries yet. Save a library to User Defined Libraries, or import a library file."));
    dialogs.with(|host| {
        if host.get_by_id::<HostedListManager>(dialog_id(k.manage)).is_none() {
            host.open(dialog);
        }
    });
    Ok(Value::Null)
}

/// The rows of the dialog: each User Defined library by name, with its file's name.
fn entries(app: &VectorcraftApp, k: Kind) -> Vec<ListManagerEntry> {
    let row = |id: &str, name: &str| {
        let file = id.strip_prefix("user/").unwrap_or(id).to_string();
        ListManagerEntry::new(id, name).detail(file).kind(LIBRARY)
    };
    (k.user)(app).user_files().into_iter().map(|(info, _)| row(&info.id, &info.name)).collect()
}

/// Once per frame: the open dialogs show the libraries as they are now, and the action pressed in one
/// runs.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    for k in kinds() {
        let Some(dialogs) = app.dialogs() else { return };
        let id = dialog_id(k.manage);
        if dialogs.with(|host| host.get_by_id::<HostedListManager>(id).is_some()) {
            show_rows(app, k, None);
        }
        // A choice that kept the dialog open waits on it; the one that closed it is its answer.
        let choices = dialogs.with(|host| {
            let kept = host.get_mut_by_id::<HostedListManager>(id).and_then(HostedListManager::take_choice);
            [kept, host.take_by_id::<HostedListManager>(id).and_then(DialogResult::ok)]
        });
        for choice in choices.into_iter().flatten() {
            if let Err(e) = run_choice(app, k, &choice) {
                app.status(e);
            }
        }
    }
}

/// Gives the open dialog of `k` the libraries as they are now, with library `select` selected.
fn show_rows(app: &VectorcraftApp, k: Kind, select: Option<&str>) {
    let rows = entries(app, k);
    let Some(dialogs) = app.dialogs() else { return };
    dialogs.with(|host| {
        if let Some(dialog) = host.get_mut_by_id::<HostedListManager>(dialog_id(k.manage)) {
            dialog.set_entries(rows);
            if let Some(library) = select {
                dialog.select(library);
            }
        }
    });
}

/// Runs the action `choice` of the dialog of `k`.
fn run_choice(app: &mut VectorcraftApp, k: Kind, choice: &ListManagerChoice) -> Result<(), String> {
    if choice.action == IMPORT {
        pick_library_file(app, None, library_pick_filters(k.kind), move |app, params| import(app, k, params))?;
        return Ok(());
    }
    let library = choice.entry.as_deref().ok_or("select a library first")?;
    if choice.is_rename() {
        let renamed = app.run(k.rename, json!({ "library": library, "name": choice.name }));
        let now = renamed.as_ref().ok().and_then(|r| r["library"].as_str()).unwrap_or(library);
        show_rows(app, k, Some(now));
        return renamed.map(drop);
    }
    match choice.action.as_str() {
        OPEN => app.run(k.open, json!({ "library": library })).map(drop),
        REVEAL => reveal(app, k, library, "Show in Folder"),
        DELETE => ask_delete(app, k, library),
        action => Err(format!("`{}` has no action `{action}`", k.manage)),
    }
}

/// Load the library file that `params` give and copy it into the user library folder; the open dialog
/// selects the copy.
fn import(app: &mut VectorcraftApp, k: Kind, params: Value) -> Result<Value, String> {
    let loaded = app.run(k.load, params)?;
    let copy = app.run(k.copy, json!({ "library": loaded["library"] }))?;
    show_rows(app, k, copy["library"].as_str());
    show_load_notes(app, &loaded);
    Ok(copy)
}

/// The name of User Defined library `library` and the path of its file.
fn user_file(app: &VectorcraftApp, k: Kind, library: &str) -> Option<(String, String)> {
    let files = (k.user)(app).user_files();
    files.into_iter().find(|(info, _)| info.id == library).map(|(info, path)| (info.name.clone(), path.to_string()))
}

fn named_file(app: &VectorcraftApp, k: Kind, library: &str) -> Result<(String, String), String> {
    user_file(app, k, library).ok_or_else(|| format!("`{library}` isn't a User Defined library (see {})", k.list))
}

/// Ask whether to delete library `library`; OK runs the engine's command, which can't be undone. It
/// deletes only the version of the file that was listed when the question opened.
fn ask_delete(app: &mut VectorcraftApp, k: Kind, library: &str) -> Result<(), String> {
    let (name, _) = named_file(app, k, library)?;
    let version = (k.user)(app).version(library);
    let message = crate::i18n::fmt(tl!("Delete the library “{name}”?"), &[("name", &name)]);
    let detail = tl!("Its file is deleted from this machine, which can't be undone. What documents already use of it stays.");
    crate::dialogs::confirm::ask(app, &message, detail, k.delete, json!({ "library": library, "sha256": version }));
    Ok(())
}

/// Show the file of library `library` in the system's file manager for `id`, a command or the name of a
/// button.
fn reveal(app: &mut VectorcraftApp, k: Kind, library: &str, id: &str) -> Result<(), String> {
    let (_, path) = named_file(app, k, library)?;
    crate::io::reveal_path(app, id, &path)
}

/// Whether the panel of library `id` of `k` has the rows that rename, delete and show the library: it
/// is a User Defined one.
pub(super) fn has_rows(app: &VectorcraftApp, k: Kind, id: &str) -> bool {
    id.starts_with("user/") && user_file(app, k, id).is_some()
}

/// `ui.libraryPanel.rename {panel}`, `ui.libraryPanel.delete {panel}` and `ui.libraryPanel.reveal
/// {panel}`: ask for a new name of the User Defined library that open library panel `panel` shows, ask
/// whether to delete it, or show its file in the system's file manager. An error for any other library.
pub(crate) fn command(app: &mut VectorcraftApp, id: &str, p: &Value) -> Result<Value, String> {
    let given = p.get("panel").and_then(Value::as_str).unwrap_or_default();
    let (k, library) = parse(given).ok_or_else(|| format!("`{given}` isn't a library panel (see window.swatchLibrary)"))?;
    if !is_open(&app.ui, given) {
        return Err(format!("library panel `{given}` isn't open"));
    }
    let (name, _) = named_file(app, k, library)?;
    match id {
        RENAME_COMMAND => crate::panels::libraries::ask(app, k.rename, "Rename Library", name, json!({ "library": library })),
        DELETE_COMMAND => ask_delete(app, k, library)?,
        REVEAL_COMMAND => reveal(app, k, library, id)?,
        _ => return Err(format!("`{id}` isn't a library panel command")),
    }
    Ok(Value::Null)
}

/// Brings what names a library by its id up to date with the libraries renamed and deleted in this
/// session. A renamed library's panel, its settings, its place in every workspace and the limits of the
/// Color Guide and Recolor Artwork take the new id. A deleted library's panel closes, its settings and
/// its place in every workspace go, also when it was persistent, and the limits are none. Each rename
/// and deletion that [`crate::state::UiState::library_changes_followed`] doesn't count is followed once,
/// in order, so that libraries which swap their names keep what is theirs. When it counts none (`None`),
/// the ids that no library has any more are followed. While the dock is drawing, all of it waits for the
/// next frame: the dock would close a panel only after its id can name another library's panel.
pub(crate) fn follow(app: &mut VectorcraftApp) {
    let changes = kinds().map(|k| (k.user)(app).changes());
    if app.ui.library_changes_followed == Some(changes) {
        return;
    }
    if crate::panel_docking::puts_off_changes(app) {
        if let Some(ctx) = &app.ui_ctx {
            ctx.request_repaint();
        }
        return;
    }
    let followed = app.ui.library_changes_followed.replace(changes);
    let counts = followed.map_or([None; 4], |counts| counts.map(Some));
    for (k, count) in kinds().into_iter().zip(counts) {
        let libraries = (k.user)(app);
        let changes = count.map_or_else(|| former_ids(libraries), |count| libraries.changes_since(count).to_vec());
        for change in &changes {
            let (id, now) = match change {
                LibraryChange::Renamed { from, to } => {
                    follow_rename(app, k, from, to);
                    (from, to.as_str())
                }
                LibraryChange::Deleted { id } => {
                    follow_deletion(app, k, id);
                    (id, "")
                }
            };
            if k.kind == SWATCHES {
                follow_limits(app, id, now);
            }
        }
    }
}

/// The renames and deletions of `libraries` whose ids no library is listed under again.
fn former_ids(libraries: &dyn UserLibraries) -> Vec<LibraryChange> {
    let renames = libraries.renames().into_iter().map(|(from, to)| LibraryChange::Renamed { from: from.to_string(), to: to.to_string() });
    renames.chain(libraries.deletions().into_iter().map(|id| LibraryChange::Deleted { id: id.to_string() })).collect()
}

/// Gives the limit of the Color Guide and of an open Recolor Artwork that is swatch library `id` the
/// value `now`: another id, or empty for none ([`crate::dialogs::recolor::follow_change`]).
fn follow_limits(app: &mut VectorcraftApp, id: &str, now: &str) {
    if app.ui.color_guide_limit == id {
        app.ui.color_guide_limit = now.to_string();
    }
    crate::dialogs::recolor::follow_change(app, id, now);
}

/// Closes the panel of deleted library `id` of `k` and drops its settings and its place in every
/// workspace.
fn follow_deletion(app: &mut VectorcraftApp, k: Kind, id: &str) {
    app.ui.library_panels.retain(|p| !(p.kind == k.kind && p.id == id));
    let panel = panel_id(k.kind, id);
    app.ui.library_selection.remove(&panel);
    if is_open(&app.ui, &panel) {
        close(app, &panel);
    }
    if knows(&app.ui.dock_workspace, &panel) {
        forget(Arc::make_mut(&mut app.ui.dock_workspace), &panel);
    }
    let set = &mut app.ui.workspaces.set;
    for layout in set.saved.iter_mut().map(|w| &mut w.layout).chain(set.edited.values_mut()).filter(|layout| knows(layout, &panel)) {
        forget(layout, &panel);
    }
}

/// What the limit `limit` of Recolor Artwork, the id of a swatch library, is after the library was
/// renamed (its new id) or deleted (empty, for none). `None` when it stays, also when another library
/// has the id now.
pub(crate) fn limit_now(app: &VectorcraftApp, limit: &str) -> Option<String> {
    let libraries = &app.session.swatch_libraries;
    libraries.renamed_to(limit).map(str::to_string).or_else(|| libraries.was_deleted(limit).then(String::new))
}

/// Gives the panel of library `from` of `k`, its settings and its place in every workspace the id `to`.
fn follow_rename(app: &mut VectorcraftApp, k: Kind, from: &str, to: &str) {
    let ui = &mut app.ui;
    if ui.library_panels.iter().any(|p| p.kind == k.kind && p.id == from) {
        // Settings left from an earlier library of that id give way.
        ui.library_panels.retain(|p| !(p.kind == k.kind && p.id == to));
        for p in ui.library_panels.iter_mut().filter(|p| p.kind == k.kind && p.id == from) {
            p.id = to.to_string();
        }
    }
    let (from, to) = (panel_id(k.kind, from), panel_id(k.kind, to));
    // A panel that shows the new id as missing gives way to this one.
    if is_open(&app.ui, &from) && is_open(&app.ui, &to) {
        close(app, &to);
    }
    let ui = &mut app.ui;
    ui.library_selection.remove(&from);
    if ui.transient_panel.as_ref() == Some(&from) {
        ui.transient_panel = Some(to.clone());
    }
    rename_shown(&mut ui.open_panel, &mut ui.docking_hidden_groups, &from, &to);
    for record in ui.workspaces.records.values_mut().chain(ui.workspaces.edited.values_mut()) {
        rename_shown(&mut record.open_panel, &mut record.docking_hidden_groups, &from, &to);
    }
    if knows(&ui.dock_workspace, &from) {
        rename_strip(Arc::make_mut(&mut ui.dock_workspace), &from, &to);
    }
    let set = &mut ui.workspaces.set;
    for layout in set.saved.iter_mut().map(|w| &mut w.layout).chain(set.edited.values_mut()).filter(|layout| knows(layout, &from)) {
        if layout.layout().contains(&from) && layout.layout().contains(&to) {
            forget(layout, &to);
        }
        rename_strip(layout, &from, &to);
    }
    // A layout that can't be changed keeps the former id, which no library has.
    if is_open(&app.ui, &from) {
        close(app, &from);
    }
}

/// Gives panel `from` the id `to` in the open flyout `flyout` and in the groups `groups` of panels hidden
/// together. Its group is then the only one with `to`.
fn rename_shown(flyout: &mut Option<String>, groups: &mut Vec<Vec<String>>, from: &String, to: &String) {
    if groups.iter().any(|group| group.contains(from)) {
        for group in groups.iter_mut() {
            group.retain(|panel| panel != to);
        }
        groups.retain(|group| !group.is_empty());
    }
    for panel in flyout.iter_mut().chain(groups.iter_mut().flatten()).filter(|panel| *panel == from) {
        panel.clone_from(to);
    }
}

/// Does `layout` have `panel`, open or as a place it goes back to?
fn knows(layout: &Workspace<String>, panel: &String) -> bool {
    layout.layout().contains(panel) || layout.hidden().iter().chain(layout.floated()).any(|(p, _)| p == panel)
}

/// Closes `panel` in `layout` and drops the places it goes back to. A layout saved by a newer version
/// is left as it is.
fn forget(layout: &mut Workspace<String>, panel: &String) {
    if layout.version() > Workspace::<String>::VERSION {
        return;
    }
    if layout.set_visible(panel.clone(), false, None, false, |_| Permissions::default()).is_err() {
        return;
    }
    if layout.floated().iter().any(|(p, _)| p == panel) {
        let floated = layout.floated().iter().filter(|(p, _)| p != panel).cloned().collect();
        layout.replace(Workspace::from_parts(layout.layout().clone(), layout.hidden().to_vec(), floated));
    }
    layout.forget_hidden(|p| p == panel);
}

#[cfg(test)]
mod tests;
