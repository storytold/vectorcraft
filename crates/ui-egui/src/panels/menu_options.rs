//! The options of the panels for the command search: every panel menu row that has a check, and the check boxes that a
//! panel declares as commands ([`PANEL_CHECKS`]). They are read from the rows and states the menus themselves show, so a
//! new row is found without being listed here.

use craft::keymap::CommandRef;
use craft::ui::menu::PanelRow;
use craft::ui::runtime::commands::{self, CommandStates};

use super::{PANEL_CHECKS, PANEL_MENUS, library_panel, open_library_panels, panel_rows};
use crate::VectorcraftApp;
use crate::i18n::Lang;

/// An option of a panel that is on or off now.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PanelOption {
    /// The panel's id.
    pub(crate) panel: String,
    /// The command that turns it on or off, or chooses it.
    pub(crate) command: CommandRef,
    /// Its label in the interface language, after the submenus it is in.
    pub(crate) label: String,
    /// The same in English.
    pub(crate) english: String,
    pub(crate) on: bool,
}

/// A command of a panel, as its menu lists it.
struct Row {
    /// The labels of the submenus the row is in.
    menus: Vec<String>,
    /// The row's own label, where it does not show its command's title.
    label: Option<String>,
    command: CommandRef,
}

impl Row {
    /// `title`, or the row's own label, after the submenus.
    fn name(&self, title: &str) -> String {
        let label = self.label.as_deref().unwrap_or(title);
        self.menus.iter().map(String::as_str).chain([label]).collect::<Vec<_>>().join(" › ")
    }
}

/// Adds the command rows of `rows` to `out`, submenus' rows included. A row that the user hid is left out.
fn command_rows(rows: &[PanelRow], menus: &mut Vec<String>, out: &mut Vec<Row>) {
    for row in rows {
        match row {
            PanelRow::Command(command) | PanelRow::Alternated(command, _) | PanelRow::Shortcut(command, _) => {
                out.push(Row { menus: menus.clone(), label: None, command: command.clone() });
            }
            PanelRow::Labelled(label, command) => {
                out.push(Row { menus: menus.clone(), label: Some(label.as_str().to_string()), command: command.clone() });
            }
            PanelRow::Submenu(label, rows) | PanelRow::SubmenuEnabled(label, _, rows) => {
                menus.push(label.as_str().to_string());
                command_rows(rows, menus, out);
                menus.pop();
            }
            PanelRow::Keyed(_, row) | PanelRow::Tinted(_, row) => command_rows(std::slice::from_ref(&**row), menus, out),
            _ => {}
        }
    }
}

/// The commands of `panel` in the current language: its menu's rows, then the check boxes its menu has no row for.
fn rows_of(app: &VectorcraftApp, panel: &str) -> Vec<Row> {
    let mut out = Vec::new();
    command_rows(&panel_rows(app, panel), &mut Vec::new(), &mut out);
    for check in PANEL_CHECKS.iter().filter(|(id, _)| *id == panel).flat_map(|(_, checks)| checks.iter()) {
        let command = CommandRef::new(check.command);
        if !out.iter().any(|row| row.command == command) {
            out.push(Row { menus: Vec::new(), label: None, command });
        }
    }
    out
}

/// The states of `panel`'s commands now, in the current language.
fn states_of(app: &VectorcraftApp, panel: &str) -> CommandStates {
    let mut states = CommandStates::new();
    if let Some(menu) = PANEL_MENUS.iter().find(|menu| menu.id == panel) {
        (menu.states)(app, &mut states);
    } else {
        library_panel::menu_states(app, panel, &mut states);
    }
    states
}

/// The options of `panel` with the checks and titles in `states`. A command without a title there has the label that
/// `ctx`'s command catalog gives it.
fn options_of(app: &VectorcraftApp, ctx: &egui::Context, panel: &str, states: &CommandStates) -> Vec<PanelOption> {
    let rows = rows_of(app, panel);
    let checked = |row: &Row| states.get(&row.command).is_some_and(|state| state.is_checked().is_some());
    if !rows.iter().any(checked) {
        return Vec::new();
    }
    let english = (crate::i18n::current() != Lang::EN).then(|| crate::i18n::in_language(Lang::EN, || (rows_of(app, panel), states_of(app, panel))));
    let mut out = Vec::new();
    for (at, row) in rows.into_iter().enumerate() {
        let Some((state, on)) = states.get(&row.command).and_then(|state| Some((state, state.is_checked()?))) else { continue };
        let resolved = state.title_ref().is_none().then(|| commands::resolve(ctx, row.command.clone()));
        let catalog = resolved.as_ref().and_then(|resolved| resolved.catalog_label.as_deref());
        let Some(title) = state.title_ref().map(|title| &**title).or_else(|| catalog.and(resolved.as_ref()).map(|resolved| &*resolved.label)) else {
            continue;
        };
        let label = row.name(title);
        let english = match &english {
            None => label.clone(),
            Some((rows, states)) => {
                let title = states.get(&row.command).and_then(|state| state.title_ref()).map(|title| &**title).or(catalog).unwrap_or(title);
                rows.get(at).filter(|english| english.command == row.command).unwrap_or(&row).name(title)
            }
        };
        out.push(PanelOption { panel: panel.to_string(), command: row.command, label, english, on });
    }
    out
}

/// The options of every panel in [`PANEL_MENUS`], in its order, then those of the open library panels, with the states and
/// titles the menus show now.
pub(crate) fn all(app: &VectorcraftApp, ctx: &egui::Context) -> Vec<PanelOption> {
    let panels = PANEL_MENUS.iter().map(|menu| menu.id.to_string()).chain(open_library_panels(app));
    panels.flat_map(|panel| options_of(app, ctx, &panel, &app.menus.states)).collect()
}

/// Looks up the picked option again, by name if its command changed.
pub(crate) fn now(app: &VectorcraftApp, ctx: &egui::Context, picked: &PanelOption) -> Option<PanelOption> {
    let panel = &picked.panel;
    let mut options = options_of(app, ctx, panel, &states_of(app, panel));
    let at = options
        .iter()
        .position(|option| option.command == picked.command)
        .or_else(|| options.iter().position(|option| option.english == picked.english))?;
    Some(options.swap_remove(at))
}
