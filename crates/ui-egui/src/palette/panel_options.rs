//! The palette's results for the options of the panels ([`menu_options`]): one per panel menu row or panel check box that
//! is on or off, shown as "Option, in Panel: On" or "Option, in Panel: Off". Search reads the name without the state.
//! A pick runs the option's command with the panel open or closed. A library panel's options appear while it is open.
//! While the settings inside windows are listed, the Preferences check boxes that a pick turns on or off show their
//! states in the same way ([`preference_rows`]).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use craft::behavior::IconId;
use craft::keymap::CommandRef;
use craft::ui::menu::HelpEntry;
use craft::ui::primitives::IconSpec;

use super::last_segment;
use super::settings::{PANEL_ORDER, SETTING_NAME, english_of, named, plain};
use crate::VectorcraftApp;
use crate::i18n::{Lang, in_language, tr};
use crate::panels::library_panel;
use crate::panels::menu_options::{self, PanelOption};
use crate::shortcuts::switches;

/// The `panel` of the options that are Preferences check boxes, which are in no panel.
const PREFERENCES: &str = "preferences";

/// An option of a panel, or a Preferences check box, and its result.
#[derive(Clone)]
pub(super) struct OptionRow {
    option: PanelOption,
    entry: HelpEntry,
}

impl OptionRow {
    /// The result's id: the one the setting of the same panel and name has in [`super::settings`].
    pub(super) fn id(&self) -> &str {
        self.entry.ids().first().map_or("", String::as_str)
    }

    /// The row as shown, with its state in the accessible label.
    fn shown(&self) -> HelpEntry {
        let entry = &self.entry;
        let mut shown = HelpEntry::new(entry.command().clone(), format!("{}: {}", entry.label().as_str(), state_text(self.option.on)))
            .with_english(entry.english().unwrap_or_else(|| entry.label()).clone())
            .with_ids(entry.ids().iter().cloned())
            .with_tie_order(PANEL_ORDER);
        if let Some(home) = entry.home() {
            shown = shown.with_home(home.clone());
        }
        if let Some(icon) = entry.icon() {
            shown = shown.with_icon(icon.clone());
        }
        shown
    }
}

/// A panel's name in English and in the interface language, and its icon.
type Panel = (String, String, IconSpec<'static>);

/// The name and icon of `panel`, from its own result `entry`, or of the library its panel shows.
fn panel_of(app: &VectorcraftApp, panel: &str, entry: Option<&HelpEntry>) -> Option<Panel> {
    let icon = || IconSpec::svg(IconId::new("library"));
    if let Some(entry) = entry {
        let (english, shown) = (last_segment(english_of(entry)), last_segment(entry.label().as_str()));
        return Some((english.to_string(), shown.to_string(), entry.icon().cloned().unwrap_or_else(icon)));
    }
    let shown = library_panel::tab_label(app, panel)?;
    let english = in_language(Lang::EN, || library_panel::tab_label(app, panel))?;
    Some((english, shown, icon()))
}

/// The options that `entries`, whose places by id are `by_id`, do not already have as commands, and the Preferences
/// check boxes among `entries` with their states, which take the place of those entries.
pub(super) fn rows(app: &VectorcraftApp, ctx: &egui::Context, entries: &[HelpEntry], by_id: &HashMap<String, usize>) -> Vec<OptionRow> {
    let commands: HashSet<_> = entries.iter().map(|e| e.command().key_text()).collect();
    let entry = |id: &str| by_id.get(id).and_then(|&at| entries.get(at));
    let template = tr(crate::i18n::current(), SETTING_NAME);
    let mut panels: HashMap<String, Option<Panel>> = HashMap::new();
    let mut listed_commands = HashSet::new();
    let mut listed_ids = HashSet::new();
    let mut out = Vec::new();
    for option in menu_options::all(app, ctx) {
        // A row can give a listed command params of its own, as Links' Show Missing Links does.
        let has_result = commands.contains(&option.command.key_text())
            || entry(&option.command.id).is_some_and(|e| last_segment(english_of(e)) == last_segment(&option.english));
        if has_result {
            continue;
        }
        let target = format!("panel:{}", option.panel);
        let panel = panels.entry(option.panel.clone()).or_insert_with(|| panel_of(app, &option.panel, entry(&target)));
        let Some((english, shown, icon)) = panel else { continue };
        if !listed_commands.insert((option.panel.clone(), option.command.key())) {
            continue;
        }
        let english_name = plain(&option.english);
        let mut suffix = String::new();
        let mut number = 1;
        let id = loop {
            let id = format!("{target}#{english_name}{suffix}");
            // The search compares ids without case.
            if listed_ids.insert(id.to_lowercase()) {
                break id;
            }
            number += 1;
            suffix = format!(" ({number})");
        };
        let shown_name = plain(&option.label);
        let mut row = HelpEntry::new(option.command.clone(), named(template, &format!("{shown_name}{suffix}"), shown))
            .with_english(named(SETTING_NAME, &format!("{english_name}{suffix}"), english))
            .with_icon(icon.clone())
            .with_ids([id])
            .with_tie_order(PANEL_ORDER);
        if let Some(home) = entry(&target).and_then(HelpEntry::home) {
            row = row.with_home(home.clone());
        }
        out.push(OptionRow { option, entry: row });
    }
    out.extend(preference_rows(app, entries));
    out
}

/// The Preferences check boxes among `entries` that a pick turns on or off, with their states.
fn preference_rows(app: &VectorcraftApp, entries: &[HelpEntry]) -> Vec<OptionRow> {
    let mut found = entries.iter().filter_map(|entry| Some((entry, switches::toggled(entry.command())?))).peekable();
    if found.peek().is_none() {
        return Vec::new();
    }
    let is_on = switches::preferences(app);
    let row = |(entry, key): (&HelpEntry, &str)| {
        let (english, label) = crate::prefs_dialog::switch_name(app, crate::i18n::current(), key)?;
        let option = PanelOption {
            panel: PREFERENCES.to_string(),
            command: entry.command().clone(),
            label: plain(label).to_string(),
            english: plain(english).to_string(),
            on: is_on(key)?,
        };
        Some(OptionRow { option, entry: entry.clone() })
    };
    found.filter_map(row).collect()
}

/// The option `picked` as it is now.
fn now(app: &VectorcraftApp, ctx: &egui::Context, picked: &PanelOption) -> Option<PanelOption> {
    match switches::toggled(&picked.command) {
        Some(key) => Some(PanelOption { on: switches::preferences(app)(key)?, ..picked.clone() }),
        None => menu_options::now(app, ctx, picked),
    }
}

/// How an option that is `on` or off shows.
fn state_text(on: bool) -> &'static str {
    if on { tl!("On") } else { tl!("Off") }
}

/// Whether a search finds `a` and `b` by the same words: their commands and states can differ.
pub(super) fn same_names(a: &[OptionRow], b: &[OptionRow]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| a.id() == b.id() && a.entry.label().as_str() == b.entry.label().as_str() && english_of(&a.entry) == english_of(&b.entry))
}

/// Puts `options` in `rows`, which starts with a row for each of `entries`: after them, or in place of the setting with
/// the same id. `before` are the options `rows` has now, which it loses.
pub(super) fn put(rows: &mut Vec<HelpEntry>, entries: &[HelpEntry], by_id: &HashMap<String, usize>, before: &[OptionRow], options: &[OptionRow]) {
    rows.truncate(entries.len());
    for at in before.iter().filter_map(|old| by_id.get(old.id()).copied()) {
        if let (Some(row), Some(entry)) = (rows.get_mut(at), entries.get(at)) {
            *row = entry.clone();
        }
    }
    put_entries(rows, by_id, options.iter().map(OptionRow::shown));
}

/// The same rows in the same order, with the option names as searched.
pub(super) fn search_rows(rows: &[HelpEntry], entries: usize, by_id: &HashMap<String, usize>, options: &[OptionRow]) -> Vec<HelpEntry> {
    let mut search = rows[..entries].to_vec();
    put_entries(&mut search, by_id, options.iter().map(|option| option.entry.clone()));
    search
}

fn put_entries(rows: &mut Vec<HelpEntry>, by_id: &HashMap<String, usize>, entries: impl Iterator<Item = HelpEntry>) {
    for entry in entries {
        match entry.ids().first().and_then(|id| by_id.get(id)).and_then(|&at| rows.get_mut(at)) {
            Some(row) => *row = entry,
            None => rows.push(entry),
        }
    }
}

/// The key that counts the picks of an option whose command has boolean params: the command's key with each of them
/// false, so both states share it and the command without params keeps its own.
pub(super) fn alternate_pick_key(command: &CommandRef) -> Option<String> {
    let params = command.params.as_object()?;
    if !params.values().any(serde_json::Value::is_boolean) {
        return None;
    }
    let mut params = params.clone();
    for value in params.values_mut().filter(|value| value.is_boolean()) {
        *value = false.into();
    }
    Some(CommandRef::with_params(&command.id, serde_json::Value::Object(params)).key())
}

/// The pick keys for options whose command keys include boolean params.
pub(super) fn pick_keys(options: &[OptionRow]) -> HashMap<Cow<'_, str>, String> {
    let mut keys = HashMap::new();
    for row in options {
        let command = &row.option.command;
        if let Some(key) = alternate_pick_key(command) {
            keys.insert(command.key_text(), key);
        }
    }
    keys
}

/// Keeps the recent picks `recent` on their options in `options`. The command of some options names the state it sets, so
/// it is another one after each pick.
pub(super) fn follow(recent: &mut Vec<CommandRef>, options: &[OptionRow]) {
    let mut moved = false;
    for command in recent.iter_mut() {
        if options.iter().any(|row| row.option.command == *command) {
            continue;
        }
        if let Some(row) = options.iter().find(|row| sets_other_state(&row.option.command, command)) {
            command.clone_from(&row.option.command);
            moved = true;
        }
    }
    if moved {
        let mut seen = HashSet::new();
        recent.retain(|command| seen.insert(command.key()));
    }
}

/// Whether `a` and `b` are one command whose params differ only in what is on or off.
fn sets_other_state(a: &CommandRef, b: &CommandRef) -> bool {
    let (Some(x), Some(y)) = (a.params.as_object(), b.params.as_object()) else { return false };
    a.id == b.id
        && x.len() == y.len()
        && x.iter().all(|(key, v)| y.get(key).is_some_and(|other| v == other || (v.is_boolean() && other.is_boolean())))
}

/// The option that a pick of `command` changes, when the palette lists `command` as one.
pub(super) fn listed<'a>(canvas: &'a crate::caches::CanvasCache, command: &CommandRef) -> Option<&'a OptionRow> {
    let (_, built) = canvas.palette.as_ref()?;
    built.options.iter().find(|row| row.option.command == *command)
}

/// For a `command` listed as an option, whether it can run now, else why not; `None` for any other command. An option
/// can run when its panel menu row can, which the catalog of commands does not know, and while the Home screen does not
/// cover the document it needs.
pub(super) fn refusal(app: &VectorcraftApp, command: &CommandRef) -> Option<Option<String>> {
    let option = &listed(&app.canvas, command)?.option;
    let enabled = app.menus.states.get(command).is_none_or(|state| state.is_enabled()) && !crate::menus::hidden_by_home(app, &command.id);
    Some((!enabled).then(|| format!("command `{}` is not available right now", option.label)))
}

/// Says in the status bar whether the option that a pick of `command` changed is on or off now. `sets` is the count of
/// status lines before the pick: a line that the command itself set stays.
pub(crate) fn say_state(app: &mut VectorcraftApp, ctx: &egui::Context, command: &CommandRef, sets: u64) {
    if app.ui.status_sets != sets {
        return;
    }
    let Some(row) = listed(&app.canvas, command) else { return };
    if let Some(now) = now(app, ctx, &row.option) {
        app.status(format!("{}: {}", now.label, state_text(now.on)));
    }
}

#[cfg(test)]
#[path = "tests_panel_options.rs"]
mod tests;
