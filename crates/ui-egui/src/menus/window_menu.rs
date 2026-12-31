//! The Window menu, in its two layouts: with the specialized panels and the libraries in submenus, or with every panel
//! in one list (User Interface › Menus › Show All Panels in One List). [`place`] says where each panel is listed.

use std::collections::BTreeMap;

use super::tree::{Listed, sort_by_localized_label};
use super::{Node, Sep, c, cp, json, sub};

/// The command of the menu's Show All Panels in One List, which turns the preference `windowPanelsInOneList` on or off.
pub(crate) const ONE_LIST: &str = "window.panelsInOneList";

/// The submenu of the type panels, which both layouts have.
const TYPE: &str = "Type";
const COLOR_TOOLS: &str = "Color Tools";
const OBJECT_TOOLS: &str = "Object Tools";
const IMAGES: &str = "Images";
const OUTPUT: &str = "Output";
const WEB_AND_SCRIPTING: &str = "Web and Scripting";

/// Where the Window menu lists a panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// At the top level.
    Top,
    /// In the submenu of this name, in both layouts.
    Always(&'static str),
    /// In the submenu of this name, or at the top level while all panels are in one list.
    Grouped(&'static str),
    /// Nowhere: another menu or a command opens the panel.
    Unlisted,
}

impl Place {
    /// The submenu that lists the panel, `None` at the top level.
    fn submenu(self, one_list: bool) -> Option<&'static str> {
        match self {
            Place::Always(name) => Some(name),
            Place::Grouped(name) if !one_list => Some(name),
            _ => None,
        }
    }
}

/// Where panel `id` of [`crate::state::all_panels`] is listed. Each panel has an arm here, so a new panel has to choose
/// its place; the menu lists one without an arm at the top level.
pub(super) fn place(id: &str) -> Option<Place> {
    use crate::{addons, panels};
    Some(match id {
        "properties"
        | "layers"
        | "libraries"
        | panels::properties::QUICK_ACTIONS_ID
        | "color"
        | "swatches"
        | "brushes"
        | "symbols"
        | "stroke"
        | "gradient"
        | "transparency"
        | "appearance"
        | "graphicStyles"
        | "artboards"
        | "transform"
        | "align"
        | "pathfinder"
        | "history"
        | "actions"
        | "info"
        | "navigator"
        | "magicWand"
        | panels::find_replace_art::ID
        | panels::search_replace::ID
        | "attributes"
        | panels::links::ID
        | panels::three_d::ID
        | panels::learn::ID => Place::Top,
        "character" | "paragraph" | "glyphs" | "charStyles" | "openType" | "paraStyles" | "tabs" => Place::Always(TYPE),
        panels::FONTS_ID | panels::retype::ID => Place::Grouped(TYPE),
        "colorGuide" | "colorThemes" | panels::color_wheel::ID | panels::swatch_strip::ID => Place::Grouped(COLOR_TOOLS),
        panels::blend::ID | panels::path_length::ID | "patternOptions" | panels::repeater::ID => Place::Grouped(OBJECT_TOOLS),
        "imageTrace" | panels::concept_vector::ID | panels::mockup::ID => Place::Grouped(IMAGES),
        panels::asset_export::ID | "docInfo" | panels::flattener_preview::ID | panels::preflight::ID | "separations" => Place::Grouped(OUTPUT),
        panels::css_properties::ID | panels::svg_interactivity::ID | panels::svg_source::ID | panels::script_console::ID | panels::variables::ID => {
            Place::Grouped(WEB_AND_SCRIPTING)
        }
        // The Actions panel, the Help menu and the add-ons' own menus open these.
        panels::action_studio::ID
        | panels::discover::ID
        | addons::cleanup::ID
        | addons::color::ID
        | addons::packaging::ID
        | addons::packaging::preview::ID
        | addons::pathtools::ID
        | addons::pathtools::parallel_offset::ID
        | addons::pathtools::shape::ID
        | addons::pen::ID
        | addons::units::ID => Place::Unlisted,
        _ => return None,
    })
}

/// The rows of the Window menu.
pub(super) fn rows(listed: &Listed) -> Vec<Node> {
    let one_list = listed.panels_in_one_list;
    let mut rows = vec![
        c("New Window", "window.newWindow"),
        sub("Arrange", arrange_rows()),
        sub("Workspace", crate::workspaces::menu_items(&listed.workspaces)),
        Sep,
    ];
    if listed.application_frame {
        rows.extend([c("Application Frame", crate::application_frame::FRAME), c("Application Bar", crate::application_frame::BAR)]);
    }
    rows.push(c("Control", "window.control"));
    let mut toolbars = crate::custom_toolbars::menu_items(&listed.toolbars);
    if one_list {
        rows.extend(bar_rows());
    } else {
        toolbars = bar_rows().into_iter().chain([Sep]).chain(toolbars).collect();
    }
    rows.extend([c("Tools", "window.toolbar"), sub("Toolbars", toolbars), Sep]);
    rows.extend(panel_rows(listed));
    rows.push(Sep);
    let mut libraries = vec![
        sub("Brush Libraries", crate::panels::brushes::window_menu()),
        sub("Graphic Style Libraries", crate::panels::graphic_styles::window_menu()),
        sub("Swatch Libraries", crate::panels::swatches::window_menu()),
        sub("Symbol Libraries", crate::panels::symbols::window_menu()),
    ];
    sort_by_localized_label(&mut libraries, crate::i18n::current());
    if one_list {
        rows.extend(libraries);
    } else {
        rows.push(sub("Artwork Libraries", libraries));
    }
    rows.extend([Sep, sub("Plug-ins", crate::panels::plugin_panel::window_menu()), Sep, c("Show All Panels in One List", ONE_LIST)]);
    rows
}

/// The bars that the Toolbars submenu holds, or the top level while all panels are in one list.
fn bar_rows() -> [Node; 5] {
    [
        c("Document Bar", "window.documentBar"),
        c("Status Bar", "window.statusBar"),
        c("Help Bar", "window.helpBar"),
        c("Contextual Task Bar", "window.taskBar"),
        c("Quick Pen Toolbar", "window.quickPenToolbar"),
    ]
}

/// The panels and their submenus, each list in the order of the interface language. A submenu that no panel is in is
/// left out.
fn panel_rows(listed: &Listed) -> Vec<Node> {
    let lang = crate::i18n::current();
    let mut rows = vec![];
    let mut submenus: BTreeMap<&'static str, Vec<Node>> = BTreeMap::new();
    for (id, label) in crate::state::all_panels() {
        let place = place(id).unwrap_or(Place::Top);
        if place == Place::Unlisted {
            continue;
        }
        let row = if id == crate::panels::learn::ID {
            cp("Learn", "window.learn", json!({}))
        } else {
            cp(label, "window.panel", json!({ "panel": id, "toggle": true }))
        };
        match place.submenu(listed.panels_in_one_list) {
            Some(name) => submenus.entry(name).or_default().push(row),
            None => rows.push(row),
        }
    }
    for (name, mut panels) in submenus {
        sort_by_localized_label(&mut panels, lang);
        rows.push(sub(name, panels));
    }
    sort_by_localized_label(&mut rows, lang);
    rows
}

/// Window › Arrange.
fn arrange_rows() -> Vec<Node> {
    let mut rows = vec![c("Cascade", "window.arrange.cascade")];
    rows.extend(tile_items());
    rows.extend([
        c("Float in Window", "window.arrange.floatInWindow"),
        c("Float All in Windows", "window.arrange.floatAllInWindows"),
        c("Consolidate All Windows", "window.arrange.consolidateAllWindows"),
    ]);
    rows
}

/// Window → Arrange's Tile layouts, one `window.arrange.tile` `layout` each.
fn tile_items() -> Vec<Node> {
    vec![
        c("Tile", "window.arrange.tile"),
        cp("Tile All Vertically", "window.arrange.tile", json!({"layout": "vertical"})),
        cp("Tile All Horizontally", "window.arrange.tile", json!({"layout": "horizontal"})),
        cp("2-Up Layout", "window.arrange.tile", json!({"layout": "2up"})),
        cp("3-Up Layout", "window.arrange.tile", json!({"layout": "3up"})),
        cp("4-Up Layout", "window.arrange.tile", json!({"layout": "4up"})),
        cp("6-Up Layout", "window.arrange.tile", json!({"layout": "6up"})),
    ]
}

#[cfg(test)]
mod tests;
