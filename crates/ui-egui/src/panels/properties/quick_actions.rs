//! The Properties panel's Quick Actions as the user arranges them, for each kind of selection: commands added from
//! the More Quick Actions menu (`ui.quickActions.add`), buttons removed (`ui.quickActions.remove`) and moved
//! (`ui.quickActions.move`) from a button's context menu, and the default ones shown again with Reset Quick Actions
//! in the panel menu (`ui.quickActions.reset`). `ui.quickActions.list` lists them. A tool added from the Tools submenu
//! of Add to Quick Actions is a button that chooses the tool.
//!
//! A kind the user has not changed shows the default Quick Actions offered by [`super::default_actions`]. Once
//! changed, the preferences keep the kind's whole list in the user's order, including retained defaults and added
//! commands. Each retained default appears only while the selection offers it.

use std::collections::{BTreeMap, HashSet};

use craft::behavior::IconId;
use craft::ui::buttons::{Button, IconButton};
use craft::ui::contract::{PopupKind, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::display::Divider;
use craft::ui::layout_components::Row;
use craft::ui::menu::{Menu, MenuItem, PanelRow};
use craft::ui::runtime::commands::{CommandRef, CommandState, CommandStates};
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::{ColorMode, NodeKind};
use vectorcraft_engine::cmd::{selected_root_ids, selection_has_corner_target, selection_has_edit_points_target, selection_has_releasable_container};
use vectorcraft_tools::builder::{is_live_paint, live_paint_takes};
use vectorcraft_tools::distort::perspective::{PerspectiveGrid, Plane};

use crate::VectorcraftApp;
use crate::custom_toolbars::items;

/// Adds a command to the selection's Quick Actions.
pub const ADD: &str = "ui.quickActions.add";
/// Removes a button from the selection's Quick Actions.
pub const REMOVE: &str = "ui.quickActions.remove";
/// Moves a button of the selection's Quick Actions to the previous or next position.
pub const MOVE: &str = "ui.quickActions.move";
/// Shows the default Quick Actions again for a kind of selection.
pub const RESET: &str = "ui.quickActions.reset";
/// Lists the selection's Quick Actions and the commands the More Quick Actions menu offers.
pub const LIST: &str = "ui.quickActions.list";

/// The kinds of selection that keep Quick Actions of their own, by the names the preferences and the
/// `ui.quickActions.*` commands give them.
pub(crate) const KINDS: [&str; 8] = ["multiple", "path", "group", "type", "image", "blend", "symbol", "other"];

/// The start of a tool button's id: `tool:` and the tool's id, as the Command Palette lists the tool.
const TOOL: &str = "tool:";

/// The most commands one kind's Quick Actions keep.
const MAX_ACTIONS: usize = 64;

/// Why the `ui.quickActions.*` commands that act on the selection do not run with nothing selected.
const NOTHING_SELECTED: &str = "select an object first: Quick Actions are kept for each kind of selection";

/// A Quick Actions button as the panel shows it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shown {
    /// Its id in the preferences and in `ui.quickActions.*`: a default Quick Action's command, a menu bar item's id
    /// as a toolbar made with New Toolbar holds it ([`items::MenuBarItem::id`]), or [`TOOL`] and a tool's id.
    pub id: String,
    /// Its label in the interface language.
    pub label: String,
    /// What a click on it runs.
    pub run: CommandRef,
    /// Whether the button's selection can supply the target it needs.
    enabled: bool,
}

/// The kind of the selection, one of [`KINDS`]; none with nothing selected.
pub(crate) fn kind(app: &VectorcraftApp) -> Option<&'static str> {
    let n = crate::panels::selection_len(app);
    if n > 1 {
        return Some("multiple");
    }
    let node = crate::panels::first_selected(app)?;
    Some(match &node.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => "path",
        NodeKind::Group { .. } => "group",
        NodeKind::Text(_) => "type",
        NodeKind::Image(_) | NodeKind::PlacedDocument(_) => "image",
        NodeKind::Blend { .. } => "blend",
        NodeKind::SymbolInstance { .. } => "symbol",
        _ => "other",
    })
}

/// The selection's Quick Actions in the order the panel shows them.
pub(crate) fn shown(app: &mut VectorcraftApp) -> Vec<Shown> {
    let kind = kind(app);
    let defaults = if kind.is_some_and(|kind| app.ui.quick_actions.contains_key(kind)) {
        super::default_actions(app)
    } else {
        return super::prioritized_actions(app).iter().filter(|(_, on)| *on).map(|(action, _)| default_shown(action)).collect();
    };
    let Some(arranged) = kind.and_then(|kind| app.ui.quick_actions.get(kind)) else { return vec![] };
    let lang = crate::i18n::current();
    let trace = trace_button_run(app).map(|run| run.key());
    let mut seen = HashSet::new();
    arranged
        .iter()
        .filter_map(|id| {
            let id = button_id(id);
            match defaults.iter().find(|(action, _)| action.command == id) {
                Some((action, on)) => on.then(|| default_shown(action)),
                None => added(app, &id, lang).filter(|s| trace.as_ref().is_none_or(|key| *key != s.run.key())),
            }
        })
        .filter(|s| seen.insert(s.id.clone()))
        .collect()
}

/// A default Quick Action as the panel shows it.
fn default_shown(action: &super::QuickAction) -> Shown {
    Shown { id: action.command.to_string(), label: action.label.to_string(), run: CommandRef::new(action.command), enabled: true }
}

/// The added command `id`, a menu bar item that does something, by the item's own id (a saved menu path finds it);
/// none for an id that is not one, such as an item a later version took out. An id that starts with [`TOOL`] is an
/// added tool ([`tool_shown`]).
/// `Shown.enabled` reflects whether the selection meets the command's [`SELECTION_TARGETS`] requirements,
/// and the button is enabled when both `Shown.enabled` and the menu's own enabled state for the command are true.
fn added(app: &VectorcraftApp, id: &str, lang: crate::i18n::Lang) -> Option<Shown> {
    if id.starts_with(TOOL) {
        return tool_shown(id, lang);
    }
    let items = items::menu_bar_items();
    let item = items.find(id).filter(|item| item.built())?;
    let enabled = selection_target(&item.command.id).is_none_or(|(without, has_target)| {
        (match without {
            Without::Fails => false,
            Without::Runs => true,
            Without::RunsIf(can_run) => can_run(app),
        }) || has_target(app)
    });
    let label = item_label(app, item, &item.label, lang);
    let label = match item.path.as_slice() {
        [_, .., title] => format!("{}: {label}", crate::i18n::tr(lang, title)),
        _ => label,
    };
    Some(Shown { id: item.id.clone(), label, run: item.run(), enabled })
}

/// The added tool `id` ([`TOOL`] and a tool's id), whose button chooses the tool; none for an id that names no tool.
fn tool_shown(id: &str, lang: crate::i18n::Lang) -> Option<Shown> {
    let tool = vectorcraft_tools::catalog::tool_info(id.strip_prefix(TOOL)?)?;
    let run = CommandRef::with_params("tool.select", json!({ "tool": tool.id }));
    Some(Shown { id: format!("{TOOL}{}", tool.id), label: crate::i18n::tool_name(lang, tool).into_owned(), run, enabled: true })
}

/// The tools the Tools submenu of Add to Quick Actions lists, under the headings of the Add Tool… menu of a toolbar
/// made with New Toolbar ([`crate::edit_toolbar::sections`]), each with whether
/// Add to Quick Actions can add it: not while the Quick Actions show it or the kind holds [`MAX_ACTIONS`].
fn tool_rows(app: &mut VectorcraftApp, shown: &[Shown]) -> Vec<(&'static str, Vec<(Shown, Offer)>)> {
    let full = is_full(app);
    let lang = crate::i18n::current();
    crate::edit_toolbar::sections()
        .iter()
        .map(|(heading, tools)| {
            let rows = tools
                .iter()
                .filter_map(|tool| tool_shown(&format!("{TOOL}{}", tool.id), lang))
                .map(|entry| {
                    let offer = if shown.iter().any(|s| s.id == entry.id) {
                        Offer::Shown
                    } else if full {
                        Offer::Full
                    } else {
                        Offer::Addable
                    };
                    (entry, offer)
                })
                .collect();
            (*heading, rows)
        })
        .collect()
}

/// The item's label in the interface language, with the menu's state-dependent title when it changes.
fn item_label(app: &VectorcraftApp, item: &items::MenuBarItem, label: &str, lang: crate::i18n::Lang) -> String {
    let id = &item.command.id;
    let shown = crate::menus::display_label(app, id, &item.label);
    if shown != item.label && shown != crate::i18n::tr_id(lang, id, &item.label) {
        shown
    } else if label == item.label {
        item.shown_label(lang)
    } else {
        crate::i18n::tr(lang, label).to_string()
    }
}

/// The default Quick Action's id for a menu item that runs the same action, or the given id.
fn action_id(id: &str) -> &str {
    match id {
        "object.blend.options" => "ui.blendOptions",
        "edit.findReplace" => "ui.findAndReplace",
        _ => id,
    }
}

/// The button that a saved or given id names: the id of the menu bar item a menu path or a command with params finds
/// ([`items::current_id`]), the default Quick Action that a menu item runs ([`action_id`]), and for `tool.select` with
/// a `tool` param the tool's button, [`TOOL`] and the tool's id.
fn button_id(id: &str) -> String {
    let current = items::current_id(id);
    let tool = CommandRef::parse_key(&current)
        .filter(|c| c.id == "tool.select")
        .and_then(|c| c.params.get("tool").and_then(Value::as_str).map(|tool| format!("{TOOL}{tool}")));
    tool.unwrap_or_else(|| action_id(&current).to_string())
}

/// Whether the saved id `kept` identifies the same action as the button `id`.
fn same_button(kept: &str, id: &str) -> bool {
    action_id(kept) == id || button_id(kept) == id || items::menu_bar_items().find(kept).is_some_and(|item| action_id(&item.id) == id)
}

/// What the Image Trace button runs, which the Quick Actions section shows before the Quick Actions for one selected
/// raster image; none for any other selection.
fn trace_button_run(app: &VectorcraftApp) -> Option<CommandRef> {
    let one_image =
        crate::panels::selection_len(app) == 1 && crate::panels::first_selected(app).is_some_and(|n| matches!(n.kind, NodeKind::Image(_)));
    one_image.then(crate::panels::image_trace::trace_run)
}

/// What a command of [`SELECTION_TARGETS`] does without a target in the selection.
#[derive(Clone, Copy)]
enum Without {
    /// It is an error, has nothing to change or only sets the paint of new art, so its button is off.
    Fails,
    /// It acts on the whole document or sets defaults, so its button stays on.
    Runs,
    /// It can run without a target when the given condition holds.
    RunsIf(HasTarget),
}

/// Whether the selection holds an object the command of a [`SELECTION_TARGETS`] row acts on.
type HasTarget = fn(&VectorcraftApp) -> bool;

/// The commands whose own check passes with nothing selected although they act on the selection: what each does
/// without a target there, and whether the selection holds one.
const SELECTION_TARGETS: &[(&str, Without, HasTarget)] = &[
    ("object.clippingMask.release", Without::Fails, |app| vectorcraft_engine::cmd::selection_has_clipping_release_target(&app.session)),
    ("imageTrace.make", Without::Fails, has_trace_target),
    ("imageTrace.makeAndExpand", Without::Fails, has_trace_target),
    ("imageTrace.release", Without::Fails, crate::panels::image_trace::any_trace_selected),
    ("imageTrace.expand", Without::Fails, crate::panels::image_trace::any_trace_selected),
    ("livePaint.make", Without::Fails, can_make_live_paint),
    ("livePaint.merge", Without::Fails, super::can_merge_live_paint),
    ("livePaint.release", Without::Fails, has_live_paint),
    ("livePaint.expand", Without::Fails, has_live_paint),
    ("text.setStyle", Without::Fails, |app| has_selected_roots(app) && has_selected_text(app)),
    ("type.smartPunctuation", Without::Runs, has_selected_text),
    ("type.bold", Without::Runs, has_text_style),
    ("type.italic", Without::Runs, has_text_style),
    ("type.highlightFontSize", Without::Runs, has_text_style),
    ("text.insertInline", Without::Fails, |app| {
        crate::panels::character::text_editing(app).is_some()
            && app.session.active().is_some_and(|st| vectorcraft_engine::cmd::current_symbol(&st.doc).is_some())
    }),
    ("object.blend.make", Without::Fails, |app| selected_root_ids(&app.session).len() >= 2),
    ("object.blend.options", Without::Runs, |app| app.session.has_selected_blend()),
    ("object.envelope.options", Without::Runs, |app| crate::menus::enabled(app, "object.envelope.release")),
    ("object.pattern.edit", Without::Fails, |app| {
        app.session.active().is_some_and(|st| {
            st.selection
                .objects
                .iter()
                .filter_map(|id| st.doc.node(*id))
                .flat_map(|node| &node.appearance.items)
                .any(|item| matches!(item.paint(), vectorcraft_color::Paint::Pattern { .. }))
        })
    }),
    ("object.createTrimMarks", Without::RunsIf(nothing_selected), has_selected_roots),
    ("perspective.attach", Without::Fails, |app| {
        has_selected_roots(app) && app.session.active().is_some_and(|st| PerspectiveGrid::current(&st.doc).plane != Plane::None)
    }),
    ("perspective.release", Without::Fails, |app| {
        app.session.active().is_some_and(|st| {
            let grid = PerspectiveGrid::current(&st.doc);
            selected_root_ids(&app.session).into_iter().any(|id| grid.attachment_of(&st.doc, id).is_some())
        })
    }),
    ("perspective.plane.matchObject", Without::Fails, |app| {
        app.session
            .active()
            .is_some_and(|st| st.selection.objects.first().is_some_and(|&id| PerspectiveGrid::current(&st.doc).attachment_of(&st.doc, id).is_some()))
    }),
    ("perspective.editText", Without::Fails, |app| {
        crate::panels::first_selected(app).is_some_and(|n| matches!(n.kind, NodeKind::Text(_)) && n.projection().is_some())
    }),
    ("graph.design", Without::Runs, has_selected_roots),
    ("ui.collectForExport", Without::Fails, has_selected_roots),
    ("plugin.applyLastFilter", Without::RunsIf(nothing_selected), has_selected_roots),
    ("plugin.lastFilter", Without::RunsIf(nothing_selected), has_selected_roots),
    ("addon.cutting.banner", Without::RunsIf(nothing_selected), has_selected_roots),
    ("addon.cleanup.fix", Without::RunsIf(nothing_selected), has_selected_roots),
    ("addon.cleanup.releaseAll", Without::RunsIf(|app| app.session.active().is_some_and(|st| st.selection.symbol_part.is_none())), |app| {
        selection_has_releasable_container(&app.session)
    }),
    ("effect.apply", Without::Fails, |app| app.session.appearance_effect_target(&Value::Null).is_some()),
    ("addon.color.printFixes", Without::RunsIf(|app| is_cmyk(app) && nothing_selected(app)), |app| is_cmyk(app) && has_selected_roots(app)),
    ("addon.color.fillToStroke", Without::Fails, has_paint_copy_target),
    ("addon.color.strokeToFill", Without::Fails, has_paint_copy_target),
    ("addon.packaging.check", Without::RunsIf(nothing_selected), has_selected_roots),
    ("addon.pathtools.cornerSet", Without::Fails, |app| selection_has_corner_target(&app.session)),
    ("addon.select.editPointsOnly", Without::Fails, |app| selection_has_edit_points_target(&app.session)),
];

/// What command `id` does without a target in the selection, and what finds one there; none for a command that is not
/// one of [`SELECTION_TARGETS`].
fn selection_target(id: &str) -> Option<(Without, HasTarget)> {
    SELECTION_TARGETS.iter().find(|(command, ..)| *command == id).map(|(_, without, has_target)| (*without, *has_target))
}

/// Whether Image Trace finds an object to trace in the selection.
fn has_trace_target(app: &VectorcraftApp) -> bool {
    vectorcraft_engine::cmd::image_trace_target(&app.session, &Value::Null).is_ok()
}

/// Whether Live Paint › Make takes every selected object and has something to make: one Live Paint group selected alone
/// is made already.
fn can_make_live_paint(app: &VectorcraftApp) -> bool {
    let roots = selected_root_ids(&app.session);
    app.session.active().is_some_and(|st| {
        let nodes: Vec<_> = roots.iter().filter_map(|id| st.doc.node(*id)).collect();
        let made_already = matches!(nodes.as_slice(), [only] if is_live_paint(only));
        !made_already && nodes.into_iter().all(live_paint_takes)
    }) && super::shows_live_paint_outline(app, &roots)
}

/// Whether Live Paint › Release and Expand find a Live Paint group: one inside another selected object does not count.
fn has_live_paint(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| selected_root_ids(&app.session).into_iter().any(|id| st.doc.node(id).is_some_and(is_live_paint)))
}

/// Whether the active document has no selected objects.
fn nothing_selected(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| st.selection.is_empty())
}

/// Whether the active document is in CMYK mode.
fn is_cmyk(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| st.doc.color_mode == ColorMode::Cmyk)
}

/// Whether the selection supplies an object to a command that takes whole objects.
fn has_selected_roots(app: &VectorcraftApp) -> bool {
    !selected_root_ids(&app.session).is_empty()
}

/// Whether the paint copy commands can act on selected text characters or whole objects.
fn has_paint_copy_target(app: &VectorcraftApp) -> bool {
    crate::panels::character::text_editing(app).is_some_and(|(_, start, end)| start != end) || has_selected_roots(app)
}

/// Whether the selection holds type.
fn has_selected_text(app: &VectorcraftApp) -> bool {
    crate::panels::character::first_selected_text(app).is_some()
}

/// Whether type is selected or edited: with none, Bold, Italic and Other… (Size) set new type.
fn has_text_style(app: &VectorcraftApp) -> bool {
    crate::panels::character::text_style(app).is_some()
}

/// Whether Add to Quick Actions can add a command of the More Quick Actions menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Offer {
    /// It can be added.
    Addable,
    /// The Quick Actions show it already.
    Shown,
    /// A default Quick Action that this selection does not offer, such as Expand Shape for a path that is not a live
    /// shape: added, it would not show.
    NotOffered,
    /// The Quick Actions for this kind of selection hold [`MAX_ACTIONS`] commands already.
    Full,
}

/// A row of the More Quick Actions menu.
#[derive(Clone, Debug)]
pub(crate) enum MoreRow {
    /// A command, with whether Add to Quick Actions can add it.
    Item(Shown, Offer),
    /// A menu of the menu bar, or one of its submenus, by its title in the interface language.
    Menu(String, Vec<MoreRow>),
    /// A dividing line between two groups of rows.
    Divider,
    /// A caption over the rows that follow it, in the interface language.
    Heading(String),
}

impl MoreRow {
    /// What the row is to [`items::grouped`].
    fn part(&self) -> items::Part {
        match self {
            MoreRow::Item(..) | MoreRow::Menu(..) => items::Part::Entry,
            MoreRow::Divider => items::Part::Divider,
            MoreRow::Heading(_) => items::Part::Heading,
        }
    }
}

/// The rows of the More Quick Actions menu for the selection: the default Quick Actions it offers that the Quick
/// Actions do not show (the user removed them), then the Object menu, and the Type menu for a selection that holds
/// type, in their submenus and groups as the menu bar has them, with each item whose command acts on the selection
/// ([`acting_on_selection`]) and is on in the menu bar. A submenu with no such item is left out. An item that runs what the
/// Image Trace button runs counts as shown while the section shows that button.
pub(crate) fn more_rows(app: &mut VectorcraftApp, shown: &[Shown]) -> Vec<MoreRow> {
    let has_type = has_selected_text(app);
    let full = is_full(app);
    let addable = if full { Offer::Full } else { Offer::Addable };
    let mut seen = HashSet::new();
    let mut not_offered = HashSet::new();
    let mut out = Vec::new();
    for (action, on) in super::default_actions(app) {
        if !on {
            not_offered.insert(action.command);
        } else if !shown.iter().any(|s| s.id == action.command) && seen.insert(action.command.to_string()) {
            out.push(MoreRow::Item(default_shown(&action), addable));
        }
    }
    let all = items::menu_bar_items();
    let lang = crate::i18n::current();
    let menus: Vec<(&String, &[items::Row])> = all
        .rows
        .iter()
        .filter_map(|row| match row {
            items::Row::Menu(title, inner) if title == "Object" || (has_type && title == "Type") => Some((title, inner.as_slice())),
            _ => None,
        })
        .collect();
    let mut commands = HashSet::new();
    for (_, inner) in &menus {
        commands_of(inner, &all, &mut commands);
    }
    let acting = acting_on_selection(app, commands);
    let trace = trace_button_run(app);
    let walk = Walk { app, all: &all, shown, trace: trace.as_ref(), not_offered: &not_offered, acting: &acting, addable };
    for (title, inner) in menus {
        let rows = walk.rows(inner, &mut seen);
        if !rows.is_empty() {
            out.push(MoreRow::Menu(crate::i18n::tr(lang, title).to_string(), rows));
        }
    }
    out
}

/// The commands of the items under the menu bar's rows `rows`, added to `out`.
fn commands_of<'a>(rows: &[items::Row], all: &'a items::MenuBarItems, out: &mut HashSet<&'a str>) {
    for row in rows {
        match row {
            items::Row::Menu(_, inner) => commands_of(inner, all, out),
            items::Row::Item(at, _) => out.extend(all.items.get(*at).filter(|item| item.built()).map(|item| item.command.id.as_str())),
            items::Row::Divider | items::Row::Heading(_) => {}
        }
    }
}

/// What [`more_rows`] walks the menu bar's rows with.
struct Walk<'a> {
    /// The app whose menu state decides which rows are offered.
    app: &'a VectorcraftApp,
    /// The menu bar's items.
    all: &'a items::MenuBarItems,
    /// The Quick Actions the panel shows.
    shown: &'a [Shown],
    /// What the Image Trace button runs while the section shows it ([`trace_button_run`]).
    trace: Option<&'a CommandRef>,
    /// The default Quick Actions this selection does not offer.
    not_offered: &'a HashSet<&'static str>,
    /// The commands that act on the selection ([`acting_on_selection`]).
    acting: &'a HashSet<&'a str>,
    /// The offer of a command that the Quick Actions do not show: [`Offer::Full`] while they hold [`MAX_ACTIONS`].
    addable: Offer,
}

impl Walk<'_> {
    /// The rows of [`more_rows`] for the menu bar's rows `rows`: the enabled items the menu bar shows that act on the
    /// selection and are new to `seen`, in their submenus, with the dividers between the groups that are left
    /// ([`items::grouped`]).
    fn rows(&self, rows: &[items::Row], seen: &mut HashSet<String>) -> Vec<MoreRow> {
        let lang = crate::i18n::current();
        let mut out = Vec::new();
        for row in rows {
            match row {
                items::Row::Menu(title, inner) => {
                    let inner = self.rows(inner, seen);
                    if !inner.is_empty() {
                        out.push(MoreRow::Menu(crate::i18n::tr(lang, title).to_string(), inner));
                    }
                }
                items::Row::Item(at, label) => {
                    let Some(item) = self.all.items.get(*at) else { continue };
                    let id = action_id(&item.id);
                    if seen.contains(id)
                        || !self.acting.contains(item.command.id.as_str())
                        || !matches!(crate::menus::shown_state(self.app, &item.command.id, &item.command.params), Some((true, _)))
                    {
                        continue;
                    }
                    seen.insert(id.to_string());
                    let shown_label = item_label(self.app, item, label, lang);
                    let run = item.run();
                    let offer = if self.shown.iter().any(|s| s.id == id) || self.trace.is_some_and(|t| t.key() == run.key()) {
                        Offer::Shown
                    } else if self.not_offered.contains(id) {
                        Offer::NotOffered
                    } else {
                        self.addable
                    };
                    out.push(MoreRow::Item(Shown { id: id.to_string(), label: shown_label, run, enabled: true }, offer));
                }
                items::Row::Divider => out.push(MoreRow::Divider),
                items::Row::Heading(label) => out.push(MoreRow::Heading(crate::i18n::tr(lang, label).to_string())),
            }
        }
        items::grouped(out, MoreRow::part)
    }
}

/// Every command of `rows`, in order, with whether Add to Quick Actions can add it.
fn flattened(rows: &[MoreRow], out: &mut Vec<(Shown, Offer)>) {
    for row in rows {
        match row {
            MoreRow::Item(entry, offer) => out.push((entry.clone(), *offer)),
            MoreRow::Menu(_, inner) => flattened(inner, out),
            MoreRow::Divider | MoreRow::Heading(_) => {}
        }
    }
}

/// The commands of `ids` that run now and require a selection in the current document ([`probe_acting`]), asked again
/// only when the menus' state, the document, its revision, its selection or whether a text is being edited changes.
/// The More Quick Actions menu asks at every frame while it is open.
fn acting_on_selection<'a>(app: &mut VectorcraftApp, ids: HashSet<&'a str>) -> HashSet<&'a str> {
    use std::cell::RefCell;
    use std::hash::{Hash, Hasher};
    thread_local! {
        /// The key of the last answer, and the answer.
        static LAST: RefCell<Option<(u64, HashSet<String>)>> = const { RefCell::new(None) };
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    crate::menus::model::state_key(app, None).hash(&mut h);
    app.session.active().map(|st| (st.uid, st.revision, st.selections)).hash(&mut h);
    app.session.tool_wants_text().hash(&mut h);
    let mut sorted: Vec<&str> = ids.iter().copied().collect();
    sorted.sort_unstable();
    sorted.hash(&mut h);
    let key = h.finish();
    if let Some(kept) = LAST.with_borrow(|last| last.as_ref().filter(|(k, _)| *k == key).map(|(_, set)| set.clone())) {
        return ids.into_iter().filter(|id| kept.contains(*id)).collect();
    }
    let acting = probe_acting(app, ids);
    LAST.with_borrow_mut(|last| *last = Some((key, acting.iter().map(|id| id.to_string()).collect())));
    acting
}

/// The commands of `ids` that run now and can't run in a copy of the current document with nothing selected, and those
/// of [`SELECTION_TARGETS`] that have a target in the selection.
fn probe_acting<'a>(app: &mut VectorcraftApp, ids: HashSet<&'a str>) -> HashSet<&'a str> {
    let Some(active) = app.session.active_mut() else { return HashSet::new() };
    // The Object and Type menu checks do not read history.
    let history = std::mem::take(&mut active.history);
    let mut document = active.clone();
    active.history = history;
    document.selection.clear();
    // The copied state's revision caches describe the original selection.
    document.revision = document.revision.wrapping_add(1);
    document.selections = document.selections.wrapping_add(1);

    let mut probe = vectorcraft_engine::Session::new();
    probe.prefs = app.session.prefs.clone();
    // Open a slot for the copy with the current document's profiles so opening it keeps the active color settings.
    let mut slot = vectorcraft_doc::Document::new(1.0, 1.0);
    slot.color_profiles = document.doc.color_profiles.clone();
    probe.add_document(slot, None);
    let Some(active) = probe.active_mut() else { return HashSet::new() };
    *active = document;

    let mut acting = HashSet::new();
    let mut app_commands = Vec::new();
    for id in ids.into_iter().filter(|id| crate::menus::enabled(app, id)) {
        if let Some((_, has_target)) = selection_target(id) {
            acting.extend(has_target(app).then_some(id));
            continue;
        }
        match vectorcraft_engine::find_command(id) {
            Some(spec) => acting.extend((spec.enabled)(&probe).is_err().then_some(id)),
            None => app_commands.push(id),
        }
    }
    if !app_commands.is_empty() {
        std::mem::swap(&mut *app.session, &mut probe);
        let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            acting.extend(app_commands.into_iter().filter(|id| !crate::menus::enabled(app, id)));
        }));
        std::mem::swap(&mut *app.session, &mut probe);
        if let Err(payload) = checked {
            std::panic::resume_unwind(payload);
        }
    }
    acting
}

fn action_icon(id: &str, tools: crate::icons::ToolIcons) -> Option<&'static str> {
    if let Some(icon) = crate::custom_toolbars::items::icon(id, tools) {
        return Some(icon);
    }
    let icon = match id {
        "object.clippingMask.make" | "object.maskImage" => "dc-clipping-mask",
        "object.isolate" => "dc-isolate",
        "object.expandShape" => "dc-expand-shape",
        "livePaint.merge" => "dc-live-paint-merge",
        "ui.blendOptions" => "dc-blend",
        "object.repeat.options" => "dc-repeater",
        "ui.recolorDialog" => "dc-recolor-artwork",
        "ui.retype" => "dc-retype",
        "ui.findAndReplace" => "search",
        "type.createOutlines" => "dc-outline-stroke",
        crate::panels::concept_vector::OPEN => "dc-concept-to-vector",
        crate::addons::image::REMOVE_BACKGROUND => "dc-remove-background",
        _ => return None,
    };
    Some(icon)
}

/// One Quick Actions button, the `place.0`th of `place.1`, with its context menu: Move Left, Move Right and Remove
/// from Quick Actions. Unite is the Pathfinder panel's Shape Mode, which the caller runs: it returns whether Alt was
/// held when Unite was clicked, and `None` for any other button or no click.
pub(super) fn button(
    ui: &mut Ui,
    action: &Shown,
    unite_tip: Option<&str>,
    place: (usize, usize),
    rtl: bool,
    tools: crate::icons::ToolIcons,
) -> Option<bool> {
    let mut response = None;
    let mut unite = None;
    // A menu owned by a dimmed button takes no clicks, so the row around the button owns the menu and a right click
    // on the button opens it while the command is off.
    let row = Row::new()
        .show(ui, |ui, _| {
            let button =
                if action.id == UNITE { Button::new(action.label.clone()) } else { Button::command(action.run.clone()).label(action.label.clone()) };
            let button = match action_icon(&action.id, tools) {
                Some(icon) => button.icon(IconId::new(icon)),
                None => button,
            };
            let button = match unite_tip.filter(|_| action.id == UNITE) {
                Some(tip) => button.tooltip(tip.to_owned()),
                None => button,
            };
            let out = button.enabled(action.enabled).show(ui);
            if action.id == UNITE {
                unite = out.clicked().then_some(out.mods.alt);
            }
            response = Some(out.response);
        })
        .output;
    if craft::ui::runtime::measure::active(ui.ctx()) {
        return None;
    }
    let response = response?;
    Menu::context(action.label.clone(), &row).opened_by(&response, Trigger::Context).show(ui, |ui, _| edit_items(ui, action, place, rtl));
    unite
}

/// The Unite Quick Action's command.
pub(super) const UNITE: &str = "object.pathfinder.unite";

/// The shortcut tooltip of the Unite Quick Action, when shown.
pub(super) fn unite_tip(app: &VectorcraftApp, ctx: &egui::Context, actions: &[Shown]) -> Option<String> {
    let unite = actions.iter().find(|action| action.enabled && action.id == UNITE)?;
    let members = !vectorcraft_engine::cmd::selected_member_modes(&app.session).is_empty();
    super::super::pathfinder::shape_mode_shortcut_tip(app, UNITE, &unite.label, members, ctx.input(|i| i.modifiers.alt))
}

/// Move Left, Move Right and Remove from Quick Actions for the Quick Action `action`, the `place.0`th of `place.1`.
fn edit_items(ui: &mut Ui, action: &Shown, place: (usize, usize), rtl: bool) {
    let (i, n) = place;
    let earlier = (-1, i > 0);
    let later = (1, i + 1 < n);
    let (left, right) = if rtl { (later, earlier) } else { (earlier, later) };
    let moved = |by: i64| CommandRef::with_params(MOVE, json!({ "command": action.id, "by": by }));
    let removed = CommandRef::with_params(REMOVE, json!({ "command": action.id }));
    MenuItem::command(moved(left.0)).label(tl!("Move Left")).enabled(left.1).show(ui);
    MenuItem::command(moved(right.0)).label(tl!("Move Right")).enabled(right.1).show(ui);
    MenuItem::command(removed).label(tl!("Remove from Quick Actions")).show(ui);
}

/// The More Quick Actions button after the Quick Actions, and its menu: the rows of [`more_rows`], where a click on
/// a command runs it, then Add to Quick Actions with the same rows, where a click adds the command (dimmed: it can't
/// be added), and its Tools submenu with every tool under the headings of a toolbar's Add Tool… menu ([`tool_rows`]),
/// where a click adds a button that chooses the tool, and Edit Quick Actions, with a submenu for each Quick Action
/// that holds the items of its context menu, so the keyboard reaches them also for a dimmed button. As [`button`], it
/// returns whether Alt was held when the menu's Unite was clicked, which the caller runs.
pub(super) fn more_button(app: &mut VectorcraftApp, ui: &mut Ui, shown: &[Shown]) -> Option<bool> {
    let rtl = app.ui_direction().is_rtl();
    let opener = IconButton::new(IconId::new("ellipsis")).label(tl!("More Quick Actions")).popup(PopupKind::Menu).show(ui).response;
    if craft::ui::runtime::measure::active(ui.ctx()) {
        return None;
    }
    let mut unite = None;
    Menu::new(tl!("More Quick Actions")).opened_by(&opener, Trigger::Click).show(ui, |ui, _| {
        let rows = more_rows(app, shown);
        let members = !vectorcraft_engine::cmd::selected_member_modes(&app.session).is_empty();
        let alt = ui.input(|i| i.modifiers.alt);
        let shortcuts = super::super::pathfinder::shape_mode_shortcuts(app, UNITE, members, alt);
        more_menu_rows(ui, &rows, false, shortcuts.first().copied(), &mut unite);
        Divider::horizontal().show(ui);
        let tools = tool_rows(app, shown);
        Menu::submenu_row(ui, tl!("Add to Quick Actions"), |ui, _| {
            more_menu_rows(ui, &rows, true, None, &mut unite);
            Divider::horizontal().show(ui);
            Menu::submenu_row(ui, tl!("Tools"), |ui, _| {
                for (heading, rows) in &tools {
                    MenuItem::heading(crate::i18n::colon(tl!(heading))).show(ui);
                    for (entry, offer) in rows {
                        let add = CommandRef::with_params(ADD, json!({ "command": entry.id }));
                        MenuItem::command(add).label(entry.label.clone()).enabled(*offer == Offer::Addable).show(ui);
                    }
                }
            });
        });
        if !shown.is_empty() {
            Menu::submenu_row(ui, tl!("Edit Quick Actions"), |ui, _| {
                for (i, action) in shown.iter().enumerate() {
                    Menu::submenu_row(ui, action.label.clone(), |ui, _| edit_items(ui, action, (i, shown.len()), rtl));
                }
            });
        }
    });
    unite
}

/// Draws `rows` of the More Quick Actions menu: a click on a command runs it, or with `adding` adds it to the Quick
/// Actions. A click on Unite sets `unite` to whether Alt was held at the click ([`activation_alt`]), for the caller to
/// run.
fn more_menu_rows(ui: &mut Ui, rows: &[MoreRow], adding: bool, unite_shortcut: Option<craft::keymap::Chord>, unite: &mut Option<bool>) {
    for row in rows {
        match row {
            MoreRow::Menu(title, inner) => {
                Menu::submenu_row(ui, title.clone(), |ui, _| more_menu_rows(ui, inner, adding, unite_shortcut, unite));
            }
            MoreRow::Item(entry, offer) if adding => {
                let add = CommandRef::with_params(ADD, json!({ "command": entry.id }));
                MenuItem::command(add).label(entry.label.clone()).enabled(*offer == Offer::Addable).show(ui);
            }
            MoreRow::Item(entry, _) if entry.id == UNITE => {
                let item = MenuItem::new(entry.label.clone());
                let item = match unite_shortcut {
                    Some(chord) => item.shortcut(chord.display(crate::keymap::platform())),
                    None => item,
                };
                let out = item.show(ui);
                if out.ran {
                    *unite = Some(activation_alt(ui, &out.response));
                }
            }
            MoreRow::Item(entry, _) => {
                MenuItem::command(entry.run.clone()).label(entry.label.clone()).show(ui);
            }
            MoreRow::Divider => {
                Divider::horizontal().show(ui);
            }
            MoreRow::Heading(label) => {
                MenuItem::heading(label.clone()).show(ui);
            }
        }
    }
}

/// Whether Alt was held at the activation that ran the menu row `row` this pass, so an Alt released later in the same
/// pass still counts. A click reads the modifiers of the pass's last primary release over the row. Without one, Enter
/// or Space reads those of the pass's last press of either key, and a pass with neither reads the pass's modifiers.
fn activation_alt(ui: &Ui, row: &egui::Response) -> bool {
    let rect = ui.ctx().layer_transform_to_global(row.layer_id).map_or(row.interact_rect, |to_global| to_global * row.interact_rect);
    ui.input(|i| {
        let click = i.events.iter().rev().find_map(|event| match event {
            egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers } if rect.contains(*pos) => {
                Some(modifiers.alt)
            }
            _ => None,
        });
        let key = || {
            i.events.iter().rev().find_map(|event| match event {
                egui::Event::Key { key: egui::Key::Enter | egui::Key::Space, pressed: true, modifiers, .. } => Some(modifiers.alt),
                _ => None,
            })
        };
        click.or_else(key).unwrap_or(i.modifiers.alt)
    })
}

/// The Properties panel menu's rows: Reset Quick Actions.
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    vec![PanelRow::Command(CommandRef::new(RESET))]
}

/// The states of the panel menu's rows: Reset Quick Actions is on while the selection's kind shows Quick Actions
/// the user changed.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let changed = kind(app).is_some_and(|kind| app.ui.quick_actions.contains_key(kind));
    states.set(CommandRef::new(RESET), CommandState::new().enabled(changed).title(tl!("Reset Quick Actions")));
}

/// Runs a `ui.quickActions.*` command; `None` for any other id.
pub(crate) fn command(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    if matches!(id, ADD | REMOVE | MOVE | RESET | LIST) && !p.is_object() && !p.is_null() {
        return Some(Err(format!("params must be an object (got {p})")));
    }
    Some(match id {
        ADD => command_param(p).and_then(|id| add(app, &id)),
        REMOVE => command_param(p).and_then(|id| remove(app, &id)),
        MOVE => command_param(p).and_then(|id| {
            let by = match p.get("by").and_then(Value::as_i64) {
                Some(by @ (-1 | 1)) => by,
                _ => return Err(format!("by must be -1 (previous) or 1 (next) (got {})", p.get("by").unwrap_or(&Value::Null))),
            };
            move_by(app, &id, by)
        }),
        RESET => reset(app, p),
        LIST => list(app),
        _ => return None,
    })
}

/// The `command` param: the Quick Action's id, which also accepts a menu path or a command with params
/// ([`button_id`]).
fn command_param(p: &Value) -> Result<String, String> {
    match p.get("command") {
        Some(Value::String(id)) if !id.is_empty() => Ok(button_id(id)),
        Some(v) => Err(format!("command must be a command's id (got {v})")),
        None => Err("command (a command's id) is required".into()),
    }
}

/// The selection's kind, or the error that nothing is selected.
fn selected_kind(app: &VectorcraftApp) -> Result<&'static str, String> {
    kind(app).ok_or_else(|| NOTHING_SELECTED.to_string())
}

/// The default Quick Actions of every kind, in order, as a kind's list starts when the user first changes it.
fn default_ids(app: &mut VectorcraftApp) -> Vec<String> {
    super::prioritized_actions(app).into_iter().map(|(action, _)| action.command.to_string()).collect()
}

/// The list `kind` keeps: the user's, or the default one when the user has not changed it.
fn arranged(app: &mut VectorcraftApp, kind: &str) -> Vec<String> {
    match app.ui.quick_actions.get(kind) {
        Some(list) => list.clone(),
        None => default_ids(app),
    }
}

/// `list` without the commands that are gone, such as one of a removed plug-in. A default Quick Action that the
/// selection does not offer stays.
fn available(app: &mut VectorcraftApp, mut list: Vec<String>) -> Vec<String> {
    let defaults = super::default_actions(app);
    let lang = crate::i18n::current();
    list.retain(|kept| {
        let kept = button_id(kept);
        defaults.iter().any(|(action, _)| action.command == kept) || added(app, &kept, lang).is_some()
    });
    list
}

/// Whether the Quick Actions of the selection's kind hold [`MAX_ACTIONS`] commands. The commands that are gone do not
/// count, as adding a command to a full list drops them.
fn is_full(app: &mut VectorcraftApp) -> bool {
    let list = kind(app).and_then(|kind| app.ui.quick_actions.get(kind)).filter(|list| list.len() >= MAX_ACTIONS).cloned();
    list.is_some_and(|list| available(app, list).len() >= MAX_ACTIONS)
}

/// Keeps `list` for `kind`: a list that equals the default one is not kept, so the kind shows the default Quick
/// Actions again. Returns the result of the `ui.quickActions.*` command that changed it.
fn keep(app: &mut VectorcraftApp, kind: &'static str, list: Vec<String>) -> Value {
    let defaults = default_ids(app);
    if list.len() == defaults.len() && list.iter().zip(&defaults).all(|(kept, id)| same_button(kept, id)) {
        app.ui.quick_actions.remove(kind);
    } else {
        app.ui.quick_actions.insert(kind.to_string(), list);
    }
    shown_result(app, kind)
}

/// The result of a `ui.quickActions.*` command: the selection's kind, whether the user changed its Quick Actions,
/// and the buttons the panel shows.
fn shown_result(app: &mut VectorcraftApp, kind: &str) -> Value {
    let actions: Vec<Value> = shown(app).iter().map(|s| json!({ "command": s.id, "label": s.label })).collect();
    json!({ "kind": kind, "changed": app.ui.quick_actions.contains_key(kind), "actions": actions })
}

/// Adds the command `id` at the end of the selection's Quick Actions.
fn add(app: &mut VectorcraftApp, id: &str) -> Result<Value, String> {
    let kind = selected_kind(app)?;
    if id == "select.globalEdit" {
        return Err("the Global Edit control already runs `select.globalEdit`".into());
    }
    let default = super::default_actions(app).into_iter().find(|(action, _)| action.command == id);
    match default {
        Some((_, false)) => return Err(format!("this selection does not offer `{id}` as a Quick Action")),
        Some(_) => {}
        None if id.starts_with(TOOL) && tool_shown(id, crate::i18n::current()).is_none() => {
            return Err(format!("`{id}` names no tool"));
        }
        None if added(app, id, crate::i18n::current()).is_none() => {
            return Err(format!("`{id}` is not a Quick Action or a menu bar item that a Quick Action can run"));
        }
        None => {}
    }
    if shown(app).iter().any(|s| s.id == id) {
        return Err(format!("the Quick Actions already show `{id}`"));
    }
    if let Some(trace) = trace_button_run(app)
        && added(app, id, crate::i18n::current()).is_some_and(|s| s.run.key() == trace.key())
    {
        return Err(format!("the Image Trace button already runs `{id}`"));
    }
    let mut list = arranged(app, kind);
    if list.len() >= MAX_ACTIONS {
        list = available(app, list);
    }
    if list.len() >= MAX_ACTIONS {
        return Err(format!("the Quick Actions hold at most {MAX_ACTIONS} commands"));
    }
    list.push(id.to_string());
    Ok(keep(app, kind, list))
}

/// Takes the button `id` out of the selection's Quick Actions.
fn remove(app: &mut VectorcraftApp, id: &str) -> Result<Value, String> {
    let kind = selected_kind(app)?;
    if !shown(app).iter().any(|s| s.id == id) {
        return Err(format!("the Quick Actions of this selection show no `{id}`"));
    }
    let mut list = arranged(app, kind);
    list.retain(|kept| !same_button(kept, id));
    Ok(keep(app, kind, list))
}

/// Swaps `id` with the previous (-1) or next (1) button shown for the selection, skipping hidden entries in the saved order.
fn move_by(app: &mut VectorcraftApp, id: &str, by: i64) -> Result<Value, String> {
    let kind = selected_kind(app)?;
    let shown: Vec<String> = shown(app).into_iter().map(|s| s.id).collect();
    let at = shown.iter().position(|s| s == id).ok_or_else(|| format!("the Quick Actions of this selection show no `{id}`"))?;
    let to = if by < 0 { at.checked_sub(1) } else { Some(at + 1).filter(|to| *to < shown.len()) };
    let neighbor = to.and_then(|to| shown.get(to)).ok_or_else(|| {
        let end = if by < 0 { "first" } else { "last" };
        format!("`{id}` is the {end} Quick Action already")
    })?;
    let mut list = arranged(app, kind);
    let a = list.iter().position(|kept| same_button(kept, id));
    let b = list.iter().position(|kept| same_button(kept, neighbor));
    let (Some(a), Some(b)) = (a, b) else { return Err(format!("the Quick Actions of this selection show no `{id}`")) };
    list.swap(a, b);
    Ok(keep(app, kind, list))
}

/// Shows the default Quick Actions again for `kind` (one of [`KINDS`]; omitted or null: the kind of the selection).
fn reset(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let kind = match p.get("kind") {
        None | Some(Value::Null) => selected_kind(app)?,
        Some(Value::String(name)) => {
            KINDS.into_iter().find(|k| k == name).ok_or_else(|| format!("kind must be one of {} (got `{name}`)", KINDS.join(", ")))?
        }
        Some(v) => return Err(format!("kind must be one of {} (got {v})", KINDS.join(", "))),
    };
    let was = app.ui.quick_actions.remove(kind).is_some();
    Ok(json!({ "kind": kind, "reset": was }))
}

/// The selection's Quick Actions, the commands the More Quick Actions menu lists and the tools its Tools submenu lists.
fn list(app: &mut VectorcraftApp) -> Result<Value, String> {
    let kind = selected_kind(app)?;
    let mut out = shown_result(app, kind);
    let shown = shown(app);
    let mut entries = Vec::new();
    flattened(&more_rows(app, &shown), &mut entries);
    let more: Vec<Value> = entries
        .iter()
        .map(|(entry, offer)| {
            json!({ "command": entry.id, "label": entry.label, "shown": *offer == Offer::Shown, "addable": *offer == Offer::Addable })
        })
        .collect();
    out["more"] = json!(more);
    let tools: Vec<Value> = tool_rows(app, &shown)
        .into_iter()
        .flat_map(|(_, rows)| rows)
        .map(
            |(entry, offer)| json!({ "command": entry.id, "label": entry.label, "shown": offer == Offer::Shown, "addable": offer == Offer::Addable }),
        )
        .collect();
    out["tools"] = json!(tools);
    Ok(out)
}

/// Reads the saved Quick Actions: for each kind of [`KINDS`], its commands as text, each once, at most
/// [`MAX_ACTIONS`]. A kind, a list or a command that does not read is left out, so the rest of the preferences still
/// read. A list whose entries all fail to read is left out too, so its kind shows the default Quick Actions. An empty
/// list is kept: the user removed every button of its kind. The snapping presets' read-only Custom row, which could be
/// added before, is dropped, and a list that held only that row stays as an empty one.
pub(crate) fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<BTreeMap<String, Vec<String>>, D::Error> {
    let v = <Value as serde::Deserialize>::deserialize(d)?;
    let mut out = BTreeMap::new();
    for (kind, list) in v.as_object().into_iter().flatten() {
        let (Some(kind), Some(list)) = (KINDS.into_iter().find(|k| k == kind), list.as_array()) else { continue };
        let mut seen = HashSet::new();
        let mut ids: Vec<String> =
            list.iter().filter_map(Value::as_str).filter(|id| !id.is_empty() && seen.insert(*id)).take(MAX_ACTIONS).map(str::to_string).collect();
        if list.is_empty() || !ids.is_empty() {
            ids.retain(|id| !items::names_custom_preset(id));
            out.insert(kind.to_string(), ids);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
