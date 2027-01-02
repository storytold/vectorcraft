//! Edit → Keyboard Shortcuts: what a shortcut can be given ([`entries`]), the framework's
//! Keyboard Shortcuts dialog over the window's keymap ([`show`]), and the `shortcuts.*` commands.
//!
//! The user's sets live in [`crate::state::UiState::shortcut_sets`] (persisted through
//! [`crate::keymap::stored`]), over the built-in sets [`BUILTINS`]. The set in use reaches the key
//! stage as `VectorcraftApp::shortcut_overrides`, from which the runtime builds the window's keymap.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use craft::host::{PickRequest, Picked};
use craft::i18n::WordSet as _;
use craft::keymap::{
    AssignError, Binding, CommandDef, CommandKind, CommandRef, ConflictKind, Dispatch, ForeignSet, ImportOptions, Keymap, Overrides, Policy,
    Profiles, Scope, Trigger,
};
use craft::menu::shortcuts::{Area, DialogState, Format, HoldSetting, JSON_FORMAT, Options, Outcome, ShortcutWords, ShortcutsDialog};
use craft::menu::{Item, Platforms, Target};
use craft::ui::contract::CommandSet as _;
use craft::ui::runtime::commands;
use craft::ui::runtime::env::{WordRows, WordsOverride, with_env};
use serde::Deserialize as _;
use serde_json::{Value, json};

use self::params_doc::{names_a_required_field, outside_marks};
use crate::file_asks::{self, Owner};
use crate::i18n::LangExt as _;
use crate::keymap::{command_of, entry_key, read_entries, stored, stored_key, usable_bindings};
use crate::menus::{Node, opt_text};
use crate::shortcut_sheet::PageSize;
use crate::shortcuts::{framework_edit, switches};
use crate::type_editing::{TypeEditorCommand, copied_command};
use crate::workspaces::options::CancelPoint;
use crate::{VectorcraftApp, menus};

mod params_doc;

pub const PRESETS: &[&str] = &["VectorCraft Defaults", "Classic Defaults"];
pub const CUSTOM: &str = "Custom";
/// Set names earlier versions saved: (old name, current name).
pub const LEGACY_PRESETS: &[(&str, &str)] = &[("Illustrator Defaults", "Classic Defaults")]; // brand-ok: legacy preference value

/// The built-in sets, [`PRESETS`] by name. Both are the registry defaults.
pub static BUILTINS: [(&str, Overrides); 2] = [(PRESETS[0], Overrides::new()), (PRESETS[1], Overrides::new())];

/// The current name of a shortcut set: names earlier versions saved map to today's.
pub fn set_name(name: &str) -> &str {
    LEGACY_PRESETS.iter().find(|(old, _)| *old == name).map_or(name, |(_, new)| new)
}

/// Registry default shortcut of a command (engine or UI command) on [`crate::keymap::platform`].
pub fn default_command_shortcut(id: &str) -> Option<&'static str> {
    default_command_shortcut_on(id, crate::keymap::platform())
}

/// Registry default shortcut of a command on platform `p`.
fn default_command_shortcut_on(id: &str, p: craft::keymap::Platform) -> Option<&'static str> {
    if let Some(c) = vectorcraft_engine::find_command(id) {
        return c.shortcut;
    }
    menus::UI_COMMANDS.iter().find(|c| c.0 == id).map(|c| ui_command_default(c.0, c.2, p)).filter(|s| !s.is_empty())
}

/// The default shortcut `sc` of UI command `id` on platform `p` (empty for none). Select Last
/// Selection Tool has none on macOS, which takes Cmd+` to switch between an app's windows.
pub(crate) fn ui_command_default(id: &str, sc: &'static str, p: craft::keymap::Platform) -> &'static str {
    if id == "tool.selectLastSelection" && p.is_mac() { "" } else { sc }
}

/// Window menu items that show a panel (`window.panel {panel}`) with a default shortcut: (panel
/// id, shortcut). Every panel can be given one in the editor (entry key `panel:<id>`).
pub const PANEL_SHORTCUTS: &[(&str, &str)] = &[
    ("brushes", "F5"),
    ("color", "F6"),
    ("layers", "F7"),
    ("colorGuide", "Shift+F3"),
    ("graphicStyles", "Shift+F5"),
    ("appearance", "Shift+F6"),
    ("align", "Shift+F7"),
    ("transform", "Shift+F8"),
    ("info", "Cmd+F8"),
    ("gradient", "Cmd+F9"),
    ("pathfinder", "Cmd+Shift+F9"),
    ("stroke", "Cmd+F10"),
    ("transparency", "Cmd+Shift+F10"),
    ("attributes", "Cmd+F11"),
    ("symbols", "Cmd+Shift+F11"),
    ("character", "Cmd+T"),
    ("paragraph", "Cmd+Alt+T"),
    ("tabs", "Cmd+Shift+T"),
    ("openType", "Cmd+Alt+Shift+T"),
];

/// Default shortcut of an entry key (`tool:<id>`, `panel:<id>` or a command id) on
/// [`crate::keymap::platform`].
pub fn default_of(key: &str) -> Option<&'static str> {
    default_on(key, crate::keymap::platform())
}

/// Default shortcut of an entry key on platform `p`.
pub(crate) fn default_on(key: &str, p: craft::keymap::Platform) -> Option<&'static str> {
    if let Some(t) = key.strip_prefix("tool:") {
        return vectorcraft_tools::tool_info(t).and_then(|t| t.shortcut);
    }
    if let Some(panel) = key.strip_prefix("panel:") {
        return PANEL_SHORTCUTS.iter().find(|(id, _)| *id == panel).map(|(_, sc)| *sc);
    }
    default_command_shortcut_on(key, p)
}

// ---------- entries ----------

#[derive(Clone, Debug)]
pub struct Entry {
    /// `tool:<id>` or a command id.
    pub key: String,
    pub label: String,
    /// Menu path ("Object › Arrange") or "Tools".
    pub group: String,
    pub is_tool: bool,
    /// Keyboard Shortcuts adds the key to the entry's name: another entry has the same group and
    /// label ([`distinct_names`]).
    pub shows_key: bool,
    /// For a plug-in item whose `group` and `label` name the plug-in and its command in the UI
    /// language from the plug-in's translations: the group and label with the manifest's own text,
    /// which status and error messages use ([`english_name`]). `None` for every other entry.
    pub english: Option<(String, String)>,
}

/// The editor's entries, the Effect menu's effect items and Object › Plug-ins' filter items while
/// the installed plug-ins are those of one [`menus::plugin_revision`].
pub(crate) struct Snapshot {
    /// The plug-in revision read before the menus were walked.
    pub revision: u64,
    /// The UI language the menus were walked in, which names plug-in items in a plug-in's own
    /// translations.
    pub lang: &'static str,
    pub effects: Arc<[EffectItem]>,
    pub filters: Arc<[FilterItem]>,
    /// The scripts of the Scripts folder that have an entry.
    pub scripts: Arc<[crate::scripts_menu::ScriptRow]>,
    pub entries: Arc<[Entry]>,
}

/// The entries for the plug-ins installed and the scripts listed now: [`plugin_snapshot`] with the
/// rows of File › Scripts ([`crate::scripts_menu::rows`]).
pub(crate) fn snapshot() -> Arc<Snapshot> {
    crate::scripts_menu::snapshot_with_rows(plugin_snapshot(), with_scripts)
}

/// `base` with an entry for each script of `rows` after its own. A script whose group and label
/// another entry has shows its key ([`Entry::shows_key`]).
fn with_scripts(base: &Snapshot, rows: &[crate::scripts_menu::ScriptRow]) -> Snapshot {
    let scripts: Vec<Entry> = rows
        .iter()
        .map(|row| Entry {
            key: row.command.key(),
            label: row.label.clone(),
            group: row.path.join(" › "),
            is_tool: false,
            shows_key: false,
            english: None,
        })
        .collect();
    let mut names: HashMap<String, usize> = HashMap::new();
    for e in base.entries.iter().chain(&scripts) {
        *names.entry(name_of(e, &e.group, &e.label)).or_default() += 1;
    }
    let shared = |e: &Entry| names.get(&name_of(e, &e.group, &e.label)).is_some_and(|n| *n > 1);
    let scripts = scripts.into_iter().map(|e| Entry { shows_key: shared(&e), ..e });
    Snapshot {
        revision: base.revision,
        lang: base.lang,
        effects: base.effects.clone(),
        filters: base.filters.clone(),
        scripts: rows.into(),
        entries: base.entries.iter().cloned().chain(scripts).collect(),
    }
}

/// The entries for the plug-ins installed now: rebuilt when a plug-in is installed or removed, so
/// a live-effect or filter plug-in installed later has its row, and one removed has none, and when
/// the UI language changes, so plug-in items show the plug-in's text in it.
fn plugin_snapshot() -> Arc<Snapshot> {
    static LAST: Mutex<Option<Arc<Snapshot>>> = Mutex::new(None);
    let lang = crate::i18n::current().code();
    let mut revision = menus::plugin_revision();
    let last = LAST.lock().unwrap_or_else(|e| e.into_inner()).clone();
    // A test's walk hook runs even when a snapshot of this revision is already stored.
    #[cfg(test)]
    let hooked = {
        let f = tests::WHILE_WALKING.take();
        let hooked = f.is_some();
        tests::WHILE_WALKING.set(f);
        hooked
    };
    #[cfg(not(test))]
    let hooked = false;
    if let Some(s) = last.filter(|s| s.revision == revision && s.lang == lang && !hooked) {
        return s;
    }
    // When a plug-in is installed or removed during the walk, the entries may not match
    // `revision`, and the keymap cached for it would lack rows or hold extra ones. The menus are
    // walked again at the new revision, and a snapshot that still doesn't match is not cached.
    let mut s = build_snapshot(revision, lang);
    for _ in 0..8 {
        let now = menus::plugin_revision();
        if now == revision {
            let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
            // A newer snapshot another thread stored meanwhile stays.
            if last.as_ref().is_none_or(|l| l.revision <= revision) {
                *last = Some(s.clone());
            }
            return s;
        }
        revision = now;
        s = build_snapshot(revision, lang);
    }
    s
}

/// The snapshot of the menus as they are now, under plug-in revision `revision`, walked in UI
/// language `lang`.
fn build_snapshot(revision: u64, lang: &'static str) -> Arc<Snapshot> {
    // Built without the lock held: the Effect menu is walked anew.
    #[cfg(test)]
    if let Some(f) = tests::WHILE_WALKING.take() {
        f();
    }
    let effects: Arc<[EffectItem]> = build_effect_items().into();
    let filters: Arc<[FilterItem]> = build_filter_items().into();
    let (head, tail) = fixed_entries();
    let mut entries: Vec<Entry> = head
        .iter()
        .cloned()
        .chain(vectorcraft_tools::catalog::plugin_tools().into_iter().map(tool_entry))
        .chain(effects.iter().map(|e| Entry {
            key: format!("effect:{}", e.effect),
            label: e.label.clone(),
            group: e.group.clone(),
            is_tool: false,
            shows_key: false,
            english: vectorcraft_plugins::effect::plugin_id(&e.effect).and_then(|id| own_plugin_text(id, lang, &e.group, &e.label)),
        }))
        .chain(filters.iter().map(|f| Entry {
            key: format!("plugin:{}", f.id),
            label: f.label.clone(),
            group: f.group.clone(),
            is_tool: false,
            shows_key: false,
            english: own_plugin_text(&f.id, lang, &f.group, &f.label),
        }))
        .chain(vectorcraft_engine::cmd::plugin::command_specs().into_iter().map(|c| {
            // A plug-in command's label and its plug-in's name in `lang`, as its menu shows them. A
            // command placed in another menu keeps that menu's path.
            let own = (c.menu.join(" › "), c.label.to_string());
            let (label, group) = match vectorcraft_engine::cmd::plugin::command_of(c.id) {
                Some((plugin, command)) if vectorcraft_engine::cmd::plugin::placed_menu(&plugin, &command).is_some() => {
                    (plugin.manifest().shown_command_menu_label(&command, lang), own.0.clone())
                }
                Some((plugin, command)) => {
                    let m = plugin.manifest();
                    let path: Vec<String> = c.menu.iter().take(2).map(|s| s.to_string()).chain([m.shown_name(lang)]).collect();
                    (m.shown_command_label(&command, lang), path.join(" › "))
                }
                None => (own.1.clone(), own.0.clone()),
            };
            let english = (own != (group.clone(), label.clone())).then_some(own);
            Entry { key: c.id.into(), label, group, is_tool: false, shows_key: false, english }
        }))
        .chain(tail.iter().cloned())
        .collect();
    distinct_names(&mut entries);
    Arc::new(Snapshot { revision, lang, effects, filters, scripts: Arc::default(), entries: entries.into() })
}

/// The group and label of plug-in `id`'s menu item, shown as `group` and `label` in UI language
/// `lang`, with the manifest's own name in place of the name its translations give there
/// ([`Entry::english`]); `None` when no such plug-in is installed or `lang` shows its own name.
fn own_plugin_text(id: &str, lang: &str, group: &str, label: &str) -> Option<(String, String)> {
    use vectorcraft_plugins::permissions;
    let plugin = vectorcraft_plugins::registry::get(id)?;
    let m = plugin.manifest();
    let (shown, own) = (m.shown_name(lang), permissions::display_text(m.name.trim(), permissions::MAX_SHOWN_NAME));
    if shown == own {
        return None;
    }
    // A plug-in with commands of its own has a submenu named after it.
    let parts: Vec<&str> = group.splitn(3, " › ").collect();
    let submenu = matches!(parts.as_slice(), ["Object" | "Effect", "Plug-ins", name] if *name == shown);
    let group = parts.iter().enumerate().map(|(i, s)| if submenu && i == 2 { own.as_str() } else { *s }).collect::<Vec<_>>().join(" › ");
    let label = match label.strip_prefix(shown.as_str()) {
        Some(rest) if own.ends_with('…') => format!("{own}{}", rest.trim_start_matches('…')),
        Some(rest) => format!("{own}{rest}"),
        None => label.to_string(),
    };
    Some((group, label))
}

/// Every tool, command and panel the editor can give a shortcut; [`listed`] says which it lists.
pub fn entries() -> Arc<[Entry]> {
    snapshot().entries.clone()
}

/// The entry of tool `t`.
fn tool_entry(t: &vectorcraft_tools::ToolInfo) -> Entry {
    Entry { key: format!("tool:{}", t.id), label: t.label.to_string(), group: "Tools".into(), is_tool: true, shows_key: false, english: None }
}

/// The entries no plug-in changes: (tools, commands and panels; UI commands). The plug-ins' tools,
/// the Effect menu's items, Object › Plug-ins' filters and the plug-in commands go between them.
fn fixed_entries() -> &'static (Vec<Entry>, Vec<Entry>) {
    static E: OnceLock<(Vec<Entry>, Vec<Entry>)> = OnceLock::new();
    E.get_or_init(|| {
        let mut v: Vec<Entry> = vectorcraft_tools::catalog::all_tools().map(tool_entry).collect();
        let mut seen = HashSet::new();
        // The commands listed only because an item of the menu bar runs them as a key press would
        // (Set Corners…).
        let mut by_the_menu_bar = HashSet::new();
        for c in vectorcraft_engine::command_specs() {
            let own = listed_on_its_own(c);
            if !(own || a_menu_bar_item_runs(c.id, c.params)) || !seen.insert(c.id) {
                continue;
            }
            if !own {
                by_the_menu_bar.insert(c.id);
            }
            let group = command_group(c.id, c.menu);
            v.push(Entry { key: c.id.into(), label: c.label.into(), group, is_tool: false, shows_key: false, english: None });
        }
        v.extend(crate::state::all_panels().map(|(id, label)| Entry {
            key: format!("panel:{id}"),
            label: label.to_string(),
            group: "Window".into(),
            is_tool: false,
            shows_key: false,
            english: None,
        }));
        v.extend((10..=100).step_by(10).map(|percent| Entry {
            key: craft::keymap::CommandRef::with_params("transparency.set", json!({"opacity": percent})).key(),
            label: format!("Set Opacity to {percent}%"),
            group: "Object › Opacity".into(),
            is_tool: false,
            shows_key: false,
            english: None,
        }));
        // Each item of a menu that runs a command with params of its own is an entry, as the items of Type › Change
        // Case are (#14628).
        v.extend(item_rows().rows.iter().map(|row| Entry {
            key: row.command.key(),
            label: row.label.clone(),
            group: row.group.clone(),
            is_tool: false,
            shows_key: false,
            english: None,
        }));
        // The settings that a key turns on or off, or inverts while it is held.
        v.extend(switches::rows().iter().map(|row| Entry {
            key: row.command.key(),
            label: row.label.to_string(),
            group: row.group.clone(),
            is_tool: false,
            shows_key: false,
            english: None,
        }));
        // Each effect of the Effect menu comes next, by its own key (#3296): see [`snapshot`].
        let mut tail = vec![];
        for (id, label, sc, params) in menus::UI_COMMANDS {
            let own = ui_listed_on_its_own(id, sc, params);
            if !seen.insert(id) || !(own || a_menu_bar_item_runs(id, params)) {
                continue;
            }
            if !own {
                by_the_menu_bar.insert(id);
            }
            tail.push(Entry {
                key: id.to_string(),
                label: label.to_string(),
                group: command_group(id, &[]),
                is_tool: false,
                shows_key: false,
                english: None,
            });
        }
        // A command listed only because an item of the menu bar runs it can have the group and
        // label of another entry. When that entry is an engine command that no item of the menu bar
        // runs, the command the item runs keeps the name and the other entry is shown in its own
        // group ([`own_group`]): File › Export Selection… runs `file.exportSelection`, as the menu
        // item does, and `document.exportSelection` shows as Document › Export Selection…. When
        // that is the group the other entry has already, both are listed: Object › Expand… runs
        // the Expand dialog, and `object.expand` shows its key. Otherwise the command is left out:
        // Window › Learn stays the Learn panel's entry. Entries that still have the same name,
        // plug-ins included, are given names of their own by [`distinct_names`].
        let name = |e: &Entry| (e.group.clone(), e.label.clone());
        let movable = |e: &Entry| {
            !by_the_menu_bar.contains(e.key.as_str())
                && vectorcraft_engine::find_command(&e.key).is_some()
                && !menu_bar_items().contains_key(e.key.as_str())
        };
        let new_names: HashSet<_> = v.iter().chain(&tail).filter(|e| by_the_menu_bar.contains(e.key.as_str())).map(name).collect();
        for e in v.iter_mut().chain(tail.iter_mut()) {
            if new_names.contains(&name(e)) && movable(e) {
                e.group = own_group(&e.key);
            }
        }
        let names: HashSet<_> = v.iter().chain(&tail).filter(|e| !by_the_menu_bar.contains(e.key.as_str()) && !movable(e)).map(name).collect();
        let keep = |e: &Entry| !by_the_menu_bar.contains(e.key.as_str()) || !names.contains(&name(e));
        v.retain(keep);
        tail.retain(keep);
        (v, tail)
    })
}

/// A menu item that runs a command with params of its own (View › Rotate View › 15°) and has a row in Keyboard
/// Shortcuts: what it runs, its label and its menu path.
struct ItemRow {
    command: craft::keymap::CommandRef,
    label: String,
    group: String,
}

/// The [`ItemRow`]s in menu order, each command once, and the params of each by command id.
#[derive(Default)]
struct ItemRows {
    rows: Vec<ItemRow>,
    params: HashMap<String, Vec<Value>>,
}

impl ItemRows {
    /// Adds the items of `nodes`, which are at the menu path `path`, that the menus of the platform `on` show.
    fn add(&mut self, nodes: &[Node], path: &mut Vec<String>, on: Platforms) {
        for node in nodes {
            match node {
                Node::Item(Item { platforms, .. }) | Node::Submenu { platforms, .. } if !platforms.contains(on) => {}
                Node::Item(it) if has_params_of_its_own(it) && !self.has(&it.command.id, &it.command.params) => {
                    self.params.entry(it.command.id.clone()).or_default().push(it.command.params.clone());
                    self.rows.push(ItemRow { command: it.command.clone(), label: it.label.clone(), group: path.join(" › ") });
                }
                Node::Submenu { label, children, .. } => {
                    path.push(label.clone());
                    self.add(children, path, on);
                    path.pop();
                }
                _ => {}
            }
        }
    }

    fn has(&self, id: &str, params: &Value) -> bool {
        self.params.get(id).is_some_and(|list| list.contains(params))
    }
}

/// The rows of the menus' items with params of their own.
fn item_rows() -> &'static ItemRows {
    static ROWS: OnceLock<ItemRows> = OnceLock::new();
    ROWS.get_or_init(|| item_rows_on(Target::current()))
}

/// [`item_rows`] with the menus of the platform `target`: the application menu, with the Settings pages, Language and
/// Appearance, is on macOS alone. A group is the item's path with all panels in one list, whichever layout the Window
/// menu has, so the rows of a panel or a library stay under Window and its name.
fn item_rows_on(target: Target) -> ItemRows {
    let mut rows = ItemRows::default();
    for (name, items) in menus::menu_tree_with_panels(true) {
        rows.add(&items, &mut vec![name.to_string()], target.platforms());
    }
    rows
}

/// Has the menu item that runs command `id` with `params` a row of its own ([`item_rows`])? So has a script of the
/// Scripts folder, listed now or not ([`crate::scripts_menu::script_of`]).
pub(crate) fn has_item_row(id: &str, params: &Value) -> bool {
    !is_bare(params) && (item_rows().has(id, params) || crate::scripts_menu::script_of(id, params).is_some())
}

/// What a key given to the row of the menu item that runs `id` with `params` runs: what a click on that item runs
/// ([`menus::click_target`]). `None` for a command without such a row, and for a script, whose key runs its command
/// as it is.
pub(crate) fn item_row_target(id: &str, params: &Value) -> Option<(String, Value)> {
    if !has_item_row(id, params) {
        return None;
    }
    let row = item_rows().rows.iter().find(|row| row.command.id == id && row.command.params == *params)?;
    Some(menus::click_target(&row.label, id, params))
}

/// Does the menu item `it` need a row for its params? It does unless it lists user data or a plug-in ([`on_the_bar`]),
/// runs nothing, has an entry of its own already (a panel, an effect, a tool, an Object › Align item, the first
/// Settings page), or gives the one set of params its command's plain row runs with ([`menu_target`]).
fn has_params_of_its_own(it: &Item) -> bool {
    let (id, params) = (it.command.id.as_str(), &it.command.params);
    if is_bare(params) || menus::unbound(id) || menus::snapping_presets::is_status(id, params) {
        return false;
    }
    // Type › Size, and not Type › Font.
    if !on_the_bar(id, &it.label, params) && !(id == "text.setStyle" && params.get("size").is_some()) {
        return false;
    }
    let has_an_entry = match id {
        "object.align" | "tool.select" => true,
        "edit.preferences" => params.get("category").and_then(Value::as_str) == vectorcraft_engine::cmd::prefscmds::PREF_CATEGORIES.first().copied(),
        _ => false,
    };
    let plain_row_runs_it = || {
        menu_target(id).is_some()
            && (command_doc(id).is_some_and(|(_, doc)| a_menu_bar_item_runs(id, doc)) || crate::palette::PICK_RUNS.contains(&id))
    };
    let key = it.command.key();
    !has_an_entry
        && !plain_row_runs_it()
        && entry_key(&it.command) == key
        // A key too long for a saved set could not be read back.
        && craft::keymap::CommandRef::parse_key(&key).is_some_and(|command| command == it.command)
}

/// One Effect menu item a shortcut can be given (#3296): the effect's id, the command its item runs
/// (`effect.dialog`, or `effect.apply` for an effect without options), its label and its menu path.
#[derive(Clone, Debug)]
pub struct EffectItem {
    pub effect: String,
    pub command: &'static str,
    pub label: String,
    pub group: String,
}

/// The Effect menu's effect items, in menu order, each once, with the live-effect plug-ins
/// installed now.
pub fn effect_items() -> Arc<[EffectItem]> {
    snapshot().effects.clone()
}

/// Walks the Effect menu for [`effect_items`].
fn build_effect_items() -> Vec<EffectItem> {
    fn walk(items: &[Node], path: &mut Vec<String>, seen: &mut HashSet<String>, out: &mut Vec<EffectItem>) {
        for node in items {
            match node {
                Node::Item(it) => {
                    let command = match it.command.id.as_str() {
                        "effect.dialog" => "effect.dialog",
                        "effect.apply" => "effect.apply",
                        _ => continue,
                    };
                    if let Some(effect) = it.command.params.get("effect").and_then(serde_json::Value::as_str)
                        && seen.insert(effect.to_string())
                    {
                        out.push(EffectItem { effect: effect.to_string(), command, label: it.label.clone(), group: path.join(" › ") });
                    }
                }
                Node::Submenu { label, children, .. } => {
                    path.push(label.clone());
                    walk(children, path, seen, out);
                    path.pop();
                }
                _ => {}
            }
        }
    }
    let mut out = vec![];
    let mut seen = HashSet::new();
    for (name, items) in menus::menu_tree() {
        if name == "Effect" {
            walk(&items, &mut vec![name.to_string()], &mut seen, &mut out);
        }
    }
    out
}

/// One filter plug-in's Object › Plug-ins item (`plugin.dialog {id}`) a shortcut can be given: the
/// plug-in's id, its label (the plug-in's name, with an ellipsis when it opens a dialog) and its
/// menu path.
#[derive(Clone, Debug)]
pub struct FilterItem {
    pub id: String,
    pub label: String,
    pub group: String,
}

/// Object › Plug-ins' filter items, in menu order, each once, with the filter plug-ins installed
/// now.
pub fn filter_items() -> Arc<[FilterItem]> {
    snapshot().filters.clone()
}

/// Walks the Object menu for [`filter_items`].
fn build_filter_items() -> Vec<FilterItem> {
    fn walk(items: &[Node], path: &mut Vec<String>, seen: &mut HashSet<String>, out: &mut Vec<FilterItem>) {
        for node in items {
            match node {
                Node::Item(it) if it.command.id == "plugin.dialog" => {
                    if let Some(id) = it.command.params.get("id").and_then(serde_json::Value::as_str)
                        && seen.insert(id.to_string())
                    {
                        out.push(FilterItem { id: id.to_string(), label: it.label.clone(), group: path.join(" › ") });
                    }
                }
                Node::Submenu { label, children, .. } => {
                    path.push(label.clone());
                    walk(children, path, seen, out);
                    path.pop();
                }
                _ => {}
            }
        }
    }
    let mut out = vec![];
    let mut seen = HashSet::new();
    for (name, items) in menus::menu_tree() {
        if name == "Object" {
            walk(&items, &mut vec![name.to_string()], &mut seen, &mut out);
        }
    }
    out
}

/// The label in the UI language of entry `key` when it is put together from translated parts: an opacity preset
/// ([`opacity_preset_label`]), a Settings page, whose menu item reads `Page…`, or a plug-in's tool, whose name can have
/// a translated marker after it ([`crate::i18n::tool_name`]).
pub(crate) fn composed_label(key: &str) -> Option<String> {
    if let Some(tool) = plugin_tool(key) {
        return Some(crate::i18n::tool_name(crate::i18n::current(), tool).into_owned());
    }
    if key.starts_with("edit.preferences ") {
        let command = craft::keymap::CommandRef::parse_key(key)?;
        return Some(format!("{}…", crate::i18n::t(command.params.get("category")?.as_str()?)));
    }
    opacity_preset_label(key)
}

/// Display a fixed opacity preset using one translatable pattern for all percentages.
fn opacity_preset_label(key: &str) -> Option<String> {
    key.strip_prefix("transparency.set ")?;
    let command = craft::keymap::CommandRef::parse_key(key)?;
    let percent = command.params.get("opacity")?.as_u64()?;
    Some(crate::i18n::fmt(opacity_preset_pattern(), &[("percent", &percent.to_string())]))
}

fn opacity_preset_pattern() -> &'static str {
    #[cfg(test)]
    if let Some((language, pattern)) = tests::OPACITY_PATTERN.get()
        && crate::i18n::current() == language
    {
        return pattern;
    }
    tl!("Set Opacity to {percent}%")
}

/// Entry `e`'s label in the UI language, by its command or effect id first, as the menus name it. A
/// plug-in's own name and its commands' labels, already in the UI language from the plug-in's
/// translations, are not translated again, and neither is a script's file name.
fn shown_label(e: &Entry) -> Cow<'_, str> {
    if let Some(label) = composed_label(&e.key) {
        return Cow::Owned(label);
    }
    if has_own_text(&e.key) {
        return Cow::Borrowed(&e.label);
    }
    if let Some(tool) = e.key.strip_prefix("tool:").and_then(vectorcraft_tools::tool_info) {
        return crate::i18n::tool_name(crate::i18n::current(), tool);
    }
    let id = key_id(&e.key);
    Cow::Borrowed(crate::i18n::t_id(id.strip_prefix("effect:").unwrap_or(id), &e.label))
}

/// The id of entry key `key`, which is `id` or `id {params}`; an effect's is `effect:<effect id>`.
fn key_id(key: &str) -> &str {
    key.split(' ').next().unwrap_or(key)
}

/// The tool that entry key `key` names when an installed plug-in adds it.
fn plugin_tool(key: &str) -> Option<&'static vectorcraft_tools::ToolInfo> {
    let id = key.strip_prefix("tool:").filter(|id| vectorcraft_tools::plugin_tool::plugin_id(id).is_some())?;
    vectorcraft_tools::tool_info(id)
}

/// Does `key` identify plug-in or script text, even after the plug-in or script is removed?
fn has_own_text(key: &str) -> bool {
    key.starts_with("plugin:")
        || key_id(key) == crate::scripts_menu::COMMAND
        || vectorcraft_engine::cmd::plugin::is_command_id(key)
        || key.strip_prefix("effect:").and_then(vectorcraft_plugins::effect::plugin_id).is_some()
        || key.strip_prefix("tool:").and_then(vectorcraft_tools::plugin_tool::plugin_id).is_some()
}

/// The menu path ending in `label` and the range of plug-in or script names in it.
/// A name with ` › ` stays one part. For a script entry, `script` supplies the original folder names.
pub(crate) fn menu_path(e: &Entry, label: String, script: Option<&crate::scripts_menu::ScriptRow>) -> (Vec<String>, std::ops::Range<usize>) {
    let menus: Vec<&str> = match script {
        Some(row) => row.path.iter().map(String::as_str).collect(),
        None if e.group.is_empty() => vec![],
        None => e.group.split(" › ").collect(),
    };
    let own_text = has_own_text(&e.key);
    let titles = if own_text { crate::dialogs::plugin::app_titles(&menus) } else { menus.len() };
    let (app, own) = menus.split_at(titles);
    let mut path: Vec<String> = app.iter().map(|s| s.to_string()).collect();
    if script.is_some() {
        path.extend(own.iter().map(|s| s.to_string()));
    } else if !own.is_empty() {
        // A plug-in has one submenu, named after it.
        path.push(own.join(" › "));
    }
    path.push(label);
    let names = if own_text { titles..path.len() } else { 0..0 };
    (path, names)
}

/// The menu path of entry `e` in the UI language, one segment at a time; the names of plug-ins and
/// of the Scripts folder's subfolders stay as they are ([`crate::dialogs::plugin::translate_path`]).
fn shown_group(e: &Entry) -> String {
    crate::dialogs::plugin::translate_path(&e.group, has_own_text(&e.key), |s| tl!(s))
}

/// How Keyboard Shortcuts names entry `e`: a tool by its label, the others after their menu, and
/// an entry that [`Entry::shows_key`] with its key after the name.
pub(crate) fn shown_name(e: &Entry) -> String {
    name_of(e, &shown_group(e), &shown_label(e))
}

/// [`shown_name`] in English, for a status or error message, which is translated when shown; a
/// plug-in item by its manifest's own text ([`Entry::english`]).
fn english_name(e: &Entry) -> String {
    match &e.english {
        Some((group, label)) => name_of(e, group, label),
        None => name_of(e, &e.group, &e.label),
    }
}

/// Entry `e`'s name with its group and label as `group` and `label`.
fn name_of(e: &Entry, group: &str, label: &str) -> String {
    let name = if e.is_tool || e.group.is_empty() { label.to_string() } else { format!("{group} › {label}") };
    if e.shows_key { format!("{name} ({})", e.key) } else { name }
}

/// The group of command `id`, whose menu path is `menu`: that path, or for a command no menu holds
/// the menu path of the item of the menu bar that runs it ([`menu_bar_path`]: Recolor Artwork…
/// goes under Edit › Edit Colors), or else [`own_group`].
fn command_group(id: &str, menu: &[&str]) -> String {
    if !menu.is_empty() {
        return menu.join(" › ");
    }
    menu_bar_path(id).map_or_else(|| own_group(id), str::to_string)
}

/// The group of a command that neither a menu nor an item of the menu bar holds: the menu path the
/// items of the menu bar that run the commands of its id's first two parts share (Remove Corners
/// goes under Object › Plug-ins › Path Precision Tools with Set Corners), else its [`GROUPS`]
/// entry, else [`id_group`].
fn own_group(id: &str) -> String {
    if let Some(path) = family_path(id) {
        return path.to_string();
    }
    GROUPS
        .iter()
        .find(|(key, _)| if key.ends_with('.') { id.starts_with(key) } else { id == *key })
        .map_or_else(|| id_group(id), |(_, g)| g.to_string())
}

/// The one menu path of the items of the menu bar that run the other commands whose id starts with
/// the first two parts of an id of three or more parts (`addon.pathtools.`).
fn family_path(id: &str) -> Option<&'static str> {
    let mut parts = id.splitn(3, '.');
    let (Some(a), Some(b), Some(_)) = (parts.next(), parts.next(), parts.next()) else { return None };
    let prefix = format!("{a}.{b}.");
    let mut paths = menu_bar_paths().keys().filter(|k| k.starts_with(&prefix) && k.as_str() != id).filter_map(|k| menu_bar_path(k));
    let first = paths.next()?;
    paths.all(|p| p == first).then_some(first)
}

/// The groups of the commands of Keyboard Shortcuts that no menu holds and whose id's first part
/// is no name: (id, or the start of ids when it ends with `.`; group). A panel's commands go under
/// the panel's Window menu item (Window › Layers), and a dialog's under the menu or panel that
/// opens it.
const GROUPS: &[(&str, &str)] = &[
    ("addon.", "Object › Plug-ins"),
    ("app.", "Application"),
    ("css.", "Window › CSS Properties"),
    ("curvatureOptions.", "Window › Control"),
    ("docInfo.", "Window › Document Info"),
    ("imageTrace.", "Window › Image Trace"),
    ("livePaint.", "Object › Live Paint"),
    ("newTypeOptions.", "Window › Control"),
    ("penOptions.", "Window › Control"),
    ("plugin.", "Object › Plug-ins"),
    ("pointOptions.", "Window › Control"),
    ("scissorsOptions.", "Window › Control"),
    ("selectionOptions.", "Window › Control"),
    ("svgFilter.", "SVG Filters"),
    ("svgInteractivity.", "Window › SVG Interactivity"),
    ("threeD.", "Window › 3D and Materials"),
    ("ui.action.", "Window › Actions"),
    ("ui.actionSet.", "Window › Actions"),
    ("ui.align.", "Window › Align"),
    ("ui.blendOptions", "Window › Properties"),
    ("ui.brushObjectOptions", "Window › Brushes"),
    ("ui.brushOptions", "Window › Brushes"),
    ("ui.bulletsAndNumbering", "Window › Paragraph"),
    ("ui.colorGroupOptions", "Window › Swatches"),
    ("ui.colorGuideOptions", "Window › Color Guide"),
    ("ui.colorPicker", "Color"),
    ("ui.colorRgbPercent", "Window › Color"),
    ("ui.conceptVector.", "Window › Concept to Vector"),
    ("ui.corners", "Window › Transform"),
    ("ui.cutDryRun", "File › Cut"),
    ("ui.dialogReset", "Dialogs"),
    ("ui.dxfOptionsDialog", "File"),
    ("ui.epsOptionsDialog", "File"),
    ("ui.fileInfoDialog", "File"),
    ("ui.findAndReplace", "Window › Properties"),
    ("ui.findFontsInFolder", "Type"),
    ("ui.gradient.", "Window › Gradient"),
    ("ui.hpglOptionsDialog", "File"),
    ("ui.hyphenation", "Window › Paragraph"),
    ("ui.javascriptFilesDialog", "Window › SVG Interactivity"),
    ("ui.justification", "Window › Paragraph"),
    ("ui.layerOptions", "Window › Layers"),
    ("ui.layersPanelOptions", "Window › Layers"),
    ("ui.loadAllStyles", "Window › Character Styles"),
    ("ui.loadCharStyles", "Window › Character Styles"),
    ("ui.loadParaStyles", "Window › Paragraph Styles"),
    ("ui.missingFontsDialog", "Type"),
    ("ui.newArtboard", "Window › Artboards"),
    ("ui.newBrush", "Window › Brushes"),
    ("ui.newCharStyle", "Window › Character Styles"),
    ("ui.newColorGroup", "Window › Swatches"),
    ("ui.newLayer", "Window › Layers"),
    ("ui.newParaStyle", "Window › Paragraph Styles"),
    ("ui.newSwatch", "Window › Swatches"),
    ("ui.perspectivePlane", "View › Perspective Grid"),
    ("ui.perspectiveUserPreset1.", "View › Perspective Grid › One Point Perspective"),
    ("ui.perspectiveUserPreset2.", "View › Perspective Grid › Two Point Perspective"),
    ("ui.perspectiveUserPreset3.", "View › Perspective Grid › Three Point Perspective"),
    ("ui.placementOptionsDialog", "Window › Links"),
    ("ui.quickActions.", "Window › Properties"),
    ("ui.rasterEffectsSettingsDialog", "Effect"),
    ("ui.recolorRedo", "Edit › Edit Colors › Recolor Artwork"),
    ("ui.recolorUndo", "Edit › Edit Colors › Recolor Artwork"),
    ("ui.relinkDialog", "Window › Links"),
    ("ui.rename", "Window › Layers"),
    ("ui.retype", "Window › Properties"),
    ("ui.sampleScreenColor", "Color"),
    ("ui.savePdfDialog", "File"),
    ("ui.shortcutImportDialog", "Shortcuts"),
    ("ui.simplifyAuto", "Object › Path › Simplify"),
    ("ui.simplifyMoreOptions", "Object › Path › Simplify"),
    ("ui.smoothAuto", "Object › Path › Smooth"),
    ("ui.spotColors", "Window › Swatches"),
    ("ui.symbolOptions", "Window › Symbols"),
    ("ui.tateChuYokoSettings", "Window › Character"),
    ("ui.transform.", "Window › Transform"),
    ("ui.warichuSettings", "Window › Character"),
];

/// The group of a command no menu holds: the first part of its id, capitalised (`edit.x` → "Edit").
fn id_group(id: &str) -> String {
    let mut c = id.split('.').next().unwrap_or_default().chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// Gives entries that have the same group and label names of their own, and leaves the others as
/// they are. It runs on the whole snapshot, plug-ins included, after [`fixed_entries`] has shown an
/// engine command in its own group ([`own_group`]) or left out a command listed only because an item of the
/// menu bar runs it:
/// 1. A command that an item of the menu bar runs, as a key press would run it, is shown under
///    that item's menu path ([`menu_bar_path`]): the four Other Library… commands go under Window ›
///    Swatch Libraries, Brush Libraries, Graphic Style Libraries and Symbol Libraries.
/// 2. A command whose id is another command's id with one more part is shown under that command's
///    label: Reset Panel goes under Character Style Options and Paragraph Style Options.
/// 3. Entries that still have the same name show their key after it ([`Entry::shows_key`]), except
///    the one entry an item of the menu bar runs: File › New… stays the New Document dialog's
///    entry, and `file.new` shows as File › New… (file.new). An entry whose name is then the name
///    another entry has with its key (a plug-in named "Blur (plugin:a)") shows its key too.
fn distinct_names(entries: &mut [Entry]) {
    // The entries of each name that more than one entry has.
    fn shared(entries: &[Entry]) -> Vec<Vec<usize>> {
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        // A plug-in item counts under the name it shows and under its manifest's own name.
        for (i, e) in entries.iter().enumerate() {
            let (shown, english) = (name_of(e, &e.group, &e.label), english_name(e));
            if english != shown {
                by_name.entry(english).or_default().push(i);
            }
            by_name.entry(shown).or_default().push(i);
        }
        by_name.into_values().filter(|list| list.len() > 1).collect()
    }
    for i in shared(entries).into_iter().flatten() {
        let Some(e) = entries.get_mut(i).filter(|e| !e.is_tool) else { continue };
        if let Some(path) = menu_bar_path(&e.key) {
            e.group = path.to_string();
        } else if let Some((parent, _)) = e.key.rsplit_once('.').and_then(|(parent, _)| command_doc(parent)) {
            e.group = parent.trim_end_matches('…').to_string();
        }
    }
    // A pass gives every entry of a shared name but one its key, so a name is shared again only by
    // an entry whose label ends with another entry's key; one pass per entry is enough.
    for _ in 0..entries.len() {
        let lists = shared(entries);
        if lists.is_empty() {
            break;
        }
        for list in lists {
            let plain: Vec<usize> = list.iter().copied().filter(|&i| entries.get(i).is_some_and(|e| !e.shows_key)).collect();
            let on_the_menu_bar: Vec<usize> =
                plain.iter().copied().filter(|&i| entries.get(i).is_some_and(|e| !e.is_tool && menu_bar_path(&e.key).is_some())).collect();
            // The entry an item of the menu bar runs keeps the plain name, unless another entry
            // already shows that name with its key.
            let keeps = on_the_menu_bar.first().copied().filter(|_| on_the_menu_bar.len() == 1 && plain.len() == list.len());
            for i in plain {
                if let Some(e) = entries.get_mut(i)
                    && keeps != Some(i)
                {
                    e.shows_key = true;
                }
            }
        }
    }
}

/// The (label, params doc) of engine or UI command `id`.
fn command_doc(id: &str) -> Option<(&'static str, &'static str)> {
    vectorcraft_engine::find_command(id).map(|c| (c.label, c.params)).or_else(|| menus::UI_COMMANDS.iter().find(|c| c.0 == id).map(|c| (c.1, c.3)))
}

/// The (menu path, params) of each item of the menu bar that [`menu_bar_items`] reads, by command
/// id, with the Window menu's panels in one list: "Window › Swatch Libraries" for Other Library… of the swatch libraries.
fn menu_bar_paths() -> &'static HashMap<String, Vec<(String, Value)>> {
    fn walk(items: &[Node], path: &mut Vec<String>, out: &mut HashMap<String, Vec<(String, Value)>>) {
        for node in items {
            match node {
                Node::Item(it) if on_the_bar(&it.command.id, &it.label, &it.command.params) => {
                    out.entry(it.command.id.clone()).or_default().push((path.join(" › "), it.command.params.clone()));
                }
                Node::Submenu { label, children, .. } => {
                    path.push(label.clone());
                    walk(children, path, out);
                    path.pop();
                }
                _ => {}
            }
        }
    }
    static PATHS: OnceLock<HashMap<String, Vec<(String, Value)>>> = OnceLock::new();
    PATHS.get_or_init(|| {
        let mut out = HashMap::new();
        for (name, items) in menus::menu_tree_with_panels(true) {
            walk(&items, &mut vec![name.to_string()], &mut out);
        }
        out
    })
}

/// The menu path of the item of the menu bar that runs command `id` as a key press runs it
/// ([`a_menu_bar_item_runs`]): the first item that runs it with no params, or else the first item,
/// whose params all its items give.
pub(crate) fn menu_bar_path(id: &str) -> Option<&'static str> {
    let (_, params) = command_doc(id)?;
    let items = menu_bar_paths().get(id).filter(|_| a_menu_bar_item_runs(id, params))?;
    chosen_path(items)
}

/// The menu path [`menu_bar_path`] takes from a command's (menu path, params) items: the first
/// item with no params, or else the first item.
fn chosen_path(items: &[(String, Value)]) -> Option<&str> {
    items.iter().find(|(_, p)| is_bare(p)).or(items.first()).map(|(path, _)| path.as_str())
}

/// Does a command's params doc (`{a?, b?: bool} …`) say it runs with no params, as a shortcut runs
/// it? It does when it starts with `{` and [`names_a_required_field`] finds no field a call must give.
fn runs_without_params(params: &str) -> bool {
    params.starts_with('{') && !names_a_required_field(params)
}

/// Do `shortcuts.list` and [`export_sections`] list `e` under `keymap`? An entry that
/// [`needs_a_value`] is listed only while the user has given it a shortcut that the keymap uses, in
/// any context (a hold alone is none). The dialog's table lists more of them ([`in_table`]). A script outside the
/// automation read roots is left out ([`crate::scripts_menu::may_list`]).
fn listed(keymap: &Keymap, e: &Entry) -> bool {
    crate::scripts_menu::may_list(&e.key) && (!needs_a_value(&e.key) || keymap.bindings(&command_of(&e.key)).iter().any(|b| !b.trigger.is_hold()))
}

/// Does a shortcut for the entry `key` run nothing useful: the command [`needs_a_value`], no other command asks for it
/// ([`stand_in`]), and it does not run without one ([`crate::palette::PICK_RUNS`])?
fn runs_nothing(key: &str) -> bool {
    needs_a_value(key) && stand_in(key).is_none() && !crate::palette::PICK_RUNS.contains(&key)
}

thread_local! {
    /// The commands that [`runs_nothing`] marks and that have a shortcut or a hold in the keymap of the dialog [`show`]
    /// draws, for [`in_table`], which the dialog takes as a plain function.
    static KEYED_VALUE_COMMANDS: std::cell::RefCell<HashSet<String>> = std::cell::RefCell::default();
}

/// Does the dialog's table list `def`? A command whose shortcut [`runs_nothing`] is listed only while it has a shortcut
/// or a hold, where they can be cleared.
fn in_table(def: &CommandDef) -> bool {
    let key = def.command.key_text();
    !runs_nothing(&key) || KEYED_VALUE_COMMANDS.with_borrow(|keyed| keyed.contains(key.as_ref()))
}

/// Reads [`KEYED_VALUE_COMMANDS`] from `keymap`. Returns whether they changed. A hold counts while Hold Shortcuts is off
/// too, when [`Keymap::bindings`] leaves it out: the set keeps it, and it acts again when the setting is on.
fn read_keyed_value_commands(keymap: &Keymap) -> bool {
    // Copied only for an entry that has texts and no shortcut, which are holds or texts the keymap drops.
    let with_holds = std::cell::LazyCell::new(|| {
        let mut copy = keymap.clone();
        copy.set_holds(true);
        copy
    });
    let has_a_key = |command: &CommandRef, texts: &[String]| {
        !keymap.bindings(command).is_empty() || !keymap.holds() && !texts.is_empty() && !with_holds.bindings(command).is_empty()
    };
    let commands = read_entries(keymap.overrides()).filter(|(command, _)| runs_nothing(&command.key_text()));
    let keyed: HashSet<String> = commands.filter(|(command, texts)| has_a_key(command, texts)).map(|(command, _)| command.key()).collect();
    KEYED_VALUE_COMMANDS.with_borrow_mut(|was| {
        let changed = *was != keyed;
        *was = keyed;
        changed
    })
}

/// Commands with only optional params that do nothing, fail, or have only an unwanted effect when
/// a key press runs them with none, and that no item of the menu bar runs: Transparency and
/// Opacity Mask Options need a value to set, Align and Distribute a direction, Delete Swatch and
/// Move Swatch a swatch name, and the library, data set, text style and SVG filter loaders a file,
/// which their menu items ask for. The four library saves (Save Swatch Library…, Save Graphic Style Library…, Save Brush
/// Library… and Save Symbol Library…) write nothing without a `path` or `user`, and their panels'
/// menu items open the save dialog through a UI command instead; Export for Screens run with no
/// params writes no file and replaces the document's remembered export settings with empty ones.
/// File › Export › Export for Screens… opens its dialog. The commands after them have no menu
/// path: the setters of panels and dialogs (Fill, Stroke Options, Character, Set Bounds, Edit
/// Mockup, Set New Art Appearance), the exports and saves that give the file back without a `path` (Save Document
/// gives the file back when the document has no file yet; File › Save takes a key instead; Save
/// Color Table does the same, as does Save Metadata Template without a `path` or `name`, and Export
/// Cut File, whose File › Cut… dialog asks where to save), the
/// undo group's begin and end, and the commands that need a point, a value or a name
/// (Create Dimension, Edit Freeform Point, Select by Color, Move Brush, Paintbrush, Map Art, Quick
/// Pen, Automatic Plane Positioning, which changes nothing without `at` or `clear`, Apply
/// Repeater Geometry, which fails without a `name` or `data`, and Select Slices and Highlight
/// Variable, which clear the choice without one). New Symbol is left out because the Symbols panel
/// runs it through the Symbol Options dialog.
const NEEDS_A_PARAM: [&str; 91] = [
    "transparency.set",
    "transparency.setOpacityMask",
    "stroke.set",
    "layer.setProps",
    "object.align",
    "object.distribute",
    "swatch.delete",
    "swatch.move",
    "swatch.spotOptions",
    "edit.colors.adjustBalance",
    "swatch.library.load",
    "graphicStyle.loadLibrary",
    "symbol.loadLibrary",
    "brush.loadLibrary",
    "dataset.import",
    "variable.loadLibrary",
    "charStyle.load",
    "paraStyle.load",
    "textStyle.loadAll",
    "svgFilter.import",
    "swatch.library.save",
    "graphicStyle.saveLibrary",
    "brush.saveLibrary",
    "symbol.saveLibrary",
    "document.exportForScreens",
    "addon.pathtools.setAnchor",
    "addon.shapes.configure",
    "appearance.addEffect",
    "appearance.setNewArt",
    "artboard.align",
    "artboard.distribute",
    "assets.export",
    "assets.export3D",
    "assets.settings.set",
    "attributes.set",
    "brush.freehand",
    "brush.move",
    "css.export",
    "cut.export",
    "dimension.create",
    "document.export",
    "document.exportDxf",
    "document.exportEps",
    "document.exportForWeb",
    "document.exportForWeb.saveColorTable",
    "document.exportPdf",
    "document.save",
    "document.setup",
    "edit.undoGroup.begin",
    "edit.undoGroup.end",
    "eyedropper.setOptions",
    "file.info.saveTemplate",
    "file.package",
    "library.createGroup",
    "links.placementOptions",
    "links.unembed",
    "livePaint.gapOptions",
    "object.blend.createSpine",
    "object.blend.setEasing",
    "object.intertwine.arrange",
    "object.mockup.set",
    "object.objectsOnPath.options",
    "object.puppetWarp.pins",
    "object.repeater.geometry.apply",
    "object.setBounds",
    "object.setLiveShape",
    "object.setOverprint",
    "object.setProps",
    "object.slice.select",
    "paint.freeform.setPoint",
    "paint.setFill",
    "paint.setGradientGeom",
    "paint.setStroke",
    "path.quickPen",
    "perspective.grid.define",
    "perspective.grid.set",
    "perspective.plane.infer",
    "perspective.plane.move",
    "print.setup",
    "select.color",
    "select.globalEditOptions",
    "stroke.setAdvanced",
    "symbol.new",
    "symbol.options",
    "text.newTypeStyle",
    "text.setFormat",
    "text.setRangeStyle",
    "text.setStyle",
    "threeD.mapArt",
    "type.ruby",
    "variable.highlight",
];

/// UI commands with no default key and no menu bar item that runs them without params, which a key
/// press can run with none: each opens its dialog for the selection, the current
/// item or the panel's selection, or reports in the status bar why it cannot. Rename names the
/// selection, Color Picker… opens for the proxy in front, Brush Options… for the selected path's
/// brush, Layer Options for the highlighted rows, and Rotate View asks for the angle that its menu
/// items give.
pub(crate) const KEY_ONLY_UI: [&str; 16] = [
    "ui.rename",
    "ui.colorPicker",
    "ui.newSwatch",
    "ui.newColorGroup",
    "ui.colorGroupOptions",
    "ui.newBrush",
    "ui.brushOptions",
    "ui.layerOptions",
    "ui.corners",
    "ui.placementOptionsDialog",
    "ui.relinkDialog",
    "ui.perspectivePlane",
    "ui.bulletsAndNumbering",
    "ui.missingFontsDialog",
    "ui.findFontsInFolder",
    "view.rotate",
];

/// UI commands that only answer when they run with no params, so a click or a key press, which drops
/// the answer, does nothing: nine queries (the lists of shortcuts, shortcut conflicts, toolbars,
/// workspaces, tutorials, matching fonts, Quick Actions, printers and a printer's options), and the
/// setters of the workspace's units and options, the Layers panel's Filter, the Color panel, the Color Wheel
/// panel, the Retype panel's samples and the controls under the tools, each with a [`stand_in`].
pub(crate) const UI_ANSWERS: [&str; 16] = [
    "shortcuts.list",
    "shortcuts.conflicts",
    "window.toolbar.list",
    "window.workspace.list",
    "learn.list",
    "retype.list",
    crate::panels::properties::quick_actions::LIST,
    "print.printers",
    "print.printerOptions",
    "window.workspace.setUnits",
    "window.workspace.setOptions",
    "ui.layersFilter",
    "ui.colorPanel",
    "ui.colorWheel",
    "retype.preview",
    "toolbar.show",
];

/// The command that asks for the values that command `id` needs and a key press does not give,
/// as the item in the menu bar, a panel's menu or a tool's options for the same job does.
/// Returns `None` for a command without one. The four Save … Library commands open their
/// dialogs; the four Other Library… commands, Import Data Sets…, Load Variable Library…, the text
/// style loaders and Import SVG Filter… ask for a file; Unembed asks where to write the selected
/// embedded images; Export for Screens, Save for Web, Export PDF
/// (the Save PDF dialog), Document Setup, Package, Print Setup (Print), Placement Options, Gap
/// Options, Define Perspective Grid, Move Plane (Perspective Plane Options), Layer Options…, Spot
/// Colors, Adjust Color Balance… and Export Cut File (Cut…) open their dialogs; Symbol Options…
/// opens on the Symbols panel's current symbol; Export Document, Export DXF and Export EPS open
/// Export As, the last two on their format; Export CSS asks where to write the CSS; Save Document
/// runs File › Save; Edit Mockup shows the Mockup panel, which has its values; and Eyedropper
/// Options opens the Eyedropper tool's options. The rest can't be given a shortcut, and stand in
/// on a saved toolbar button: Set Workspace Units and Set Workspace Options open Workspace Options; Toolbar: Show Controls
/// opens the All Tools drawer, whose Show section has the controls; and the settings of the Layers, Color, Color Wheel and Retype panels show their panel.
pub(crate) fn stand_in(id: &str) -> Option<craft::keymap::CommandRef> {
    let (command, params) = match id {
        "swatch.library.save" => ("ui.saveSwatchLibrary", Value::Null),
        "graphicStyle.saveLibrary" => ("ui.saveGraphicStyleLibrary", Value::Null),
        "brush.saveLibrary" => ("ui.saveBrushLibrary", Value::Null),
        "symbol.saveLibrary" => ("ui.saveSymbolLibrary", Value::Null),
        "swatch.library.load" => ("window.swatchLibrary.other", Value::Null),
        "graphicStyle.loadLibrary" => ("window.graphicStyleLibrary.other", Value::Null),
        "symbol.loadLibrary" => ("window.symbolLibrary.other", Value::Null),
        "brush.loadLibrary" => ("window.brushLibrary.other", Value::Null),
        "dataset.import" => ("ui.variables.importDataSets", Value::Null),
        "variable.loadLibrary" => ("ui.variables.loadLibrary", Value::Null),
        "charStyle.load" => ("ui.loadCharStyles", Value::Null),
        "paraStyle.load" => ("ui.loadParaStyles", Value::Null),
        "textStyle.loadAll" => ("ui.loadAllStyles", Value::Null),
        "svgFilter.import" => ("ui.importSvgFilter", Value::Null),
        "document.exportForScreens" => ("file.exportForScreens", Value::Null),
        "document.exportForWeb" => ("file.saveForWeb", Value::Null),
        "document.exportPdf" => ("file.export.pdf", Value::Null),
        "document.setup" => ("file.documentSetup", Value::Null),
        "file.package" => ("ui.packageDialog", Value::Null),
        "print.setup" => ("file.print", Value::Null),
        "links.placementOptions" => ("ui.placementOptionsDialog", Value::Null),
        "links.unembed" => ("ui.links.unembed", Value::Null),
        "livePaint.gapOptions" => ("ui.livePaintGapOptions", Value::Null),
        "perspective.grid.define" => ("ui.perspectiveGridDialog", Value::Null),
        "perspective.plane.move" => ("ui.perspectivePlane", Value::Null),
        "layer.setProps" => ("ui.layerOptions", Value::Null),
        "swatch.spotOptions" => ("ui.spotColors", Value::Null),
        "edit.colors.adjustBalance" => ("ui.colorBalanceDialog", Value::Null),
        "cut.export" => ("ui.cutDialog", Value::Null),
        "symbol.options" => ("ui.symbolOptions", json!({"edit": true})),
        "document.export" => ("file.exportAs", Value::Null),
        "document.exportDxf" => ("file.exportAs", json!({"format": "dxf"})),
        "document.exportEps" => ("file.exportAs", json!({"format": "eps"})),
        "css.export" => ("css.exportFile", Value::Null),
        "document.save" => ("file.save", Value::Null),
        "object.mockup.set" => ("window.panel", json!({"panel": crate::panels::mockup::ID})),
        "eyedropper.setOptions" => ("tool.options", json!({"tool": "eyedropper"})),
        "window.workspace.setUnits" | "window.workspace.setOptions" => ("window.workspace.options", Value::Null),
        "toolbar.show" => ("window.editToolbar", Value::Null),
        "ui.layersFilter" => ("window.panel", json!({"panel": "layers"})),
        "ui.colorPanel" => ("window.panel", json!({"panel": "color"})),
        "ui.colorWheel" => ("window.panel", json!({"panel": crate::panels::color_wheel::ID})),
        "retype.preview" => ("window.panel", json!({"panel": crate::panels::retype::ID})),
        _ => return None,
    };
    Some(craft::keymap::CommandRef::with_params(command, params))
}

/// What a key press that gives no params runs for command `id`: its [`stand_in`], or, for another
/// command of [`NEEDS_A_PARAM`], the reason the press runs nothing. `None` for any other command,
/// and for one that a Command Palette pick runs with no params ([`crate::palette::PICK_RUNS`]),
/// which the press runs as it is.
pub(crate) fn key_press_target(id: &str) -> Option<Result<craft::keymap::CommandRef, String>> {
    if let Some(command) = stand_in(id) {
        return Some(Ok(command));
    }
    (NEEDS_A_PARAM.contains(&id) && !crate::palette::PICK_RUNS.contains(&id))
        .then(|| Err(format!("command `{id}` needs values, which a shortcut does not give")))
}

/// The (label, params) of each menu bar item, by command id.
fn menu_bar_items() -> &'static HashMap<String, Vec<(String, Value)>> {
    static ITEMS: OnceLock<HashMap<String, Vec<(String, Value)>>> = OnceLock::new();
    ITEMS.get_or_init(|| bar_items(&menus::menu_tree()))
}

/// The (label, params) of each item of the menus `tree`, by command id. Items that list an
/// installed plug-in ([`menus::lists_plugin`]) or show a name that is user data
/// ([`menus::shows_a_name`]: a custom toolbar, a script, a recent file, a saved selection) are left
/// out: [`menu_bar_items`] is built once, and such items come and go after that.
fn bar_items(tree: &[(&'static str, Vec<Node>)]) -> HashMap<String, Vec<(String, Value)>> {
    fn walk(items: &[Node], out: &mut HashMap<String, Vec<(String, Value)>>) {
        for node in items {
            match node {
                Node::Item(it) if on_the_bar(&it.command.id, &it.label, &it.command.params) => {
                    out.entry(it.command.id.clone()).or_default().push((it.label.clone(), it.command.params.clone()));
                }
                Node::Submenu { children, .. } => walk(children, out),
                _ => {}
            }
        }
    }
    let mut out = HashMap::new();
    for (_, items) in tree {
        walk(items, &mut out);
    }
    out
}

/// Is the menu item with `label` that runs command `id` with params `p` one [`bar_items`] reads: it
/// lists no installed plug-in and shows no name that is user data?
fn on_the_bar(id: &str, label: &str, p: &Value) -> bool {
    !menus::lists_plugin(id, p) && !menus::shows_a_name(id, label)
}

fn is_bare(p: &Value) -> bool {
    p.as_object().is_none_or(|o| o.is_empty())
}

/// What a shortcut without params for command `id` runs when no menu bar item runs `id` without
/// params and every item that runs it gives the same params: what a click on that item runs
/// ([`menus::click_target`]), so Print Ink Fixes runs with its menu item's params and Clean Up…
/// opens its dialog.
pub(crate) fn menu_target(id: &str) -> Option<(String, Value)> {
    let items = menu_bar_items().get(id)?;
    let (label, p) = items.first().filter(|(_, p)| !is_bare(p))?;
    items.iter().all(|(_, q)| q == p).then(|| menus::click_target(label, id, p))
}

/// Is `key` a command with no default shortcut that a key press can't run: no item of the menu
/// bar runs it without params or with one set of params ([`menu_target`]), it opens no dialog when
/// run without them (as the Variables panel's commands do), and it is a query, whose answer a key
/// press drops (Select All Unused), a command of [`NEEDS_A_PARAM`], or a command whose params doc
/// names a field a call must give, with a menu path (File › Document Setup › Units, `{units}`) or
/// without one (Close Path, `{id}`)? Or is it a UI command of [`UI_ANSWERS`]?
pub(crate) fn needs_a_value(key: &str) -> bool {
    if UI_ANSWERS.contains(&key) {
        return true;
    }
    static KEYS: OnceLock<HashSet<&'static str>> = OnceLock::new();
    KEYS.get_or_init(|| {
        vectorcraft_engine::command_specs()
            .iter()
            .filter(|c| {
                c.shortcut.is_none()
                    && !a_menu_bar_item_runs(c.id, c.params)
                    && !crate::dialogs::variables::opens(c.id)
                    && (!c.journal || NEEDS_A_PARAM.contains(&c.id) || names_a_required_field(c.params))
            })
            .map(|c| c.id)
            .collect()
    })
    .contains(key)
}

/// Does an item of the menu bar run command `id`, whose params doc is `params`, as a key press runs
/// it: with no params, or with the one set of params all its items give ([`menu_target`])? A menu
/// item that runs the command itself with params of its own counts only when the params doc names
/// no required field: Edit › Find Next gives `find` empty, which it rejects.
fn a_menu_bar_item_runs(id: &str, params: &str) -> bool {
    menu_bar_items().get(id).is_some_and(|ps| ps.iter().any(|(_, p)| is_bare(p)))
        || menu_target(id).is_some_and(|(target, _)| target != id || !names_a_required_field(params))
}

/// Is `id` a UI command that fails when it runs with no params: its params doc names a field a call
/// must give, no item of the menu bar runs it ([`a_menu_bar_item_runs`]), and a key press does not
/// run it on its own ([`ui_listed_on_its_own`])? `toolbar.addTool` needs a `tool`.
pub(crate) fn ui_command_needs_params(id: &str) -> bool {
    crate::menus::UI_COMMANDS
        .iter()
        .find(|c| c.0 == id)
        .is_some_and(|c| names_a_required_field(c.3) && !a_menu_bar_item_runs(c.0, c.3) && !ui_listed_on_its_own(c.0, c.2, c.3))
}

/// Is engine command `c` listed in Edit › Keyboard Shortcuts whether or not an item of the menu bar
/// runs it? A command with a menu path of its own is. One without (a panel menu item) is when a key
/// alone can run it: it has a default key, or it is an undoable command, not an alias, whose params
/// doc names no field a call must give ([`runs_without_params`]).
fn listed_on_its_own(c: &vectorcraft_engine::CommandSpec) -> bool {
    !c.menu.is_empty() || c.shortcut.is_some() || (c.journal && !vectorcraft_engine::cmd::is_alias(c.id) && runs_without_params(c.params))
}

/// Is UI command `id` (default key `sc`, params doc `params`) listed in Edit › Keyboard Shortcuts
/// whether or not an item of the menu bar runs it? It is when it has a default key or a params doc
/// of `{}` or `{path?…}`, where a call with no path picks a file, or is one of [`KEY_ONLY_UI`] or a
/// Show and Hide row of a panel menu ([`crate::panels::option_rows`]). A params doc of `{path}` or
/// `{path: …}` (Save Summary…, a Scripts folder script) needs a path, so a key press alone can't
/// run it.
fn ui_listed_on_its_own(id: &str, sc: &str, params: &str) -> bool {
    !sc.is_empty() || params.starts_with("{}") || params.starts_with("{path?") || KEY_ONLY_UI.contains(&id) || crate::panels::option_rows::has(id)
}

/// Does a menu bar item run the command with no params, so that it does what its label says and opens
/// no dialog? A command no menu bar item runs (the Crop Image item runs `ui.cropImage`), a menu item
/// that gives it params, a [`NEEDS_A_PARAM`] command and a field a call must give each rule it out.
pub(crate) fn runs_with_no_values(c: &vectorcraft_engine::CommandSpec) -> bool {
    menu_bar_items().contains_key(c.id)
        && menu_target(c.id).is_none()
        && !NEEDS_A_PARAM.contains(&c.id)
        && !crate::dialogs::variables::opens(c.id)
        && !names_a_required_field(c.params)
}

/// Each character of `text` that is outside a span opened by a double quote or a backtick, as the
/// engine's params object reads it: only the same mark closes a span ([`outside_marks`]).
pub(crate) fn outside_quotes_and_backticks(text: &str) -> impl Iterator<Item = (usize, char, usize)> + '_ {
    outside_marks(text, &['"', '`'])
}

pub fn entry(key: &str) -> Option<Entry> {
    entries().iter().find(|e| e.key == key).cloned()
}

/// The group and label of plug-in item `key` (`plugin:<id>` or `effect:<id>`) with the manifest's
/// own text, when the item shows the plug-in's name in the UI language from its translations
/// ([`Entry::english`]); `None` for every other entry.
pub(crate) fn own_plugin_text_of(key: &str) -> Option<(String, String)> {
    if !key.starts_with("plugin:") && !key.starts_with("effect:") {
        return None;
    }
    entries().iter().find(|e| e.key == key).and_then(|e| e.english.clone())
}

/// Reads a set in the `vectorcraft-shortcuts` form earlier versions wrote: its name (an earlier
/// name maps to today's; none is [`CUSTOM`]) and its overrides, with its hold shortcuts.
pub fn import_json(v: &Value) -> Result<(String, Overrides), String> {
    let o = v.get("overrides").and_then(Value::as_object).ok_or("not a VectorCraft shortcut set (missing `overrides`)")?;
    for (k, v) in o {
        let s = v.as_str().ok_or_else(|| format!("shortcut for `{k}` must be a string"))?;
        if !s.is_empty() && stored::parse_vc(s).is_none() {
            return Err(format!("can't parse shortcut `{s}` for `{k}`"));
        }
    }
    let mut out = stored::from_value(Value::Object(o.clone()));
    // A hold on Zoom In expands its old defaults, without the shifted alias the set never had.
    stored::add_holds(&mut out, &v["holds"]);
    Ok((v.get("set").and_then(Value::as_str).map_or(CUSTOM, set_name).to_string(), out))
}

/// `v` as craft-keymap JSON, which [`Profiles::import`] reads: a set in the form earlier versions
/// wrote ([`import_json`]) is written in it, under its name, or [`CUSTOM`] for a built-in set's.
fn keymap_json(v: &Value) -> Result<String, String> {
    if v.get("overrides").is_none() || v.get("format").and_then(Value::as_str) == Some(JSON_FORMAT) {
        return Ok(v.to_string());
    }
    let (name, overrides) = import_json(v)?;
    let mut sets = Profiles::default();
    let name =
        sets.save_as(&name, overrides.clone(), &BUILTINS).or_else(|_| sets.save_as(CUSTOM, overrides, &BUILTINS)).map_err(|e| e.to_string())?;
    sets.export(&name, &BUILTINS).map_err(|e| e.to_string())
}

/// Export Text's file formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextFormat {
    /// A text file with a line for each row ([`text_list`]).
    Text,
    /// The printable shortcut sheet as a PDF ([`crate::shortcut_sheet::sheet_pdf`]).
    Sheet,
    /// A CSV file of [`export_sections`] ([`crate::shortcut_sheet::csv`]).
    Csv,
}

impl TextFormat {
    pub const ALL: [Self; 3] = [Self::Text, Self::Sheet, Self::Csv];

    /// The format in the dialog's Export and in a save panel's file types.
    const fn format(self) -> Format {
        match self {
            Self::Text => Format::new("text", "Text", &["txt"]),
            Self::Sheet => Format::new("sheet", "Shortcut sheet", &["pdf"]),
            Self::Csv => Format::new("csv", "CSV", &["csv"]),
        }
    }

    /// The `format` param's value.
    pub fn name(self) -> &'static str {
        self.format().id
    }

    fn extension(self) -> &'static str {
        self.format().extensions.first().copied().unwrap_or_default()
    }

    /// `request` with this format among its file types.
    fn filter(self, request: PickRequest) -> PickRequest {
        let f = self.format();
        request.filter(file_asks::filter_name(crate::i18n::current(), f.label), f.extensions)
    }

    fn file_name(self) -> String {
        format!("VectorCraft Shortcuts.{}", self.extension())
    }

    /// `path` with `format`'s extension: kept when it has it in any letter case, the extension of
    /// another of these formats replaced, and the extension added to any other path.
    fn with_extension(path: &str, format: Self) -> String {
        let ext = vectorcraft_engine::cmd::fileio::extension(path);
        if ext.eq_ignore_ascii_case(format.extension()) {
            path.to_string()
        } else if Self::ALL.iter().any(|f| f.extension().eq_ignore_ascii_case(&ext)) {
            std::path::Path::new(path).with_extension(format.extension()).to_string_lossy().into_owned()
        } else {
            format!("{path}.{}", format.extension())
        }
    }

    /// The format a save dialog's answer picked: the file type it reports, else the extension of
    /// `path`; text for any other.
    fn picked(path: &str, file_type: Option<&str>) -> Self {
        let ext = file_type.map_or_else(|| vectorcraft_engine::cmd::fileio::extension(path), str::to_string);
        Self::ALL.into_iter().find(|f| f.extension().eq_ignore_ascii_case(ext.trim_start_matches('.'))).unwrap_or(Self::Text)
    }
}

/// The section name for menu commands no menu holds, as Export Text's heading has it.
const MENU_COMMANDS: &str = "Menu Commands";

/// What `command` has in `keymap`: its shortcuts, joined as the dialog joins them, and its hold shortcut while holds act.
/// Either is empty when it has none. A shortcut for a context other than the command's own is followed by that context's
/// name.
fn shown_keys(keymap: &Keymap, command: &CommandRef) -> [String; 2] {
    let p = keymap.platform();
    let bindings = keymap.bindings(command);
    let in_context = |b: &Binding, keys: String| match &b.scope {
        Some(scope) => format!("{keys} ({})", crate::i18n::t(keymap.scopes().label(scope.as_str()))),
        None => keys,
    };
    let singles = bindings.iter().filter(|b| !b.trigger.is_hold()).map(|b| in_context(b, b.trigger.display(p)));
    let holds = bindings
        .iter()
        .filter(|b| b.trigger.is_hold() && keymap.holds())
        .filter_map(|b| b.trigger.chord().map(|chord| in_context(b, format!("{} {}", tl!("Hold"), chord.display(p)))));
    [singles.collect::<Vec<_>>().join(" · "), holds.collect::<Vec<_>>().join(" · ")]
}

/// [`shown_keys`] of entry `key` as one text, as a row of the dialog shows them.
fn shown_bindings(keymap: &Keymap, key: &str) -> String {
    shown_keys(keymap, &command_of(key)).into_iter().filter(|keys| !keys.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// The rows of the dialog's Menu Commands tab without an entry in `snapshot` that Export Text has under `keymap`: the
/// Type tool's own commands, and the others whose shortcuts the set changes. The others are commands of shared
/// components, some of which VectorCraft does not show.
fn commands_without_entry<'a>(keymap: &'a Keymap, snapshot: &Snapshot) -> impl Iterator<Item = Cow<'a, CommandDef>> {
    let entries: HashSet<String> = snapshot.entries.iter().map(|e| stored_key(&e.key)).collect();
    let changed: HashSet<String> = read_entries(keymap.overrides()).map(|(command, _)| command.key()).collect();
    editable_commands(keymap).filter(move |def| {
        let key = def.command.key_text();
        let has_row = || TypeEditorCommand::from_ref(&def.command).is_some() || changed.contains(key.as_ref());
        is_menu_command(def) && !entries.contains(key.as_ref()) && has_row()
    })
}

/// Export Text's list for the set named `set`: a title and the set's name, then the Tools rows and the Menu Commands rows,
/// each a line of its name, a tab and its shortcuts, with a second tab and the hold shortcut when it has one. The rows are
/// those [`listed`] under `keymap`, in the order of the entries, and then the [`commands_without_entry`].
fn text_list(keymap: &Keymap, set: &str) -> String {
    // A name can come from a plug-in, a script's file or the user: it stays on its line and in its column.
    let one_line = |name: &str| name.replace(char::is_control, " ");
    let row = |name: &str, command: &CommandRef| {
        let [shortcuts, hold] = shown_keys(keymap, command);
        let hold = if hold.is_empty() { hold } else { format!("\t{hold}") };
        format!("{}\t{shortcuts}{hold}", one_line(name))
    };
    let mut tools = vec![String::new(), tl!("Tools").to_string()];
    let mut commands = vec![String::new(), tl!(MENU_COMMANDS).to_string()];
    let snapshot = snapshot();
    for e in snapshot.entries.iter().filter(|e| listed(keymap, e)) {
        let section = if e.is_tool { &mut tools } else { &mut commands };
        section.push(row(&shown_name(e), &command_of(&e.key)));
    }
    commands.extend(commands_without_entry(keymap, &snapshot).map(|def| row(crate::i18n::t_id(&def.command.id, &def.label), &def.command)));
    let head = [tl!("Keyboard Shortcuts").to_string(), format!("{} {}", tl!("Set:"), one_line(set))];
    let mut text = head.into_iter().chain(tools).chain(commands).collect::<Vec<_>>().join("\n");
    text.push('\n');
    text
}

/// Export Text's rows in sections, for the shortcut sheet and the CSV file: Tools, then one section
/// per top-level menu in the order the dialog first lists a command of it, with the names and
/// shortcuts of `keymap` as the dialog shows them, each name without its top-level menu. A row
/// without a shortcut is there with an empty one, unless its command needs a value.
pub fn export_sections(keymap: &Keymap) -> Vec<crate::shortcut_sheet::Section> {
    use crate::shortcut_sheet::{Row, Section};
    let snapshot = snapshot();
    let mut tools = Section { title: tl!("Tools").to_string(), rows: vec![] };
    let mut menus: Vec<Section> = vec![];
    for e in snapshot.entries.iter().filter(|e| listed(keymap, e)) {
        let shortcut = shown_bindings(keymap, &e.key);
        if e.is_tool {
            tools.rows.push(Row { name: shown_name(e), shortcut });
            continue;
        }
        let group = shown_group(e);
        let (top, rest) = group.split_once(" › ").unwrap_or((group.as_str(), ""));
        let top = if top.is_empty() { tl!(MENU_COMMANDS) } else { top };
        let label = shown_label(e);
        let inner = if rest.is_empty() { label.into_owned() } else { format!("{rest} › {label}") };
        let name = if e.shows_key { format!("{inner} ({})", e.key) } else { inner };
        match menus.iter_mut().find(|s| s.title == top) {
            Some(s) => s.rows.push(Row { name, shortcut }),
            None => menus.push(Section { title: top.to_string(), rows: vec![Row { name, shortcut }] }),
        }
    }
    std::iter::once(tools).chain(menus).collect()
}

/// The file `format` writes for the set `name` of `keymap`, in the UI language: the sheet on `page`.
fn export_text_file(format: TextFormat, keymap: &Keymap, name: &str, page: PageSize) -> Result<Vec<u8>, String> {
    let set = if PRESETS.contains(&name) { crate::i18n::t(name) } else { name };
    match format {
        TextFormat::Text => Ok(text_list(keymap, set).into_bytes()),
        TextFormat::Sheet => {
            let title = format!("{} · {set}", tl!("Keyboard Shortcuts"));
            crate::shortcut_sheet::sheet_pdf(&title, &export_sections(keymap), page)
        }
        TextFormat::Csv => Ok(crate::shortcut_sheet::csv(&export_sections(keymap), ["Group", "Command", "Shortcut"]).into_bytes()),
    }
}

/// The sheet's paper when `pageSize` is left out: A4 when the current document prints on A4 (its
/// print settings, or, with none saved, a first artboard of A4 size either way up), else Letter.
fn default_sheet_page(app: &VectorcraftApp) -> PageSize {
    let Some(st) = app.session.active() else { return PageSize::Letter };
    let a4 = match st.doc.print_setup.clone().and_then(|v| serde_json::from_value::<vectorcraft_pdf::PrintSettings>(v).ok()) {
        Some(settings) => settings.media == vectorcraft_pdf::Media::A4,
        None => st.doc.artboards.first().is_some_and(|a| {
            let (w, h) = PageSize::A4.landscape();
            let (long, short) = (a.rect.width().max(a.rect.height()), a.rect.width().min(a.rect.height()));
            (long - w).abs() < 1.0 && (short - h).abs() < 1.0
        }),
    };
    if a4 { PageSize::A4 } else { PageSize::Letter }
}

// ---------- the dialog ----------

/// The purpose of the file dialogs of shortcut sets: they share a remembered folder.
pub(crate) const SHORTCUT_SETS: &str = "shortcut-sets";

/// Keyboard Shortcuts while it is open (`VectorcraftApp::shortcuts_dialog`).
pub(crate) struct ShortcutsDialogState {
    pub state: DialogState,
    /// The keymap the dialog edits: a copy of the window's, taken by the first [`show`].
    pub keymap: Option<Keymap>,
    /// The window's keymap `keymap` was copied from: a plug-in installed or removed later gives the window another.
    window: Option<Arc<Keymap>>,
    pub hold: HoldSetting,
    /// A set another app saved as text, for the review the next [`show`] opens.
    pub pending_review: Option<(ForeignSet, ImportOptions)>,
    /// A set as craft-keymap JSON that Import… read, which the next [`show`] loads.
    pub pending_import: Option<String>,
    /// The set under review, for the answers the review reports.
    pub reviewed: Option<ForeignSet>,
    /// The sets and the names of the sets in use that Cancel goes back to, from the first [`show`] of the dialog.
    cancel_point: Option<CancelPoint>,
}

/// Opens Keyboard Shortcuts on the Tools tab, with the Hold Shortcuts preferences.
pub(crate) fn open(app: &mut VectorcraftApp) {
    let (min, max) = vectorcraft_engine::KEY_HOLD_DELAY_RANGE;
    let prefs = &app.session.prefs;
    // The first pass has a range of delays that ends a rounding step above that of the later ones, by which `show` finds
    // that Cancel put this setting back.
    let hold = HoldSetting::new(prefs.hold_shortcuts, prefs.key_hold_delay(), min..=max.next_up());
    app.shortcuts_dialog = Some(Box::new(ShortcutsDialogState {
        state: DialogState::new(),
        keymap: None,
        window: None,
        hold,
        pending_review: None,
        pending_import: None,
        reviewed: None,
        cancel_point: None,
    }));
}

fn is_tool(def: &CommandDef) -> bool {
    matches!(def.kind, CommandKind::Tool { .. })
}

/// A tool of the Tools panel: a tool in the app's scope. The tools of a workspace's own dialog
/// (Content-Aware Fill, Liquify, Select and Mask, Vanishing Point and others) are scoped to that dialog, and neither tab lists them.
fn is_app_tool(def: &CommandDef) -> bool {
    is_tool(def) && def.scope.is_app()
}

/// The app's rule for the keys a command takes: a tool's shortcut is one key, alone or with Shift,
/// or the tool's own default (the Quick Pen's Alt+P). A row of the While Held tab takes a shortcut that acts when its key
/// goes down.
fn accept(def: &CommandDef, binding: &Binding) -> Result<(), String> {
    let t = binding.trigger;
    if t.is_click() {
        return Err(tl!("a shortcut can't be a mouse button").to_string());
    }
    if is_held_row(def) {
        accept_held_trigger(t)?;
    }
    let one_key = t.single_chord().is_some_and(|chord| !(chord.mods.cmd || chord.mods.ctrl || chord.mods.alt));
    let own_default = def.defaults.iter().any(|d| d.trigger == t);
    if is_tool(def) && !t.is_hold() && !one_key && !own_default {
        Err(tl!("tool shortcuts must be a single key (optionally with Shift)").to_string())
    } else {
        Ok(())
    }
}

/// Checks that the trigger of a While Held row acts on a single press.
fn accept_held_trigger(trigger: Trigger) -> Result<(), String> {
    if trigger.is_hold() || trigger.is_double() {
        return Err(tl!("this row already acts while its key is held: give it an ordinary shortcut").to_string());
    }
    Ok(())
}

/// A row of the Preferences tab: a key that turns a preference on or off.
fn is_preference_row(def: &CommandDef) -> bool {
    def.command.id == switches::TOGGLE
}

/// A row of the While Held tab: a key that inverts a setting while it is held.
fn is_held_row(def: &CommandDef) -> bool {
    def.command.id == switches::WHILE_HELD
}

/// A row of the Menu Commands tab: what has none in the other tabs. VectorCraft has no painting-tool opacity commands, so
/// theirs are left out; their saved bindings stay in the set.
fn is_menu_command(def: &CommandDef) -> bool {
    !is_tool(def) && !def.command.id.starts_with("toolOpacity.opacity_") && !is_preference_row(def) && !is_held_row(def)
}

/// How the dialog behaves: Tools, Menu Commands, Preferences and While Held as tabs, the rules for the keys a command
/// takes ([`accept`]), the sets another app saves as text, and Export Text's formats.
fn options() -> Options {
    Options::default().with(|o| {
        o.area_tabs = true;
        o.own_areas = true;
        o.areas = vec![
            Area::new("tools", "Tools", is_app_tool),
            Area::new("menu", MENU_COMMANDS, is_menu_command),
            Area::new("preferences", switches::PREFERENCES_LABEL, is_preference_row),
            Area::new("held", switches::WHILE_HELD_LABEL, is_held_row),
        ];
        o.visible = Some(in_table);
        // Keep room for the set actions and the three editable binding rows when the dialog first opens.
        o.size = Some(egui::vec2(880.0, 680.0));
        o.summary = false;
        o.builtin_set_labels = PRESETS.iter().map(|name| ((*name).to_owned(), crate::i18n::t(name).to_owned())).collect();
        o.accept = Some(Box::new(accept));
        o.import_formats = vec![Format::new("kys", "Shortcut set", &["kys"]), Format::new("json", "VectorCraft shortcut set", &["json"])];
        o.export_formats = TextFormat::ALL.map(TextFormat::format).to_vec();
    })
}

/// The dialog for one call, over the user's sets.
fn dialog<'a>(keymap: &'a mut Keymap, sets: &'a mut Profiles, hold: &'a mut HoldSetting, options: &'a Options) -> ShortcutsDialog<'a> {
    ShortcutsDialog::new(keymap).sets(sets, &BUILTINS).holds(hold).options(options)
}

/// Moves Type tool copies and whole script paths in the dialog's keymap and saved sets.
fn migrate_dialog_set(keymap: &mut Keymap, sets: &mut Profiles) {
    let mut live = keymap.overrides().clone();
    let copies = move_type_copies(&mut live, keymap.platform());
    let scripts = move_script_paths(&mut live);
    if copies || scripts {
        clean_saved_sets(sets);
        keymap.set_overrides(live);
    }
}

/// After deleting the set in use, select the shared set and copy its shortcuts to the dialog.
/// If the shared set is missing, keep the default set selected by the deletion as the shared set.
fn leave_deleted_set(keymap: &mut Keymap, sets: &mut Profiles, shared: &mut String, before: &[String]) {
    if sets.names(&BUILTINS).len() >= before.len() {
        return;
    }
    if sets.select(shared, &BUILTINS).is_err() {
        sets.active_name(&BUILTINS).clone_into(shared);
    }
    keymap.set_overrides(sets.active_overrides(&BUILTINS).clone());
}

/// The sets that Cancel would bring back now, those of the last Save or of the start: runs Cancel on a copy.
fn sets_on_cancel(ui: &egui::Ui, keymap: &Keymap, sets: &Profiles, state: &DialogState, hold: &HoldSetting, options: &Options) -> Profiles {
    let (mut keymap, mut sets, mut state, mut hold) = (keymap.clone(), sets.clone(), state.clone(), hold.clone());
    dialog(&mut keymap, &mut sets, &mut hold, options).cancel(ui, &mut state);
    sets
}

/// Keyboard Shortcuts for this pass, while it is open: the review or the set waiting for it, the
/// dialog, and what it reports.
pub(crate) fn show(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    let Some(mut current) = app.shortcuts_dialog.take() else { return };
    // A plug-in installed or removed while the dialog is open changes the window's commands: the dialog takes them,
    // keeping its edits.
    if let Some(window) = commands::keymap(ui.ctx()).filter(|w| current.window.as_ref().is_none_or(|was| !Arc::ptr_eq(was, w))) {
        let fresh = match current.keymap.take() {
            Some(edited) if edited.catalog().iter().map(Cow::Borrowed).eq(editable_commands(&window)) => edited,
            edited => editable_keymap(&window, edited.map_or_else(|| Overrides::clone(&app.shortcut_overrides), |edited| edited.overrides().clone())),
        };
        current.keymap = Some(fresh);
        current.window = Some(window);
    }
    let ShortcutsDialogState { state, keymap: Some(keymap), hold, pending_review, pending_import, reviewed, cancel_point, .. } = &mut *current else {
        // The window's keymap comes with its first frame: the dialog shows from the next.
        app.shortcuts_dialog = Some(current);
        return;
    };
    let options = options();
    let sets = &mut app.ui.shortcut_sets;
    // A set selected here is used directly (`Profiles::active_overrides`), not through `use_active_set`: pin its
    // newer defaults once when the set is shown or selected, and say when the set is too full to take an entry.
    let active = sets.active_name(&BUILTINS).to_string();
    if app.shortcuts_pinned.as_deref() != Some(active.as_str()) {
        let mut pinned = sets.active_overrides(&BUILTINS).clone();
        let (added, full) = pin_new_defaults(&mut pinned, &snapshot());
        if added {
            // The picker loaded the unpinned set into the dialog's keymap: both it and the key stage take the
            // migrated bindings now, so OK cannot store the old ones back.
            keymap.set_overrides(pinned.clone());
            app.shortcut_overrides = Arc::new(pinned.clone());
            if let Err(e) = sets.store(pinned, &BUILTINS, CUSTOM) {
                state.show_error(e.to_string());
            }
        }
        if let Some(full) = full {
            state.show_error(crate::i18n::msg(full));
        }
        app.shortcuts_pinned = Some(active);
    }
    let cancel_point = cancel_point.get_or_insert_with(|| CancelPoint::new(&app.ui));
    cancel_point.refresh(&app.ui);
    let sets = &mut app.ui.shortcut_sets;
    // Before an import, which selects the set it adds.
    let names = sets.names(&BUILTINS);
    let before_show = sets.active_name(&BUILTINS).to_string();
    if let Some((set, import)) = pending_review.take() {
        *reviewed = Some(set.clone());
        dialog(keymap, sets, hold, &options).review_import(ui, state, set, import);
    }
    if let Some(text) = pending_import.take() {
        match dialog(keymap, sets, hold, &options).import_json(ui, state, &text) {
            Ok(_) => migrate_dialog_set(keymap, sets),
            Err(e) => state.show_error(e.to_string()),
        }
    }
    let words = ShortcutWords::word("keyboardShortcuts.holdExplanation").map(|word| {
        WordsOverride::Overlay(WordRows::new().row(word, tl!(
            "Tap a key to run its usual shortcut. Hold it past the delay to run its Hold assignment once. For example, assign Hold V to Direct Selection and tap V for Selection. Hold assignments take priority over temporary tool shortcuts in Preferences › General."
        )))
    });
    read_keyed_value_commands(keymap);
    let delays = hold.range.clone();
    let outcome = with_env(ui, |env| env.words = words, |ui| dialog(keymap, sets, hold, &options).show(ui, state)).outcome;
    // Cancel after a Save reports `Outcome::Ok` as OK does. Only Cancel puts back the whole hold setting that the dialog
    // opened with, and with it the range of delays from `open`.
    let cancelled = matches!(outcome, Some(Outcome::Cancel)) || hold.range != delays;
    let (min, max) = vectorcraft_engine::KEY_HOLD_DELAY_RANGE;
    hold.range = min..=max;
    let asks_cancel = !cancelled && (matches!(outcome, Some(Outcome::Ok)) || (outcome.is_some() && cancel_point.sets_changed(sets)));
    let on_cancel = asks_cancel.then(|| sets_on_cancel(ui, keymap, sets, state, hold, &options));
    let mut selected_another = false;
    if sets.active_name(&BUILTINS) != before_show {
        selected_another = sets.get(&before_show, &BUILTINS).is_some();
        // Cancel removes the sets added in the dialog: that deletes none.
        if let Some(shared) = app.ui.shared_options.shortcut_set.as_mut().filter(|_| !cancelled) {
            leave_deleted_set(keymap, sets, shared, &names);
        }
        migrate_dialog_set(keymap, sets);
    }
    // Keep Both of a newer default is written into the set. A set chosen or imported in this pass is pinned in the next.
    if matches!(outcome, Some(Outcome::Changed))
        && app.shortcuts_pinned.as_deref() == Some(sets.active_name(&BUILTINS))
        && let Some(kept) = keep_new_defaults(&app.shortcut_overrides, keymap.overrides(), &snapshot())
    {
        keymap.set_overrides(kept);
    }
    // A shortcut taken away or a set chosen in this pass changes the table's rows in the next.
    if read_keyed_value_commands(keymap) {
        ui.ctx().request_repaint();
    }
    // An edit, and the OK after it, hand the dialog's keymap to the key stage.
    let edited = matches!(outcome, Some(Outcome::Ok | Outcome::Changed)).then(|| Arc::new(keymap.overrides().clone()));
    let setting = hold.clone();
    let reviewed = if matches!(outcome, Some(Outcome::Remembered { .. })) { reviewed.take() } else { None };
    if cancelled {
        cancel_point.restore(&mut app.ui);
    } else {
        cancel_point.keep(&mut app.ui, &names, selected_another, &before_show, on_cancel);
    }
    if state.is_open() {
        app.shortcuts_dialog = Some(current);
    }
    match outcome {
        Some(Outcome::Ok) => {
            if let Err(e) = save_hold_setting(app, &setting) {
                app.status(e);
            }
        }
        Some(Outcome::Import { .. }) => {
            file_asks::ask(app, crate::dialogs::shortcut_import::open_request(), Owner::Free, |app, picked| {
                with_picked_set(app, picked, import_into_dialog)
            });
        }
        Some(Outcome::Export { name, json, .. }) => {
            let filename = crate::io::dated_settings_filename(&name, "json");
            let written = crate::io::save::write_named(app, None, &filename, json.into_bytes(), |_, path| Ok(json!({ "path": path })));
            report(app, written);
        }
        Some(Outcome::ExportAs { format, name, keymap, .. }) => {
            let format = TextFormat::ALL.into_iter().find(|f| f.name() == format).unwrap_or(TextFormat::Text);
            let page = default_sheet_page(app);
            let written = export_text_file(format, &keymap, &name, page)
                .and_then(|bytes| crate::io::save::write_named(app, None, &format.file_name(), bytes, |_, path| Ok(json!({ "path": path }))));
            report(app, written);
        }
        Some(Outcome::Remembered { targets, codes, .. }) => {
            if let Some(set) = reviewed {
                crate::dialogs::shortcut_import::remember(app, &set, &targets, &codes);
            }
        }
        _ => {}
    }
    if let Some(overrides) = edited {
        app.shortcut_overrides = overrides;
    }
}

/// Saves the dialog's Hold Shortcuts setting as preferences, as OK in Preferences saves them.
fn save_hold_setting(app: &mut VectorcraftApp, setting: &HoldSetting) -> Result<(), String> {
    let prefs = &app.session.prefs;
    if setting.on != prefs.hold_shortcuts || setting.delay != prefs.key_hold_delay() {
        app.run("prefs.set", json!({"values": {"holdShortcuts": setting.on, "keyHoldDelay": setting.delay}}))?;
        crate::prefs_dialog::snapshot(app);
        app.prefs_changed = true;
    }
    Ok(())
}

/// An error of the dialog's own file step, under its table, or on the status line once it has
/// closed. A cancelled file dialog is none.
fn report(app: &mut VectorcraftApp, result: Result<Value, String>) {
    let Err(e) = result else { return };
    if e == "cancelled" {
        return;
    }
    match app.shortcuts_dialog.as_mut() {
        Some(open) => open.state.show_error(e),
        None => app.status(e),
    }
}

type SetReader = fn(&mut VectorcraftApp, &str, &[u8]) -> Result<Value, String>;

/// Runs `then` on the file an Open answer chose: as the browser read it, or read from its path. A
/// `.kys` file is read by Import Shortcut Set, up to its reader's cap.
fn with_picked_set(app: &mut VectorcraftApp, picked: Picked, then: SetReader) -> Result<Value, String> {
    match picked {
        Picked::Contents(files) => {
            let (name, bytes) = files.into_iter().next().ok_or("cancelled")?;
            then(app, &name, &bytes)
        }
        picked => with_set_at(app, &picked.first_path().ok_or("cancelled")?.to_string_lossy(), then),
    }
}

/// Runs `then` on the file at `path`, as [`with_picked_set`] does.
fn with_set_at(app: &mut VectorcraftApp, path: &str, then: SetReader) -> Result<Value, String> {
    if crate::dialogs::shortcut_import::is_kys(path) {
        return crate::dialogs::shortcut_import::command(app, &json!({ "path": path }));
    }
    let bytes = match (&app.services.read_head, &app.services.read) {
        (Some(read), _) => read(path, (craft::keymap::MAX_EXPORT_BYTES + 1).max(vectorcraft_engine::cmd::shortcutset::READ_LIMIT))?,
        (None, Some(read)) => read(path)?,
        _ => return Err("no file reader".into()),
    };
    then(app, path, &bytes)
}

/// Bound the original JSON file before parsing or serializing its normalized form.
fn shortcut_json(bytes: &[u8]) -> Result<Value, String> {
    if bytes.len() > craft::keymap::MAX_EXPORT_BYTES {
        return Err(craft::keymap::ProfileError::TooLarge.to_string());
    }
    serde_json::from_slice(bytes).map_err(|e| e.to_string())
}

/// The dialog's Import…: a set another app saved as text opens its review; a JSON set waits for
/// the dialog's next pass, which loads it.
fn import_into_dialog(app: &mut VectorcraftApp, name: &str, bytes: &[u8]) -> Result<Value, String> {
    if app.shortcuts_dialog.is_none() {
        return Err("Keyboard Shortcuts closed before the set was read".into());
    }
    if crate::dialogs::shortcut_import::is_text_set(name, bytes) {
        return crate::dialogs::shortcut_import::open(app, name, bytes);
    }
    let v = shortcut_json(bytes)?;
    let text = keymap_json(&v)?;
    validate_import_bindings(&text)?;
    if let Some(open) = app.shortcuts_dialog.as_mut() {
        open.pending_import = Some(text);
    }
    Ok(Value::Null)
}

// ---------- commands ----------

/// The string `p` gives for `key` ([`opt_text`]), as text of its own.
fn text_param(p: &Value, key: &str) -> Result<Option<String>, String> {
    opt_text(p, key).map(|text| text.map(str::to_owned))
}

/// The commands that change the sets wait while Keyboard Shortcuts is open: it edits them.
pub(crate) fn dialog_closed(app: &VectorcraftApp) -> Result<(), String> {
    if app.shortcuts_dialog.is_some() { Err("Keyboard Shortcuts is open: change the shortcuts there".into()) } else { Ok(()) }
}

/// The commands of `window`, the window's keymap, that Keyboard Shortcuts lists: all but the Type
/// tool's and the framework's copies of app commands ([`copied_command`]), whose app command has the row. An app command
/// whose shortcuts a copy of the framework's runs in the window has them itself here, so the same shortcut on another
/// command is a conflict.
fn editable_commands(window: &Keymap) -> impl Iterator<Item = Cow<'_, CommandDef>> {
    window.catalog().iter().filter(|def| copied_command(&def.command).is_none()).map(|def| {
        if framework_edit(&def.command.id).is_some() { Cow::Owned(def.clone().with_dispatch(Dispatch::Keymap)) } else { Cow::Borrowed(def) }
    })
}

/// The window's keymap `window` with [`editable_commands`] alone and `overrides`, for the dialog and
/// the shortcut commands to read or change.
fn editable_keymap(window: &Keymap, overrides: Overrides) -> Keymap {
    let platform = window.platform();
    let mut keymap = Keymap::new(editable_commands(window).map(Cow::into_owned).collect(), window.scopes().clone(), platform)
        .with_reserved(craft::keymap::reserved::system(platform))
        .with_typing_rule(window.typing_rule())
        .with_delete_keys(window.delete_keys());
    keymap.set_holds(window.holds());
    keymap.set_overrides(overrides);
    keymap
}

/// The window's keymap with the set in use, for a command to read or change ([`editable_keymap`]).
/// The window builds it in its first frame.
fn current_keymap(app: &VectorcraftApp) -> Result<Keymap, String> {
    let window = app.ui_ctx.as_ref().and_then(commands::keymap).ok_or("the window has not drawn a frame")?;
    // Under what each Effect menu item runs now, before the next frame's menus move them there.
    let mut keymap = editable_keymap(&window, crate::keymap::overrides_in_use(&app.shortcut_overrides, &snapshot().effects));
    keymap.set_holds(app.session.prefs.hold_shortcuts);
    Ok(keymap)
}

/// [`current_keymap`] with its hold shortcuts counted whether Hold Shortcuts is on or not: the
/// editor lists and sets them either way, and the preference decides only whether they act.
fn editing_keymap(app: &VectorcraftApp) -> Result<Keymap, String> {
    let mut keymap = current_keymap(app)?;
    keymap.set_holds(true);
    Ok(keymap)
}

/// Saves `keymap`'s overrides to the set in use (an edit of a built-in set becomes a set of the
/// user's, named after [`CUSTOM`]) and hands them to the key stage.
fn keep(app: &mut VectorcraftApp, keymap: &Keymap) -> Result<(), String> {
    let edited = keep_new_defaults(&app.shortcut_overrides, keymap.overrides(), &snapshot()).unwrap_or_else(|| keymap.overrides().clone());
    app.ui.shortcut_sets.store(edited.clone(), &BUILTINS, CUSTOM).map_err(|e| e.to_string())?;
    app.shortcut_overrides = Arc::new(edited);
    Ok(())
}

/// Whether `command` competes with the app's commands `defs` for a shortcut: only at application scope, or as a
/// dynamic menu row (a script, a workspace, a proof setup) that carries params or a plug-in's command, installed or
/// not. A panel, context or dialog command (Keyboard Shortcuts' Rename) does not.
fn competes(command: &CommandRef, defs: &[CommandDef]) -> bool {
    if matches!(command.id.split('.').next(), Some("typeEditor" | "canvasView" | "shortcutSets")) {
        return false;
    }
    command.key() != command.id
        || vectorcraft_engine::cmd::plugin::is_command_id(&command.id)
        || defs.iter().find(|d| d.command.key() == command.key()).is_some_and(|d| d.scope.is_app())
}

/// Pins Zoom In and the Shared Points tool in `overrides` where the set gives their newer default shortcut to another
/// command, with the app's command scopes ([`competes`]). Returns whether it added an entry, and what to say when the
/// set was too full for one.
fn pin_new_defaults(overrides: &mut Overrides, snapshot: &Snapshot) -> (bool, Option<&'static str>) {
    let p = crate::keymap::platform();
    let defs = crate::keymap::catalog_defs(p, snapshot);
    let is_app = |key: &str| CommandRef::parse_key(key).is_some_and(|command| competes(&command, &defs));
    let zoom = stored::pin_zoom_primary(overrides, p, &is_app);
    let shared_points = stored::pin_shared_points(overrides, p, &is_app);
    let full = if zoom == stored::DefaultPin::Full {
        Some("the shortcut set is full: Zoom In's Cmd+= could not be added, so it still shares Cmd+Shift+= with the saved command")
    } else if shared_points == stored::DefaultPin::Full {
        Some(
            "the shortcut set is full: the Shared Points tool could not be left without a shortcut, so it still shares Shift+A with the saved command",
        )
    } else {
        None
    };
    (zoom == stored::DefaultPin::Added || shared_points == stored::DefaultPin::Added, full)
}

/// The set `edited` from `before`, with entries for the newer defaults it shares with another command (Keep Both), so
/// [`pin_new_defaults`] does not take it for a set saved before those defaults. `None` when it needs none.
fn keep_new_defaults(before: &Overrides, edited: &Overrides, snapshot: &Snapshot) -> Option<Overrides> {
    let p = crate::keymap::platform();
    let defs = crate::keymap::catalog_defs(p, snapshot);
    let is_app = |key: &str| CommandRef::parse_key(key).is_some_and(|command| competes(&command, &defs));
    let mut kept = edited.clone();
    stored::keep_shared_defaults(before, &mut kept, p, &is_app).then_some(kept)
}

/// Hands the set in use to the key stage, each Effect menu item's shortcut under the command its
/// item runs now. A set saved before Zoom In gained Cmd+Shift+= or the Shared Points tool had Shift+A is migrated
/// here, with the app's command scopes: this runs for the active set at startup and for each set selected later.
/// Returns what the status bar says when the set was too full to migrate.
pub(crate) fn use_active_set(app: &mut VectorcraftApp) -> Option<&'static str> {
    clean_script_paths(&mut app.ui.shortcut_sets);
    let active = app.ui.shortcut_sets.active_overrides(&BUILTINS);
    let mut overrides = active.clone();
    drop_clicks(&mut overrides, crate::keymap::platform());
    let snapshot = snapshot();
    let (_, full) = pin_new_defaults(&mut overrides, &snapshot);
    if let Some(full) = full {
        app.status(full);
    }
    app.shortcut_overrides = Arc::new(crate::keymap::overrides_in_use(&overrides, &snapshot.effects));
    full
}

/// Whether the binding text `text` is on a mouse button.
fn is_click_text(text: &str) -> bool {
    Binding::parse(text).is_ok_and(|b| b.trigger.is_click())
}

/// Removes the mouse-button bindings from a set's entries, which no VectorCraft shortcut runs
/// from. An entry left with no binding gets its defaults on platform `p` back, without the ones
/// the set gives to another command ([`restore_defaults`]). Returns whether anything was removed.
pub(crate) fn drop_clicks(overrides: &mut Overrides, p: craft::keymap::Platform) -> bool {
    let changed: Vec<(String, Vec<String>)> = overrides
        .iter()
        .filter(|(_, texts)| texts.iter().any(|t| is_click_text(t)))
        .map(|(key, texts)| (key.to_string(), texts.iter().filter(|t| !is_click_text(t)).cloned().collect()))
        .collect();
    let any = !changed.is_empty();
    let mut emptied = vec![];
    for (key, texts) in changed {
        if texts.is_empty() {
            overrides.remove(&key);
            emptied.push(key);
        } else {
            overrides.insert(key, texts);
        }
    }
    if !emptied.is_empty() {
        restore_defaults(overrides, &emptied, p);
    }
    any
}

/// Keeps the commands of the removed entries `emptied` from taking back a default shortcut that
/// `overrides` gives to another command: such a command gets an entry with its other defaults. A
/// key an entry shares by default, as Superscript does with Zoom In, does not count as given. A key
/// of a plug-in that is not installed does: the settings load while the plug-ins still do.
fn restore_defaults(overrides: &mut Overrides, emptied: &[String], p: craft::keymap::Platform) {
    let defs = crate::keymap::catalog_defs(p, &snapshot());
    let defaults: HashMap<String, &[Binding]> = defs.iter().map(|d| (d.command.key(), d.defaults.as_slice())).collect();
    let command_key = |key: &str| craft::keymap::CommandRef::parse_key(key).map(|c| c.key());
    let mut present: HashSet<String> = HashSet::new();
    let mut given: HashSet<Trigger> = HashSet::new();
    for (command, texts) in read_entries(overrides) {
        let key = command.key();
        if competes(&command, &defs) {
            let own = defaults.get(&key).copied().unwrap_or_default();
            let app_wide = texts.iter().filter_map(|t| Binding::parse(t).ok()).filter(|b| b.scope.as_ref().is_none_or(|s| s.is_app()));
            let triggers = app_wide.map(|b| b.trigger.effective(p));
            given.extend(triggers.filter(|t| own.iter().all(|d| d.trigger.effective(p) != *t)));
        }
        present.insert(key);
    }
    for key in emptied {
        // Another spelling of the same command in the set says what its shortcuts are.
        let Some(command) = command_key(key).filter(|c| !present.contains(c)) else { continue };
        let all = defaults.get(&command).copied().unwrap_or_default();
        let free: Vec<String> = all.iter().filter(|b| !given.contains(&b.trigger.effective(p))).map(Binding::to_string).collect();
        if free.len() < all.len() {
            overrides.insert(key.clone(), free);
        }
    }
}

/// Moves saved bindings of app command copies to their app commands on platform `p`. Type tool
/// copies move to the application scope. Framework edit copies keep any context the binding names
/// outside the application scope. Copies compete within each scope, and other app commands reserve
/// their application shortcuts. Scoped bindings always count as custom shortcuts.
/// The custom shortcuts of a Type tool copy take the place of its app command's defaults, and an
/// entry of the app command takes precedence. A framework edit copy had a row of its own, and the
/// shortcuts of both rows ran the command. So its shortcuts, holds among them, join those of the
/// app command: its entry, or else the defaults no other command has. A copy that adds none to
/// them leaves the app command as it is. In a full entry the app command's own shortcuts stay, then
/// come those of its copies and last the texts the keymap drops. A shortcut that has no room stays
/// free for another command. Clicks and bindings the keymap drops ([`usable_bindings`]) are
/// skipped, as are holds on Type tool copies. Every spelling of a copy is removed. Returns whether
/// any copy has an entry the keymap reads.
pub(crate) fn move_type_copies(overrides: &mut Overrides, p: craft::keymap::Platform) -> bool {
    let copies: Vec<_> = read_entries(overrides)
        .filter_map(|(command, texts)| Some((copied_command(&command)?, crate::shortcuts::engine_id(&command.id).is_some(), texts.to_vec())))
        .collect();
    let is_copy = |key: &str| CommandRef::parse_key(key).is_some_and(|command| copied_command(&command).is_some());
    let spellings: Vec<String> = overrides.iter().map(|(key, _)| key).filter(|key| is_copy(key)).map(str::to_string).collect();
    for key in &spellings {
        overrides.remove(key);
    }
    if copies.iter().all(|(_, _, texts)| texts.is_empty()) {
        return !copies.is_empty();
    }
    let defs = crate::keymap::catalog_defs(p, &snapshot());
    let defaults: HashMap<String, &[Binding]> = defs.iter().filter(|d| d.scope.is_app()).map(|d| (d.command.key(), d.defaults.as_slice())).collect();
    let is_default = |id: &str, b: &Binding| {
        b.scope.is_none() && defaults.get(id).is_some_and(|own| own.iter().any(|d| d.trigger.effective(p) == b.trigger.effective(p)))
    };
    let given: HashSet<String> = read_entries(overrides).map(|(command, _)| command.key()).collect();
    // A command keeps its defaults without an entry, and with one whose shortcuts the keymap drops.
    let replaced: HashSet<String> = read_entries(overrides)
        .filter(|(_, texts)| texts.is_empty() || usable_bindings(texts, p).next().is_some())
        .map(|(command, _)| command.key())
        .collect();
    let edits: HashSet<&str> = copies.iter().filter(|(_, framework_edit, _)| *framework_edit).map(|(id, _, _)| *id).collect();
    // Whether the app command has `b` only from a copy: a default that its entry left out counts for a framework edit.
    let adds = |id: &str, b: &Binding| !is_default(id, b) || (edits.contains(id) && replaced.contains(id));
    let mut moved: BTreeMap<&str, Vec<Binding>> = BTreeMap::new();
    let binding_key = |b: &Binding| (b.scope.clone(), b.trigger.effective(p));
    for (id, framework_edit, texts) in &copies {
        if given.contains(*id) && !*framework_edit {
            continue;
        }
        let mut bindings: Vec<_> = usable_bindings(texts, p).collect();
        for binding in &mut bindings {
            if !*framework_edit || binding.scope.as_ref().is_some_and(Scope::is_app) {
                binding.scope = None;
            }
        }
        bindings.retain(|b| (*framework_edit || !b.trigger.is_hold()) && !b.trigger.is_click() && (!*framework_edit || adds(id, b)));
        if bindings.iter().any(|b| adds(id, b)) {
            moved.insert(*id, bindings);
        }
    }
    // The shortcuts the set gives to other commands, a plug-in or a script that is not loaded yet among them.
    let app_wide = |b: &Binding| b.scope.as_ref().is_none_or(|scope| scope.is_app());
    let others = read_entries(overrides).filter(|(command, _)| competes(command, &defs)).flat_map(|(_, texts)| usable_bindings(texts, p));
    let mut taken: HashSet<Trigger> = others.filter(app_wide).map(|b| b.trigger.effective(p)).collect();
    taken.extend(
        defaults
            .iter()
            .filter(|(id, _)| !replaced.contains(*id) && !moved.contains_key(id.as_str()))
            .flat_map(|(_, own)| own.iter().map(|b| b.trigger.effective(p))),
    );
    // The entries of app commands, each as its shortcuts and the texts the keymap drops.
    let entries: HashMap<String, (Vec<String>, Vec<String>)> = read_entries(overrides)
        .filter(|(command, _)| replaced.contains(&command.key()))
        .map(|(command, texts)| {
            let usable = |text: &String| usable_bindings(std::slice::from_ref(text), p).next().is_some();
            (command.key(), texts.iter().cloned().partition(usable))
        })
        .collect();
    let own_defaults = |id: &str| if edits.contains(id) && !replaced.contains(id) { defaults.get(id).copied().unwrap_or_default() } else { &[] };
    // An entry holds a limited number of shortcuts, the app command's own first. Those of its copies are reserved only as
    // far as they have room beside all of these.
    let room = |id: &str| {
        let own = entries.get(id).map_or_else(|| own_defaults(id).len(), |(usable, _)| usable.len());
        craft::keymap::MAX_BINDINGS.saturating_sub(own)
    };
    let (reserved, mut seen) = loop {
        let mut seen = HashSet::new();
        let reserved: BTreeMap<_, Vec<_>> = copies
            .iter()
            .filter_map(|(id, _, _)| Some((*id, moved.get(id)?)))
            .map(|(id, bindings)| {
                let own = entries.get(id).into_iter().flat_map(|(usable, _)| usable.iter().filter_map(|text| Binding::parse(text).ok()));
                let own: HashSet<_> = own.collect();
                let kept = bindings
                    .iter()
                    .filter(|b| (b.scope.is_some() || !taken.contains(&b.trigger.effective(p))) && !own.contains(*b))
                    .filter(|b| seen.insert(binding_key(b)))
                    .take(room(id))
                    .cloned()
                    .collect();
                (id, kept)
            })
            .collect();
        // A command left with none of its copy's shortcuts keeps its defaults, which can take one from another copy.
        let Some(id) = reserved.iter().find_map(|(id, bindings)| bindings.iter().all(|b| !adds(id, b)).then_some(*id)) else {
            break (reserved, seen);
        };
        moved.remove(id);
        if !replaced.contains(id) {
            taken.extend(defaults.get(id).into_iter().flat_map(|own| own.iter().map(|b| b.trigger.effective(p))));
        }
    };
    taken.extend(seen.iter().filter(|(scope, _)| scope.is_none()).map(|(_, trigger)| *trigger));
    for (id, bindings) in moved {
        let (mut texts, dropped) = entries.get(id).cloned().unwrap_or_default();
        let own: HashSet<Binding> = texts.iter().filter_map(|text| Binding::parse(text).ok()).collect();
        texts.extend(own_defaults(id).iter().filter(|b| taken.insert(b.trigger.effective(p))).map(Binding::to_string));
        texts.extend(reserved[id].iter().map(Binding::to_string));
        for b in &bindings {
            if texts.len() >= craft::keymap::MAX_BINDINGS {
                break;
            }
            // A shortcut that is not reserved joins the others when no command has it.
            let key = binding_key(b);
            if !own.contains(b) && (b.scope.is_some() || !taken.contains(&key.1)) && seen.insert(key) {
                taken.extend(b.scope.is_none().then(|| b.trigger.effective(p)));
                texts.push(b.to_string());
            }
        }
        texts.extend(dropped);
        texts.truncate(craft::keymap::MAX_BINDINGS);
        let _ = overrides.insert(id, texts);
    }
    true
}

/// Removes whole-path script entries and moves their shortcuts to the script's row if that row has
/// no entry. Returns whether any whole-path entries were removed.
pub(crate) fn move_script_paths(overrides: &mut Overrides) -> bool {
    let saved: Vec<_> = overrides.iter().filter_map(|(key, _)| Some((key.to_string(), crate::scripts_menu::key_of_saved_path(key)?))).collect();
    if saved.is_empty() {
        return false;
    }
    // Parsing the keys gives the same command key for every spelling of a row.
    let mut commands: HashSet<_> = overrides.iter().filter_map(|(key, _)| CommandRef::parse_key(key).map(|command| command.key())).collect();
    for (key, row) in saved {
        if let Some(texts) = overrides.remove(&key)
            && commands.insert(row.clone())
        {
            let _ = overrides.insert(row, texts);
        }
    }
    true
}

/// [`clean_saved_sets`] when a set has a shortcut saved for a script by its whole path, which [`move_script_paths`]
/// finds once the Scripts folder is known: after the settings load.
pub(crate) fn clean_script_paths(sets: &mut Profiles) {
    let has_path = |set: &Overrides| set.iter().any(|(key, _)| crate::scripts_menu::key_of_saved_path(key).is_some());
    if sets.sets().values().any(has_path) {
        clean_saved_sets(sets);
    }
}

/// [`drop_clicks`], [`move_type_copies`] and [`move_script_paths`] for every user set in `sets`, as the settings load
/// and after an import, so the set in use, the Keyboard Shortcuts dialog and `shortcuts.export` read the
/// same bindings. The set in use stays in use.
pub(crate) fn clean_saved_sets(sets: &mut Profiles) {
    // Built-in names first, so each name below is one `save_as` stores.
    sets.reconcile(&BUILTINS);
    let cleaned: Vec<(String, Overrides)> = sets
        .sets()
        .iter()
        .filter_map(|(name, overrides)| {
            let mut overrides = overrides.clone();
            let platform = crate::keymap::platform();
            // The mouse buttons first: a command that had only one keeps its defaults, as with other shortcuts that the
            // keymap drops, and no copy takes them.
            let clicks = drop_clicks(&mut overrides, platform);
            let copies = move_type_copies(&mut overrides, platform);
            let scripts = move_script_paths(&mut overrides);
            (copies || clicks || scripts).then(|| (name.clone(), overrides))
        })
        .collect();
    if cleaned.is_empty() {
        return;
    }
    let active = sets.active_name(&BUILTINS).to_string();
    for (name, overrides) in cleaned {
        // `save_as` replaces the stored set of that name and makes it the set in use.
        let _ = sets.save_as(&name, overrides, &BUILTINS);
    }
    let _ = sets.select(&active, &BUILTINS);
}

/// A chord in VectorCraft's spelling.
pub(crate) fn parse_chord(text: &str) -> Result<craft::keymap::Chord, String> {
    stored::parse_vc(text).ok_or_else(|| format!("can't parse shortcut `{text}`"))
}

/// A shortcut in VectorCraft's spelling: a chord `X`, a double press `X X` or a hold `Hold X` (kb.C13b).
fn parse_trigger(text: &str) -> Result<Trigger, String> {
    let text = text.trim();
    if let Some(chord) = text.strip_prefix("Hold ") {
        return Ok(Trigger::hold(parse_chord(chord)?));
    }
    match text.split_once(' ') {
        Some((first, second)) if first == second.trim() => Ok(Trigger::double(parse_chord(first)?)),
        _ => Ok(Trigger::single(parse_chord(text)?)),
    }
}

/// Entry `key`'s shortcut and hold shortcut in `keymap`, in the crate's spelling.
fn row_bindings(keymap: &Keymap, key: &str) -> (Option<String>, Option<String>) {
    let command = command_of(key);
    // A command the window's keymap takes from its next frame (a plug-in installed now) has what its set gives it.
    let bindings = match keymap.bindable(&command) {
        Some(_) => keymap.bindings(&command),
        None => keymap.overrides().get(&stored_key(key)).unwrap_or_default().iter().filter_map(|text| Binding::parse(text).ok()).collect(),
    };
    binding_texts(&bindings)
}

fn binding_texts(bindings: &[Binding]) -> (Option<String>, Option<String>) {
    let shortcut = bindings.iter().find(|b| !b.trigger.is_hold()).map(|b| b.trigger.to_string());
    let hold = bindings.iter().find(|b| b.trigger.is_hold()).and_then(|b| b.trigger.chord()).map(|chord| chord.to_string());
    (shortcut, hold)
}

/// Why the keymap refused a binding, naming the entries that hold it as the dialog names them.
fn refusal(e: AssignError, keymap: &Keymap) -> String {
    let p = keymap.platform();
    match e {
        AssignError::Taken(holders) => {
            let names: Vec<String> = holders
                .iter()
                .map(|h| {
                    let k = entry_key(&h.command);
                    entry(&k).map_or(k, |e| english_name(&e))
                })
                .collect();
            let trigger = holders.first().map(|h| h.binding.trigger.display(p)).unwrap_or_default();
            format!("{trigger} is already used by {}", names.join(", "))
        }
        AssignError::Reserved(t) => format!("{} is reserved by the system", t.display(p)),
        e => e.to_string(),
    }
}

/// `shortcuts.set {id, shortcut?, hold?, force?}`: gives entry `id` a shortcut (null: its default;
/// empty: none) and a hold shortcut (null or empty: none). Without `hold`, a missing `shortcut`
/// removes the shortcut, as it always has; with `hold` alone, the shortcut is left as it is. Both
/// are checked before either is kept.
fn set(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let key = text_param(p, "id")?.unwrap_or_default();
    let shortcut = text_param(p, "shortcut")?;
    let force = menus::opt_bool(p, "force")?.unwrap_or(false);
    let hold = text_param(p, "hold")?;
    dialog_closed(app)?;
    let mut keymap = editing_keymap(app)?;
    let command = command_of(&key);
    let def = keymap.bindable(&command).cloned().ok_or_else(|| format!("unknown tool or command `{key}`"))?;
    let (mut singles, mut holds): (Vec<Binding>, Vec<Binding>) = keymap.bindings(&command).into_iter().partition(|b| !b.trigger.is_hold());
    let has_hold = p.get("hold").is_some();
    let sets_shortcut = p.get("shortcut").is_some() || !has_hold;
    if sets_shortcut {
        singles = match (p.get("shortcut"), shortcut.as_deref()) {
            (Some(Value::Null), _) => keymap.default_bindings(&command).into_iter().filter(|b| !b.trigger.is_hold()).collect(),
            (_, None | Some("")) => vec![],
            (_, Some(text)) => vec![Binding::new(parse_trigger(text)?)],
        };
    }
    if has_hold {
        holds = match hold.as_deref() {
            None | Some("") => vec![],
            Some(text) => vec![Binding::new(Trigger::hold(parse_chord(text)?))],
        };
    }
    // An entry the editor lists only with a shortcut takes a hold shortcut only with one.
    if singles.is_empty() && needs_a_value(&key) {
        if hold.as_deref().is_some_and(|h| !h.is_empty()) {
            return Err(format!("`{key}` needs a shortcut before it can have a hold shortcut"));
        }
        holds.clear();
    }
    for b in singles.iter().chain(&holds) {
        accept(&def, b)?;
    }
    let policy = if force { Policy::Steal } else { Policy::Refuse };
    let bindings: Vec<Binding> = singles.into_iter().chain(holds).collect();
    let done = match keymap.set_bindings(&command, bindings.clone(), policy) {
        // An action's function key is the action's own option, not a binding to take: the command
        // gets the chord beside it, and the action's key keeps priority.
        Err(AssignError::Taken(holders)) if holders.iter().all(|h| h.command.id == crate::panels::actions::PLAY_ACTION) => {
            keymap.set_bindings(&command, bindings, Policy::Keep)
        }
        r => r,
    }
    .map_err(|e| refusal(e, &keymap))?;
    let mut removed: Vec<String> = vec![];
    for h in &done.taken_from {
        let k = entry_key(&h.command);
        if !removed.contains(&k) {
            removed.push(k);
        }
    }
    // The type editor's own commands (Commit on Cmd+Enter) give up a chord the user binds, as production's editor let
    // any bound command run instead. A call that sets a hold shortcut alone binds no chord.
    let bound = if sets_shortcut { keymap.bindings(&command) } else { vec![] };
    for (b, chord) in bound.into_iter().filter_map(|b| b.trigger.single_chord().map(|chord| (b, chord))) {
        for editor in keymap.holders(&chord).into_iter().filter(|h| *h != command && TypeEditorCommand::from_ref(h).is_some()) {
            let k = entry_key(&editor);
            if keymap.remove(&editor, &b) && !removed.contains(&k) {
                removed.push(k);
            }
        }
    }
    // An entry listed only with a shortcut loses its hold shortcut with its last shortcut.
    for k in &removed {
        let other = command_of(k);
        if needs_a_value(k) && keymap.bindings(&other).iter().all(|b| b.trigger.is_hold()) && !keymap.clear(&other) {
            return Err(AssignError::Full.to_string());
        }
    }
    give_back_function_keys(&mut keymap);
    keep(app, &keymap)?;
    let (shortcut, hold) = row_bindings(&keymap, &key);
    Ok(json!({"id": key, "shortcut": shortcut, "hold": hold, "removedFrom": removed}))
}

/// Off macOS, Cut, Copy and Paste keep only their primary shortcut while another command has their
/// function key ([`stored::legacy`] pins them so); each takes its key back, with its defaults, once
/// no other command has it.
fn give_back_function_keys(keymap: &mut Keymap) {
    if keymap.platform().is_mac() {
        return;
    }
    for (edit, primary, alias) in crate::keymap::EDIT_FUNCTION_KEYS {
        let (Ok(primary), Ok(alias)) = (parse_chord(primary), parse_chord(alias)) else { continue };
        let command = command_of(edit);
        let pinned = keymap.overrides().get(&stored_key(edit)).is_some_and(|texts| {
            let primary = Binding::new(primary);
            matches!(texts, [text] if Binding::parse(text).is_ok_and(|b| b == primary))
        });
        // A component's own F2 (a preset row's Rename) acts only where that component has the keys.
        let app_holder = |c: &craft::keymap::CommandRef| keymap.bindable(c).is_none_or(|d| d.scope.is_app());
        if pinned && keymap.holders(&alias).iter().filter(|c| app_holder(c)).all(|c| *c == command) {
            keymap.reset(&command);
        }
    }
}

/// `shortcuts.list {query?}`: the entries the editor lists, with their shortcuts.
fn list(app: &VectorcraftApp, p: &Value) -> Result<Value, String> {
    let q = text_param(p, "query")?.unwrap_or_default().to_lowercase();
    let keymap = editing_keymap(app)?;
    let plays = crate::panels::actions::function_keys(&app.ui.actions);
    let platform = keymap.platform();
    let copies = crate::type_editing::app_keys(keymap.catalog(), keymap.overrides());
    let outside_actions = menus::model::edit_keys_outside_actions(&plays, platform);
    let shown = menus::model::shown_framework_edits((keymap.catalog(), keymap.overrides()), &copies, platform, outside_actions);
    // The keymap reads another spelling of a command's key (`cut.export {}`) as the command too.
    let given: HashSet<String> =
        keymap.overrides().iter().filter_map(|(key, _)| craft::keymap::CommandRef::parse_key(key)).map(|command| command.key()).collect();
    let snapshot = snapshot();
    let rows = snapshot
        .entries
        .iter()
        .filter(|e| listed(&keymap, e))
        .filter(|e| q.is_empty() || e.label.to_lowercase().contains(&q) || e.key.to_lowercase().contains(&q))
        .map(|e| {
            let (shortcut, hold) = framework_edit(&e.key)
                .and_then(|id| shown.get(id))
                .map_or_else(|| row_bindings(&keymap, &e.key), |keys| binding_texts(keys));
            let key = stored_key(&e.key);
            let overridden = keymap.overrides().get(&key).is_some() || given.contains(&key);
            json!({"id": e.key, "label": e.label, "group": e.group, "shortcut": shortcut, "hold": hold, "default": default_of(&e.key), "overridden": overridden})
        })
        .collect();
    Ok(Value::Array(rows))
}

/// `shortcuts.conflicts`: each shortcut more than one entry has, hold shortcuts as `Hold X`.
fn conflicts(app: &VectorcraftApp) -> Result<Value, String> {
    let keymap = editing_keymap(app)?;
    let mut by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    // Cmd+Shift+= is deliberately shared: Superscript runs it with type selected, Zoom In otherwise. Only that one
    // chord is exempt, and only when both commands have it among their defaults.
    let shifted = stored::parse_vc("Cmd+Shift+=").map(|chord| Trigger::single(chord).effective(keymap.platform()));
    let shared_zoom = |c: &craft::keymap::Conflict| {
        Some(c.chord) == shifted
            && matches!((c.a.0.id.as_str(), c.b.0.id.as_str()), ("type.superscript", "view.zoomIn") | ("view.zoomIn", "type.superscript"))
            && keymap.twins_in(c)
    };
    for c in keymap.conflicts().into_iter().filter(|c| c.kind == ConflictKind::Clash && !shared_zoom(c)) {
        let ids = by.entry(c.chord.to_string()).or_default();
        for k in [entry_key(&c.a.0), entry_key(&c.b.0)] {
            if !ids.contains(&k) {
                ids.push(k);
            }
        }
    }
    Ok(Value::Array(by.into_iter().map(|(c, k)| json!({"shortcut": c, "ids": k})).collect()))
}

/// Makes the set `name` the one in use.
fn select_set(app: &mut VectorcraftApp, name: &str) -> Result<Value, String> {
    dialog_closed(app)?;
    let previous = app.ui.shortcut_sets.active_name(&BUILTINS).to_owned();
    app.ui.shortcut_sets.select(name, &BUILTINS).map_err(|e| e.to_string())?;
    crate::workspaces::options::keep_selected_set(&mut app.ui, &previous);
    use_active_set(app);
    Ok(Value::Null)
}

/// `shortcuts.preset {name}`: selects a built-in shortcut set, for this workspace until Reset if it sets its own.
fn preset(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let name = text_param(p, "name")?;
    let Some(name) = name.as_deref().map(set_name).filter(|n| PRESETS.contains(n)) else {
        return Err(format!("unknown preset (one of {})", PRESETS.join(", ")));
    };
    select_set(app, name)
}

/// `shortcuts.export {path?}`: the set in use as craft-keymap JSON, written to `path` or a picked
/// file.
fn export(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let path = text_param(p, "path")?;
    let sets = &app.ui.shortcut_sets;
    let json = sets.export(sets.active_name(&BUILTINS), &BUILTINS).map_err(|e| e.to_string())?;
    let filters = file_asks::filters(&[("Shortcut sets", &["json"])]);
    let filename = crate::io::dated_settings_filename("VectorCraft Shortcuts", "json");
    crate::io::save::write_named_as(app, path, &filename, filters, json.into_bytes(), |_, path| Ok(json!({ "path": path })))
}

/// `shortcuts.exportText {path?, format?, pageSize?}`: the set in use as text, a shortcut sheet or
/// CSV. A given path is written as text unless `format` says otherwise; a save dialog offers every
/// format (text first) unless `format` names one, and its answer picks the format. With no file
/// dialog, writer or download, the file comes back: text under `text`, the sheet as base64 under
/// `pdf`.
fn export_text(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let path = text_param(p, "path")?;
    let format = text_param(p, "format")?
        .map(|f| {
            TextFormat::ALL
                .into_iter()
                .find(|t| t.name() == f)
                .ok_or_else(|| format!("`format` must be one of {}", TextFormat::ALL.map(TextFormat::name).join(", ")))
        })
        .transpose()?;
    let page = match text_param(p, "pageSize")? {
        None => default_sheet_page(app),
        Some(n) => PageSize::parse(&n).ok_or_else(|| format!("`pageSize` must be one of {}", PageSize::ALL.map(PageSize::name).join(", ")))?,
    };
    let keymap = current_keymap(app)?;
    let name = app.ui.shortcut_sets.active_name(&BUILTINS).to_string();
    if let Some(path) = path {
        return write_text_file(app, &keymap, &name, format.unwrap_or(TextFormat::Text), page, Some(path));
    }
    let shown = format.unwrap_or(TextFormat::Text);
    if !crate::io::is_web(app) {
        let asked = ask_text_file(app, format, (shown.file_name(), None), keymap.clone(), name.clone(), page);
        if !asked.is_null() {
            return Ok(asked);
        }
    }
    write_text_file(app, &keymap, &name, shown, page, None)
}

/// Export Text's save panel, suggesting `file` in `folder` (the last folder used when `None`) and
/// offering the file type `format` names, or every one. The answer is written as [`export_text`]
/// says; an answer in the document portal that would be written under another name opens the panel
/// again with that name in the answer's folder, for the picked format.
fn ask_text_file(
    app: &mut VectorcraftApp,
    format: Option<TextFormat>,
    (file, folder): (String, Option<std::path::PathBuf>),
    km: Keymap,
    set: String,
    page: PageSize,
) -> Value {
    let offered: Vec<TextFormat> = format.map_or_else(|| TextFormat::ALL.to_vec(), |f| vec![f]);
    let mut request = offered.iter().fold(PickRequest::save(SHORTCUT_SETS).file_name(file), |r, f| f.filter(r));
    if let Some(folder) = folder {
        request = request.directory(folder);
    }
    file_asks::ask(app, request, Owner::Free, move |app, picked| {
        let Picked::Saved { path, file_type } = picked else { return Err("cancelled".into()) };
        let answer = path.to_string_lossy().into_owned();
        let typed = file_type.and_then(|i| offered.get(i)).copied();
        let picked = format.unwrap_or_else(|| TextFormat::picked(&answer, typed.map(TextFormat::extension)));
        // The format that `format` names, or that the dialog reports as the type picked, gives
        // the name its extension. A file already at a path changed that way, which the dialog
        // did not check, is replaced only after asking.
        let path = if format.is_some() || typed.is_some() { TextFormat::with_extension(&answer, picked) } else { answer.clone() };
        if let Some(again) = crate::io::save::portal_ask_again(app, &answer, &path) {
            return Ok(ask_text_file(app, Some(picked), again, km, set, page));
        }
        let there = std::path::Path::new(&path).exists();
        crate::io::save::replaces_found(app, &answer, &path, there, move |app, path| {
            let write = move |app: &mut VectorcraftApp, path: &str| write_text_file(app, &km, &set, picked, page, Some(path.to_string()));
            crate::io::save::write_asking(app, path, write, |_, _, saved| Ok(saved))
        })
    })
}

/// Writes Export Text's file to `path`; with none, downloads it, or returns it.
fn write_text_file(
    app: &mut VectorcraftApp,
    keymap: &Keymap,
    name: &str,
    format: TextFormat,
    page: PageSize,
    path: Option<String>,
) -> Result<Value, String> {
    let bytes = export_text_file(format, keymap, name, page)?;
    match path {
        Some(path) => {
            vectorcraft_engine::cmd::fileio::check_data_file(&app.session, &path)?;
            match app.services.write.as_mut() {
                Some(w) => w(&path, &bytes).map(|_| json!({"path": path})),
                None => Err("no file writer".into()),
            }
        }
        None => match app.services.download.as_mut() {
            Some(dl) => dl(&format.file_name(), &bytes).map(|()| Value::Null),
            None if format == TextFormat::Sheet => Ok(json!({"pdf": vectorcraft_svg::base64_encode(&bytes)})),
            None => Ok(json!({"text": String::from_utf8_lossy(&bytes)})),
        },
    }
}

/// `shortcuts.import {path? | data?}`: a set in craft-keymap JSON or in the form earlier versions
/// wrote becomes the set in use; a set another app saved as text opens its review.
fn import(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    dialog_closed(app)?;
    if let Some(v) = p.get("data") {
        return import_set(app, v);
    }
    match text_param(p, "path")? {
        Some(path) => with_set_at(app, &path, import_bytes),
        None => Ok(file_asks::ask(app, crate::dialogs::shortcut_import::open_request(), Owner::Free, |app, picked| {
            with_picked_set(app, picked, import_bytes)
        })),
    }
}

/// [`import`] of the file `name` holding `bytes`.
fn import_bytes(app: &mut VectorcraftApp, name: &str, bytes: &[u8]) -> Result<Value, String> {
    if crate::dialogs::shortcut_import::is_text_set(name, bytes) {
        return crate::dialogs::shortcut_import::open(app, name, bytes);
    }
    let v = shortcut_json(bytes)?;
    import_set(app, &v)
}

/// Refuses mouse buttons and checks While Held triggers in the normalized set, including converted legacy holds.
/// A set that does not read is left to its import.
fn validate_import_bindings(text: &str) -> Result<(), String> {
    let Ok(doc) = serde_json::from_str::<Value>(text) else { return Ok(()) };
    let Some(overrides) = doc.get("overrides").and_then(|v| Overrides::deserialize(v).ok()) else { return Ok(()) };
    if let Some((key, _)) = overrides.iter().find(|(_, texts)| texts.iter().any(|text| is_click_text(text))) {
        return Err(format!("{}: `{key}`", tl!("a shortcut can't be a mouse button")));
    }
    for (key, texts) in overrides.iter() {
        if CommandRef::parse_key(key).is_some_and(|command| command.id == switches::WHILE_HELD) {
            for binding in texts.iter().filter_map(|text| Binding::parse(text).ok()) {
                accept_held_trigger(binding.trigger)?;
            }
        }
    }
    Ok(())
}

/// [`import`] of the set `v`.
fn import_set(app: &mut VectorcraftApp, v: &Value) -> Result<Value, String> {
    let text = keymap_json(v)?;
    validate_import_bindings(&text)?;
    let name = app.ui.shortcut_sets.import(&text, &BUILTINS).map_err(|e| e.to_string())?;
    clean_saved_sets(&mut app.ui.shortcut_sets);
    let full = use_active_set(app);
    let mut out = json!({"set": name, "overrides": app.shortcut_overrides.len()});
    if let Some(full) = full {
        out["warning"] = json!(full);
    }
    Ok(out)
}

/// `shortcuts.*` UI commands. `None` = not ours.
pub fn run_command(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    Some(match id {
        "edit.keyboardShortcuts" => {
            if app.shortcuts_dialog.is_none() {
                open(app);
            }
            Ok(Value::Null)
        }
        "shortcuts.set" => set(app, p),
        "shortcuts.list" => list(app, p),
        "shortcuts.conflicts" => conflicts(app),
        "shortcuts.reset" => select_set(app, PRESETS[0]),
        "shortcuts.preset" => preset(app, p),
        "shortcuts.export" => export(app, p),
        "shortcuts.exportText" => export_text(app, p),
        "shortcuts.import" => import(app, p),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft::keymap::Scopes;

    include!("tests/support/shortcut_editor/tests.rs");

    thread_local! {
        /// Run by [`snapshot`] on this thread once, after it reads the plug-in revision and before
        /// it walks the menus.
        pub(super) static WHILE_WALKING: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
        pub(super) static OPACITY_PATTERN: std::cell::Cell<Option<(crate::i18n::Lang, &'static str)>> = const { std::cell::Cell::new(None) };
    }

    /// The keymap of the entries with `overrides`, on this platform.
    fn keymap_with(overrides: Overrides) -> Keymap {
        let p = crate::keymap::platform();
        Keymap::new(crate::keymap::catalog_defs(p, &snapshot()), Scopes::new(), p).with_overrides(overrides)
    }

    /// Overrides of entry keys, in VectorCraft's spelling.
    fn overrides(entries: Value) -> Overrides {
        stored::from_value(entries)
    }

    /// Deleting the set in use puts the shared set in use. Deleting the shared set next puts the default set in use
    /// and keeps the workspace's configured name.
    #[test]
    fn a_deleted_workspace_set_leaves_the_shared_one_in_use() {
        let bindings = overrides(json!({"object.group": "F8"}));
        let mut shared = "Shared".to_owned();
        let mut sets = Profiles::default();
        sets.save_as(&shared, bindings.clone(), &BUILTINS).unwrap();
        sets.save_as("Own", Overrides::new(), &BUILTINS).unwrap();
        let mut keymap = keymap_with(Overrides::new());
        let before = sets.names(&BUILTINS);
        sets.rename("Own", "Mine", &BUILTINS).unwrap();
        leave_deleted_set(&mut keymap, &mut sets, &mut shared, &before);
        assert_eq!((sets.active_name(&BUILTINS), keymap.overrides()), ("Mine", &Overrides::new()));
        sets.delete("Mine", &BUILTINS).unwrap();
        leave_deleted_set(&mut keymap, &mut sets, &mut shared, &before);
        assert_eq!((sets.active_name(&BUILTINS), keymap.overrides(), shared.as_str()), ("Shared", keymap_with(bindings).overrides(), "Shared"));
        let before = sets.names(&BUILTINS);
        sets.delete("Shared", &BUILTINS).unwrap();
        leave_deleted_set(&mut keymap, &mut sets, &mut shared, &before);
        assert_eq!((sets.active_name(&BUILTINS), shared.as_str()), (PRESETS[0], PRESETS[0]));
        assert_eq!(keymap.overrides(), sets.active_overrides(&BUILTINS));
        let mut ui = crate::UiState { shortcut_sets: sets, ..Default::default() };
        ui.workspace_options.shortcut_set = Some("Mine".to_owned());
        ui.shared_options.shortcut_set = Some(shared);
        assert_eq!(crate::workspaces::options::current(&ui).shortcut_set.as_deref(), Some("Mine"));
    }

    /// A valid set padded past the shared file limit must not become acceptable after JSON
    /// normalization. The real dialog's browser pick leaves its draft and saved preferences alone.
    #[test]
    fn the_shortcut_dialog_refuses_oversized_browser_json_before_normalization() {
        use std::cell::RefCell;
        use std::rc::Rc;

        use craft::ui::testing::{Fixture, Room};

        let (mut app, _) = app();
        open(&mut app);
        let prefs = serde_json::to_value(&app.session.prefs).unwrap();
        let overrides = app.shortcut_overrides.clone();
        let saved = app.ui.shortcut_sets.clone();
        let app = Rc::new(RefCell::new(app));
        let shown = Rc::clone(&app);
        let mut fixture = Fixture::new(move |ui| show(&mut shown.borrow_mut(), ui));
        fixture.in_room(Room::Window);
        app.borrow_mut().ui_ctx = Some(fixture.ctx().clone());
        let picker = crate::tests::picks::scripted(&mut app.borrow_mut());
        fixture.settle();
        let import = fixture.by_label("Import…").expect("the shortcut dialog's Import button");
        fixture.click(&import).settle();
        assert_eq!(picker.requests().len(), 1);
        let mut large = imported_json();
        large.resize(craft::keymap::MAX_EXPORT_BYTES + 1, b' ');
        picker.answer_contents(&[("Studio.json", &large)]);
        crate::file_asks::poll(&mut app.borrow_mut());
        {
            let app = app.borrow();
            assert!(app.ui.status.contains("shortcut set file too large"), "{}", app.ui.status);
            let draft = app.shortcuts_dialog.as_ref().unwrap();
            assert!(draft.pending_import.is_none());
            assert_eq!(app.shortcut_overrides, overrides);
            assert_eq!(serde_json::to_value(&app.ui.shortcut_sets).unwrap(), serde_json::to_value(&saved).unwrap());
            assert_eq!(serde_json::to_value(&app.session.prefs).unwrap(), prefs);
        }
        fixture.settle();
        let import = fixture.by_label("Import…").unwrap();
        fixture.click(&import).settle();
        picker.answer_contents(&[("Studio.json", &imported_json())]);
        crate::file_asks::poll(&mut app.borrow_mut());
        assert!(app.borrow().shortcuts_dialog.as_ref().unwrap().pending_import.is_some(), "a small set still reaches the draft");
    }

    /// A plug-in installed while the menus are walked doesn't leave a snapshot under the revision
    /// read before the walk: the keymap built for that revision would then lack the plug-in's row.
    #[test]
    fn a_plugin_installed_while_the_menus_are_walked_gets_a_new_snapshot() {
        use vectorcraft_plugins::wat as tpl;
        let install = |id: &str| {
            let manifest = format!(r#"{{"id":"{id}","name":"{id}","version":"1","kind":"filter","params":{{}}}}"#);
            vectorcraft_plugins::registry::install_bytes(&wat::parse_str(tpl::returning(&manifest, r#"{"objects":[]}"#)).unwrap()).unwrap();
        };
        let (before, during) = ("test.ui.walk-before", "test.ui.walk-during");
        install(before);
        // Stores the snapshot of this revision, as another test thread may already have done.
        snapshot();
        WHILE_WALKING.set(Some(Box::new(move || {
            // Another caller builds the snapshot and catalog of the revision read before the walk.
            crate::keymap::catalog_defs(crate::keymap::platform(), &snapshot());
            install(during);
        })));
        let s = snapshot();
        let keys: Vec<&str> = s.entries.iter().map(|e| e.key.as_str()).collect();
        let catalog = crate::keymap::catalog_defs(crate::keymap::platform(), &s).len();
        vectorcraft_plugins::registry::remove(before);
        vectorcraft_plugins::registry::remove(during);
        assert!(keys.contains(&"plugin:test.ui.walk-during"), "the walk lists the plug-in");
        assert_eq!(catalog, s.entries.len(), "the catalog of the snapshot's revision has every entry");
    }

    /// A saved override that no chord can be (a modifier's own key) keeps the default; an empty
    /// one leaves the entry without a shortcut.
    #[test]
    fn saved_modifier_only_overrides_give_the_default_back() {
        // The Selection tool has a default key to give back; the Group Selection tool production's test used has none.
        let km = keymap_with(overrides(json!({"tool:selection": "Shift+ShiftLeft", "edit.preferences": ""})));
        let group = command_of("tool:selection");
        assert!(!km.default_bindings(&group).is_empty());
        assert_eq!(km.bindings(&group), km.default_bindings(&group));
        assert!(!km.problems().is_empty(), "the text that is no chord is reported");
        assert!(km.bindings(&command_of("edit.preferences")).is_empty());
    }

    /// A tool takes one key, alone or with Shift; other commands take any chord.
    #[test]
    fn tool_shortcuts_must_be_single_keys() {
        let p = crate::keymap::platform();
        let defs = crate::keymap::catalog_defs(p, &snapshot());
        let def = |key: &str| defs.iter().find(|d| d.command == command_of(key)).cloned().unwrap_or_else(|| panic!("no row {key}"));
        let accepts = |def: &CommandDef, text: &str| accept(def, &Binding::parse(text).unwrap()).is_ok();
        let (pen, prefs) = (def("tool:pen"), def("edit.preferences"));
        for text in ["Cmd+K", "Shift+Alt+K", "K K"] {
            assert!(!accepts(&pen, text), "{text}");
            assert!(accepts(&prefs, text), "{text}");
        }
        for text in ["K", "Shift+K"] {
            assert!(accepts(&pen, text), "{text}");
        }
    }

    /// A mouse button is no shortcut: the dialog refuses one for any entry, and `shortcuts.import`
    /// and the dialog's Import… refuse a set that binds one and keep the set in use.
    #[test]
    fn mouse_button_bindings_are_refused() {
        let p = crate::keymap::platform();
        let defs = crate::keymap::catalog_defs(p, &snapshot());
        let undo = defs.iter().find(|d| d.command == command_of("edit.undo")).cloned().unwrap_or_else(|| panic!("no row edit.undo"));
        assert!(accept(&undo, &Binding::parse("Shift+MMB").unwrap()).is_err());
        let (mut app, _ctx) = app();
        let sets = app.ui.shortcut_sets.clone();
        let file = json!({"format": JSON_FORMAT, "version": 1, "name": "Mouse", "overrides": {"edit.undo": "Shift+MMB"}});
        let error = app.run("shortcuts.import", json!({ "data": file })).unwrap_err();
        assert!(error.contains("edit.undo"), "{error}");
        assert_eq!(app.ui.shortcut_sets, sets);
        app.run("edit.keyboardShortcuts", json!({})).unwrap();
        let bytes = serde_json::to_vec(&file).unwrap();
        assert!(import_into_dialog(&mut app, "Mouse.json", &bytes).is_err(), "the dialog's Import… refuses it too");
        assert_eq!(app.shortcuts_dialog.as_ref().map(|open| open.pending_import.is_none()), Some(true));
    }

    #[test]
    fn import_refuses_hold_and_double_press_bindings_for_while_held_rows() {
        let row = CommandRef::with_params(switches::WHILE_HELD, json!({"command": "view.smartGuides"})).key();
        let row = row.as_str();
        let files = [
            json!({"format": JSON_FORMAT, "version": 1, "name": "Held", "overrides": {(row): "Hold F"}}),
            json!({"format": JSON_FORMAT, "version": 1, "name": "Held", "overrides": {(row): "F F"}}),
            json!({"format": "vectorcraft-shortcuts", "version": 1, "set": "Held", "overrides": {}, "holds": {(row): "F"}}),
        ];
        let message = "this row already acts while its key is held: give it an ordinary shortcut";
        for file in files {
            let (mut app, _ctx) = app();
            let sets = app.ui.shortcut_sets.clone();
            assert_eq!(app.run("shortcuts.import", json!({"data": file})).unwrap_err(), message);
            assert_eq!(app.ui.shortcut_sets, sets);

            app.run("edit.keyboardShortcuts", json!({})).unwrap();
            let bytes = serde_json::to_vec(&file).unwrap();
            assert_eq!(import_into_dialog(&mut app, "Held.json", &bytes).unwrap_err(), message);
            assert_eq!(app.shortcuts_dialog.as_ref().map(|open| open.pending_import.is_none()), Some(true));
        }
    }

    /// A saved set that already binds a mouse button loses that binding when it is used: an entry
    /// with only mouse buttons goes, so its command keeps its defaults, and other texts stay.
    #[test]
    fn a_saved_set_s_mouse_button_bindings_are_dropped_when_it_is_used() {
        let (mut app, _ctx) = app();
        let mut overrides = Overrides::new();
        assert!(overrides.insert(stored_key("edit.undo"), vec!["Shift+MMB".to_string()]));
        assert!(overrides.insert(stored_key("edit.redo"), vec!["Shift+MMB".to_string(), "F5".to_string()]));
        let name = app.ui.shortcut_sets.save_as("Mouse", overrides, &BUILTINS).unwrap();
        app.ui.shortcut_sets.select(&name, &BUILTINS).unwrap();
        use_active_set(&mut app);
        assert_eq!(app.shortcut_overrides.get(&stored_key("edit.undo")), None);
        assert_eq!(app.shortcut_overrides.get(&stored_key("edit.redo")), Some(&["F5".to_string()][..]));
    }

    /// Underline has one row in Keyboard Shortcuts and one line in the text file: the Type tool's copy of it, which
    /// follows its shortcut, has none, and `shortcuts.set` refuses the copy's id. The tool's own Commit Text has both.
    #[test]
    fn the_type_tools_copy_of_an_app_command_has_no_row() {
        let (mut app, ctx) = app();
        let chord = "Cmd+Alt+Shift+F10";
        app.run("shortcuts.set", json!({"id": "type.underline", "shortcut": chord})).unwrap();
        // The window's keymap gives the copy the new chord.
        crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
        crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
        let keymap = current_keymap(&app).unwrap();
        let text = text_list(&keymap, "Studio");
        let shown = parse_chord(chord).unwrap().display(crate::keymap::platform());
        assert_eq!(text.matches(&shown).count(), 1, "{text}");
        let commit = format!("Commit Text\t{}", Binding::parse("Cmd+Enter").unwrap().trigger.display(crate::keymap::platform()));
        assert!(text.lines().any(|line| line == commit), "{commit:?} is no line of {text}");
        let refused = app.run("shortcuts.set", json!({"id": "typeEditor.underline", "shortcut": "Cmd+Alt+Shift+F9"}));
        assert_eq!(refused, Err("unknown tool or command `typeEditor.underline`".to_string()));

        open(&mut app);
        dialog_pass(&mut app, &ctx);
        let keymap = app.shortcuts_dialog.as_ref().and_then(|dialog| dialog.keymap.as_ref()).expect("the dialog's keymap");
        assert!(keymap.bindable(&command_of("typeEditor.underline")).is_none());
        assert!(keymap.bindable(&command_of("typeEditor.commit")).is_some());
        assert_eq!(shown_bindings(keymap, "type.underline"), shown);
    }

    /// Select All and Clear have one row each in Keyboard Shortcuts: the framework's copies, which have their shortcuts
    /// in the window's keymap, have none. `shortcuts.set` refuses a copy's id, and a command and its copy are no conflict.
    #[test]
    fn the_frameworks_copy_of_an_app_command_has_no_row() {
        let (mut app, ctx) = app();
        app.run("shortcuts.set", json!({"id": "select.all", "shortcut": "Cmd+Alt+Shift+F10"})).unwrap();
        for _ in 0..2 {
            crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
        }
        let window = craft::ui::runtime::commands::keymap(&ctx).expect("the window's keymap");
        assert_eq!(app.run("shortcuts.conflicts", json!({})).unwrap(), json!([]));
        for (copy, _) in crate::shortcuts::FRAMEWORK_EDITS {
            let refused = app.run("shortcuts.set", json!({"id": copy, "shortcut": "Cmd+Alt+Shift+F9"}));
            assert_eq!(refused, Err(format!("unknown tool or command `{copy}`")));
        }
        open(&mut app);
        dialog_pass(&mut app, &ctx);
        let dialog = app.shortcuts_dialog.as_ref().and_then(|dialog| dialog.keymap.as_ref()).expect("the dialog's keymap");
        for (copy, id) in crate::shortcuts::FRAMEWORK_EDITS {
            let (copied, command) = (CommandRef::new(copy), CommandRef::new(id));
            let keys = window.bindings(&command);
            assert!(!keys.is_empty(), "{id} has a shortcut");
            assert_eq!(window.bindings(&copied), keys, "{copy}");
            assert!(dialog.bindable(&copied).is_none(), "{copy}");
            assert_eq!(dialog.bindings(&command), keys, "{id}");
        }
    }

    /// The shortcut of Select All or Clear is taken for every other command: `shortcuts.set` refuses it, and with `force`
    /// takes it away from the command. `shortcuts.conflicts` lists the shortcut when a set gives it to both.
    #[test]
    fn a_shortcut_of_select_all_or_clear_is_a_conflict_for_another_command() {
        let (key, other) = ("Cmd+Alt+Shift+F10", "type.underline");
        for (_, id) in crate::shortcuts::FRAMEWORK_EDITS {
            let (mut app, _) = app();
            app.run("shortcuts.set", json!({"id": id, "shortcut": key})).unwrap();
            assert!(app.run("shortcuts.set", json!({"id": other, "shortcut": key})).is_err(), "{id} has the shortcut");
            let given = app.run("shortcuts.set", json!({"id": other, "shortcut": key, "force": true})).unwrap();
            assert_eq!(given["removedFrom"], json!([id]));

            let mut both = Overrides::new();
            for id in [id, other] {
                assert!(both.insert(stored_key(id), vec![spelled(key)]));
            }
            let name = app.ui.shortcut_sets.save_as("Both", both, &BUILTINS).unwrap();
            app.ui.shortcut_sets.select(&name, &BUILTINS).unwrap();
            use_active_set(&mut app);
            let conflicts = app.run("shortcuts.conflicts", json!({})).unwrap();
            let clash = |row: &Value| row["ids"].as_array().is_some_and(|ids| ids.contains(&json!(id)) && ids.contains(&json!(other)));
            assert!(conflicts.as_array().unwrap().iter().any(clash), "{id}: {conflicts}");
        }
    }

    /// The default shortcuts of app command `id` and then `more`, as texts of a set.
    fn with_defaults(id: &str, more: &[String]) -> Vec<String> {
        let defs = crate::keymap::catalog_defs(crate::keymap::platform(), &snapshot());
        let command = command_of(id);
        let own = defs.iter().find(|d| d.scope.is_app() && d.command == command).unwrap();
        own.defaults.iter().map(Binding::to_string).chain(more.iter().cloned()).collect()
    }

    /// A set saved by an earlier version can hold shortcuts for the framework's copy of Select All or Clear, which had a
    /// row beside the command's own. They join the command's: its entry in the set, or else its defaults. A copy that adds
    /// none to them leaves the command as it is, since the command's own row ran it too.
    #[test]
    fn a_saved_shortcut_of_a_framework_copy_goes_to_its_app_command() {
        let (f10, f11) = ("Cmd+Alt+Shift+F10", "Cmd+Alt+Shift+F11");
        let set = moved(&[("edit.select_all", &[f10]), ("edit.delete", &[])]);
        assert_eq!(set.iter().collect::<Vec<_>>(), [("select.all", with_defaults("select.all", &[spelled(f10)]).as_slice())]);
        assert!(with_defaults("edit.clear", &[]).len() > 1);
        let set = moved(&[("edit.delete", &["Backspace"])]);
        assert!(set.iter().next().is_none(), "one of the defaults");
        let set = moved(&[("edit.delete", &["Backspace", f10]), ("edit.clear", &[f11, f10])]);
        let kept = [f11, f10, "Backspace"].map(spelled);
        assert_eq!(set.iter().collect::<Vec<_>>(), [("edit.clear", &kept[..])], "the command's own row had no Backspace");
        for copied in ["Backspace", f10] {
            let set = moved(&[("edit.delete", &[copied]), ("edit.clear", &[])]);
            assert_eq!(set.iter().collect::<Vec<_>>(), [("edit.clear", &[spelled(copied)][..])], "the command's own row had none");
        }
        let mut set = Overrides::new();
        assert!(set.insert("edit.delete", vec![spelled(f10)]) && set.insert("edit.clear", vec!["no shortcut".to_string()]));
        assert!(move_type_copies(&mut set, crate::keymap::platform()));
        assert_eq!(set.get("edit.clear"), Some(with_defaults("edit.clear", &[spelled(f10)]).as_slice()), "an entry without a shortcut");
    }

    /// A full entry of the app command makes room for a shortcut of the framework's copy only with a text that is no
    /// shortcut. A shortcut without room stays with the command that has it as a default.
    #[test]
    fn a_framework_copys_shortcuts_join_an_entry_as_far_as_it_has_room() {
        let custom: Vec<String> = (1..=craft::keymap::MAX_BINDINGS).map(|i| spelled(&format!("Cmd+Alt+Shift+F{i}"))).collect();
        let (one, last) = (&custom[..1], &custom[custom.len() - 1..]);
        let moved = |entries: &[(&str, &[String])]| {
            let mut set = Overrides::new();
            for (key, texts) in entries {
                assert!(set.insert(*key, texts.to_vec()), "{key}");
            }
            assert!(move_type_copies(&mut set, crate::keymap::platform()));
            set
        };

        let words: Vec<String> = (1..custom.len()).map(|i| format!("no shortcut {i}")).collect();
        let set = moved(&[("edit.delete", last), ("edit.clear", &[&words[..1], one, &words[1..]].concat())]);
        assert_eq!(set.get("edit.clear"), Some([one, last, &words[..words.len() - 1]].concat().as_slice()));

        let all = with_defaults("select.all", &[]);
        let more = [spelled("Cmd+Alt+Shift+F17")];
        let set = moved(&[("edit.delete", &all[..1]), ("edit.clear", &custom), ("edit.select_all", &more)]);
        assert_eq!(set.get("edit.clear"), Some(custom.as_slice()));
        assert_eq!(set.get("select.all"), Some(with_defaults("select.all", &more).as_slice()));

        // Clear takes the default of Select All, which leaves room for one more shortcut there.
        let set = moved(&[("edit.delete", &all[..1]), ("edit.select_all", &custom)]);
        assert_eq!(set.get("edit.clear"), Some(with_defaults("edit.clear", &all[..1]).as_slice()));
        assert_eq!(set.get("select.all"), Some([&all[1..], &custom[..=custom.len() - all.len()]].concat().as_slice()));
    }

    /// The first copy keeps a shared shortcut only when its app command has room.
    #[test]
    fn a_full_clear_entry_leaves_a_shared_copy_shortcut_for_select_all() {
        let clear: Vec<String> = (1..=craft::keymap::MAX_BINDINGS).map(|i| spelled(&format!("Cmd+Alt+Shift+F{i}"))).collect();
        let shared = [spelled("Cmd+Alt+Shift+F17")];
        for room in [0, 1] {
            let own = &clear[..clear.len() - room];
            let mut set = Overrides::new();
            assert!(set.insert("edit.clear", own.to_vec()));
            assert!(set.insert("edit.delete", shared.to_vec()));
            assert!(set.insert("edit.select_all", shared.to_vec()));
            assert!(move_type_copies(&mut set, crate::keymap::platform()));
            let clear_keys = [own, &shared[..room]].concat();
            assert_eq!(set.get("edit.clear"), Some(clear_keys.as_slice()));
            let all = with_defaults("select.all", &shared);
            assert_eq!(set.get("select.all"), (room == 0).then_some(all.as_slice()));
        }
    }

    /// A shortcut saved for the framework's Delete in one context goes to Clear for that context only, beside one for the
    /// whole app, and also when another command has the same shortcut for the whole app.
    #[test]
    fn saved_framework_shortcuts_keep_their_binding_scopes() {
        let scoped = "canvasView: Backspace";
        let global = "Cmd+Alt+Shift+F10";
        let scoped_text = Binding::parse(scoped).unwrap().to_string();
        let move_delete = |texts: &[&str], other| {
            let mut set = Overrides::new();
            assert!(set.insert("edit.delete", texts.iter().map(ToString::to_string).collect()));
            if let Some(key) = other {
                assert!(set.insert(key, vec![spelled("Backspace")]));
            }
            assert!(move_type_copies(&mut set, crate::keymap::platform()));
            set
        };
        let set = move_delete(&[scoped, global], None);
        assert_eq!(set.get("edit.clear"), Some(with_defaults("edit.clear", &[scoped_text.clone(), spelled(global)]).as_slice()));

        let set = move_delete(&[scoped], None);
        let beside_defaults = with_defaults("edit.clear", &[scoped_text]);
        assert_eq!(set.get("edit.clear"), Some(beside_defaults.as_slice()));

        // Backspace for the whole app is another command's.
        let without: Vec<String> = beside_defaults.into_iter().filter(|text| *text != spelled("Backspace")).collect();
        let set = move_delete(&[scoped], Some("edit.undo"));
        assert_eq!(set.get("edit.clear"), Some(without.as_slice()));
        assert_eq!(set.get("edit.undo"), Some(&[spelled("Backspace")][..]));

        let set = move_delete(&[scoped], Some("edit.select_all"));
        assert_eq!(set.get("edit.clear"), Some(without.as_slice()));
        assert_eq!(set.get("select.all"), Some(with_defaults("select.all", &[spelled("Backspace")]).as_slice()));
    }

    /// Framework edit holds keep their scope and available defaults, and Type tool copies drop holds.
    #[test]
    fn saved_framework_hold_shortcuts_move_to_the_app_commands() {
        let p = crate::keymap::platform();
        let defs = crate::keymap::catalog_defs(p, &snapshot());
        let migrate = |entries: &[(&str, &[&str])]| {
            let mut set = Overrides::new();
            for (key, texts) in entries {
                assert!(set.insert(*key, texts.iter().map(ToString::to_string).collect()));
            }
            assert!(move_type_copies(&mut set, p));
            set
        };
        let trigger = Trigger::hold(parse_chord("Q").unwrap());
        let scoped = Binding::in_scope(trigger, Scope::new("canvasView").unwrap()).to_string();
        let hold = Binding::new(trigger).to_string();
        let chord = Binding::parse("Cmd+Alt+Shift+F10").unwrap().to_string();
        let clear = command_of("edit.clear");
        let clear = defs.iter().find(|d| d.scope.is_app() && d.command == clear).unwrap();
        let clear_with = |hold: &String| with_defaults("edit.clear", std::slice::from_ref(hold));

        let type_hold = Binding::new(Trigger::hold(parse_chord("U").unwrap())).to_string();
        let set = migrate(&[("edit.select_all", &[&chord, &hold]), ("typeEditor.underline", &[&type_hold])]);
        assert_eq!(set.iter().collect::<Vec<_>>(), [("select.all", with_defaults("select.all", &[chord, hold.clone()]).as_slice())]);

        let set = migrate(&[("edit.delete", &[&hold]), ("edit.select_all", &[&hold])]);
        assert_eq!(set.iter().collect::<Vec<_>>(), [("edit.clear", clear_with(&hold).as_slice())]);

        let set = migrate(&[("edit.delete", &[&hold]), ("edit.undo", &[&hold])]);
        assert_eq!(set.iter().collect::<Vec<_>>(), [("edit.undo", std::slice::from_ref(&hold))]);

        let set = migrate(&[("edit.delete", &[&scoped]), ("edit.undo", &[&hold])]);
        assert_eq!(set.get("edit.clear"), Some(clear_with(&scoped).as_slice()));

        let taken = &clear.defaults[0].to_string();
        let set = migrate(&[("edit.delete", &[&hold]), ("edit.undo", &[taken])]);
        let expected: Vec<_> = clear.defaults.iter().skip(1).map(Binding::to_string).chain(std::iter::once(hold)).collect();
        assert_eq!(set.get("edit.clear"), Some(expected.as_slice()));
    }

    /// A set saved by an earlier version can hold a shortcut for the Type tool's copy of Underline, which no row could
    /// clear: loading the settings and both imports leave it out of the set, and the set's other shortcuts stay.
    #[test]
    fn a_saved_shortcut_of_a_type_tool_copy_leaves_the_set() {
        let keys = |set: &Overrides| (set.get("typeEditor.underline").is_some(), set.get("edit.undo").map(<[String]>::to_vec));
        let want = (false, Some(vec!["F5".to_string()]));
        let mut saved = Overrides::new();
        assert!(saved.insert("typeEditor.underline", vec![]));
        assert!(saved.insert("edit.undo", vec!["F5".to_string()]));
        let mut ui = crate::state::UiState::default();
        ui.shortcut_sets.save_as("Studio", saved.clone(), &BUILTINS).unwrap();
        assert_eq!(keys(ui.sanitized().shortcut_sets.active_overrides(&BUILTINS)), want, "loading the settings");

        let mut sets = Profiles::default();
        let name = sets.save_as("Studio", saved, &BUILTINS).unwrap();
        let file = sets.export(&name, &BUILTINS).unwrap();
        let (mut app, ctx) = app();
        app.run("shortcuts.import", json!({"data": serde_json::from_str::<Value>(&file).unwrap()})).unwrap();
        assert_eq!(keys(app.ui.shortcut_sets.active_overrides(&BUILTINS)), want, "shortcuts.import");

        app.run("shortcuts.reset", json!({})).unwrap();
        open(&mut app);
        dialog_pass(&mut app, &ctx);
        import_into_dialog(&mut app, "Studio.json", file.as_bytes()).unwrap();
        dialog_pass(&mut app, &ctx);
        let keymap = app.shortcuts_dialog.as_ref().and_then(|dialog| dialog.keymap.as_ref()).expect("the dialog's keymap");
        assert_eq!(keys(keymap.overrides()), want, "the dialog's Import…");
        assert_eq!(keys(app.ui.shortcut_sets.active_overrides(&BUILTINS)), want, "the set it saved");
    }

    #[test]
    fn the_dialog_import_moves_a_scripts_whole_path_to_its_row() {
        let (mut app, _) = app();
        crate::testing::background::threaded(&mut app);
        let ctx = app.ui_ctx.clone().unwrap();
        let dir = vectorcraft_testkit::TempDir::new("shortcut-dialog-script");
        let path = dir.join("Draw.jsx");
        std::fs::write(&path, "").unwrap();
        app.session.attach_scripts_dir(dir.to_path_buf());
        app.session.set_script_listing_clock(vectorcraft_engine::script::folder::Clock::Fixed(std::time::Duration::ZERO));
        crate::scripts_menu::refresh(&app, &ctx);
        crate::scripts_menu::finish();
        crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);

        let saved = CommandRef::with_params(crate::scripts_menu::COMMAND, json!({ "path": path })).key();
        let row = CommandRef::with_params(crate::scripts_menu::COMMAND, json!({ "script": "Draw.jsx" })).key();
        let file = json!({"format": JSON_FORMAT, "version": 1, "name": "Studio", "overrides": {(&saved): "Shift+F11"}});
        open(&mut app);
        dialog_pass(&mut app, &ctx);
        import_into_dialog(&mut app, "Studio.json", file.to_string().as_bytes()).unwrap();
        dialog_pass(&mut app, &ctx);

        let keymap = app.shortcuts_dialog.as_ref().and_then(|dialog| dialog.keymap.as_ref()).expect("the dialog's keymap");
        for set in [keymap.overrides(), app.ui.shortcut_sets.active_overrides(&BUILTINS)] {
            assert_eq!(set.get(&row), Some(&["Shift+F11".to_string()][..]));
            assert!(set.get(&saved).is_none());
        }
    }

    /// `entries` of command keys as a set, saved as `move_type_copies` leaves it.
    fn moved(entries: &[(&str, &[&str])]) -> Overrides {
        let mut set = Overrides::new();
        for (key, chords) in entries {
            assert!(set.insert(*key, chords.iter().map(|chord| spelled(chord)).collect()));
        }
        move_type_copies(&mut set, crate::keymap::platform());
        set
    }

    /// A shortcut saved for the Type tool's copy of a command goes to the command itself, except when the set already
    /// has the command's own (Align Right) or another command has the shortcut: Save, or a plug-in that is not loaded.
    #[test]
    fn a_saved_shortcut_of_a_type_tool_copy_goes_to_its_app_command() {
        let (plugin, f12) = (r#"plugin.dialog {"id":"acme.missing"}"#, "Cmd+Alt+Shift+F12");
        let set = moved(&[
            ("typeEditor.underline", &["Cmd+Alt+Shift+F10", "Cmd+S"]),
            ("typeEditor.hyphenate", &[f12]),
            (plugin, &[f12]),
            ("typeEditor.align_right", &["Cmd+Alt+Shift+F11"]),
            ("type.alignRight", &["Cmd+Alt+Shift+F9"]),
        ]);
        let kept: Vec<_> = set.iter().map(|(key, texts)| (key, texts.join(" "))).collect();
        assert_eq!(
            kept,
            [(plugin, spelled(f12)), ("type.alignRight", spelled("Cmd+Alt+Shift+F9")), ("type.underline", spelled("Cmd+Alt+Shift+F10"))]
        );
    }

    /// Two copies saved with each other's shortcuts keep them on their commands. When one of the shortcuts is another
    /// command's instead, its command keeps its default, which the other copy then does not take.
    #[test]
    fn type_tool_copies_that_trade_shortcuts_keep_the_trade() {
        let (left, right) = ("Cmd+Shift+L", "Cmd+Shift+R");
        let set = moved(&[("typeEditor.align_left", &[right]), ("typeEditor.align_right", &[left])]);
        assert_eq!(set.get("type.alignLeft"), Some(&[spelled(right)][..]));
        assert_eq!(set.get("type.alignRight"), Some(&[spelled(left)][..]));
        assert!(moved(&[("typeEditor.align_left", &[right]), ("typeEditor.align_right", &["Cmd+S"])]).is_empty());
    }

    /// Two copies saved with one shortcut leave it to the first, and a hold shortcut, which never acted while the tool
    /// typed, does not replace the command's default.
    #[test]
    fn type_tool_copies_leave_a_shared_shortcut_to_one_command_and_drop_holds() {
        let chord = "Cmd+Alt+Shift+F10";
        let mut set = Overrides::new();
        assert!(set.insert("typeEditor.hyphenate", vec![spelled(chord)]));
        assert!(set.insert("typeEditor.underline", vec![spelled(chord)]));
        assert!(set.insert("typeEditor.align_left", vec!["Hold U".to_string()]));
        assert!(move_type_copies(&mut set, crate::keymap::platform()));
        assert_eq!(set.iter().collect::<Vec<_>>(), [("type.hyphenate", &[spelled(chord)][..])]);
        // Align Left keeps its default beside a second shortcut, so Align Right does not take it.
        let left = "Cmd+Shift+L";
        let set = moved(&[("typeEditor.align_left", &[left, chord]), ("typeEditor.align_right", &[left])]);
        assert_eq!(set.iter().collect::<Vec<_>>(), [("type.alignLeft", &[spelled(left), spelled(chord)][..])]);
    }

    /// The keymap reads one entry per command, so another spelling of a copy beside its plain key moves nothing, and a
    /// shortcut in an entry it does not read (`edit.undo {}`) is free for the copy's command.
    #[test]
    fn a_type_tool_copy_moves_only_the_entry_the_keymap_reads() {
        let (f10, f11) = ("Cmd+Alt+Shift+F10", "Cmd+Alt+Shift+F11");
        let set = moved(&[("typeEditor.underline {}", &[f11]), ("typeEditor.underline", &[f10])]);
        assert_eq!(set.iter().collect::<Vec<_>>(), [("type.underline", &[spelled(f10)][..])]);
        let set = moved(&[("edit.undo", &["Cmd+Z"]), ("edit.undo {}", &[f10]), ("typeEditor.underline", &[f10])]);
        assert_eq!(set.get("type.underline"), Some(&[spelled(f10)][..]));
    }

    /// The shortcuts of Underline after its copy, saved with `texts`, is moved in a set with `other`.
    fn underline_after(texts: &[&str], other: Option<(&str, &str)>) -> Option<Vec<String>> {
        let mut set = Overrides::new();
        assert!(set.insert("typeEditor.underline", texts.iter().map(ToString::to_string).collect()));
        if let Some((key, text)) = other {
            assert!(set.insert(key, vec![text.to_string()]));
        }
        assert!(move_type_copies(&mut set, crate::keymap::platform()));
        set.get("type.underline").map(<[String]>::to_vec)
    }

    /// A shortcut of a copy that the keymap drops, in a scope the app does not have or on a chord the system reserves,
    /// does not go to the copy's command. One in a scope it has does.
    #[test]
    fn a_type_tool_copy_leaves_a_shortcut_the_keymap_drops_behind() {
        let chord = spelled("Cmd+Alt+Shift+F10");
        let reserved = craft::keymap::reserved::system(crate::keymap::platform())[0].to_string();
        assert_eq!(underline_after(&[&format!("No Such Panel: {chord}")], None), None);
        assert_eq!(underline_after(&[&reserved], None), None);
        assert_eq!(underline_after(&[&reserved, &chord], None), Some(vec![chord.clone()]));
        for scope in ["Application", "typeEditor", "canvasView"] {
            assert_eq!(underline_after(&[&format!("{scope}: {chord}")], None), Some(vec![chord.clone()]), "{scope}");
        }
    }

    /// Undo keeps its default when the keymap drops every shortcut the set gives it, so a copy saved with that chord
    /// does not take it. A shortcut of Undo that the keymap takes frees the chord.
    #[test]
    fn a_type_tool_copy_takes_no_default_of_a_command_whose_shortcuts_the_keymap_drops() {
        let undo = keymap_with(Overrides::new()).default_bindings(&command_of("edit.undo"))[0].to_string();
        let reserved = craft::keymap::reserved::system(crate::keymap::platform())[0].to_string();
        for dropped in [format!("No Such Panel: {undo}"), reserved, "Hold Cmd+P".to_string()] {
            assert_eq!(underline_after(&[&undo], Some(("edit.undo", dropped.as_str()))), None, "{dropped}");
        }
        let f10 = spelled("Cmd+Alt+Shift+F10");
        assert_eq!(underline_after(&[&undo], Some(("edit.undo", f10.as_str()))), Some(vec![undo.clone()]));
    }

    /// Saved settings lose a mouse button before a copy's shortcut moves: Undo, left with none, has its default again,
    /// which a copy saved with that chord does not take. A command with only a mouse button takes its copy's shortcut.
    #[test]
    fn a_type_tool_copy_takes_no_default_of_a_command_that_loses_its_mouse_button() {
        let undo = keymap_with(Overrides::new()).default_bindings(&command_of("edit.undo"))[0].to_string();
        let f10 = spelled("Cmd+Alt+Shift+F10");
        let mut saved = Overrides::new();
        for (key, text) in [("edit.undo", "MMB"), ("typeEditor.underline", undo.as_str())] {
            assert!(saved.insert(key, vec![text.to_string()]));
        }
        for (key, text) in [("type.hyphenate", "MMB"), ("typeEditor.hyphenate", f10.as_str())] {
            assert!(saved.insert(key, vec![text.to_string()]));
        }
        let mut ui = crate::state::UiState::default();
        ui.shortcut_sets.save_as("Mouse", saved, &BUILTINS).unwrap();
        let ui = ui.sanitized();
        let cleaned = ui.shortcut_sets.get("Mouse", &BUILTINS).unwrap_or_else(|| panic!("no set Mouse"));
        assert_eq!(cleaned.iter().collect::<Vec<_>>(), [("type.hyphenate", &[f10][..])]);
    }

    /// A hold shortcut given to Underline leaves the shortcut of the Type tool's own command that has Underline's chord.
    #[test]
    fn a_hold_shortcut_takes_no_chord_from_a_type_tool_command() {
        let (mut app, _ctx) = app();
        app.run("shortcuts.set", json!({"id": "typeEditor.step_right", "shortcut": "Cmd+Shift+U"})).unwrap();
        let r = app.run("shortcuts.set", json!({"id": "type.underline", "hold": "U"})).unwrap();
        assert_eq!(r["removedFrom"], json!([]));
        let saved = app.shortcut_overrides.get("typeEditor.step_right").map(<[String]>::to_vec);
        assert_eq!(saved, Some(vec![spelled("Cmd+Shift+U")]));
    }

    /// A command that loses its mouse button as the settings load does not take back a default key
    /// the saved set gives to another command, so that command keeps its shortcut. Its other
    /// defaults return.
    #[test]
    fn a_dropped_mouse_button_takes_no_key_the_saved_set_gives_away() {
        use craft::keymap::{Active, Lookup};
        let p = crate::keymap::platform();
        let default_chord = |key: &str| keymap_with(Overrides::new()).default_bindings(&command_of(key))[0].to_string();
        let (undo, cut) = (default_chord("edit.undo"), default_chord("edit.cut"));
        let mut ui = crate::state::UiState::default();
        let mut mouse = Overrides::new();
        for (key, text) in [
            ("edit.undo", "Shift+MMB"),
            ("view.fitAll", undo.as_str()),
            ("edit.cut", "MMB"),
            ("tool:pen", "F2"),
            ("view.zoomIn", "Shift+Mouse4"),
            ("type.superscript", "Cmd+Shift+="),
            ("edit.redo", "Mouse5"),
        ] {
            assert!(mouse.insert(stored_key(key), vec![text.to_string()]), "{key}");
        }
        ui.shortcut_sets.save_as("Mouse", mouse, &BUILTINS).unwrap();
        let ui = ui.sanitized();
        let saved = ui.shortcut_sets.get("Mouse", &BUILTINS).unwrap_or_else(|| panic!("no set Mouse"));
        assert_eq!(saved.get("edit.undo"), Some(&[][..]), "Undo's only default is Fit All's now");
        assert_eq!(saved.get("edit.redo"), None, "nothing else has Redo's defaults");
        assert_eq!(saved.get("view.zoomIn"), None, "Superscript shares its default with Zoom In");
        let km = keymap_with(saved.clone());
        let runs = |text: &str| match km.lookup(&parse_chord(text).unwrap(), false, &Active::NONE) {
            Lookup::Run(command) => Some(command),
            _ => None,
        };
        assert_eq!(runs(&undo), Some(command_of("view.fitAll")));
        assert_eq!(runs("F2"), Some(command_of("tool:pen")));
        assert_eq!(runs(&cut), Some(command_of("edit.cut")), "Cut's other default returns");
        assert_eq!(saved.get("edit.cut").is_none(), p.is_mac(), "Cut has no F2 on macOS");
    }

    /// A removed entry stays removed when the set holds the same command under another spelling of
    /// its key, and a key held in one panel only is free for the command that gets its defaults. A
    /// key of a plug-in that has not loaded yet is not free.
    #[test]
    fn restored_defaults_follow_the_set_s_other_entries() {
        let p = craft::keymap::Platform::Windows;
        let mut spelled_twice = Overrides::new();
        for (key, text) in [("edit.cut", "MMB"), ("edit.cut {}", "F8"), ("tool:pen", "F2")] {
            assert!(spelled_twice.insert(key, vec![text.to_string()]));
        }
        assert!(drop_clicks(&mut spelled_twice, p));
        assert_eq!(spelled_twice.get("edit.cut"), None);
        assert_eq!(spelled_twice.get("edit.cut {}"), Some(&["F8".to_string()][..]));
        for first in ["view.fitAll", "view.fitAll null"] {
            let mut unread = Overrides::new();
            for (key, text) in [("edit.cut", "MMB"), (first, "F8"), ("view.fitAll {}", "F2")] {
                assert!(unread.insert(key, vec![text.to_string()]));
            }
            let read = keymap_with(unread.clone()).bindings(&command_of("view.fitAll"));
            assert_eq!(read, [Binding::parse("F8").unwrap()], "{first}");
            assert!(drop_clicks(&mut unread, p));
            assert_eq!(unread.get("edit.cut"), None, "{first}: the keymap does not read the entry with F2");
        }
        let mut in_a_dialog = Overrides::new();
        for (key, text) in [("edit.cut", "MMB"), ("shortcutSets.rename", "F2")] {
            assert!(in_a_dialog.insert(key, vec![text.to_string()]));
        }
        assert!(drop_clicks(&mut in_a_dialog, p));
        assert_eq!(in_a_dialog.get("edit.cut"), None);
        for plugin_key in ["plugin:test.ui.not-loaded", "plugin.test.ui.not-loaded.convert"] {
            let mut to_a_plugin = Overrides::new();
            for (key, text) in [("edit.cut", "MMB"), (plugin_key, "F2")] {
                assert!(to_a_plugin.insert(stored_key(key), vec![text.to_string()]));
            }
            assert!(drop_clicks(&mut to_a_plugin, p));
            assert_eq!(to_a_plugin.get("edit.cut"), Some(&["Cmd+X".to_string()][..]), "{plugin_key}");
        }
    }

    /// An item that another entry covers, that only shows a state or that lists the user's own data has no row of its own.
    #[test]
    fn a_menu_item_another_entry_covers_has_no_row_of_its_own() {
        for (id, params, why) in [
            ("object.align", json!({"horizontal": "left"}), "an Align command does the same"),
            ("window.panel", json!({"panel": "layers", "toggle": true}), "the panel has an entry"),
            (menus::snapping_presets::COMMAND, json!({"preset": "custom"}), "the item only shows a state"),
            ("text.setStyle", json!({"font": "Source Sans 3"}), "the item lists a font"),
        ] {
            assert!(!has_item_row(id, &params), "{id} {params}: {why}");
        }
    }

    /// The items of the application menu, which macOS alone shows, have a row there and on no other platform.
    #[test]
    fn an_item_of_the_application_menu_has_a_row_on_macos_alone() {
        let language = json!({"lang": "auto"});
        assert!(item_rows_on(Target::Mac).has("app.language", &language));
        let windows = item_rows_on(Target::Windows);
        assert!(!windows.has("app.language", &language));
        assert!(windows.has("view.rotate", &json!({"angle": 15.0})), "the View menu is on both");
    }

    /// The dialog's table lists a command that needs a value only while it has a shortcut: the Remove button of its last
    /// one takes the row away.
    #[test]
    fn the_dialog_lists_a_command_that_needs_a_value_only_with_a_shortcut() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        let ctx = app.ui_ctx.clone().unwrap();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
        let labels = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
            let raw = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let nodes = crate::testing::app_frame(app, &ctx, raw).platform_output.accesskit_update.map(|update| update.nodes).unwrap_or_default();
            nodes.iter().filter_map(|(_, n)| Some((n.label()?.to_owned(), n.bounds()))).collect::<Vec<_>>()
        };
        // The table's row names each shortcut of its command, or that it has none.
        let listed = |labels: &[(String, _)]| labels.iter().any(|(label, _)| label.starts_with("Units: "));
        for _ in 0..3 {
            labels(&mut app, vec![]);
        }
        let units = command_of("document.setUnits");
        let frames = |app: &mut VectorcraftApp| {
            open(app);
            app.shortcuts_dialog.as_mut().unwrap().state.select(&units);
            for _ in 0..3 {
                labels(app, vec![]);
            }
            labels(app, vec![])
        };
        assert!(!listed(&frames(&mut app)), "without a shortcut");

        app.shortcuts_dialog = None;
        app.run("shortcuts.set", json!({"id": "document.setUnits", "shortcut": "Cmd+Alt+Shift+F12", "force": true})).unwrap();
        let shown = frames(&mut app);
        assert!(listed(&shown), "with a shortcut");
        let remove = shown.iter().find(|(label, _)| label.starts_with("Remove ") && label.ends_with(" from Units"));
        let bounds = remove.and_then(|(_, bounds)| *bounds).expect("the button that removes the shortcut");
        let pos = egui::pos2(((bounds.x0 + bounds.x1) / 2.0) as f32, ((bounds.y0 + bounds.y1) / 2.0) as f32);
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        for events in [vec![egui::Event::PointerMoved(pos)], vec![button(true)], vec![button(false)], vec![]] {
            labels(&mut app, events);
        }
        let keymap = app.shortcuts_dialog.as_ref().and_then(|dialog| dialog.keymap.as_ref()).expect("the dialog's keymap");
        assert!(keymap.bindings(&units).is_empty(), "the button took the shortcut");
        assert!(!listed(&labels(&mut app, vec![])), "after its shortcut is removed");
    }

    /// The dialog's table keeps a command that needs a value while it has only a hold, and one whose key runs: another
    /// command asks for the value, or the command does without it.
    #[test]
    fn the_table_keeps_a_command_with_a_hold_or_a_command_that_asks_for_its_value() {
        let mut keymap = keymap_with(Overrides::new());
        keymap.set_holds(true);
        let lists = |keymap: &Keymap, id: &str| {
            read_keyed_value_commands(keymap);
            in_table(keymap.bindable(&command_of(id)).expect("the command is in the keymap"))
        };
        assert!(!lists(&keymap, "document.setUnits"));
        assert!(lists(&keymap, "eyedropper.setOptions"), "its key opens the Eyedropper tool's options");
        assert!(lists(&keymap, "symbol.new"), "its key makes a symbol with a name of its own");
        let mut held = Overrides::new();
        assert!(held.insert("document.setUnits", vec!["Hold P".to_string()]));
        keymap.set_overrides(held);
        assert!(lists(&keymap, "document.setUnits"), "with a hold alone");
        keymap.set_holds(false);
        assert!(lists(&keymap, "document.setUnits"), "while Hold Shortcuts is off");
        for text in ["No Such Panel: Hold P", "Hold Cmd+P"] {
            let mut dropped = Overrides::new();
            assert!(dropped.insert("document.setUnits", vec![text.to_string()]));
            keymap.set_overrides(dropped);
            assert!(!lists(&keymap, "document.setUnits"), "{text}, which the keymap drops");
        }
    }

    /// The sheet's sections: Tools first, then each top-level menu once, in the order the dialog
    /// first lists a command of it, holding every row the dialog lists with its shortcut, the
    /// command named without its top-level menu.
    #[test]
    fn export_sections_hold_every_listed_row_once_by_top_level_menu() {
        let (sections, listed_rows, tops) = with_steady_plugins(|| {
            let km = keymap_with(overrides(json!({"edit.preferences": "Ctrl+Alt+Shift+9"})));
            let listed: Vec<Entry> = entries().iter().filter(|e| listed(&km, e)).cloned().collect();
            let mut tops: Vec<String> = vec![];
            for e in listed.iter().filter(|e| !e.is_tool) {
                let top = e.group.split(" › ").next().filter(|t| !t.is_empty()).unwrap_or(MENU_COMMANDS).to_string();
                if !tops.contains(&top) {
                    tops.push(top);
                }
            }
            (export_sections(&km), listed.len(), tops)
        });
        let titles: Vec<&str> = sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles[0], "Tools");
        assert_eq!(titles[1..], tops.iter().map(String::as_str).collect::<Vec<_>>()[..], "one section per top-level menu");
        for menu in ["File", "Edit", "Object", "Type", "Select", "Effect", "View", "Window", "Help"] {
            assert!(titles.contains(&menu), "no {menu} section: {titles:?}");
        }
        assert_eq!(sections.iter().map(|s| s.rows.len()).sum::<usize>(), listed_rows, "every listed row once");
        let prefs = entry("edit.preferences").expect("the Preferences row");
        let top = prefs.group.split(" › ").next().unwrap_or_default().to_string();
        let name = shown_name(&prefs).strip_prefix(&format!("{top} › ")).map(str::to_string).expect("Preferences is in a menu");
        let section = sections.iter().find(|s| s.title == top).expect("its menu's section");
        assert!(section.rows.iter().any(|r| r.name == name && r.shortcut.ends_with('9')), "{name} in {:?}", section.rows);
        let pen = shown_name(&entry("tool:pen").expect("the Pen tool"));
        assert!(sections[0].rows.iter().any(|r| r.name == pen && !r.shortcut.is_empty()), "the Pen tool's row with its key");
    }

    /// `format: "csv"` writes the CSV file: the `Group,Command,Shortcut` header, then a record per
    /// row the dialog lists, every group and row of [`export_sections`] once. Without a file it
    /// comes back under `text`.
    #[test]
    fn export_text_command_writes_a_csv_file() {
        let (mut app, _ctx) = app();
        let (returned, files, sections) = with_steady_plugins(|| {
            app.services.write = None;
            let returned = app.run("shortcuts.exportText", json!({"format": "csv"}));
            let written = writer(&mut app);
            app.run("shortcuts.exportText", json!({"path": "/a/list.csv", "format": "csv"})).unwrap();
            let files = written.borrow().clone();
            (returned, files, export_sections(&current_keymap(&app).unwrap()))
        });
        let [(path, bytes)] = files.as_slice() else { panic!("{} files", files.len()) };
        assert_eq!(path, "/a/list.csv");
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert_eq!(returned.unwrap()["text"].as_str(), Some(text.as_str()), "the same file without a writer");
        assert_eq!(text, crate::shortcut_sheet::csv(&sections, ["Group", "Command", "Shortcut"]));
        assert!(text.starts_with("\u{feff}Group,Command,Shortcut\r\nTools,"), "{text}");
        let records = text.matches("\r\n").count();
        assert_eq!(records, 1 + sections.iter().map(|s| s.rows.len()).sum::<usize>(), "a header and a record per row");
        for s in &sections {
            assert!(text.contains(&format!("\r\n{},", s.title)), "no {} group", s.title);
        }
    }

    /// With no `pageSize` the sheet is on A4 when the current document prints on A4: its print
    /// settings say so, or, with none saved, its first artboard is A4 either way up; else Letter.
    #[test]
    fn the_sheet_is_on_a4_when_the_document_prints_on_a4() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        assert_eq!(default_sheet_page(&app), PageSize::Letter, "no document");
        app.session.add_document(vectorcraft_doc::Document::new(612.0, 792.0), None);
        assert_eq!(default_sheet_page(&app), PageSize::Letter, "a Letter artboard");
        app.session.add_document(vectorcraft_doc::Document::new(595.28, 841.89), None);
        assert_eq!(default_sheet_page(&app), PageSize::A4, "an A4 artboard");
        let printing = |w, h, media| {
            let mut doc = vectorcraft_doc::Document::new(w, h);
            doc.print_setup = serde_json::to_value(vectorcraft_pdf::PrintSettings { media, ..Default::default() }).ok();
            doc
        };
        app.session.add_document(printing(595.28, 841.89, vectorcraft_pdf::Media::Letter), None);
        assert_eq!(default_sheet_page(&app), PageSize::Letter, "an A4 artboard printing on Letter");
        app.session.add_document(printing(612.0, 792.0, vectorcraft_pdf::Media::A4), None);
        assert_eq!(default_sheet_page(&app), PageSize::A4, "printing on A4");
    }

    /// The save dialog's answer picks the format: the file type it reports, else the extension
    /// typed; text for any other.
    #[test]
    fn the_save_dialogs_answer_picks_the_export_text_format() {
        assert_eq!(TextFormat::picked("/a/sheet.PDF", None), TextFormat::Sheet);
        assert_eq!(TextFormat::picked("/a/list", Some("pdf")), TextFormat::Sheet);
        assert_eq!(TextFormat::picked("/a/list.pdf", Some("txt")), TextFormat::Text);
        assert_eq!(TextFormat::picked("/a/list.txt", None), TextFormat::Text);
        assert_eq!(TextFormat::picked("/a/list", None), TextFormat::Text);
        assert_eq!(TextFormat::picked("/a/list.json", None), TextFormat::Text);
        assert_eq!(TextFormat::with_extension("/a/list", TextFormat::Sheet), "/a/list.pdf");
        assert_eq!(TextFormat::with_extension("/a/list.txt", TextFormat::Sheet), "/a/list.pdf");
        assert_eq!(TextFormat::with_extension("/a/list", TextFormat::Text), "/a/list.txt");
        assert_eq!(TextFormat::picked("/a/list.CSV", None), TextFormat::Csv);
        assert_eq!(TextFormat::picked("/a/list", Some("csv")), TextFormat::Csv);
        assert_eq!(TextFormat::with_extension("/a/list.pdf", TextFormat::Csv), "/a/list.csv");
        assert_eq!(TextFormat::with_extension("/a/list.PDF", TextFormat::Sheet), "/a/list.PDF");
        assert_eq!(TextFormat::with_extension("/a/v1.2", TextFormat::Sheet), "/a/v1.2.pdf");
    }

    /// A saved F2 on another command leaves Cut on its primary shortcut, with no conflict.
    #[test]
    fn saved_function_key_assignment_does_not_change_cut_in_the_editor() {
        if crate::keymap::platform().is_mac() {
            return;
        }
        let (mut app, _ctx) = app();
        app.ui.shortcut_sets = stored::legacy(&json!({"tool:pen": "F2"}), None, &Value::Null);
        use_active_set(&mut app);
        assert_eq!(row(&mut app, "edit.cut").unwrap()["shortcut"], spelled("Cmd+X"));
        assert_eq!(row(&mut app, "tool:pen").unwrap()["shortcut"], spelled("F2"));
        assert_eq!(app.run("shortcuts.conflicts", json!({})).unwrap(), json!([]));
    }

    /// A native profile saved before Zoom In gained Cmd+Shift+= keeps its saved assignments: Fit All keeps the
    /// shifted chord, Superscript stays without a shortcut, and Zoom In takes Cmd+=.
    #[test]
    fn a_saved_profile_that_gave_the_shifted_chord_to_fit_all_keeps_zoom_in_on_equals() {
        let (mut app, _ctx) = app();
        let mut sets = Profiles::default();
        sets.save_as("Saved on main", overrides(json!({"type.superscript": "", "view.fitAll": "Cmd+Shift+="})), &BUILTINS).unwrap();
        app.ui.shortcut_sets = sets;
        use_active_set(&mut app);
        assert_eq!(app.shortcut_overrides.get("view.zoomIn"), Some(&["Cmd+=".to_string()][..]));
        assert_eq!(app.shortcut_overrides.get("view.fitAll"), Some(&["Cmd+Shift+=".to_string()][..]));
        assert_eq!(app.shortcut_overrides.get("type.superscript").map(<[String]>::len), Some(0), "Superscript stays without a shortcut");
    }

    /// Keyboard Shortcuts and the exported lists show Shift+A as the Shared Points tool's own shortcut, and another
    /// tool takes it only with `force`.
    #[test]
    fn the_shared_points_tool_has_shift_a() {
        let (mut app, _ctx) = app();
        let shared = row(&mut app, "tool:sharedPoints").unwrap();
        assert_eq!((shared["shortcut"].clone(), shared["default"].as_str()), (json!(spelled("Shift+A")), Some("Shift+A")));
        let name = shown_name(&entry("tool:sharedPoints").expect("the Shared Points tool"));
        let tools = with_steady_plugins(|| export_sections(&keymap_with(Overrides::new()))).swap_remove(0);
        let shown = parse_chord("Shift+A").unwrap().display(crate::keymap::platform());
        assert!(tools.rows.iter().any(|r| r.name == name && r.shortcut == shown), "{:?}", tools.rows);
        assert!(app.run("shortcuts.set", json!({"id": "tool:pen", "shortcut": "Shift+A"})).is_err());
        let taken = app.run("shortcuts.set", json!({"id": "tool:pen", "shortcut": "Shift+A", "force": true})).unwrap();
        assert_eq!(taken["removedFrom"], json!(["tool:sharedPoints"]));
    }

    /// A set saved before the Shared Points tool had Shift+A keeps the key where it gave it, when the set is used and
    /// when Keyboard Shortcuts shows it, and the tool has no shortcut there. A key the set gives the tool stays.
    #[test]
    fn a_saved_set_keeps_its_shift_a_from_the_shared_points_tool() {
        for (own, want) in [(None, Value::Null), (Some("Shift+9"), json!(spelled("Shift+9")))] {
            let mut entries = json!({"tool:pen": "Shift+A"});
            if let Some(own) = own {
                entries["tool:sharedPoints"] = json!(own);
            }
            let (mut app, ctx) = app();
            app.ui.shortcut_sets.save_as("Mine", overrides(entries), &BUILTINS).unwrap();
            assert_eq!(use_active_set(&mut app), None);
            assert_eq!(row(&mut app, "tool:pen").unwrap()["shortcut"], spelled("Shift+A"), "{own:?}");
            assert_eq!(row(&mut app, "tool:sharedPoints").unwrap()["shortcut"], want, "{own:?}");
            assert_eq!(app.run("shortcuts.conflicts", json!({})).unwrap(), json!([]), "{own:?}");
            // The dialog starts from the keymap of the window's last frame.
            crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
            open(&mut app);
            dialog_pass(&mut app, &ctx);
            let keymap = app.shortcuts_dialog.as_ref().and_then(|d| d.keymap.as_ref()).expect("the dialog's keymap");
            assert_eq!(keymap.holder(&parse_chord("Shift+A").unwrap()), Some(command_of("tool:pen")), "{own:?}");
            let saved = app.ui.shortcut_sets.active_overrides(&BUILTINS).get("tool:sharedPoints").map(<[String]>::to_vec);
            assert_eq!(saved, Some(own.map(str::to_string).into_iter().collect()), "{own:?}: the dialog's set");
        }
    }

    /// Keep Both in Keyboard Shortcuts leaves Shift+A with the Shared Points tool and the other command, and the saved
    /// set still has both when it is used again, also after the tool is set to its default.
    #[test]
    fn keep_both_leaves_shift_a_with_the_shared_points_tool_too() {
        let (mut app, ctx) = app();
        open(&mut app);
        dialog_pass(&mut app, &ctx);
        let keep = options().with(|o| o.conflicts = craft::menu::shortcuts::ConflictMode::Keep);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let open = app.shortcuts_dialog.as_mut().unwrap();
            let keymap = open.keymap.as_mut().unwrap();
            for (field, value) in [("command", json!("view.grid")), ("pressed", json!("Shift+A")), ("assign", json!(true))] {
                let dialog = dialog(keymap, &mut app.ui.shortcut_sets, &mut open.hold, &keep);
                dialog.set_json_field(ui, &mut open.state, field, &value).unwrap();
            }
        });
        out.textures_delta.clear();
        dialog_pass(&mut app, &ctx);
        let edited = app.shortcuts_dialog.take().and_then(|open| open.keymap).unwrap().overrides().clone();
        app.ui.shortcut_sets.store(edited, &BUILTINS, CUSTOM).unwrap();
        for reset in [false, true] {
            if reset {
                app.run("shortcuts.set", json!({"id": "tool:sharedPoints", "shortcut": null})).unwrap();
            }
            use_active_set(&mut app);
            let bindings = editing_keymap(&app).unwrap();
            for key in ["view.grid", "tool:sharedPoints"] {
                assert!(bindings.bindings(&command_of(key)).contains(&Binding::parse("Shift+A").unwrap()), "{key} has Shift+A, reset: {reset}");
            }
        }
    }

    /// Cut, Copy and Paste take F2, F3 and F4 back, with their defaults, once the command that had
    /// the key lets it go: one that took it with `force`, and one a saved set gave it to.
    #[test]
    fn reset_stolen_edit_function_keys_restores_their_defaults() {
        if crate::keymap::platform().is_mac() {
            return;
        }
        for (alias, edit) in [("F2", "edit.cut"), ("F3", "edit.copy"), ("F4", "edit.paste")] {
            let (mut app, _ctx) = app();
            let r = app.run("shortcuts.set", json!({"id": "tool:pen", "shortcut": alias, "force": true})).unwrap();
            assert_eq!(r["removedFrom"], json!([edit]), "{alias}");
            app.run("shortcuts.set", json!({"id": "tool:pen", "shortcut": null})).unwrap();
            let r = row(&mut app, edit).unwrap();
            assert_eq!((r["overridden"].as_bool(), r["shortcut"].clone()), (Some(false), json!(r["default"].as_str().map(spelled))), "{alias}");
            let km = current_keymap(&app).unwrap();
            assert_eq!(km.holder(&parse_chord(alias).unwrap()), Some(command_of(edit)), "{alias} is {edit}'s again");

            app.ui.shortcut_sets = stored::legacy(&json!({"edit.preferences": alias}), None, &Value::Null);
            use_active_set(&mut app);
            app.run("shortcuts.set", json!({"id": "edit.preferences", "shortcut": "Cmd+Alt+Shift+F12"})).unwrap();
            let km = current_keymap(&app).unwrap();
            assert_eq!(km.holder(&parse_chord(alias).unwrap()), Some(command_of(edit)), "saved {alias} is {edit}'s again");
        }
    }

    /// #1539: a command outside the menus that runs without params (a panel menu's Break Link to
    /// Symbol) can be given a shortcut; one that needs params, a query or an alias can't.
    #[test]
    fn menuless_commands_that_run_bare_are_listed() {
        let e = entry("symbol.breakLink").expect("listed");
        assert_eq!((e.label.as_str(), e.group.as_str()), ("Break Link to Symbol", "Symbol"));
        for id in ["brush.duplicate", "path.convertAnchors", "document.json", "prefs.list"] {
            assert!(entry(id).is_none(), "{id}");
        }
        // The Symbols panel runs New Symbol through Symbol Options, so it waits for a key the user gives it.
        assert!(entry("symbol.new").is_some_and(|e| !listed(&keymap_with(Overrides::new()), &e)));
        for (doc, bare) in [
            ("{}", true),
            ("{dx?, dy?} x", true),
            ("{id?|ids?, clip?}", true),
            ("{name, newName?}", false),
            ("{a?: {b}}", true),
            ("{ids?|id?, on?: bool} turn it on or off", true),
            ("{ids?: [id…] (the selection), anchors?: [index…]}", true),
            ("{format?: a|b, size?: 1|3|5}", true),
            ("{artboard?: index=0}", true),
            ("{mode: a|b, on?: bool}", false),
            ("same as", false),
        ] {
            assert_eq!(runs_without_params(doc), bare, "{doc}");
        }
        // Panel menu commands whose params doc gives each optional field a type are listed too.
        let none = keymap_with(Overrides::new());
        for id in [
            "type.fractionalWidths",
            "type.systemLayout",
            "object.setPixelAligned",
            "links.embed",
            "links.update",
            "object.slice.delete",
            "artboard.switchOrientation",
            "appearance.targetContents",
            "paint.invert",
            "artboard.distributeSpacing",
        ] {
            assert!(entry(id).is_some_and(|e| listed(&none, &e)), "{id}");
        }
        let (mut app, _ctx) = app();
        app.run("shortcuts.set", json!({"id": "symbol.breakLink", "shortcut": "Cmd+Alt+Shift+F9", "force": true})).unwrap();
        assert_eq!(row(&mut app, "symbol.breakLink").unwrap()["shortcut"], spelled("Cmd+Alt+Shift+F9"));
    }

    /// One pass of Keyboard Shortcuts in the window of `ctx`, which `show` takes the keymap from.
    fn dialog_pass(app: &mut VectorcraftApp, ctx: &egui::Context) {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| show(app, ui));
        out.textures_delta.clear();
    }

    /// Frames of the app with the dialog open ask for no rerun once its first frame has sized it: the commands of its
    /// set row publish the state they had the frame before.
    #[test]
    fn an_open_dialog_asks_for_no_rerun_after_its_first_frame() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        let ctx = app.ui_ctx.clone().unwrap();
        let raw =
            || egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0))), ..Default::default() };
        for _ in 0..3 {
            crate::testing::app_frame(&mut app, &ctx, raw());
        }
        open(&mut app);
        crate::testing::app_frame(&mut app, &ctx, raw());
        for frame in 0..4 {
            let out = crate::testing::app_frame(&mut app, &ctx, raw());
            assert_eq!(out.platform_output.num_completed_passes, 1, "frame {frame} after the first is drawn again");
        }
    }

    fn shortcut_dialog_frame(configure: impl FnOnce(&mut VectorcraftApp)) -> egui::FullOutput {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        let ctx = app.ui_ctx.clone().unwrap();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
        let raw = || egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        for _ in 0..3 {
            crate::testing::app_frame(&mut app, &ctx, raw());
        }
        open(&mut app);
        configure(&mut app);
        for _ in 0..3 {
            crate::testing::app_frame(&mut app, &ctx, raw());
        }
        crate::testing::app_frame(&mut app, &ctx, raw())
    }

    #[test]
    fn the_dialog_opens_with_a_tab_for_each_kind_of_row() {
        use egui::accesskit::Role;

        let output = shortcut_dialog_frame(|_| {});
        let painted = crate::tests_labels::shapes_text(&output);
        assert!(painted.contains("Hold it past the delay to run its Hold assignment once."));
        assert!(painted.contains("Hold assignments take priority over temporary tool shortcuts in Preferences › General."));
        let nodes = output.platform_output.accesskit_update.expect("dialog access tree").nodes;
        let (_, areas) = nodes.iter().find(|(_, n)| n.role() == Role::TabList && n.label() == Some("Show:")).expect("area tabs");
        let labels: Vec<_> = areas
            .children()
            .iter()
            .filter_map(|child| nodes.iter().find(|(id, n)| id == child && n.role() == Role::Tab).and_then(|(_, n)| n.label()))
            .collect();
        assert_eq!(labels, ["Tools", "Menu Commands", "Preferences", "While Held"]);
    }

    #[test]
    fn the_dialog_opens_at_a_compact_size() {
        use egui::accesskit::Role;

        let nodes = shortcut_dialog_frame(|_| {}).platform_output.accesskit_update.expect("dialog access tree").nodes;
        let bounds = nodes
            .iter()
            .find(|(_, n)| n.role() == Role::Dialog && n.label() == Some("Keyboard Shortcuts"))
            .and_then(|(_, n)| n.bounds())
            .expect("Keyboard Shortcuts dialog bounds");
        assert!((880.0..=920.0).contains(&(bounds.x1 - bounds.x0)), "{bounds:?}");
        assert!((680.0..=720.0).contains(&(bounds.y1 - bounds.y0)), "{bounds:?}");
        let import = nodes.iter().find(|(_, n)| n.label() == Some("Import…")).and_then(|(_, n)| n.bounds()).expect("Import button");
        assert!(import.x1 > import.x0 && import.y1 > import.y0, "{import:?}");
        assert!(import.x0 >= bounds.x0 && import.y0 >= bounds.y0 && import.x1 <= bounds.x1 && import.y1 <= bounds.y1, "{import:?} in {bounds:?}");
    }

    #[test]
    fn the_compact_dialog_keeps_all_binding_controls_in_view() {
        use egui::accesskit::Role;

        let nodes = shortcut_dialog_frame(|app| {
            let mut overrides = Overrides::new();
            let keys = ["Ctrl+Alt+Shift+PageUp", "Ctrl+Alt+Shift+PageDown", "Ctrl+Alt+Shift+End"].into_iter().map(str::to_owned).collect();
            assert!(overrides.insert(stored_key("edit.duplicate"), keys));
            app.ui.shortcut_sets.store(overrides, &BUILTINS, CUSTOM).unwrap();
            use_active_set(app);
            app.shortcuts_dialog.as_mut().unwrap().state.select(&command_of("edit.duplicate"));
        })
        .platform_output
        .accesskit_update
        .expect("dialog access tree")
        .nodes;
        let dialog = nodes.iter().find(|(_, n)| n.role() == Role::Dialog).and_then(|(_, n)| n.bounds()).unwrap();
        let controls: Vec<_> = nodes
            .iter()
            .filter_map(|(_, n)| {
                let label = n.label()?;
                (label.starts_with("Remove ") && label.ends_with(" from Duplicate")
                    || label.starts_with("Replace ") && label.ends_with(" for Duplicate")
                    || label.starts_with("New shortcut: ")
                    || label == "Assign")
                    .then(|| (label, n.bounds().unwrap()))
            })
            .collect();
        assert_eq!(controls.iter().filter(|(label, _)| label.starts_with("Replace ")).count(), 3, "{controls:?}");
        assert_eq!(controls.iter().filter(|(label, _)| label.starts_with("Remove ")).count(), 3, "{controls:?}");
        assert_eq!(controls.len(), 8, "{controls:?}");
        for (label, bounds) in controls {
            assert!(bounds.x1 - bounds.x0 >= 16.0 && bounds.x0 >= dialog.x0 && bounds.x1 <= dialog.x1, "{label}: {bounds:?} in {dialog:?}");
            assert!(bounds.y1 - bounds.y0 >= 16.0 && bounds.y0 >= dialog.y0 && bounds.y1 <= dialog.y1, "{label}: {bounds:?} in {dialog:?}");
        }
    }

    /// The Tools tab lists the Tools panel's tools, each once, and none of the tools scoped to a workspace's dialog,
    /// which the window's keymap also holds.
    #[test]
    fn the_tools_tab_lists_only_the_apps_tools() {
        let (mut app, ctx) = app();
        open(&mut app);
        dialog_pass(&mut app, &ctx);
        dialog_pass(&mut app, &ctx);
        let keymap = app.shortcuts_dialog.as_ref().and_then(|d| d.keymap.as_ref()).expect("the dialog's keymap");
        let options = options();
        let tools = options.areas.iter().find(|a| a.id == "tools").expect("the Tools area");
        assert!(
            keymap.catalog().iter().any(|d| is_tool(d) && !d.scope.is_app()),
            "the window's keymap holds tools of a dialog's scope, which the Tools tab must leave out"
        );
        let listed: Vec<String> = keymap.catalog().iter().filter(|d| (tools.rows)(d)).map(|d| d.command.key()).collect();
        let want: Vec<String> = entries().iter().filter(|e| e.is_tool).map(|e| command_of(&e.key).key()).collect();
        assert_eq!(listed.iter().collect::<HashSet<_>>(), want.iter().collect::<HashSet<_>>());
        assert_eq!(listed.len(), want.len(), "each tool is listed once");
    }

    #[test]
    fn the_menu_shortcut_area_lists_object_opacity_instead_of_painting_opacity() {
        let (mut app, ctx) = app();
        open(&mut app);
        dialog_pass(&mut app, &ctx);
        dialog_pass(&mut app, &ctx);
        let keymap = app.shortcuts_dialog.as_ref().and_then(|dialog| dialog.keymap.as_ref()).expect("the dialog's keymap");
        let options = options();
        let menu = options.areas.iter().find(|area| area.id == "menu").expect("the Menu Commands area");
        let visible: Vec<_> = keymap.catalog().iter().filter(|def| (menu.rows)(def)).collect();
        assert!(visible.iter().all(|def| !def.command.id.starts_with("toolOpacity.opacity_")));
        let opacity: Vec<_> =
            visible.into_iter().filter(|def| def.command.id == "transparency.set" && def.command.params.get("opacity").is_some()).collect();
        assert_eq!(opacity.len(), 10);
        for (def, percent) in opacity.into_iter().zip((10..=100).step_by(10)) {
            assert_eq!(def.command.params, json!({"opacity": percent}));
            assert!(keymap.default_bindings(&def.command).is_empty(), "{} is opt-in", def.label);
        }
    }

    /// A setting's rows are on the Preferences and While Held tabs, and Menu Commands leaves them out.
    #[test]
    fn a_setting_has_a_row_on_the_tab_of_its_kind() {
        let (mut app, ctx) = app();
        open(&mut app);
        dialog_pass(&mut app, &ctx);
        dialog_pass(&mut app, &ctx);
        let keymap = app.shortcuts_dialog.as_ref().and_then(|dialog| dialog.keymap.as_ref()).expect("the dialog's keymap");
        let options = options();
        let preference = |id: &str, field: &str| craft::keymap::CommandRef::with_params(id, json!({ field: "selectInsideUnfilledShapes" }));
        for (command, tab) in [
            (preference(switches::TOGGLE, "key"), "preferences"),
            (preference(switches::WHILE_HELD, "preference"), "held"),
            (craft::keymap::CommandRef::with_params(switches::WHILE_HELD, json!({"command": "view.smartGuides"})), "held"),
            (craft::keymap::CommandRef::new("view.smartGuides"), "menu"),
        ] {
            let def = keymap.catalog().iter().find(|def| def.command == command).unwrap_or_else(|| panic!("{} has a row", command.key()));
            let tabs: Vec<_> = options.areas.iter().filter(|area| (area.rows)(def)).map(|area| area.id).collect();
            assert_eq!(tabs, [tab], "{}", command.key());
        }
    }

    #[test]
    fn an_open_shortcut_dialog_localizes_opacity_presets_without_changing_bindings() {
        let command = craft::keymap::CommandRef::with_params("transparency.set", json!({"opacity": 40}));
        let key = command.key();
        let english = "Set Opacity to 40%";
        let german = "40% Deckkraft einstellen";
        let shortcut = "Cmd+Alt+Shift+F10";
        let displayed_shortcut = parse_chord(shortcut).unwrap().display(crate::keymap::platform());
        OPACITY_PATTERN.set(Some((crate::i18n::Lang::from_pref("de"), "{percent}% Deckkraft einstellen")));
        let (mut app, ctx) = app();
        app.run("shortcuts.set", json!({"id": key, "shortcut": shortcut, "force": true})).unwrap();
        open(&mut app);
        for (language, label) in [("en", english), ("de", german), ("en", english)] {
            app.session.prefs.interface_language = language.into();
            // The dialog takes the refreshed window catalog on the next full frame.
            crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
            crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
            assert_eq!(crate::i18n::current().code(), language);
            let keymap = app.shortcuts_dialog.as_ref().and_then(|dialog| dialog.keymap.as_ref()).expect("the dialog's keymap");
            let preset = keymap.bindable(&command).expect("the same parameterized opacity command");
            assert_eq!(preset.label, label);
            assert_eq!(preset.paths[0].last().map(String::as_str), Some(label));
            assert_eq!(shown_bindings(keymap, &key), displayed_shortcut);
            assert_eq!(row_bindings(keymap, &key), (Some(spelled(shortcut)), None));
            assert_eq!(entry(&key).unwrap().label, english);
        }
        OPACITY_PATTERN.set(None);
    }

    /// An open dialog lists a live-effect plug-in installed while it is open, with the shortcut its
    /// set gives it, and drops the row while the plug-in is removed, keeping that shortcut in the
    /// set.
    #[test]
    fn an_open_dialog_follows_live_effect_plugins() {
        use vectorcraft_plugins::wat as tpl;
        let (plugin, key) = ("test.ui.openfx", "effect:plugin.test.ui.openfx");
        let wasm = wat::parse_str(tpl::module(&tpl::manifest(plugin, "effect", r#"{"wiggle":{"type":"bool"}}"#), tpl::ECHO, "", 1)).unwrap();
        let (mut app, ctx) = app();
        let saved = overrides(json!({ key: "Cmd+Alt+Shift+F5" }));
        app.ui.shortcut_sets.store(saved, &BUILTINS, CUSTOM).unwrap();
        use_active_set(&mut app);
        crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
        open(&mut app);
        dialog_pass(&mut app, &ctx);
        let lists = |app: &VectorcraftApp| {
            let keymap = app.shortcuts_dialog.as_ref().and_then(|d| d.keymap.as_ref()).expect("the dialog's keymap");
            keymap.bindable(&command_of(key)).is_some().then(|| shown_bindings(keymap, key))
        };
        assert_eq!(lists(&app), None);
        let shortcut = parse_chord("Cmd+Alt+Shift+F5").unwrap().display(crate::keymap::platform());
        vectorcraft_plugins::registry::install_bytes(&wasm).unwrap();
        crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
        dialog_pass(&mut app, &ctx);
        assert_eq!(lists(&app), Some(shortcut.clone()));
        vectorcraft_plugins::registry::remove(plugin);
        crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
        dialog_pass(&mut app, &ctx);
        assert_eq!(lists(&app), None);
        assert!(app.ui.shortcut_sets.active_overrides(&BUILTINS).get(&stored_key(key)).is_some(), "the set keeps the shortcut");
        vectorcraft_plugins::registry::install_bytes(&wasm).unwrap();
        crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
        dialog_pass(&mut app, &ctx);
        assert_eq!(lists(&app), Some(shortcut));
        vectorcraft_plugins::registry::remove(plugin);
    }

    /// A menu command whose params need a value (Units needs `{units}`) is not listed while it has
    /// no shortcut. A shortcut the user gave it keeps it listed, where it can be changed or cleared.
    #[test]
    fn commands_that_need_a_value_are_listed_only_with_the_users_shortcut() {
        let (mut app, _ctx) = app();
        let list = |app: &mut VectorcraftApp| app.run("shortcuts.list", json!({"query": "document.setUnits"})).unwrap();
        assert_eq!(list(&mut app), json!([]));
        app.run("shortcuts.set", json!({"id": "document.setUnits", "shortcut": "Cmd+Alt+Shift+F12", "force": true})).unwrap();
        let rows = list(&mut app);
        let e = &rows[0];
        assert_eq!(
            (e["id"].as_str(), e["shortcut"].clone(), e["overridden"].as_bool()),
            (Some("document.setUnits"), json!(spelled("Cmd+Alt+Shift+F12")), Some(true))
        );
        // An empty shortcut gives it no key, so it is not listed.
        app.run("shortcuts.set", json!({"id": "document.setUnits", "shortcut": ""})).unwrap();
        assert_eq!(list(&mut app), json!([]));
        // Every entry with a default shortcut is listed, and so are commands a key press runs: one
        // whose params are all optional, one the menu bar runs without params (Rotate… opens its
        // dialog) and one that opens a dialog for its values (New Variable).
        let none = keymap_with(Overrides::new());
        let all = entries();
        let dropped: Vec<&str> = all.iter().filter(|e| default_of(&e.key).is_some() && !listed(&none, e)).map(|e| e.key.as_str()).collect();
        assert!(dropped.is_empty(), "{dropped:?}");
        for id in ["edit.duplicate", "object.pathfinder.unite", "object.rotate", "variable.define", "object.distributeSpacing"] {
            assert!(entry(id).is_some_and(|e| listed(&none, &e)), "{id}");
        }
        for (doc, required) in [
            ("{}", false),
            ("{units: \"Points\"|\"Picas\"} the units", true),
            ("{ids?: [id…] (selected first), dx?, dy?}", false),
            ("{name? (trimmed, as `to`), attrs?: {…}}", false),
            ("{columns=10, rows=10 (whole numbers)}", false),
            ("{index | indices: [index…]}", true),
            ("{index?: n | indices?: [n…]}", false),
            ("{…as document.save} {path?}", false),
            ("{find, replace?: \"\"}", true),
            ("{first?, last?: numbers of lines, both or neither}", false),
            ("{fill?: a color, or empty for white, name}", true),
            ("same as file.save", false),
        ] {
            assert_eq!(names_a_required_field(doc), required, "{doc}");
        }
    }

    /// Commands whose params are all optional but that a key press can't run are not listed while
    /// they have no shortcut: Transparency and Opacity Mask Options set nothing without a value,
    /// Align needs a direction, Other Library… a file, and a query's answer (Select All Unused)
    /// is dropped. A key saved for one before keeps it listed, where it can be cleared.
    #[test]
    fn commands_a_key_press_cannot_run_are_not_listed() {
        let none = keymap_with(Overrides::new());
        // Edit › Find Next's menu item gives an empty `find`, which it rejects.
        let others = [
            "swatch.unused",
            "graphicStyle.unused",
            "document.info",
            "view.proofSetup",
            "magicWand.set",
            "edit.findNext",
            "learn.list",
            "retype.list",
        ];
        for id in NEEDS_A_PARAM.iter().chain(&others) {
            let e = entry(id).unwrap_or_else(|| panic!("{id} has an entry"));
            assert!(!listed(&none, &e), "{id}");
            assert_eq!(default_of(id), None, "{id}");
        }
        // The settings that only a toolbar button stands in for can't be given a shortcut at all.
        for id in [
            "window.workspace.setUnits",
            "window.workspace.setOptions",
            "toolbar.show",
            "ui.layersFilter",
            "ui.colorPanel",
            "ui.colorWheel",
            "retype.preview",
        ] {
            assert!(entry(id).is_none(), "{id}");
            assert!(stand_in(id).is_some(), "{id}");
        }
        let panel = stand_in("object.mockup.set").expect("Edit Mockup shows its panel");
        assert_eq!((panel.id.as_str(), panel.params), ("window.panel", json!({"panel": "mockup"})));
        let saved = keymap_with(overrides(json!({"transparency.set": "Cmd+Alt+Shift+F10"})));
        assert!(entry("transparency.set").is_some_and(|e| listed(&saved, &e)));
        let (mut app, _ctx) = app();
        // The search also returns runnable opacity presets with their own parameterized IDs.
        assert!(row(&mut app, "transparency.set").is_none(), "the bare command needs a value");
        let mask = app.run("shortcuts.list", json!({ "query": "transparency.setOpacityMask" })).unwrap();
        assert_eq!(mask, json!([]));
        // Commands that work without params stay listed: panel menu commands that act on the
        // selection, toggles, and a menu item that runs with params of its own (Clean Up…).
        for id in [
            "transparency.releaseOpacityMask",
            "transparency.toggleNewMasksClipping",
            "object.path.cleanUp",
            "addon.color.printFixes",
            "edit.findReplace",
        ] {
            assert!(entry(id).is_some_and(|e| listed(&none, &e)), "{id}");
        }
        assert_eq!(menu_target("object.path.cleanUp").map(|(id, _)| id).as_deref(), Some("ui.paramDialog"));
        assert_eq!(
            menu_target("addon.color.printFixes").map(|(id, p)| (id, p["command"].clone(), p["params"]["inkLimit"].clone())),
            Some(("ui.paramDialog".into(), json!("addon.color.printFixes"), json!(300)))
        );
        assert_eq!(menu_target("edit.findReplace").map(|(id, _)| id).as_deref(), Some("ui.paramDialog"));
        assert_eq!(menu_target("object.align"), None, "seven items, each with its own params");
        assert_eq!(menu_target("edit.undo"), None, "runs without params");
    }

    /// The menu bar items a shortcut or a command search pick reads leave out items that list an
    /// installed plug-in (a File › Open With importer, an Object › Plug-ins filter) or show a name
    /// that is user data (a custom toolbar, a script of the Scripts folder), which come and go after
    /// the items are read; the other items stay.
    #[test]
    fn menu_bar_items_leave_out_installed_plug_ins_and_user_data() {
        let tree = vec![(
            "File",
            vec![
                menus::sub("Open With", vec![menus::cp("Spins…", "file.openWith", json!({"importer": "plugin.test.spins"}))]),
                menus::cp("Filter…", "plugin.dialog", json!({"id": "test.filter"})),
                menus::cp("Mine", "window.toolbar.custom", json!({"name": "Mine"})),
                menus::named("tidy.js", crate::scripts_menu::COMMAND, json!({"path": "/scripts/tidy.js"})),
                menus::cp("Clean Up…", "object.path.cleanUp", json!({"strayPoints": true})),
            ],
        )];
        let items = bar_items(&tree);
        assert!(!items.contains_key("file.openWith"), "{items:?}");
        assert!(!items.contains_key("plugin.dialog"), "{items:?}");
        assert!(!items.contains_key("window.toolbar.custom"), "{items:?}");
        assert!(!items.contains_key(crate::scripts_menu::COMMAND), "{items:?}");
        assert_eq!(items.get("object.path.cleanUp"), Some(&vec![("Clean Up…".to_string(), json!({"strayPoints": true}))]));
    }

    /// Every command the editor lists, run as a key press runs it on a document with one or with
    /// several objects selected, reports no missing param.
    #[test]
    fn listed_commands_run_from_a_key_without_a_missing_param() {
        use vectorcraft_testkit::fixtures::Fixture;
        // The View menu's proof commands change the whole process's proof view.
        let _view = crate::testing::DefaultProofView::new();
        // These need a state the fixtures lack: text being edited, a pattern being edited, an
        // object linked to a graphic style, a plug-ins folder.
        let context = ["text.insertInline", "pattern.options", "graphicStyle.redefine", "plugin.reload"];
        let none = keymap_with(Overrides::new());
        let mut failures = vec![];
        for e in entries().iter().filter(|e| !e.is_tool && !e.key.starts_with("panel:") && listed(&none, e)) {
            if ["file.", "app.", "help."].iter().any(|p| e.key.starts_with(p)) || context.contains(&e.key.as_str()) {
                continue;
            }
            for fx in [Fixture::Single, Fixture::Multi] {
                let mut app = VectorcraftApp::new(fx.session(), Default::default());
                app.ui.status.clear();
                let (id, p) = menu_target(&e.key).unwrap_or_else(|| (e.key.clone(), json!({})));
                menus::invoke(&mut app, &id, p);
                let s = &app.ui.status;
                if s.starts_with("invalid parameters for") && (s.contains(": give ") || s.contains(": missing ")) {
                    failures.push(format!("{} [{fx:?}]: {s}", e.key));
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// A UI command whose params doc starts `{path}` or `{path: …}` needs a path, so it is neither
    /// listed on its own nor offered as a button; one that starts `{path?` picks a file without one.
    #[test]
    fn a_ui_command_that_needs_a_path_is_not_run_without_one() {
        for id in ["ui.pdfSummary.save", crate::scripts_menu::COMMAND] {
            let (_, _, sc, params) = menus::UI_COMMANDS.iter().find(|c| c.0 == id).unwrap_or_else(|| panic!("{id} is a UI command"));
            assert!(!ui_listed_on_its_own(id, sc, params), "{id} is not listed on its own");
            assert!(ui_command_needs_params(id), "{id} needs a path");
            assert!(!crate::palette::is_command(id), "{id} is not offered as a toolbar button");
        }
        for id in ["shortcuts.export", "file.open"] {
            let (_, _, sc, params) = menus::UI_COMMANDS.iter().find(|c| c.0 == id).unwrap_or_else(|| panic!("{id} is a UI command"));
            assert!(ui_listed_on_its_own(id, sc, params) || a_menu_bar_item_runs(id, params), "{id} runs without a path");
            assert!(!ui_command_needs_params(id), "{id} picks a file without a path");
        }
    }

    /// Every engine or UI command that an item of the menu bar runs as a key press runs it (without
    /// params, or with the one set of params all its items give) is listed in Edit › Keyboard
    /// Shortcuts, also when the command has no menu path of its own: Set Corners…, whose params doc
    /// names a field a call must give, the Perspective Grid toggles, Edit Custom Dictionary…, a
    /// query, and Recolor Artwork…, a UI command. Such a command is listed under the menu path of
    /// the item that runs it. A shortcut given to one survives
    /// a saved set's round trip. Find Next is left out: its menu item gives `find` empty, which the
    /// command rejects. When another entry has the same group and label, the command the menu item
    /// runs keeps the name if no menu item runs the other: File › Export Selection… is
    /// `file.exportSelection`, and `document.exportSelection` moves to Document. Otherwise the
    /// command is left out: Window › Learn is the Learn panel's entry, not `window.learn`.
    #[test]
    fn every_command_the_menu_bar_runs_can_be_given_a_shortcut() {
        let none = keymap_with(Overrides::new());
        let mut missing: Vec<&str> = menu_bar_items()
            .iter()
            .filter(|(id, items)| items.iter().any(|(_, p)| is_bare(p)) || menu_target(id).is_some())
            .map(|(id, _)| id.as_str())
            .filter(|id| *id != "edit.findNext" && *id != "window.learn")
            .filter(|id| vectorcraft_engine::find_command(id).is_some() || menus::UI_COMMANDS.iter().any(|c| c.0 == *id))
            .filter(|id| !entry(id).is_some_and(|e| listed(&none, &e)))
            .collect();
        missing.sort_unstable();
        assert!(missing.is_empty(), "{missing:?}");
        assert!(entry("window.learn").is_none(), "Window › Learn is the Learn panel's entry");
        let shown = |id: &str| entry(id).map(|e| (e.group, e.label));
        assert_eq!(shown("file.exportSelection"), Some(("File".into(), "Export Selection…".into())));
        assert_eq!(shown("document.exportSelection"), Some(("Document".into(), "Export Selection…".into())));
        // No command listed only because an item of the menu bar runs it shares its group and label
        // with another entry, except an engine command that no item of the menu bar runs, whose own
        // group is the same: that one shows its key.
        let off_the_bar = |k: &str| vectorcraft_engine::find_command(k).is_some() && !menu_bar_items().contains_key(k);
        let own = |k: &str| {
            vectorcraft_engine::command_specs()
                .iter()
                .find(|c| c.id == k)
                .map(listed_on_its_own)
                .or_else(|| menus::UI_COMMANDS.iter().find(|c| c.0 == k).map(|(id, _, sc, p)| ui_listed_on_its_own(id, sc, p)))
                .unwrap_or(true)
        };
        let (v, tail) = fixed_entries();
        let mut names: HashMap<(&str, &str), Vec<&str>> = HashMap::new();
        for e in v.iter().chain(tail) {
            names.entry((e.group.as_str(), e.label.as_str())).or_default().push(e.key.as_str());
        }
        let shared: Vec<_> = names
            .iter()
            .filter(|(_, keys)| keys.len() > 1 && keys.iter().any(|k| !own(k)) && !keys.iter().filter(|k| own(k)).all(|k| off_the_bar(k)))
            .collect();
        assert!(shared.is_empty(), "{shared:?}");
        let keyed = |id: &str| entry(id).map(|e| (e.group, e.label, e.shows_key));
        assert_eq!(keyed("ui.expandDialog"), Some(("Object".into(), "Expand…".into(), false)));
        assert_eq!(keyed("object.expand"), Some(("Object".into(), "Expand…".into(), true)));
        for (id, group) in [
            (crate::addons::pathtools::set_corners::COMMAND, "Object › Plug-ins › Path Precision Tools"),
            ("perspective.grid.snap", "View › Perspective Grid"),
            (crate::dialogs::custom_dictionary::COMMAND, "Edit"),
            ("ui.recolorDialog", "Edit › Edit Colors"),
        ] {
            let e = entry(id).unwrap_or_else(|| panic!("{id} is listed"));
            assert_eq!(e.group, group, "{id}");
        }
        let (mut app, _ctx) = app();
        let written = writer(&mut app);
        for id in
            [crate::addons::pathtools::set_corners::COMMAND, "perspective.grid.lock", crate::dialogs::custom_dictionary::COMMAND, "ui.recolorDialog"]
        {
            app.run("shortcuts.set", json!({"id": id, "shortcut": "Cmd+Alt+Shift+F11", "force": true})).unwrap();
            app.run("shortcuts.export", json!({"path": "/sets/Mine.json"})).unwrap();
            let file: Value = serde_json::from_slice(&written.borrow_mut().pop().unwrap().1).unwrap();
            app.run("shortcuts.reset", json!({})).unwrap();
            app.run("shortcuts.import", json!({ "data": file })).unwrap();
            assert_eq!(row(&mut app, id).unwrap()["shortcut"], spelled("Cmd+Alt+Shift+F11"), "{id}");
        }
    }

    /// No two entries of Keyboard Shortcuts have the same English name. A command that an item of
    /// the menu bar runs takes that item's menu path (Window › Swatch Libraries › Other Library…), a
    /// command whose id extends another command's id takes that command's label (Character Style
    /// Options › Reset Panel), and the other entries that would share a name show their key, except
    /// the one an item of the menu bar runs: File › New… is the New Document dialog's entry, and
    /// `file.new` is File › New… (file.new). An entry whose name no other entry has keeps its group.
    /// A conflict in `shortcuts.set` names the entry that has the shortcut by its whole name.
    #[test]
    fn no_two_entries_have_the_same_name() {
        let all = entries();
        let mut by_name: HashMap<String, Vec<&str>> = HashMap::new();
        for e in all.iter() {
            by_name.entry(english_name(e)).or_default().push(e.key.as_str());
        }
        let shared: Vec<_> = by_name.into_iter().filter(|(_, keys)| keys.len() > 1).collect();
        assert!(shared.is_empty(), "{shared:?}");
        let shown = |id: &str| entry(id).map(|e| (e.group, e.label, e.shows_key));
        for (id, group) in [
            ("window.brushLibrary.other", "Window › Brush Libraries"),
            ("window.graphicStyleLibrary.other", "Window › Graphic Style Libraries"),
            ("window.swatchLibrary.other", "Window › Swatch Libraries"),
            ("window.symbolLibrary.other", "Window › Symbol Libraries"),
        ] {
            assert_eq!(shown(id), Some((group.into(), "Other Library…".into(), false)), "{id}");
        }
        assert_eq!(shown("ui.charStyleOptions.resetPanel"), Some(("Character Style Options".into(), "Reset Panel".into(), false)));
        assert_eq!(shown("ui.paraStyleOptions.resetPanel"), Some(("Paragraph Style Options".into(), "Reset Panel".into(), false)));
        assert_eq!(shown("file.newDialog"), Some(("File".into(), "New…".into(), false)));
        assert_eq!(shown("file.new"), Some(("File".into(), "New…".into(), true)));
        assert_eq!(shown("text.fitHeadline"), Some(("Type".into(), "Fit Headline".into(), false)));
        assert_eq!(shown("type.fitHeadline"), Some(("Type".into(), "Fit Headline".into(), true)));
        assert_eq!(shown("text.convertListToText"), Some(("Type".into(), "Convert to Text".into(), false)));
        assert_eq!(shown("type.convertListToText"), Some(("Type › Bullets and Numbering".into(), "Convert to Text".into(), false)));
        for id in ["file.exportInBackground", "file.openInBackground", "file.saveInBackground"] {
            assert_eq!(shown(id), Some(("File".into(), "Continue in Background".into(), true)), "{id}");
        }
        assert_eq!(shown("file.cancelExport"), Some(("File".into(), "Cancel Export".into(), false)));
        assert_eq!(shown("file.cancelSave"), Some(("File".into(), "Cancel Save".into(), false)));
        let e = entry("type.fitHeadline").unwrap();
        assert!(shown_name(&e).ends_with("Fit Headline (type.fitHeadline)"), "{}", shown_name(&e));
        let e = entry("text.fitHeadline").unwrap();
        assert!(shown_name(&e).ends_with("Fit Headline"), "{}", shown_name(&e));
        let (mut app, _ctx) = app();
        let set = |app: &mut VectorcraftApp, id: &str, shortcut: &str| app.run("shortcuts.set", json!({"id": id, "shortcut": shortcut}));
        set(&mut app, "window.swatchLibrary.other", "Cmd+Alt+Shift+F11").unwrap();
        let err = set(&mut app, "window.brushLibrary.other", "Cmd+Alt+Shift+F11").unwrap_err();
        assert!(err.ends_with("is already used by Window › Swatch Libraries › Other Library…"), "{err}");
        set(&mut app, "type.fitHeadline", "Cmd+Alt+Shift+F10").unwrap();
        let err = set(&mut app, "text.fitHeadline", "Cmd+Alt+Shift+F10").unwrap_err();
        assert!(err.ends_with("is already used by Type › Fit Headline (type.fitHeadline)"), "{err}");
    }

    /// An entry has the name its menu gives it: a command or an effect whose id has its own
    /// translation shows that one, not the translation of its English label.
    #[test]
    fn an_entry_shows_the_translation_of_its_own_id() {
        let pt = crate::i18n::Lang::from_code("pt-br").unwrap();
        for (key, id, english) in [("livePaint.merge", "livePaint.merge", "Merge"), ("effect:pathfinder.add", "pathfinder.add", "Add")] {
            let own = crate::i18n::tr_id(pt, id, english);
            assert_ne!(own, crate::i18n::tr(pt, english), "{id} has its own translation");
            let e = entry(key).unwrap();
            assert_eq!(crate::i18n::in_language(pt, || shown_label(&e).into_owned()), own, "{key}");
        }
    }

    /// A submenu of Object › Plug-ins that VectorCraft itself has is in the UI language, as the menu
    /// shows it, and no part of its entry's menu path is marked as the user's own.
    #[test]
    fn a_built_in_submenu_of_plug_ins_is_translated() {
        let de = crate::i18n::Lang::from_code("de").unwrap();
        let e = entry("addon.pathtools.cornerRemove").unwrap();
        let [object, plugins, tools] = ["Object", "Plug-ins", "Path Precision Tools"].map(|s| crate::i18n::tr(de, s));
        assert_ne!(tools, "Path Precision Tools");
        assert_eq!(crate::i18n::in_language(de, || shown_group(&e)), format!("{object} › {plugins} › {tools}"));
        let (path, own) = menu_path(&e, e.label.clone(), None);
        assert_eq!((path.join(" › "), own), (format!("{} › {}", e.group, e.label), 0..0));
    }

    /// The name of a plug-in with ` › ` in it is one part of the menu path of its items, and an entry
    /// in no menu has its label alone.
    #[test]
    fn a_plugin_name_with_the_path_separator_stays_one_part() {
        let row = |key: &str, group: &str| Entry {
            key: key.into(),
            label: "Go".into(),
            group: group.into(),
            is_tool: false,
            shows_key: false,
            english: None,
        };
        let (path, own) = menu_path(&row("plugin:a", "Object › Plug-ins › Batch › Output"), "Go".into(), None);
        assert_eq!((path, own), (["Object", "Plug-ins", "Batch › Output", "Go"].map(String::from).to_vec(), 2..4));
        assert_eq!(menu_path(&row("object.group", ""), "Go".into(), None), (vec!["Go".to_string()], 0..0));
    }

    #[test]
    fn a_missing_plugin_tools_label_is_marked_as_its_own_text() {
        let e = Entry {
            key: "tool:plugin.test.shortcuts.missing_tool".into(),
            label: "Open".into(),
            group: "Tools".into(),
            is_tool: true,
            shows_key: false,
            english: None,
        };
        assert!(plugin_tool(&e.key).is_none());
        let de = crate::i18n::Lang::from_code("de").unwrap();
        assert_ne!(crate::i18n::tr(de, "Open"), "Open");
        assert_eq!(crate::i18n::in_language(de, || shown_label(&e)), "Open");
        assert_eq!(menu_path(&e, e.label.clone(), None), (vec!["Tools".to_string(), "Open".to_string()], 1..2));
    }

    /// No two entries of Keyboard Shortcuts have the same name in any UI language: each catalog
    /// translates two different English names two different ways.
    #[test]
    fn no_two_entries_have_the_same_name_in_any_language() {
        let all = entries();
        let mut shared = vec![];
        let previous = crate::i18n::current();
        for lang in crate::i18n::Lang::all() {
            crate::i18n::set_current(lang);
            let mut by_name: HashMap<String, Vec<&str>> = HashMap::new();
            for e in all.iter() {
                by_name.entry(shown_name(e)).or_default().push(e.key.as_str());
            }
            shared.extend(by_name.into_iter().filter(|(_, keys)| keys.len() > 1).map(|(name, keys)| (lang.code(), name, keys)));
        }
        crate::i18n::set_current(previous);
        shared.sort();
        assert!(shared.is_empty(), "{} names: {shared:#?}", shared.len());
    }

    /// Two filter plug-ins with the same name in the same menu show their ids, and a third whose
    /// name is one of those names with the id stays apart from it. A filter with that name in
    /// another menu, or with a label that differs by its "…", shows no id.
    #[test]
    fn a_plugin_named_like_another_row_with_its_key_stays_apart() {
        let row = |key: &str, label: &str, group: &str| Entry {
            key: key.into(),
            label: label.into(),
            group: group.into(),
            is_tool: false,
            shows_key: false,
            english: None,
        };
        let menu = "Object › Plug-ins";
        let mut rows = vec![
            row("plugin:a", "Foo", menu),
            row("plugin:b", "Foo", menu),
            row("plugin:c", "Foo (plugin:a)", menu),
            row("plugin:d", "Bar", menu),
            row("plugin:e", "Foo", "Object › Plug-ins › Other"),
            row("plugin:f", "Foo…", menu),
        ];
        distinct_names(&mut rows);
        let names: Vec<String> = rows.iter().map(english_name).collect();
        assert_eq!(
            names,
            [
                "Object › Plug-ins › Foo (plugin:a)",
                "Object › Plug-ins › Foo (plugin:b)",
                "Object › Plug-ins › Foo (plugin:a) (plugin:c)",
                "Object › Plug-ins › Bar",
                "Object › Plug-ins › Other › Foo",
                "Object › Plug-ins › Foo…"
            ]
        );
    }

    /// The entries are built again when the UI language changes, so Keyboard Shortcuts lists
    /// plug-in items in the new language.
    #[test]
    fn the_entries_are_built_again_when_the_language_changes() {
        let (en, again, de) = with_steady_plugins(|| {
            let en = snapshot();
            let again = snapshot();
            crate::i18n::set_current(crate::i18n::Lang::from_code("de").unwrap());
            let de = snapshot();
            crate::i18n::set_current(crate::i18n::Lang::EN);
            (en, again, de)
        });
        assert!(Arc::ptr_eq(&en, &again), "kept while nothing changes");
        assert_eq!((en.lang, de.lang), ("en", "de"));
    }

    /// A shortcut conflict names a translated plug-in's filter and command by the manifest's own
    /// text, as status and error messages name every entry in English, while Keyboard Shortcuts
    /// lists them in the UI language.
    #[test]
    fn a_shortcut_conflict_names_a_translated_plugin_by_its_own_text() {
        let (mut app, ctx) = app();
        let id = "test.shortcuts.translated.conflict";
        // Use unique names because tests share the registry.
        let manifest = format!(
            r#"{{"id":"{id}","name":"Neaten","kind":"filter","commands":[{{"id":"grow","label":"Grow Rim"}}],"translations":{{"de":{{"name":"Ordnen › Alles","commands":{{"grow":{{"label":"Rand wachsen"}}}}}}}}}}"#
        );
        let module = wat::parse_str(vectorcraft_plugins::wat::returning(&manifest, r#"{"objects":[]}"#)).unwrap();
        app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&module)})).unwrap();
        // A frame gives the window's keymap the plug-in's entries.
        crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
        let (grow, own) = (format!("plugin.{id}.grow"), format!("plugin:{id}"));
        let set = |app: &mut VectorcraftApp, id: &str, shortcut: Value| app.run("shortcuts.set", json!({"id": id, "shortcut": shortcut}));
        crate::i18n::set_current(crate::i18n::Lang::from_code("de").unwrap());
        let mut conflict = |first: &str, second: &str| {
            set(&mut app, first, json!("Cmd+Alt+Shift+F7")).unwrap();
            let err = set(&mut app, second, json!("Cmd+Alt+Shift+F7")).unwrap_err();
            set(&mut app, first, Value::Null).unwrap();
            err
        };
        let (by_command, by_filter) = (conflict(&grow, &own), conflict(&own, &grow));
        let command = entry(&grow);
        crate::i18n::set_current(crate::i18n::Lang::EN);
        app.run("plugin.remove", json!({"id": id})).unwrap();
        let command = command.expect("the command has a shortcut entry");
        assert_eq!(command.group, "Object › Plug-ins › Ordnen › Alles");
        assert_eq!(command.label, "Rand wachsen");
        assert!(by_command.ends_with("is already used by Object › Plug-ins › Neaten › Grow Rim"), "{by_command}");
        assert!(by_filter.ends_with("is already used by Object › Plug-ins › Neaten › Neaten"), "{by_filter}");
    }

    /// A command with items in more than one menu is shown under the path of its first item with
    /// no params, or else of its first item: Recolor Artwork… under Edit › Edit Colors, not Edit ›
    /// Edit Colors › Recolor with Preset.
    #[test]
    fn a_command_on_several_items_takes_the_path_of_its_item_with_no_params() {
        let item = |path: &str, p: Value| (path.to_string(), p);
        let items = [item("A › B", json!({"x": 1})), item("A › C", Value::Null), item("A › D", json!({}))];
        assert_eq!(chosen_path(&items), Some("A › C"));
        assert_eq!(chosen_path(&[item("A › B", json!({"x": 1})), item("A › C", json!({"x": 2}))]), Some("A › B"));
        assert_eq!(chosen_path(&[]), None);
        assert_eq!(menu_bar_path("ui.recolorDialog"), Some("Edit › Edit Colors"));
    }

    /// A command the editor lists only with a shortcut (Transparency needs a value) takes a hold
    /// shortcut only with one, and loses its hold, as it stops being listed, when the shortcut is
    /// taken away: by clearing it or by giving it to another command.
    #[test]
    fn a_hold_shortcut_needs_a_listed_entry() {
        let (mut app, _ctx) = app();
        assert!(needs_a_value("transparency.set"));
        let sets = app.ui.shortcut_sets.clone();
        let r = app.run("shortcuts.set", json!({"id": "transparency.set", "hold": "Q"}));
        assert!(r.is_err(), "{r:?}");
        assert_eq!(app.ui.shortcut_sets, sets);
        app.run("shortcuts.set", json!({"id": "transparency.set", "shortcut": "Cmd+Alt+Shift+F9", "hold": "Q", "force": true})).unwrap();
        assert_eq!(row(&mut app, "transparency.set").unwrap()["hold"], spelled("Q"));
        app.run("shortcuts.set", json!({"id": "transparency.set", "shortcut": ""})).unwrap();
        assert!(row(&mut app, "transparency.set").is_none(), "no longer listed");
        // The key is free for another command, with no conflict left behind.
        app.run("shortcuts.set", json!({"id": "paint.swap", "hold": "Q"})).unwrap();
        assert_eq!(app.run("shortcuts.conflicts", json!({})).unwrap(), json!([]));
        app.run("shortcuts.set", json!({"id": "transparency.set", "shortcut": "Cmd+Alt+Shift+F9", "hold": "Shift+Q"})).unwrap();
        app.run("shortcuts.set", json!({"id": "edit.duplicate", "shortcut": "Cmd+Alt+Shift+F9", "force": true})).unwrap();
        let km = current_keymap(&app).unwrap();
        assert!(km.bindings(&command_of("transparency.set")).is_empty(), "the hold went with the shortcut");
        assert_eq!(row(&mut app, "paint.swap").unwrap()["hold"], spelled("Q"));
    }

    /// An imported set can give Export Cut File, which needs a value, a hold shortcut alone. The
    /// text file leaves its row out, as the CSV file does, and keeps the holds of listed commands.
    /// With a shortcut as well, the row is in both files.
    #[test]
    fn the_text_file_leaves_out_an_unlisted_command_with_only_a_hold() {
        let files = |shortcuts: Value| {
            let set = json!({"overrides": shortcuts, "holds": {"cut.export": "X", "paint.swap": "Y"}});
            let mut keymap = keymap_with(import_json(&set).unwrap().1);
            keymap.set_holds(true);
            assert_eq!(keymap.bindings(&command_of("cut.export")).last().map(|b| b.trigger.is_hold()), Some(true), "the set has the hold");
            let file = |format| String::from_utf8(export_text_file(format, &keymap, "Studio", PageSize::A4).unwrap()).unwrap();
            [file(TextFormat::Text), file(TextFormat::Csv)]
        };
        let swap = shown_label(&entry("paint.swap").unwrap()).into_owned();
        for text in files(json!({})) {
            assert!(!text.contains("Export Cut File"), "a hold alone does not list it: {text}");
            assert!(text.contains(&swap), "the listed command keeps its row: {text}");
        }
        for text in files(json!({"cut.export": "Cmd+Alt+Shift+F10"})) {
            assert!(text.contains("Export Cut File"), "a shortcut lists it: {text}");
        }
        let lists = |key: &str, shortcut: &str| {
            let mut set = Overrides::new();
            assert!(set.insert(key, vec![shortcut.to_string()]));
            listed(&keymap_with(set), &entry("cut.export").unwrap())
        };
        assert!(lists("cut.export", "Application: Cmd+Alt+Shift+F10"), "a shortcut saved with its context lists it");
        assert!(!lists("cut.export", "No Such Panel: Cmd+Alt+Shift+F10"), "a shortcut the keymap drops does not");
        assert!(lists("cut.export {}", "Cmd+Alt+Shift+F10"), "another spelling of the command in the set counts too");
        let mut set = Overrides::new();
        assert!(set.insert("cut.export {}", vec!["Cmd+Alt+Shift+F10".to_string()]));
        let (mut app, _ctx) = app();
        app.shortcut_overrides = set.into();
        assert_eq!(row(&mut app, "cut.export").unwrap()["overridden"], true, "and is an override in shortcuts.list");
    }

    /// Export Text's line of entry `key`: its name as the dialog shows it, a tab and `keys`.
    fn text_row(key: &str, keys: &str) -> String {
        format!("{}\t{keys}", shown_name(&entry(key).unwrap_or_else(|| panic!("no entry {key}"))))
    }

    /// Export Text has the set's name, then the Tools and the Menu Commands rows that `shortcuts.list` has, in its order.
    /// A row without a shortcut, by default or because the set takes it away, ends after the tab.
    #[test]
    fn export_text_lists_the_tools_and_then_the_menu_commands() {
        let keymap = keymap_with(overrides(json!({"edit.preferences": "Cmd+Alt+Shift+F10", "edit.undo": ""})));
        let (text, tools, commands) = with_steady_plugins(|| {
            let all = snapshot();
            let names = |tools: bool| all.entries.iter().filter(|e| e.is_tool == tools && listed(&keymap, e)).map(shown_name).collect::<Vec<_>>();
            (text_list(&keymap, PRESETS[0]), names(true), names(false))
        });
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[..4], ["Keyboard Shortcuts", "Set: VectorCraft Defaults", "", "Tools"]);
        let end = 4 + tools.len();
        assert_eq!(lines[end..end + 2], ["", "Menu Commands"]);
        let named = |lines: &[&str]| lines.iter().map(|line| line.split('\t').next().unwrap_or_default().to_string()).collect::<Vec<_>>();
        assert_eq!(named(&lines[4..end]), tools);
        assert_eq!(named(&lines[end + 2..]), commands);
        assert!(text.ends_with('\n'));

        assert_eq!(default_of("align.horizontalLeft"), None);
        let preferences = parse_chord("Cmd+Alt+Shift+F10").unwrap().display(crate::keymap::platform());
        for (key, keys) in [("tool:pen", "P"), ("edit.preferences", preferences.as_str()), ("edit.undo", ""), ("align.horizontalLeft", "")] {
            let row = text_row(key, keys);
            assert!(lines.contains(&row.as_str()), "{row:?} is no line of {text}");
        }
    }

    /// The shortcuts of a row share one column of Export Text. A hold shortcut has the next one, and is left out while
    /// holds do not act.
    #[test]
    fn export_text_gives_a_hold_shortcut_a_column_of_its_own() {
        let (f9, f10) = ("Cmd+Alt+Shift+F9", "Cmd+Alt+Shift+F10");
        let mut set = Overrides::new();
        assert!(set.insert("paint.swap", vec![spelled(f9), spelled(f10), "Hold Y".to_string()]));
        let shown = [f9, f10].map(|text| parse_chord(text).unwrap().display(crate::keymap::platform())).join(" · ");
        for (holds, keys) in [(true, format!("{shown}\tHold Y")), (false, shown)] {
            let mut keymap = keymap_with(set.clone());
            keymap.set_holds(holds);
            let (text, row) = with_steady_plugins(|| (text_list(&keymap, "Studio"), text_row("paint.swap", &keys)));
            assert!(text.lines().any(|line| line == row), "{row:?} is no line of {text}");
        }
    }

    /// Export Text has a command of a shared component, which `shortcuts.list` leaves out, while the set gives the command
    /// a shortcut or takes its shortcuts away.
    #[test]
    fn export_text_lists_a_shared_components_command_that_the_set_changes() {
        let (app, _ctx) = app();
        let window = current_keymap(&app).unwrap();
        let zoom = window.catalog().iter().find(|def| def.scope.as_str() == "canvasView").expect("a command of the shared canvas");
        let lines = |set: Overrides| -> Vec<String> {
            let keymap = editable_keymap(&window, set);
            let text = with_steady_plugins(|| text_list(&keymap, "Studio"));
            text.lines().filter(|line| line.split('\t').next() == Some(zoom.label.as_str())).map(str::to_string).collect()
        };
        assert_eq!(lines(Overrides::new()), [""; 0]);
        let chord = "Cmd+Alt+Shift+F10";
        let shown = parse_chord(chord).unwrap().display(crate::keymap::platform());
        for (texts, keys) in [(vec![spelled(chord)], shown.as_str()), (vec![], "")] {
            let mut set = Overrides::new();
            assert!(set.insert(zoom.command.key(), texts));
            assert_eq!(lines(set), [format!("{}\t{keys}", zoom.label)]);
        }
    }

    /// The exports name the context of a shortcut that is for another one than its command's own, as the dialog does.
    #[test]
    fn exports_name_the_context_of_a_shortcut_outside_its_commands_own() {
        let (app, _ctx) = app();
        let [f9, f10, f11] = ["Cmd+Alt+Shift+F9", "Cmd+Alt+Shift+F10", "Cmd+Alt+Shift+F11"];
        let shown = |text: &str| parse_chord(text).unwrap().display(crate::keymap::platform());
        let mut set = Overrides::new();
        assert!(set.insert("typeEditor.commit", vec![format!("Application: {}", spelled(f9))]));
        assert!(set.insert("paint.swap", vec![spelled(f10), format!("typeEditor: {}", spelled(f11)), "typeEditor: Hold Y".to_string()]));
        let mut keymap = editable_keymap(&current_keymap(&app).unwrap(), set);
        keymap.set_holds(true);
        let swap = [format!("{} · {} (typeEditor)", shown(f10), shown(f11)), "Hold Y (typeEditor)".to_string()];
        assert_eq!(shown_bindings(&keymap, "paint.swap"), swap.join(" · "));
        let (text, row) = with_steady_plugins(|| (text_list(&keymap, "Studio"), text_row("paint.swap", &swap.join("\t"))));
        for row in [row, format!("Commit Text\t{} (Application)", shown(f9))] {
            assert!(text.lines().any(|line| line == row), "{row:?} is no line of {text}");
        }
    }

    /// A tab or a line break in a set's name does not start another column or line of Export Text.
    #[test]
    fn export_text_keeps_the_sets_name_on_its_line() {
        let text = text_list(&keymap_with(Overrides::new()), "Studio\tone\nTwo");
        assert_eq!(text.lines().take(4).collect::<Vec<_>>(), ["Keyboard Shortcuts", "Set: Studio one Two", "", "Tools"]);
    }

    /// A command that needs a value is listed in the editor once the user gives it a key, but the
    /// command search still leaves it out: a pick gives it no value.
    #[test]
    fn a_command_given_a_key_that_needs_a_value_is_no_pick() {
        let saved = keymap_with(overrides(json!({"document.setUnits": "Cmd+Alt+Shift+F12"})));
        let entry = entries().iter().find(|e| e.key == "document.setUnits").cloned().expect("the editor has a row for it");
        assert!(!listed(&keymap_with(Overrides::new()), &entry) && listed(&saved, &entry));
        assert!(needs_a_value("document.setUnits"));
        assert!(crate::palette::items().iter().all(|(_, id)| id != "document.setUnits"));
    }

    #[test]
    fn percentage_scaling_is_listed_under_the_transform_panel() {
        let scale = entry(crate::panels::transform::SCALE_PERCENTAGE).expect("percentage scaling has a shortcut entry");
        assert_eq!(scale.group, "Window › Transform");
        assert!(listed(&keymap_with(Overrides::new()), &scale));
        assert_ne!(scale.group, entry("object.scale").unwrap().group, "panel scaling keeps its own reference point");
    }

    /// A command no menu holds is grouped under the menu path of the item of the menu bar that runs
    /// it, or under the menu or panel it belongs to: no entry's group is a run-together id part
    /// such as "Ui", "ImageTrace" or "ThreeD".
    #[test]
    fn commands_no_menu_holds_are_grouped_by_their_menu_or_panel() {
        let menu_less =
            |key: &str| vectorcraft_engine::find_command(key).map_or_else(|| menus::UI_COMMANDS.iter().any(|c| c.0 == key), |c| c.menu.is_empty());
        let mut names: HashSet<String> = ["Tools", "Window"].into_iter().map(String::from).collect();
        names.extend(crate::state::all_panels().map(|(_, label)| label.to_string()));
        names.extend(menus::menu_tree().into_iter().map(|(top, _)| top.to_string()));
        names.extend(menu_bar_paths().values().flatten().flat_map(|(path, _)| path.split(" › ")).map(String::from));
        // A dialog's commands go under its command's label: Recolor Artwork, Character Style Options.
        let labels = menus::UI_COMMANDS.iter().map(|c| c.1).chain(vectorcraft_engine::command_specs().iter().map(|c| c.label));
        names.extend(labels.map(|label| label.trim_end_matches('…').to_string()));
        let mut wrong = vec![];
        for e in entries().iter().filter(|e| !e.is_tool && !e.key.contains(':') && menu_less(&e.key)) {
            if let Some(path) = menu_bar_path(&e.key)
                && e.group != path
            {
                wrong.push(format!("{}: {} is not under {path}", e.key, e.group));
            }
            for part in e.group.split(" › ") {
                let one_word = !part.contains(' ') && part.chars().skip(1).all(|c| !c.is_uppercase());
                if !names.contains(part) && (!one_word || ["Ui", "App", "Addon", "Css", "Plugin"].contains(&part)) {
                    wrong.push(format!("{}: {}", e.key, e.group));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        // Every row of GROUPS groups a listed command.
        let unused: Vec<_> = GROUPS
            .iter()
            .filter(|(key, _)| !entries().iter().any(|e| if key.ends_with('.') { e.key.starts_with(key) } else { e.key == *key }))
            .collect();
        assert!(unused.is_empty(), "{unused:?}");
        let group = |id: &str| entry(id).map(|e| e.group);
        assert_eq!(group("ui.recolorDialog").as_deref(), Some("Edit › Edit Colors"));
        assert_eq!(group("ui.rename").as_deref(), Some("Window › Layers"));
        assert_eq!(group("ui.justification").as_deref(), Some("Window › Paragraph"));
        assert_eq!(group("ui.conceptVector.cancel").as_deref(), Some("Window › Concept to Vector"));
        assert_eq!(group("addon.pathtools.cornerRemove").as_deref(), Some("Object › Plug-ins › Path Precision Tools"));
    }

    #[test]
    fn builtin_shortcut_set_labels_follow_the_interface_language() {
        let (app, _) = app();
        let keymap = current_keymap(&app).unwrap();
        let previous = crate::i18n::current();
        let japanese = crate::i18n::Lang::from_code("ja").unwrap();
        crate::i18n::set_current(japanese);
        let labels = options().builtin_set_labels;
        let text = |name| String::from_utf8(export_text_file(TextFormat::Text, &keymap, name, PageSize::A4).unwrap()).unwrap();
        let built_in = text(PRESETS[0]);
        let custom = text("Studio Set");
        crate::i18n::set_current(previous);
        assert_eq!(labels.get(PRESETS[0]).map(String::as_str), Some("VectorCraft の初期設定"));
        assert_eq!(labels.get(PRESETS[1]).map(String::as_str), Some("クラシックの初期設定"));
        assert_eq!(labels.len(), PRESETS.len(), "only built-in names are translated");
        assert!(built_in.lines().nth(1).is_some_and(|line| line.ends_with(" VectorCraft の初期設定")), "{:?}", built_in.lines().nth(1));
        assert!(custom.lines().nth(1).is_some_and(|line| line.ends_with(" Studio Set")), "{:?}", custom.lines().nth(1));
    }
}
