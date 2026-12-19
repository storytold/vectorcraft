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

use crate::VectorcraftApp;
use crate::i18n::{Lang, LangExt as _};
use crate::icons::ToolIcons;
use crate::menus::{self, TODO};
use crate::palette::{self, ButtonText};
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
        crate::i18n::tr_id(lang, &self.command.id, &self.label).to_string()
    }

    /// The titles of the menus that hold it in `lang`.
    pub(crate) fn shown_path(&self, lang: Lang) -> Vec<String> {
        self.path.iter().map(|title| crate::i18n::tr(lang, title).to_string()).collect()
    }

    /// What its button shows in `lang`.
    fn text(&self, lang: Lang) -> ButtonText {
        let full = self.shown_label(lang);
        let name = format!("{} › {full}", self.shown_path(lang).join(" › "));
        ButtonText { label: palette::without_ellipsis(&full).to_string(), name, command: self.run() }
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
}

/// The menu bar's items that a toolbar can hold.
#[derive(Debug)]
pub(crate) struct MenuBarItems {
    /// Each item once per place it has in the menu bar, in the bar's order.
    pub items: Vec<MenuBarItem>,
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
        let mut out =
            MenuBarItems { items: Vec::new(), rows: Vec::new(), by_id: HashMap::new(), by_path: HashMap::new(), by_command: HashMap::new() };
        for (title, nodes) in &menus {
            out.add_all(nodes, &mut vec![title.to_string()]);
        }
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
}

/// The rows of Add Menu Item for `nodes`, rows of the laid-out menu bar: the items in `places`, by
/// their commands' keys. A submenu with no such item is left out.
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
            _ => {}
        }
    }
    rows
}

/// The id of the button saved or asked for as `id`: that of the item a menu path or a command with
/// params finds ([`MenuBarItems::find`]), and `id` for any other.
pub(crate) fn current_id(id: &str) -> String {
    // No other id has a space in it.
    let found = if id.contains(' ') { menu_bar_items().find(id).map(|item| item.id.clone()) } else { None };
    found.unwrap_or_else(|| id.to_string())
}

/// The shortcut the menu bar's row of the button `id` shows, or the one of a command with no row.
pub(crate) fn shortcut(app: &VectorcraftApp, id: &str) -> Option<Chord> {
    match menu_bar_items().find(id) {
        Some(item) => menus::item_shortcut(app, &item.command.id, &item.command.params),
        None => menus::shortcut_of(app, id),
    }
}

/// The menu bar's items that a toolbar can hold, built again when the interface language changes (the
/// Window menu is in the language's order).
pub(crate) fn menu_bar_items() -> Arc<MenuBarItems> {
    type Kept = (&'static str, Arc<MenuBarItems>);
    static KEPT: Mutex<Option<Kept>> = Mutex::new(None);
    let lang = crate::i18n::current().code();
    let kept = KEPT.lock().ok().and_then(|kept| kept.as_ref().filter(|(code, _)| *code == lang).map(|(_, items)| items.clone()));
    kept.unwrap_or_else(|| {
        let items = Arc::new(MenuBarItems::of(menus::menu_tree(), Target::current()));
        if let Ok(mut kept) = KEPT.lock() {
            *kept = Some((lang, items.clone()));
        }
        items
    })
}

/// Can a toolbar hold a button for `id`: a Command Palette result ([`palette::is_command`]) or an
/// item of the menu bar?
pub(crate) fn can_hold(id: &str) -> bool {
    palette::is_command(id) || menu_bar_items().find(id).is_some()
}

/// The menu bar's items that are no results of the Command Palette, one entry per id in `lang`, for
/// Add Command's search.
pub(crate) fn search_entries(lang: Lang) -> Vec<HelpEntry> {
    let items = menu_bar_items();
    let mut seen = HashSet::new();
    items
        .items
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
/// things come and go with them, and the language rows change the whole interface.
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
        _ if menus::lists_plugin(id, params) => Some("an installed plug-in's own item"),
        _ if menus::shows_a_name(id, &item.label) => Some("a row for the user's own file, font, view, selection, library, script or workspace"),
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
/// row also hides it. `listed` for any other button.
pub(crate) fn button_text(id: &str, listed: Option<ButtonText>) -> Option<ButtonText> {
    let items = menu_bar_items();
    match (listed, items.find(id)) {
        (None, Some(item)) => Some(item.text(crate::i18n::current())),
        (Some(text), Some(item)) if id.starts_with("panel:") => Some(ButtonText { command: item.run(), ..text }),
        (listed, _) => listed,
    }
}

/// The icons of menu commands that have one of their own in the app's sets, by button id. An icon is
/// listed only where it stands for what the command does and no other button here shows it.
pub(crate) const ICONS: &[(&str, &str)] = &[
    ("file.newDialog", "file-plus"),
    ("file.open", "folder-open"),
    ("file.save", "save"),
    ("file.print", "printer"),
    ("file.exportForScreens", "share-2"),
    ("edit.undo", "undo-2"),
    ("edit.redo", "redo-2"),
    ("edit.cut", "scissors"),
    ("edit.copy", "copy"),
    ("edit.paste", "clipboard-paste"),
    ("edit.clear", "trash-2"),
    ("edit.keyboardShortcuts", "keyboard"),
    ("edit.preferences", "settings"),
    ("object.transformAgain", "loop"),
    ("object.move", "move"),
    ("object.rotate", "dc-rotate"),
    ("object.reflect", "flip-horizontal-2"),
    ("object.scale", "dc-scale"),
    ("object.shear", "dc-shear"),
    ("object.group", "group"),
    ("object.ungroup", "ungroup"),
    ("object.lock", "lock"),
    ("object.unlockAll", "lock-open"),
    ("object.hide", "eye-off"),
    ("object.showAll", "eye"),
    ("object.mesh.create", "dc-mesh"),
    ("object.slice.make", "dc-slice"),
    ("object.path.smooth", "dc-smooth"),
    ("object.path.addAnchorPoints", "pen-tool-add"),
    ("object.objectsOnPath.attach", "dc-objects-on-path"),
    ("object.blend.make", "dc-blend"),
    ("object.envelope.makeWithWarp", "dc-warp"),
    ("path.join", "dc-join"),
    ("path.removeAnchors", "pen-tool-delete"),
    ("livePaint.make", "dc-live-bucket"),
    ("ui.cropImage", "crop"),
    ("artboard.convertToArtboards", "dc-artboard"),
    ("artboard.rearrange", "dc-rearrange"),
    ("graph.setType", "dc-graph-column"),
    ("type.bold", "text_bold"),
    ("type.italic", "text_italic"),
    ("type.convertToAreaType", "dc-type-area"),
    ("type.orientation.horizontal", "dc-type"),
    ("type.orientation.vertical", "dc-type-vertical"),
    ("type.applyBullets", "dc-para-bullets"),
    ("type.applyNumbers", "dc-para-numbers"),
    ("type.hiddenCharacters", "pilcrow"),
    ("select.object.slices", "dc-slice-select"),
    ("view.zoomIn", "zoom_in"),
    ("view.zoomOut", "zoom_out"),
    ("view.fitArtboard", "maximize-2"),
    ("view.rulers", "ruler"),
    ("view.grid", "grid-3x3"),
    ("view.guides", "dc-guide-vertical"),
    ("view.printTiling", "dc-print-tiling"),
    ("perspective.grid.show", "dc-perspective"),
    ("window.newWindow", "app_window"),
    ("help.commandPalette", "search"),
    ("help.discover", "dc-help"),
    ("help.checkForUpdates", "refresh"),
    ("addon.pathtools.cornerTool", "dc-corner-tool"),
    ("addon.pathtools.sharedEdgeTool", "dc-shared-edge"),
];

/// The icon of the button for `id`: its entry in [`ICONS`], a panel's own, the tool's that a menu
/// item chooses, or the catalog's ([`crate::panels::command_icon`]). None for a command with no
/// icon yet, whose button shows its label.
pub(crate) fn icon(id: &str, tools: ToolIcons) -> Option<&'static str> {
    if let Some(panel) = id.strip_prefix("panel:") {
        return crate::state::rail_panel(panel).map(|(_, _, icon)| icon);
    }
    if let Some((_, icon)) = ICONS.iter().find(|(command, _)| *command == id) {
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
