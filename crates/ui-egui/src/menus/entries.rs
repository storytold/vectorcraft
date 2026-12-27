use craft::keymap::{Chord, CommandRef};

use super::context::context_items;
use super::labels::{display_label, dynamic_label, effect_item_label, listed_shortcut_in, lists_plugin, spelling_item_label, unlock_item_label};
use super::slots::{recent_readable, recent_slot};
use super::state::{command_shortcuts, shown_state};
use super::tree::{Listed, menu_tree_named};
use super::{Node, Serialize, Value, VectorcraftApp, unbound};

/// The label of the menu item that runs `id` with `p` and reads `label` in English, as the menus
/// draw it in the UI language: an effect's own name (Pathfinder › Add), an object's name, a
/// spelling suggestion, or [`display_label`].
pub fn shown_label(app: &VectorcraftApp, id: &str, p: &Value, label: &str) -> String {
    effect_item_label(id, p, crate::i18n::current())
        .or_else(|| unlock_item_label(app, id, p, crate::i18n::current()))
        .or_else(|| spelling_item_label(id, p))
        // An installed plug-in's panel listed by its own name keeps it, whatever it says.
        .or_else(|| lists_plugin(id, p).then(|| label.to_string()))
        .unwrap_or_else(|| display_label(app, id, label))
}

#[derive(Serialize)]
pub struct MenuEntry {
    pub path: Vec<String>,
    pub label: String,
    pub command: Option<String>,
    pub params: Value,
    pub enabled: bool,
    pub shortcut: String,
    /// `path` as the menus draw it in the UI language: a plug-in's submenu and a Scripts folder
    /// keep their names.
    #[serde(skip)]
    pub shown_path: Vec<String>,
}

/// Flattened menu for `ui.menu.list`.
pub fn menu_entries(app: &VectorcraftApp) -> Vec<MenuEntry> {
    let mut out = vec![];
    let chord = command_shortcuts(app);
    for (title, items) in menu_tree_named(app.session.prefs.font_names_in_english, &Listed::of(app)) {
        flatten(app, &chord, vec![title.to_string()], vec![crate::i18n::t(title).to_string()], &items, &mut out);
    }
    out
}

/// Flattened canvas context menu for `ui.contextMenu.list` (paths are its submenus).
pub fn context_entries(app: &VectorcraftApp) -> Vec<MenuEntry> {
    let mut out = vec![];
    flatten(app, &command_shortcuts(app), vec![], vec![], &context_items(app), &mut out);
    out
}

/// A menu item that the Actions panel's Insert Menu Item… adds to an action as a step
/// ([`insertable_items`]).
#[derive(Clone, Debug, PartialEq)]
pub struct InsertableItem {
    /// The menu title and the submenus that hold the item, as the tree names them in English.
    pub path: Vec<String>,
    /// The item's label in the tree, in English. The item that resets the current workspace is
    /// [`RESET_WORKSPACE`], since its label in the menus names the workspace in use.
    pub label: String,
    pub command: String,
    /// The item's params; `{}` for an item that has none.
    pub params: Value,
}

/// The label of Window › Workspace › Reset as a step of an action, which resets the workspace that
/// is current when it plays.
const RESET_WORKSPACE: &str = "Reset Workspace";

impl InsertableItem {
    /// The menu path and label in `lang` (`Object › Group`). The item is named by its command or
    /// effect id first, as its menu names it. The name of a proof setup, a workspace or a toolbar that
    /// the user saved is shown as it is.
    pub fn shown(&self, lang: crate::i18n::Lang) -> String {
        let id = self.command.as_str();
        let own_name = id == crate::dialogs::proof_setup::LOAD || (plays_from_window_menu(id) && super::shows_a_name(id, &self.label));
        let label = if own_name {
            self.label.clone()
        } else if self.label == RESET_WORKSPACE {
            crate::i18n::fmt(crate::i18n::tr(lang, "Reset {name}"), &[("name", crate::i18n::tr(lang, "Workspace"))])
        } else {
            effect_item_label(id, &self.params, lang).unwrap_or_else(|| crate::i18n::tr_id(lang, id, &self.label).to_string())
        };
        self.path.iter().map(|s| crate::i18n::tr(lang, s)).chain(std::iter::once(label.as_str())).collect::<Vec<_>>().join(" › ")
    }
}

/// The menus whose items are not added to actions: the application menu, File (documents and
/// files) and Help.
const NOT_INSERTED_MENUS: [&str; 3] = ["VectorCraft", "File", "Help"];

/// Commands whose menu items do more than run the command, which action playback does not do:
/// Object › Image Trace › Make and Make and Expand trace off the UI thread with progress and Cancel
/// ([`crate::trace_runs::start`]), Object › Pattern › Make and Edit Pattern open the Pattern
/// Options panel, and Edit › Find Next goes on from the last Find and Replace search or opens its
/// dialog ([`crate::dialogs::find_replace::find_next`]).
const MENU_ONLY_COMMANDS: [&str; 5] = ["imageTrace.make", "imageTrace.makeAndExpand", "object.pattern.make", "object.pattern.edit", "edit.findNext"];

/// The View menu commands that the app runs itself, not the engine, and that can be steps of an
/// action ([`plays_in_app`]): Outline, Pixel Preview, Trim View, Presentation Mode and Screen Mode,
/// the zoom, fit and rotate view items, Keep Bounding Box Square to the Page, and the items that show
/// or hide or turn snapping on or off. The saved-view slots are not among them.
const UI_STEP_COMMANDS: [&str; 35] = [
    "view.outline",
    "view.pixelPreview",
    "view.trimView",
    "view.presentation",
    "view.screenMode",
    "view.zoomIn",
    "view.zoomOut",
    "view.fitArtboard",
    "view.fitAll",
    "view.actualSize",
    "view.rotate",
    "view.rotateToSelection",
    "view.rotateReset",
    "view.edges",
    "view.artboards",
    "view.template",
    "view.rulers",
    "view.videoRulers",
    "view.boundingBox",
    crate::panels::transform::SQUARE_BOX,
    "view.textThreads",
    "view.gradientAnnotator",
    "view.cornerWidget",
    "view.livePaintGaps",
    "view.curvatureComb",
    "view.fontMetricGuides",
    "view.guides",
    "view.smartGuides",
    "view.grid",
    "view.snapToGrid",
    "view.snapToPixel",
    "view.snapToPoint",
    "view.snapToGlyph",
    super::smart_guides::ANGLES,
    super::snapping_presets::COMMAND,
];

/// The Window menu commands that can be steps of an action: the items that show or hide a panel, the
/// Control bar, the Help Bar, the Contextual Task Bar and the toolbars, the Toolbars layout items,
/// and the items that switch to a workspace, reset it or open a built-in library. New Window, the
/// Arrange items and the User Defined library slots are not among them.
const WINDOW_STEP_COMMANDS: [&str; 17] = [
    "window.panel",
    "window.learn",
    "window.control",
    "window.helpBar",
    "window.taskBar",
    "window.quickPenToolbar",
    "window.toolbar",
    "window.toolbarAdvanced",
    "window.toolbarColumns",
    "window.toolbarCompact",
    "window.toolbar.custom",
    "window.workspace",
    "window.workspace.reset",
    "window.brushLibrary",
    "window.graphicStyleLibrary",
    "window.swatchLibrary",
    "window.symbolLibrary",
];

/// Whether a step that runs command `id` is a Window menu command ([`WINDOW_STEP_COMMANDS`]).
pub fn plays_from_window_menu(id: &str) -> bool {
    WINDOW_STEP_COMMANDS.contains(&id)
}

/// Whether a step that runs command `id` is a View or Window menu command that the app runs itself
/// ([`UI_STEP_COMMANDS`], [`WINDOW_STEP_COMMANDS`]). Action playback runs such a step on its own,
/// as its menu item runs it, and not inside `command.batch`.
pub fn plays_in_app(id: &str) -> bool {
    UI_STEP_COMMANDS.contains(&id) || super::smart_guides::option(id).is_some() || plays_from_window_menu(id)
}

/// The menu path and label, in `lang`, of the View or Window menu item that a step running `id` with
/// `p` stands for ([`plays_in_app`]); the command's own label for params that no item has, and `None`
/// for any other command.
pub fn app_step_label(lang: crate::i18n::Lang, id: &str, p: &Value) -> Option<String> {
    /// The items by command id. The saved workspaces and toolbars, which the user can rename, are
    /// not among them.
    static ITEMS: std::sync::LazyLock<std::collections::HashMap<String, Vec<InsertableItem>>> = std::sync::LazyLock::new(|| {
        let mut items = std::collections::HashMap::<String, Vec<InsertableItem>>::new();
        for item in insertable_items(true, &Listed::default()) {
            if plays_in_app(&item.command) {
                items.entry(item.command.clone()).or_default().push(item);
            }
        }
        items
    });
    if !plays_in_app(id) {
        return None;
    }
    // A step with no params plays with `{}`.
    let stands_for = |item: &&InsertableItem| item.params == *p || (p.is_null() && item.params.as_object().is_some_and(serde_json::Map::is_empty));
    if let Some(item) = ITEMS.get(id).and_then(|items| items.iter().find(stands_for)) {
        return Some(item.shown(lang));
    }
    let menu = match id {
        "window.workspace" => Some("Workspace"),
        "window.toolbar.custom" => Some("Toolbars"),
        _ => None,
    };
    if let (Some(menu), Some(name)) = (menu, p.get("name").and_then(Value::as_str)) {
        let path = vec!["Window".to_string(), menu.to_string()];
        return Some(InsertableItem { path, label: name.to_string(), command: id.to_string(), params: Value::Null }.shown(lang));
    }
    super::UI_COMMANDS.iter().find(|c| c.0 == id).map(|c| crate::i18n::tr_id(lang, id, c.1).to_string())
}

/// Whether the item labeled `label` in menu `title`, which runs command `id` with `p`, can be a step
/// of an action. It can when it runs an engine command, which action playback runs as the menu
/// does, or is a View or Window menu item that the app runs itself ([`plays_in_app`]); its label does not end
/// with "…", the mark of an item that asks for values first, unless it is the name of a saved
/// workspace or toolbar; it is not in a menu of
/// [`NOT_INSERTED_MENUS`]; and it is not Undo, Redo, a Paste, an item that stands for a saved
/// selection, a saved view or a recent font, a plug-in's item, an action's own command or another
/// item of [`MENU_ONLY_COMMANDS`]. An Object › Align item can be a step: inserting it adds the Align
/// To choice of that moment to its params, as clicking it does
/// ([`crate::panels::align::with_align_to`]).
pub fn insertable(title: &str, label: &str, id: &str, p: &Value) -> bool {
    use super::slots::{RECENT_FONT_IDS, SAVED_SELECTION_IDS, SAVED_VIEW_IDS};
    let in_app = match title {
        "View" => UI_STEP_COMMANDS.contains(&id) || super::smart_guides::option(id).is_some(),
        "Window" => plays_from_window_menu(id),
        _ => false,
    };
    // A workspace or toolbar the user named can end with "…" too.
    let own_name = plays_from_window_menu(id) && super::shows_a_name(id, label);
    (vectorcraft_engine::find_command(id).is_some() || in_app)
        && (own_name || !label.ends_with('…'))
        && !NOT_INSERTED_MENUS.contains(&title)
        && !matches!(id, "edit.undo" | "edit.redo" | "command.batch")
        && !MENU_ONLY_COMMANDS.contains(&id)
        && !super::snapping_presets::is_status(id, p)
        && !id.starts_with("edit.paste")
        && !id.starts_with("prefs.")
        && !id.starts_with("action.")
        && ![&RECENT_FONT_IDS[..], &SAVED_SELECTION_IDS[..], &SAVED_VIEW_IDS[..]].iter().any(|ids| ids.contains(&id))
        && !super::labels::lists_plugin(id, p)
}

/// Every menu item that can be a step of an action ([`insertable`]), in menu order. An item that
/// shows in two places is listed in both. `english_names` and `listed` are as [`menu_tree_named`]
/// takes them. Collect for Export inserts `assets.add` with the item's params; ordinary clicks
/// use `ui.collectForExport` to also reveal the Asset Export panel.
pub fn insertable_items(english_names: bool, listed: &Listed) -> Vec<InsertableItem> {
    fn walk(title: &'static str, path: &mut Vec<String>, nodes: &[Node], out: &mut Vec<InsertableItem>) {
        for node in nodes {
            match node {
                Node::Item(it) => {
                    let id = match it.command.id.as_str() {
                        "ui.collectForExport" => "assets.add",
                        id => id,
                    };
                    if insertable(title, &it.label, id, &it.command.params) {
                        out.push(InsertableItem {
                            path: path.clone(),
                            label: if id == "window.workspace.reset" { RESET_WORKSPACE.to_string() } else { it.label.clone() },
                            command: id.to_string(),
                            params: if it.command.params.is_null() { serde_json::json!({}) } else { it.command.params.clone() },
                        });
                    }
                }
                // A submenu with a role is a piece of the Mac application menu, not a menu of the tree.
                Node::Submenu { label, children, role: None, .. } => {
                    path.push(label.clone());
                    walk(title, path, children, out);
                    path.pop();
                }
                _ => {}
            }
        }
    }
    let mut out = vec![];
    for (title, nodes) in menu_tree_named(english_names, listed) {
        walk(title, &mut vec![title.to_string()], &nodes, &mut out);
    }
    out
}

/// `nodes` flattened into `out`, each item's shortcut looked up in `chord` ([`command_shortcuts`]).
pub(super) fn flatten(
    app: &VectorcraftApp,
    chord: &dyn Fn(&CommandRef) -> Option<Chord>,
    path: Vec<String>,
    shown: Vec<String>,
    nodes: &[Node],
    out: &mut Vec<MenuEntry>,
) {
    for node in nodes {
        match node {
            Node::Item(it) if unbound(&it.command.id) => out.push(MenuEntry {
                path: path.clone(),
                label: it.label.clone(),
                command: None,
                params: Value::Null,
                enabled: false,
                shortcut: String::new(),
                shown_path: shown.clone(),
            }),
            Node::Item(it) => {
                let (l, id, p) = (it.label.as_str(), it.command.id.as_str(), &it.command.params);
                // A listed script or saved proof setup outside an automation read root is left out.
                if matches!(id, crate::scripts_menu::COMMAND | crate::dialogs::proof_setup::LOAD) && !crate::scripts_menu::readable(p) {
                    continue;
                }
                // The other rows keep their ids: `file.openRecent3` still opens the third file.
                if id.starts_with("file.openRecent") && recent_slot(app, id).is_some_and(|path| !recent_readable(path)) {
                    continue;
                }
                let Some((enabled, _)) = shown_state(app, id, p) else { continue };
                out.push(MenuEntry {
                    path: path.clone(),
                    label: unlock_item_label(app, id, p, crate::i18n::Lang::EN)
                        .or_else(|| spelling_item_label(id, p))
                        .unwrap_or_else(|| dynamic_label(app, id, l)),
                    command: Some(id.to_string()),
                    params: p.clone(),
                    enabled,
                    shortcut: listed_shortcut_in(chord, id, p).map(|c| c.to_string()).unwrap_or_default(),
                    shown_path: shown.clone(),
                })
            }
            // A submenu with a role is a piece of the Mac application menu, not a menu of the tree.
            Node::Submenu { label, children, role: None, .. } => {
                let mut p = path.clone();
                p.push(label.clone());
                // The menus draw a plug-in's submenu and a Scripts folder by their own names.
                let mut s = shown.clone();
                let own = super::labels::holds_plugin_commands(children) || crate::scripts_menu::is_folder(children);
                s.push(if own { label.clone() } else { crate::i18n::tr(crate::i18n::current(), label).to_string() });
                flatten(app, chord, p, s, children, out);
            }
            _ => {}
        }
    }
}
