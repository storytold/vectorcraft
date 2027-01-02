use craft::behavior::IconId;
use craft::menu::Item;
use craft::ui::canvas::CanvasSpace;
use craft::ui::contract::overlay::Anchor;
use craft::ui::contract::{Bind, ShowContainer as _, Trigger};
use craft::ui::menu::Menu;
use craft_geom::Point;
use egui::Pos2;
use serde_json::json;

use super::marks;
use super::outline::{hit_with, selection_hit_at};
use crate::VectorcraftApp;

/// A request for the canvas menu at `at` (screen points): a secondary click at the pointer, a touch held still there
/// ([`super::context_widget`]), or the Menu key or Shift+F10 (`key`), which the canvas reports at the view centre.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Request {
    pub(crate) at: Pos2,
    pub(crate) key: bool,
}

/// The canvas context menu (right-click, Menu key, Shift+F10). A right-click selects the object under the
/// pointer unless it already is, then the menu lists what applies to the selection
/// ([`crate::menus::context_items`]) at that point until it closes. The locked objects under the pointer
/// ([`vectorcraft_doc::hit::locked_objects_at`]) are kept in `ui.context_locked` for its Unlock submenu. With
/// the Intertwine tool, a right-click where three or more objects of the group overlap keeps the selection and
/// puts what it arranges in `ui.context_intertwine` ([`vectorcraft_tools::intertwine::menu_target`]). With the
/// Artboard tool, an artboard takes the place of the object ([`crate::panels::artboards::right_click`]). A key
/// request keeps the selection and opens the menu at it ([`prepare_key`]).
///
/// Called on every pass after the canvas shows, with its response as `opener`: the menu is shown from the
/// point stored in `ui.context_menu_at`, so a later pass without a request keeps it open.
pub(crate) fn show(app: &mut VectorcraftApp, ui: &mut egui::Ui, space: &CanvasSpace, opener: &egui::Response, request: Option<Request>) {
    if let Some(request) = request {
        let at = if request.key {
            prepare_key(app, space)
        } else {
            prepare(app, space, request.at);
            request.at
        };
        app.ui.context_menu_at = Some(at);
    }
    let Some(at) = app.ui.context_menu_at else { return };
    let mut nodes = crate::menus::context_items(app);
    crate::menus::shown_labels(app, &mut nodes);
    let mut open = true;
    let shown = Menu::new(tl!("Canvas").to_string())
        .opened_by(opener, Trigger::Manual)
        .anchor(Anchor::Point(at))
        .open(Bind::bound(&mut open))
        .show(ui, |ui, _| craft::menu::context::rows_with_icons(ui, &nodes, canvas_icon));
    if shown.output.closed.is_some() || !open {
        app.ui.context_menu_at = None;
        app.ui.context_locked = None;
        app.ui.context_intertwine = None;
        app.ui.context_artboards = None;
        app.ui.context_spelling = None;
    }
}

/// The icon each canvas menu command shows in this menu, so a row can be found by its shape (#4602). A command
/// left out has no glyph that says what it does here, and shows its catalog icon, if any, or none.
const ICONS: &[(&str, &str)] = &[
    ("edit.undo", "undo-2"),
    ("edit.redo", "redo-2"),
    ("edit.cut", "scissors"),
    ("edit.copy", "copy"),
    ("edit.paste", "clipboard-paste"),
    ("edit.clear", "trash-2"),
    ("object.group", "dc-group"),
    ("object.ungroup", "dc-ungroup"),
    ("object.path.smooth", "dc-smooth"),
    ("object.objectsOnPath.attach", "dc-objects-on-path"),
    ("path.join", "dc-join"),
    ("type.applyBullets", "dc-para-bullets"),
    ("type.applyNumbers", "dc-para-numbers"),
    ("library.add", "library"),
    ("view.grid", "grid-3x3"),
    ("view.rulers", "ruler"),
    ("view.guides.lock", "lock"),
    ("view.fitArtboard", "dc-fit-artboard"),
    ("artboard.new", "file-plus"),
    ("artboard.duplicate", "copy"),
    ("artboard.copy", "copy"),
    ("artboard.cut", "scissors"),
    ("artboard.delete", "trash-2"),
    ("artboard.rearrange", "dc-rearrange"),
    ("file.exportSelection", "dc-export-selection"),
    ("file.exportSelectionMultiple", "dc-export-selection-multiple"),
    ("file.exportForScreens", "dc-export-for-screens"),
];

/// The icons of rows whose command alone doesn't say what they do: Artboard Options (`tool.options` for the
/// Artboard tool) and the Lock Artboards and Unlock Artboards rows (`artboard.setProps` with `locked`).
const ARTBOARD_OPTIONS_ICON: &str = "dc-artboard-options";
const LOCK_ICON: &str = "lock";
const UNLOCK_ICON: &str = "lock-open";

/// The canvas menu's icon for `item`: Artboard Options' and the artboard lock rows' by their parameters, otherwise
/// its command's entry in [`ICONS`].
fn canvas_icon(item: &Item) -> Option<IconId> {
    let params = &item.command.params;
    let icon = match item.command.id.as_str() {
        "tool.options" => (params["tool"] == "artboard").then_some(ARTBOARD_OPTIONS_ICON),
        "artboard.setProps" => params["artboards"][0]["locked"].as_bool().map(|locked| if locked { LOCK_ICON } else { UNLOCK_ICON }),
        id => ICONS.iter().find(|(command, _)| *command == id).map(|(_, icon)| *icon),
    };
    icon.map(IconId::new)
}

/// The one-shot work of a request at screen point `at`: the facts the menu's rows read, and the selection.
fn prepare(app: &mut VectorcraftApp, space: &CanvasSpace, at: Pos2) {
    let p = space.view.to_doc(at);
    let zoom = space.view.zoom;
    let locked = hit_with(app, p, zoom, |doc, p, opt| {
        let opt = vectorcraft_doc::hit::HitOptions { painted_live_art_only: app.session.prefs.select_blends_and_envelopes_by_art, ..opt };
        Some(vectorcraft_doc::hit::locked_objects_at(doc, p, opt))
    });
    app.ui.context_locked = app.session.active().map(|st| st.uid).zip(locked);
    app.ui.context_intertwine = app
        .session
        .active()
        .filter(|_| app.session.tool_id() == "intertwine")
        .and_then(|st| Some((st.uid, vectorcraft_tools::intertwine::menu_target(&st.doc, &st.selection.objects, p, app.outline_view())?)));
    // Auto Spell Check: the underlined word right-clicked, for its suggestions.
    app.ui.context_spelling = if app.ui.view.auto_spell_check { marks::misspelled_word_at(app, p) } else { None };
    let on_artboards = app.session.tool_id() == "artboard";
    if on_artboards {
        crate::panels::artboards::right_click(app, p);
    }
    if !on_artboards && app.ui.context_intertwine.is_none() {
        // A locked or hidden object can't be selected; the menu is then for the selection as is.
        select_at(app, p, zoom);
    }
}

/// Selects the object at document point `p` unless it already is. Whether there is one and it is selected now.
pub(super) fn select_at(app: &mut VectorcraftApp, p: Point, zoom: f64) -> bool {
    let Some(top) = app.session.active().and_then(|st| selection_hit_at(app, p, zoom).map(|h| h.top_object(st.isolation))) else { return false };
    let selected = |app: &VectorcraftApp| app.session.active().is_some_and(|st| st.selection.contains(top));
    selected(app) || app.run("select.set", json!({ "ids": [top.0] })).is_ok() && selected(app)
}

/// The one-shot work of a key request: the menu is for the selection as it is (the selected artboards with the
/// Artboard tool), at the centre of the part of it in view, or at the view centre when none of it is in view.
/// Nothing under a point is looked up: no locked objects, word or Intertwine target. Returns the menu's point.
fn prepare_key(app: &mut VectorcraftApp, space: &CanvasSpace) -> Pos2 {
    app.ui.context_locked = None;
    app.ui.context_intertwine = None;
    app.ui.context_spelling = None;
    let on_artboards = app.session.tool_id() == "artboard";
    let bounds = if on_artboards {
        app.session.active().and_then(|st| {
            let picked = crate::panels::artboards::picked(app, st.doc.artboards.len());
            picked.iter().filter_map(|&i| st.doc.artboards.get(i).map(|a| a.rect)).reduce(|a, b| a.union(b))
        })
    } else {
        app.selection_bounds()
    };
    let view = &space.view;
    let at = bounds
        .map(|b| {
            egui::Rect::from_points(&[b.origin(), Point::new(b.x1, b.y0), Point::new(b.x1, b.y1), Point::new(b.x0, b.y1)].map(|p| view.to_screen(p)))
        })
        .map(|r| r.intersect(view.rect))
        .filter(|r| !r.is_negative())
        .map_or(view.rect.center(), |r| r.center());
    if on_artboards {
        crate::panels::artboards::measure_menu(app, view.to_doc(at));
    }
    at
}

#[cfg(test)]
mod tests {
    use craft::behavior::IconId;
    use craft::ui::primitives::has_icon;

    use craft::menu::Node;
    use serde_json::json;

    use super::{ARTBOARD_OPTIONS_ICON, ICONS, LOCK_ICON, UNLOCK_ICON, canvas_icon};
    use crate::menus::cp;

    /// Each canvas menu icon names a drawn icon and a command: a misspelt icon would leave its row's icon slot
    /// empty, and a renamed command would quietly lose its icon.
    #[test]
    fn every_canvas_menu_icon_is_an_icon_of_a_command() {
        crate::icons::register();
        for (id, icon) in ICONS {
            assert!(has_icon(&IconId::new(icon)), "{id}'s icon {icon} isn't an icon");
            let ui_command = crate::menus::UI_COMMANDS.iter().any(|c| c.0 == *id);
            assert!(vectorcraft_engine::find_command(id).is_some() || ui_command, "{id} isn't a command");
        }
        for icon in [ARTBOARD_OPTIONS_ICON, LOCK_ICON, UNLOCK_ICON] {
            assert!(has_icon(&IconId::new(icon)), "{icon} isn't an icon");
        }
    }

    /// Rows that share a command take their icon from their parameters: the Artboard Options glyph goes on
    /// Artboard Options (`tool.options` for the Artboard tool), not on another tool's options, and the Lock
    /// Artboards and Unlock Artboards rows (`artboard.setProps`) show a closed and an open lock.
    #[test]
    fn rows_that_share_a_command_take_their_icon_from_its_parameters() {
        let icon = |node: Node| match node {
            Node::Item(item) => canvas_icon(&item),
            _ => None,
        };
        let lock = |locked| cp("Lock All", "artboard.setProps", json!({ "artboards": [{ "index": 0, "locked": locked }] }));
        assert_eq!(icon(cp("Artboard Options", "tool.options", json!({ "tool": "artboard" }))), Some(IconId::new(ARTBOARD_OPTIONS_ICON)));
        assert_eq!(icon(cp("Options", "tool.options", json!({ "tool": "pen" }))), None);
        assert_eq!(icon(lock(true)), Some(IconId::new(LOCK_ICON)));
        assert_eq!(icon(lock(false)), Some(IconId::new(UNLOCK_ICON)));
        assert_ne!(icon(lock(true)), icon(lock(false)));
    }
}
