//! The menu bar's items as a toolbar made with New Toolbar holds them: the id each one has as a
//! command button, what a click on it runs, and the icon it shows.
//!
//! An item the Command Palette lists has its palette id there (`object.group`, `panel:layers`,
//! `effect:stylize.dropShadow`). An item that gives its command params of its own (Object › Align ›
//! Horizontal Align Left) has the command's key, its id and then its params as JSON
//! (`object.align {"horizontal":"left"}`). An item that is not built yet has `menu:` and its English
//! menu path (`menu:Object › Path › New Item…`), which finds the item in the same place once it is
//! built.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use craft::keymap::{Chord, CommandRef};
use craft::menu::{Item, LayoutOptions, Menu, MenuBar, Node, Target, layout};
use craft::ui::menu::HelpEntry;
use serde_json::{Value, json};

use super::icons::{ICONS, slot_icon};
use crate::VectorcraftApp;
use crate::i18n::{Lang, LangExt as _};
use crate::icons::ToolIcons;
use crate::menus::{self, TODO};
use crate::palette::{self, ButtonText};
use crate::scripts_menu::ScriptRow;
use crate::shortcut_editor;

/// The start of the id of an item that is not built yet.
const BY_PATH: &str = "menu:";

/// An item of the menu bar that a toolbar can hold.
#[derive(Clone, Debug)]
pub(crate) struct MenuBarItem {
    /// Its id among a toolbar's command buttons.
    pub id: String,
    /// The command its row in the menu bar holds.
    pub command: CommandRef,
    /// Its English label.
    pub label: String,
    /// The English titles of the menu and the submenus that hold it.
    pub path: Vec<String>,
}

impl MenuBarItem {
    /// Whether the item does something: `false` for an item that is not built yet.
    pub(crate) fn built(&self) -> bool {
        self.command.id != TODO
    }

    /// What a click on its button runs: what a click on its row in the menu bar runs. A "…" item
    /// with params of its own opens its dialog on them.
    pub(crate) fn run(&self) -> CommandRef {
        if !self.built() {
            return self.command.clone();
        }
        let (id, params) = menus::click_target(&self.label, &self.command.id, &self.command.params);
        if id == self.command.id { self.command.clone() } else { CommandRef::with_params(id, params) }
    }

    /// Its label in `lang`, as the menus draw it.
    pub(crate) fn shown_label(&self, lang: Lang) -> String {
        let field = |key: &str| self.command.params.get(key).and_then(Value::as_str);
        if let Some(label) = field("effect").and_then(|effect| crate::i18n::effect_menu_label(lang, effect)) {
            return label;
        }
        // The Settings pages read `Page…`.
        if let ("edit.preferences", Some(page)) = (self.command.id.as_str(), field("category")) {
            return format!("{}…", crate::i18n::tr(lang, page));
        }
        // A script has its file's name.
        if self.is_script() {
            return self.label.clone();
        }
        crate::i18n::tr_id(lang, &self.command.id, &self.label).to_string()
    }

    /// Whether the item runs a script of the Scripts folder.
    fn is_script(&self) -> bool {
        self.command.id == crate::scripts_menu::COMMAND
    }

    /// The titles of the menus that hold it in `lang`: the subfolders after File › Scripts keep their names.
    pub(crate) fn shown_path(&self, lang: Lang) -> Vec<String> {
        let translated = if self.is_script() { 2 } else { self.path.len() };
        let shown = |(at, title): (usize, &String)| if at < translated { crate::i18n::tr(lang, title).to_string() } else { title.clone() };
        self.path.iter().enumerate().map(shown).collect()
    }

    /// What its button shows in `lang`.
    fn text(&self, lang: Lang) -> ButtonText {
        let full = self.shown_label(lang);
        let name = format!("{} › {full}", self.shown_path(lang).join(" › "));
        let label = if self.is_script() { full } else { palette::without_ellipsis(&full).to_string() };
        ButtonText { label, name, command: self.run() }
    }
}

/// A row of the Add Menu Item submenu.
#[derive(Clone, Debug)]
pub(crate) enum Row {
    /// The item at this place in [`MenuBarItems::items`], by the English label its row has on this
    /// platform (Quit VectorCraft on macOS, where Windows has Exit).
    Item(usize, String),
    /// A menu or submenu, by its English title.
    Menu(String, Vec<Row>),
    /// A dividing line between two groups of rows.
    Divider,
    /// A caption over the rows that follow it, by its English text.
    Heading(String),
}

impl Row {
    /// What the row is to [`grouped`].
    fn part(&self) -> Part {
        match self {
            Row::Item(..) | Row::Menu(..) => Part::Entry,
            Row::Divider => Part::Divider,
            Row::Heading(_) => Part::Heading,
        }
    }
}

/// What a row of a menu copied from the menu bar is to [`grouped`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    /// An item or a submenu.
    Entry,
    /// A dividing line.
    Divider,
    /// A caption over the entries after it.
    Heading,
}

/// `rows` without the dividers and headings that have lost their entries: no divider is first, last or next to another,
/// and a heading has an entry before the next heading or divider. Rows with no entry give an empty list.
pub(crate) fn grouped<T>(rows: Vec<T>, part: impl Fn(&T) -> Part) -> Vec<T> {
    let mut out = Vec::new();
    let (mut divider, mut heading) = (None, None);
    for row in rows {
        match part(&row) {
            Part::Divider => {
                heading = None;
                divider = (!out.is_empty()).then_some(row);
            }
            Part::Heading => heading = Some(row),
            Part::Entry => {
                out.extend(divider.take());
                out.extend(heading.take());
                out.push(row);
            }
        }
    }
    out
}

/// The menu bar's items that a toolbar can hold.
#[derive(Debug)]
pub(crate) struct MenuBarItems {
    /// Items in menu bar order, followed by scripts named only by a shortcut or button.
    pub items: Vec<MenuBarItem>,
    /// How many items are listed in the menu bar, before any unlisted scripts.
    listed: usize,
    /// The menus as Add Menu Item shows them: those of the platform's menu bar.
    pub rows: Vec<Row>,
    /// The place in `items` of the first item with each id.
    by_id: HashMap<String, usize>,
    /// The place in `items` of the item at each full menu path (`Object › Group`).
    by_path: HashMap<String, usize>,
    /// The place in `items` of the first item with each command, by the command's key.
    by_command: HashMap<String, usize>,
}

impl MenuBarItems {
    /// The items of `menus`, a menu bar's menus by their titles, with the rows `target` shows.
    fn of(menus: Vec<(&'static str, Vec<Node>)>, target: Target) -> MenuBarItems {
        let mut out = MenuBarItems {
            items: Vec::new(),
            listed: 0,
            rows: Vec::new(),
            by_id: HashMap::new(),
            by_path: HashMap::new(),
            by_command: HashMap::new(),
        };
        for (title, nodes) in &menus {
            out.add_all(nodes, &mut vec![title.to_string()]);
        }
        out.listed = out.items.len();
        let bar = MenuBar::new(menus.into_iter().map(|(title, nodes)| Menu::new(title, nodes).role(menus::model::role(title))).collect());
        for menu in layout(&bar, target, &LayoutOptions::new(menus::model::APP_NAME)).bar.menus {
            let rows = rows_of(&menu.children, &out.by_command);
            if !rows.is_empty() {
                out.rows.push(Row::Menu(menu.title, rows));
            }
        }
        out
    }

    /// Adds the items of `nodes`, the rows of the menu at `path`, that a toolbar can hold.
    fn add_all(&mut self, nodes: &[Node], path: &mut Vec<String>) {
        for node in nodes {
            match node {
                Node::Item(item) if left_out(item).is_none() => self.add(item, path),
                Node::Submenu { label, children, .. } => {
                    path.push(label.clone());
                    self.add_all(children, path);
                    path.pop();
                }
                _ => {}
            }
        }
    }

    /// Adds `item` of the menu at `path`.
    fn add(&mut self, item: &Item, path: &[String]) {
        let at = self.items.len();
        let full = format!("{} › {}", path.join(" › "), item.label);
        let id = id_of(item, &full);
        self.by_id.entry(id.clone()).or_insert(at);
        self.by_path.entry(full).or_insert(at);
        self.by_command.entry(item.command.key()).or_insert(at);
        self.items.push(MenuBarItem { id, command: item.command.clone(), label: item.label.clone(), path: path.to_vec() });
    }

    /// The item with the id `id`: one saved while its item was not built is the item in the same
    /// place now, and a command's id with its params is the item that gives it those.
    pub(crate) fn find(&self, id: &str) -> Option<&MenuBarItem> {
        let by_path = || self.by_path.get(id.strip_prefix(BY_PATH)?);
        let by_command = || self.by_command.get(&CommandRef::parse_key(id).filter(|_| id.contains(' '))?.key());
        let at = self.by_id.get(id).or_else(by_path).or_else(by_command)?;
        self.items.get(*at)
    }

    /// The full name `name` of the Command Palette's result `id` with the menus that hold its row in front of the
    /// label, for a panel and a `window.` command that has a row. `name` for any other result.
    pub(crate) fn placed_name(&self, id: &str, name: String) -> String {
        let in_window = id.starts_with("panel:") || id.starts_with("window.");
        let Some(item) = self.find(id).filter(|_| in_window) else { return name };
        let label = name.rsplit(" › ").next().unwrap_or(&name);
        format!("{} › {label}", item.shown_path(crate::i18n::current()).join(" › "))
    }

    /// Adds the scripts of `rows` that the menus do not list: a toolbar's button or a shortcut names them.
    fn add_unlisted(&mut self, rows: &[ScriptRow]) {
        for row in rows.iter().filter(|row| !row.listed) {
            if !self.by_command.contains_key(&row.command.key()) {
                self.add(&Item::new(row.command.clone(), row.label.clone()), &row.path);
            }
        }
    }

    /// The title of the submenu `title` with the rows `inner` in `lang`: a subfolder of the Scripts
    /// folder keeps its name.
    pub(crate) fn shown_title(&self, title: &str, inner: &[Row], lang: Lang) -> String {
        if self.only_scripts(inner) { title.to_string() } else { crate::i18n::tr(lang, title).to_string() }
    }

    /// Whether the entries of `rows` are scripts and nothing else: File › Scripts itself also has Other Script….
    fn only_scripts(&self, rows: &[Row]) -> bool {
        let mut entries = rows.iter().filter(|row| row.part() == Part::Entry).peekable();
        entries.peek().is_some()
            && entries.all(|row| match row {
                Row::Item(at, _) => self.items.get(*at).is_some_and(MenuBarItem::is_script),
                Row::Menu(_, inner) => self.only_scripts(inner),
                Row::Divider | Row::Heading(_) => false,
            })
    }
}

/// The rows of Add Menu Item for `nodes`, rows of the laid-out menu bar: the items in `places`, by
/// their commands' keys, in the groups the menu bar has them in ([`grouped`]). A submenu with no such item is left out.
/// The list excludes items that macOS adds, such as Minimize and Hide VectorCraft.
fn rows_of(nodes: &[Node], places: &HashMap<String, usize>) -> Vec<Row> {
    let mut rows = Vec::new();
    for node in nodes {
        match node {
            Node::Item(item) => rows.extend(places.get(&item.command.key()).map(|at| Row::Item(*at, item.label.clone()))),
            Node::Submenu { label, children, .. } => {
                let inner = rows_of(children, places);
                if !inner.is_empty() {
                    rows.push(Row::Menu(label.clone(), inner));
                }
            }
            Node::Separator => rows.push(Row::Divider),
            Node::Heading(label) => rows.push(Row::Heading(label.clone())),
            _ => {}
        }
    }
    grouped(rows, Row::part)
}

/// The id of the button saved or asked for as `id`: that of the item a menu path or a command with
/// params finds ([`MenuBarItems::find`]), and `id` for any other. The path can be the item's place in either layout of
/// the Window menu ([`menu_bar_items_with_panels`]).
pub(crate) fn current_id(id: &str) -> String {
    let found_in = |one_list| menu_bar_items_with_panels(one_list).find(id).map(|item| item.id.clone());
    // No other id has a space in it.
    let found = if id.contains(' ') { found_in(false).or_else(|| found_in(true)) } else { None };
    found.unwrap_or_else(|| id.to_string())
}

/// Whether `id` is a button a toolbar held before and holds no more: Select Slices and Highlight
/// Variable, which without params clear the choice their names say they make, a query whose answer
/// a click drops ([`shortcut_editor::UI_ANSWERS`]), and the read-only Custom row of the snapping
/// presets.
pub(super) fn retired(id: &str) -> bool {
    ["object.slice.select", "variable.highlight"].contains(&id) || shortcut_editor::UI_ANSWERS.contains(&id) || names_custom_preset(id)
}

/// Does the saved button `id` name the Custom row of the snapping presets ([`is_custom_preset`])?
pub(crate) fn names_custom_preset(id: &str) -> bool {
    CommandRef::parse_key(id).is_some_and(|c| is_custom_preset(&c))
}

/// Is `command` the Custom row of View › Snapping › Presets, which shows that the switches match no
/// preset and never runs?
fn is_custom_preset(command: &CommandRef) -> bool {
    use menus::snapping_presets::{COMMAND, CUSTOM};
    command.id == COMMAND && command.params.get("preset").and_then(Value::as_str) == Some(CUSTOM.0)
}

/// The id of the button saved as `id`: that of the command that asks for the values of a command a
/// click can't run without them ([`shortcut_editor::stand_in`]), when a toolbar can hold that
/// command, and [`current_id`] for any other. A Save Swatch Library… button saved as
/// `swatch.library.save` opens the Save Swatch Library dialog.
pub(crate) fn saved_id(id: &str) -> String {
    shortcut_editor::stand_in(id)
        .map(|c| current_id(&crate::keymap::entry_key(&c)))
        .filter(|stand_in| can_hold(stand_in))
        .unwrap_or_else(|| current_id(id))
}

/// Every shortcut of the menu bar's row of the button `id`, or those of a command with no row.
pub(crate) fn shortcuts(app: &VectorcraftApp, id: &str) -> Arc<[Chord]> {
    match menu_bar_items().find(id) {
        Some(item) => menus::all_item_shortcuts(app, &item.command.id, &item.command.params),
        None => menus::all_shortcuts_of(app, id),
    }
}

/// The menu bar's items that a toolbar can hold, for a caller that shows no menu path: the ids and what the items run
/// are the same in both layouts of the Window menu.
pub(crate) fn menu_bar_items() -> Arc<MenuBarItems> {
    menu_bar_items_with_panels(false)
}

/// The menu bar's items that a toolbar can hold, with the Window menu's panels in one list (`one_list`) or some of them
/// in submenus. Each layout is built again when the interface language changes (the Window menu is in the language's
/// order) and when the scripts do ([`crate::scripts_menu::rows`]).
pub(crate) fn menu_bar_items_with_panels(one_list: bool) -> Arc<MenuBarItems> {
    type Kept = (&'static str, Arc<[ScriptRow]>, Arc<MenuBarItems>);
    static GROUPED: Mutex<Option<Kept>> = Mutex::new(None);
    static ONE_LIST: Mutex<Option<Kept>> = Mutex::new(None);
    let layout = if one_list { &ONE_LIST } else { &GROUPED };
    let lang = crate::i18n::current().code();
    // Read before the menus are walked: a listing that comes during the walk builds the items again.
    let scripts = crate::scripts_menu::rows();
    let current = |(code, rows, _): &&Kept| *code == lang && (Arc::ptr_eq(rows, &scripts) || **rows == *scripts);
    let kept = layout.lock().ok().and_then(|kept| kept.as_ref().filter(current).map(|(.., items)| items.clone()));
    kept.unwrap_or_else(|| {
        let mut items = MenuBarItems::of(menus::menu_tree_with_panels(one_list), Target::current());
        items.add_unlisted(&scripts);
        let items = Arc::new(items);
        if let Ok(mut kept) = layout.lock() {
            *kept = Some((lang, scripts.clone(), items.clone()));
        }
        items
    })
}

/// Can a toolbar hold a button for `id`: a Command Palette result ([`palette::is_command`]) or an
/// item of the menu bar?
pub(crate) fn can_hold(id: &str) -> bool {
    palette::is_command(id) || menu_bar_items().find(id).is_some()
}

/// The listed menu bar items that the Command Palette omits, one entry per id in `lang`, for Add
/// Command's search. Their paths follow the layout of the Window menu ([`menu_bar_items_with_panels`]).
pub(crate) fn search_entries(lang: Lang, one_list: bool) -> Vec<HelpEntry> {
    let items = menu_bar_items_with_panels(one_list);
    let mut seen = HashSet::new();
    items.items[..items.listed]
        .iter()
        .filter(|item| !palette::is_command(&item.id) && seen.insert(item.id.as_str()))
        .map(|item| {
            HelpEntry::new(item.run(), item.shown_label(lang))
                .with_english(item.label.clone())
                .with_path(item.shown_path(lang))
                .with_ids([item.id.clone()])
        })
        .collect()
}

/// Why a toolbar can't hold the menu bar's `item`; none when it can. Rows that list the user's own
/// things come and go with them, the language rows change the whole interface, and the snapping
/// presets' Custom row never runs. A script of the Scripts folder can be held: its button names the
/// file by its path below the folder.
pub(crate) fn left_out(item: &Item) -> Option<&'static str> {
    let (id, params) = (item.command.id.as_str(), &item.command.params);
    match id {
        TODO => None,
        menus::PLACEHOLDER => Some("a row that stands for an empty list"),
        "app.language" => Some("an interface language, which is set once"),
        // Type › Size, and not Type › Font.
        "text.setStyle" if params.get("size").is_some() => None,
        "text.setStyle" => Some("a font"),
        // The tree lists no document's filters, so these are the default ones.
        "svgFilter.apply" => None,
        crate::scripts_menu::COMMAND if crate::scripts_menu::script_of(id, params).is_some() => None,
        crate::scripts_menu::COMMAND => Some("a script whose path is too long to save"),
        _ if is_custom_preset(&item.command) => Some("a read-only row for switches that match no preset"),
        _ if menus::lists_plugin(id, params) => Some("an installed plug-in's own item"),
        _ if menus::shows_a_name(id, &item.label) => Some("a row for the user's own file, font, view, selection, library or workspace"),
        _ => None,
    }
}

/// The id of the menu bar's `item`, at the full menu path `full`, among a toolbar's command buttons.
fn id_of(item: &Item, full: &str) -> String {
    let command = &item.command;
    if command.id == TODO {
        return format!("{BY_PATH}{full}");
    }
    let entry = crate::keymap::entry_key(command);
    if palette::is_command(&entry) {
        return entry;
    }
    // A command whose items all give the same params runs with them on its own.
    if shortcut_editor::menu_target(&command.id).is_some() && palette::is_command(&command.id) {
        return command.id.clone();
    }
    command.key()
}

/// What the button for `id` shows and runs where the Command Palette's result `listed` is not the
/// menu bar's item: an item with params of its own, one not built yet, or a panel, whose Window menu
/// row also hides it. `listed` for any other button. The name's path follows the layout of the Window menu
/// ([`menu_bar_items_with_panels`], [`MenuBarItems::placed_name`]).
pub(crate) fn button_text(id: &str, listed: Option<ButtonText>, one_list: bool) -> Option<ButtonText> {
    let items = menu_bar_items_with_panels(one_list);
    match (listed, items.find(id)) {
        (None, Some(item)) => Some(item.text(crate::i18n::current())),
        (Some(ButtonText { label, name, command }), Some(item)) => {
            let command = if id.starts_with("panel:") { item.run() } else { command };
            Some(ButtonText { label, name: items.placed_name(id, name), command })
        }
        (listed, None) => listed,
    }
}

/// The icon of the button for `id`: a panel's own, its entry in [`ICONS`], its numbered family's
/// ([`super::icons::SLOT_ICONS`]), an Object › Align item's, the tool's that a menu
/// item chooses, or the catalog's ([`crate::panels::command_icon`]). None for a command with no
/// icon yet, whose button shows its label.
pub(crate) fn icon(id: &str, tools: ToolIcons) -> Option<&'static str> {
    if let Some(panel) = id.strip_prefix("panel:") {
        return crate::state::rail_panel(panel).map(|(_, _, icon)| icon);
    }
    if let Some(icon) = ICONS.iter().find(|(command, _)| *command == id).map(|(_, icon)| *icon).or_else(|| slot_icon(id)) {
        return Some(icon);
    }
    align_icon(id).or_else(|| tool_icon(id, tools)).or_else(|| crate::panels::command_icon(id, tools))
}

/// The icon of a menu item that chooses a tool (Object › Plug-ins › Smart Pen › Smart Pen Tool).
fn tool_icon(id: &str, tools: ToolIcons) -> Option<&'static str> {
    let command = CommandRef::parse_key(id).filter(|c| c.id == "tool.select")?;
    let tool = command.params.get("tool").and_then(Value::as_str)?;
    crate::panels::command_icon(&format!("tool:{tool}"), tools)
}

/// The icon of an Object › Align item that gives `object.align` its params.
fn align_icon(id: &str) -> Option<&'static str> {
    use crate::panels::align::{ALIGN, Button, bar_glyph};
    let command = CommandRef::parse_key(id).filter(|c| c.id == "object.align")?;
    if command.params == json!({ "horizontal": "center", "vertical": "center" }) {
        return Some("dc-al-center");
    }
    let row = ALIGN.iter().find(|(_, _, axis, v)| command.params == json!({ (*axis): v }))?;
    bar_glyph(Button::Align(row.2, row.3))
}

#[cfg(test)]
mod tests;
