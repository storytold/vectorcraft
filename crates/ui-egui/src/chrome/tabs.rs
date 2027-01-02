use super::{Ui, VectorcraftApp, json, zoom_label};
use crate::closed_docs;
use crate::doc_windows::{self, GRAB, TabId, Win};
use crate::field_grid::bar_lines;
use crate::panel_drag::PanelDrag;
use crate::unsaved::CloseBeside;
use craft::host::target::{Caps, Os};
use craft::theme::ControlSize;
use craft::ui::bars::{Bar, BarBackgroundPress, BarKind, BreadcrumbBar};
use craft::ui::buttons::{Button, IconButton};
use craft::ui::contract::overlay::Opener;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _, SideLabel};
use craft::ui::display::Divider;
use craft::ui::form::Field;
use craft::ui::layout::RowAlign;
use craft::ui::layout_components::Row;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::runtime::windows::{WindowAction, WindowHost, shell_of};
use craft::ui::tabs::{DocumentTab, DocumentTabs, DocumentTabsEvent, DocumentTabsOutput};
use craft::ui::text::NumberField;
use craft::ui::value_drag::Slider;

/// [`view_tab_title`] for a document with one view.
#[cfg(test)]
pub(super) fn tab_title(d: &vectorcraft_engine::DocState, zoom: f64, outline: bool, print: Option<f64>) -> String {
    view_tab_title(d, &view_tab_name(d, None, true), zoom, outline, print)
}

/// A document tab's title: "Name* @ 66.67 % (RGB/Preview)", or while an opacity mask is edited
/// "Name* @ 66.67 % (<Opacity Mask>/Opacity Mask)". The supplied `name` ([`view_tab_name`]) carries the view
/// number and any modified mark.
fn view_tab_title(d: &vectorcraft_engine::DocState, name: &str, zoom: f64, outline: bool, print: Option<f64>) -> String {
    let mode = if d.doc.mask_edit.is_some() {
        format!("<{0}>/{0}", tl!("Opacity Mask"))
    } else {
        let color = if d.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk { "CMYK" } else { "RGB" };
        format!("{color}/{}", if outline { tl!("Outline") } else { tl!("Preview") })
    };
    format!("{name} @ {} ({mode})", zoom_label(zoom, print).replace('%', " %"))
}

/// The start of [`view_tab_title`], which an inactive document tab shows alone (#8582): "Name*",
/// or for a view of a document with more than one view, "Name:2*"; the `*` only when `marked`.
fn view_tab_name(d: &vectorcraft_engine::DocState, number: Option<u32>, marked: bool) -> String {
    let number = number.map(|n| format!(":{n}")).unwrap_or_default();
    format!("{}{number}{}", d.title(), if marked && d.is_dirty() { "*" } else { "" })
}

/// The title of window `w`, a view of document `d`: its prepared name with the view's zoom and Outline or Preview.
fn window_tab_title(app: &VectorcraftApp, w: crate::doc_windows::Win, d: &vectorcraft_engine::DocState, name: &str) -> String {
    let view = crate::doc_windows::view(app, w);
    let zoom = view.map_or(1.0, |v| v.zoom);
    view_tab_title(d, name, zoom, view.is_some_and(|v| v.outline), app.print_ppi_of(Some(w)))
}

/// The title of window `w`'s tab and floating window ([`crate::doc_windows`]).
pub(crate) fn document_window_title(app: &VectorcraftApp, w: crate::doc_windows::Win) -> Option<String> {
    let d = app.session.documents().get(w.0)?;
    Some(window_tab_title(app, w, d, &view_tab_name(d, doc_windows::label(app, w), true)))
}

/// Runs command `id`, reporting its failure in the status line.
fn run_reporting(app: &mut VectorcraftApp, id: &str, params: serde_json::Value) {
    if let Err(e) = app.run(id, params) {
        app.status(e);
    }
}

/// The index among all open documents that dropping document `from` before the document of `before`
/// (after the last shown one when `None`) puts it at, counting the documents the strip does not show.
/// A document with several views moves as one.
pub(super) fn reorder_target(app: &VectorcraftApp, from: usize, before: Option<Win>) -> usize {
    let gap = match before {
        Some(w) => w.0,
        None => doc_windows::docked_windows(app).last().map_or(from, |w| w.0 + 1),
    };
    // Taking `from` out first shifts every later document left by one.
    if from < gap { gap - 1 } else { gap }
}

/// What a close asked for on a document tab closes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TabClose {
    /// The tab's own window.
    Window,
    /// Every open document: a Shift-click on the tab's ×.
    All,
}

/// What a close that a tab strip reports in this pass closes. The strip reports a middle click and a click on the × alike,
/// so the button that came up tells them apart. Both come up in one pass only when they were held down together; the close
/// is then the tab's own.
fn tab_close(ui: &Ui) -> TabClose {
    ui.input(|i| {
        // Whether Shift was held as `wanted` came up, when it came up in this pass.
        let released = |wanted| {
            i.events.iter().find_map(|event| match event {
                egui::Event::PointerButton { button, pressed: false, modifiers, .. } if *button == wanted => Some(modifiers.shift),
                _ => None,
            })
        };
        let shift_click = released(egui::PointerButton::Primary) == Some(true) && released(egui::PointerButton::Middle).is_none();
        if shift_click { TabClose::All } else { TabClose::Window }
    })
}

/// A command picked from the menu of a document tab or of the room beside the tabs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TabCommand {
    Consolidate,
    Close(Win),
    /// Close Others or Close to the Right, asked for a window.
    CloseBeside(CloseBeside, Win),
    CloseAll,
    Reopen,
    /// A window under the tabs moves to a floating window.
    Float(Win),
    /// The file manager shows the file of the document with this index.
    Reveal(usize),
    New,
    Open,
}

impl TabCommand {
    /// Runs the command. One that holds a window or a document acts on that one, whichever is current. When it fails, the
    /// status line says why.
    pub(crate) fn run(self, app: &mut VectorcraftApp) {
        let window = |(index, view): Win| json!({"index": index, "view": view});
        let (command, params) = match self {
            Self::Consolidate => ("window.arrange.consolidateAllWindows", json!({})),
            Self::Close(window) => {
                if let Err(error) = doc_windows::close_window(app, window) {
                    app.status(error);
                }
                return;
            }
            Self::CloseBeside(close, w) => (close.id(), window(w)),
            Self::CloseAll => ("file.closeAll", json!({})),
            Self::Reopen => (closed_docs::LAST, json!({})),
            Self::Float(w) => ("window.arrange.floatInWindow", window(w)),
            Self::Reveal(index) => ("file.reveal", json!({"index": index})),
            Self::New => ("file.newDialog", json!({})),
            Self::Open => ("file.open", json!({})),
        };
        run_reporting(app, command, params);
    }
}

/// What the menu of a document tab strip is for.
#[derive(Clone, Copy)]
enum MenuFor {
    /// The room beside the tabs.
    Room,
    /// A tab: the window it shows, or none once that has closed.
    Tab(Option<Win>),
}

/// A menu row: its label and its command, without one while the row is dimmed.
type MenuRow = (String, Option<TabCommand>);

/// The rows of the menu of a document tab strip, in groups with a line between them. `window` is the floating window
/// the strip is in, or none for the main window's.
fn menu_rows(app: &VectorcraftApp, menu: MenuFor, window: Option<Win>) -> Vec<Vec<MenuRow>> {
    let row = |label: &str, command: Option<TabCommand>| (label.to_owned(), command);
    let can_consolidate = (app.ui.tiled || !doc_windows::floating_windows(app).is_empty())
        && crate::application_frame::off_reason(app, "window.arrange.consolidateAllWindows").is_none();
    let consolidate = if window.is_some() { tl!("Consolidate All into Main Window") } else { tl!("Consolidate All to Here") };
    let consolidate = row(consolidate, can_consolidate.then_some(TabCommand::Consolidate));
    let close = |w: Option<Win>| row(tl!("Close"), w.map(TabCommand::Close));
    let close_all = row(tl!("Close All"), (!app.session.documents().is_empty()).then_some(TabCommand::CloseAll));
    let new = row(tl!("New Document"), Some(TabCommand::New));
    let open = row(tl!("Open Document"), Some(TabCommand::Open));
    let tab = match menu {
        MenuFor::Tab(tab) => tab,
        MenuFor::Room => {
            let shown = window.or_else(|| doc_windows::tab_window(app).filter(|_| !crate::menus::home_showing(app)));
            let reopens = closed_docs::of_command(app, closed_docs::LAST).is_some();
            let reopen = (closed_docs::tab_menu_label(app), reopens.then_some(TabCommand::Reopen));
            return vec![vec![consolidate, close(shown), close_all, reopen, new, open]];
        }
    };
    let beside = |close: CloseBeside| tab.filter(|w| close.closes_any(app, *w)).map(|w| TabCommand::CloseBeside(close, w));
    let after = crate::menus::display_label(app, CloseBeside::ToTheRight.id(), "Close to the Right");
    let docked = tab.filter(|w| !doc_windows::floats(app, *w));
    let saved = tab.filter(|w| app.session.documents().get(w.0).is_some_and(|d| d.path.is_some()) && crate::io::can_reveal(app));
    vec![
        vec![close(tab), row(tl!("Close Others"), beside(CloseBeside::Others)), (after, beside(CloseBeside::ToTheRight)), close_all],
        vec![row(tl!("Move to New Window"), docked.map(TabCommand::Float)), consolidate],
        vec![row(tl!("Show in Folder"), saved.map(|w| TabCommand::Reveal(w.0)))],
        vec![new, open],
    ]
}

/// The tab whose menu is asked for in this pass: the one the secondary button came up on, or the focused one for the
/// keys that open a menu and for assistive technology.
fn tab_asked(ui: &Ui, out: &DocumentTabsOutput<Win>) -> Option<Win> {
    let request = out.events.iter().find_map(|event| match event {
        DocumentTabsEvent::ContextMenu(request) if request.click || request.pointer.is_none() => Some(request.key),
        _ => None,
    });
    // The strip sends no request for the tab it shows a part of before the button that lists the hidden ones. The tab
    // under the pointer is the one the button came up on when no move followed in this pass.
    let released = || Opener::context_release_at(&out.response).filter(|at| ui.input(|i| i.pointer.latest_pos()) == Some(*at));
    request.or_else(|| released().and(out.hovered))
}

/// The menu of the document tab strip `out`: that of a tab, or that of the room beside the tabs, by the place where the
/// secondary button comes up. It stays closed when the button comes up on a tab and the pointer leaves that tab in the
/// same pass. A tab's menu is for the tab's document and view, whatever becomes of the tabs around it while it is open,
/// and its rows for that tab are dimmed once the tab has closed. `window` is the floating window the strip is in.
fn strip_menu(app: &VectorcraftApp, ui: &mut Ui, out: &DocumentTabsOutput<Win>, window: Option<Win>) -> Option<TabCommand> {
    let anchor = &out.response;
    let target = anchor.id.with("vectorcraft.menuTab");
    if let Some(id) = tab_asked(ui, out).and_then(|w| doc_windows::tab_id(app, w)) {
        ui.data_mut(|d| d.insert_temp(target, id));
    } else if out.empty_context_release.is_some() || Opener::context_key_at(anchor).is_some() {
        ui.data_mut(|d| d.remove::<TabId>(target));
    } else {
        let on_tab = Opener::context_release_at(anchor).is_some();
        // The strip asks for its menu when the pointer ends the pass over it, wherever the button came up.
        let moved_on = anchor.hovered() && ui.input(|i| i.pointer.button_released(egui::PointerButton::Secondary));
        if on_tab || moved_on {
            return None;
        }
    }
    let menu = match ui.data(|d| d.get_temp::<TabId>(target)) {
        Some(id) => MenuFor::Tab(doc_windows::find_tab(app, id)),
        None => MenuFor::Room,
    };
    let shown = Menu::context(tl!("Documents"), anchor).show(ui, |ui, _| {
        let mut picked = None;
        for (at, group) in menu_rows(app, menu, window).into_iter().enumerate() {
            if at > 0 {
                Divider::horizontal().show(ui);
            }
            for (label, command) in group {
                let ran = MenuItem::new(label).enabled(command.is_some()).show(ui).ran;
                picked = picked.or(command.filter(|_| ran));
            }
        }
        picked
    });
    shown.inner.flatten()
}

/// Document tab strip: the current window's tab shows "Name @ 66.67 % (RGB/Preview)", each other
/// tab "Name" alone with the whole title as its tooltip (#8582), and the tab of a document with
/// unsaved changes the strip's modified mark. Each view Window › New Window
/// opened has a tab of its own; floating windows have none ([`crate::doc_windows`]). A tab dragged
/// along the strip moves its document (`document.move`, #5663); one released over no strip floats
/// its view in a window; one from a floating window's strip docks here. A middle click closes a tab
/// as its × does (#6506). On the Home screen no tab is the current one. A tab and the room beside
/// the tabs each have a context menu ([`strip_menu`]).
pub fn doc_tabs(app: &mut VectorcraftApp, ui: &mut Ui) {
    let shown = doc_windows::tab_window(app).filter(|_| !crate::menus::home_showing(app));
    let tabs: Vec<DocumentTab<Win>> = doc_windows::docked_windows(app)
        .into_iter()
        .filter_map(|w| {
            let d = app.session.documents().get(w.0)?;
            // The tab's modified mark shows unsaved changes, so its text has no `*`.
            let name = view_tab_name(d, doc_windows::label(app, w), false);
            let whole = window_tab_title(app, w, d, &name);
            let tab = if Some(w) == shown {
                // The modified mark follows the document's name, before the view's zoom and mode.
                DocumentTab::new(w, whole).name_len(name.len())
            } else {
                DocumentTab::new(w, name).tooltip(whole)
            };
            Some(tab.modified(d.is_dirty()))
        })
        .collect();
    let mut strip = DocumentTabs::new(tl!("Documents"), &tabs).reorderable(true).tear_off(true).large(app.session.prefs.large_tabs);
    if let Some(w) = shown {
        strip = strip.selected(w);
    }
    // The strip selects a tab on the press; the tab is shown once the press ends without moving it, as a drag along
    // the strip or off it is not a switch.
    let pressed = egui::Id::unique("vectorcraft.tabPressed");
    // Art carried off the canvas that rests over a tab shows its document at once, for the art to drop in.
    let carrying = craft::ui::runtime::drag::active::<PanelDrag>(ui.ctx()).is_some_and(|d| matches!(*d, PanelDrag::Art { .. }));
    if !carrying {
        app.canvas.carry_target = None;
    }
    let held = !carrying && ui.input(|i| i.pointer.primary_down());
    let output = strip.show(ui);
    if let Some(command) = strip_menu(app, ui, &output, None) {
        command.run(app);
        return;
    }
    for event in output.events {
        if matches!(event, DocumentTabsEvent::Reordered { .. } | DocumentTabsEvent::TornOff { .. } | DocumentTabsEvent::DroppedInto { .. }) {
            ui.data_mut(|d| d.remove::<Win>(pressed));
        }
        match event {
            DocumentTabsEvent::Selected(w) if held => {
                ui.data_mut(|d| d.insert_temp(pressed, w));
            }
            // The move of its patterns alone goes on in the document it began in.
            DocumentTabsEvent::Selected(_) | DocumentTabsEvent::Picked(_)
                if carrying && crate::canvas::drag_out::moves_patterns_now(app, ui.ctx()) => {}
            DocumentTabsEvent::Selected(w) | DocumentTabsEvent::Picked(w) => {
                doc_windows::show_window(app, w);
                if carrying {
                    app.canvas.carry_target = app.session.active().map(|d| d.uid);
                }
            }
            DocumentTabsEvent::CloseRequested(w) => {
                if tab_close(ui) == TabClose::All {
                    ui.data_mut(|d| d.remove::<Win>(pressed));
                    run_reporting(app, "file.closeAll", json!({}));
                    return;
                }
                if let Err(e) = doc_windows::close_window(app, w) {
                    app.status(e);
                }
            }
            DocumentTabsEvent::Reordered { documents, before, .. } => {
                if let Some(&(from, _)) = documents.first() {
                    let to = reorder_target(app, from, before);
                    if to != from {
                        run_reporting(app, "document.move", json!({"from": from, "to": to}));
                    }
                }
            }
            DocumentTabsEvent::TornOff { documents, at, .. } => {
                let at = at - GRAB;
                for (index, view) in documents {
                    run_reporting(app, "window.arrange.floatInWindow", json!({"index": index, "view": view, "at": [at.x, at.y]}));
                }
            }
            DocumentTabsEvent::DroppedInto { documents, .. } => {
                // A tab of this strip dropped back on it past the tabs is already docked.
                let floating: Vec<Win> = documents.into_iter().filter(|w| doc_windows::floats(app, *w)).collect();
                for (index, view) in floating {
                    run_reporting(app, "window.arrange.consolidateAllWindows", json!({"index": index, "view": view}));
                }
            }
            // The strip's menu takes the requests for it above. Tab activation, file drops and
            // double clicks on the room have no separate document action here.
            _ => {}
        }
    }
    // A press that moved past a click's reach is a drag, whether or not it reordered the tabs.
    if held && ui.input(|i| i.pointer.is_decidedly_dragging()) {
        ui.data_mut(|d| d.remove::<Win>(pressed));
    }
    if !held && let Some(w) = ui.data_mut(|d| d.remove_temp::<Win>(pressed)) {
        doc_windows::show_window(app, w);
    }
}

/// The tab at the top of window `w`'s floating OS window ([`crate::doc_windows`]): a strip with the
/// window's tab and its ×, as the tab has under the main strip. Dragged onto the main strip it
/// docks there ([`doc_tabs`]); the window moves by its title bar, so a tear-off is ignored. With
/// `in_title_bar`, the strip sits in the title bar the app draws for the window, and a drag that starts on the
/// strip's room past the tab moves the window as the rest of the bar does. → whether the tab's × or a middle click
/// asked to close the window or all documents, and any command chosen in the strip's menu.
pub(crate) fn window_tab(app: &VectorcraftApp, ui: &mut Ui, w: Win, in_title_bar: bool) -> (Option<TabClose>, Option<TabCommand>) {
    let tabs = [DocumentTab::new(w, document_window_title(app, w).unwrap_or_default())];
    let strip = DocumentTabs::new(tl!("Window"), &tabs).selected(w).reorderable(true).tear_off(true).large(app.session.prefs.large_tabs);
    let out = strip.show(ui);
    if in_title_bar {
        move_by_empty_room(ui, &out.response, out.hovered.is_some());
    }
    let command = strip_menu(app, ui, &out, Some(w));
    let close = out.events.into_iter().any(|event| matches!(event, DocumentTabsEvent::CloseRequested(x) if x == w)).then(|| tab_close(ui));
    (close, command)
}

/// Moves the window from a primary press on `strip` outside its tabs (`on_tab`). A tracked macOS move starts on the
/// press. Elsewhere, Windows included, it starts after the pointer passes a click's reach, and a click on the room
/// does not start a move.
fn move_by_empty_room(ui: &Ui, strip: &egui::Response, on_tab: bool) {
    let key = strip.id.with("vectorcraft.movesWindow");
    let (pressed, down, dragging) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.is_decidedly_dragging()));
    if pressed {
        let on_room = strip.contains_pointer() && !on_tab;
        let shell = shell_of(ui.ctx(), ui.ctx().viewport_id());
        let from_press = shell.caps.contains(Caps::OS_MOVES_TRACKED) && shell.os == Os::Mac;
        if on_room && from_press {
            ui.data_mut(|d| d.remove::<bool>(key));
            WindowHost::of(ui.ctx()).act(ui.ctx().viewport_id(), WindowAction::StartMove);
        } else {
            ui.data_mut(|d| d.insert_temp(key, on_room));
        }
    }
    if !down {
        ui.data_mut(|d| d.remove::<bool>(key));
    } else if dragging && ui.data_mut(|d| d.remove_temp::<bool>(key)) == Some(true) {
        WindowHost::of(ui.ctx()).act(ui.ctx().viewport_id(), WindowAction::StartMove);
    }
}

/// Makes document `i` the current one, as a click on its tab does: the Home screen closes, and
/// with the Artboard tool the artboard the document shows becomes the tool's target.
pub(crate) fn show_document(app: &mut VectorcraftApp, i: usize) {
    app.ui.home = None;
    let changed = app.session.active_index() != Some(i);
    if app.session.set_active(i)
        && changed
        && app.session.tool_id() == "artboard"
        && let Some(n) = app.session.active().map(|d| d.doc.artboards.len())
    {
        // A document switch recreates the tool; restore the displayed board as its target.
        // Clicking the current tab keeps its existing multiselection and tool options.
        let selected = crate::panels::artboards::selected(app, n);
        crate::panels::artboards::select(app, selected);
    }
}

/// `window.nextDocument` (`forward`) and `window.previousDocument`: makes the open document after
/// the current one in tab order (before it) the current one, as a click on its tab does. After the
/// last document comes the first, and before the first document comes the last. On the Home
/// screen, where no tab is the current one, the next document is the first and the previous
/// document is the last. Each view Window › New Window opened is a step of its own. Returns
/// `{index}`, with the view's number as `view` while the document has more than one view.
pub fn step_document(app: &mut VectorcraftApp, forward: bool) -> Result<serde_json::Value, String> {
    let all = crate::doc_windows::windows(app);
    let n = all.len();
    if n == 0 {
        return Err("no document open".into());
    }
    let current = crate::doc_windows::current(app).filter(|_| !crate::menus::home_showing(app)).and_then(|c| all.iter().position(|w| *w == c));
    let k = match (current, forward) {
        (Some(a), true) => (a + 1) % n,
        (Some(a), false) => (a + n - 1) % n,
        (None, true) => 0,
        (None, false) => n - 1,
    };
    let Some(&w) = all.get(k) else { return Err("no document open".into()) };
    crate::doc_windows::show_window(app, w);
    Ok(match crate::doc_windows::label(app, w) {
        Some(view) => json!({ "index": w.0, "view": view }),
        None => json!({ "index": w.0 }),
    })
}

/// The bars over the current document's canvas, drawn after it: the isolation bar and the bar of a
/// missing language pack. They lie inside the rulers, so the rulers and scroll bars stay uncovered.
pub(crate) fn canvas_bars(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(view) = app.canvas_view() else { return };
    isolation_bar(app, ui, view.rect);
    crate::language_packs::bar(app, ui, view.rect);
}

/// Forgets an edit of Dim others that has not ended when the pass that ends did not draw the isolation bar: its
/// control is gone, and the edit with it. The canvas goes back to the saved opacity in the next pass.
pub(crate) fn drop_unshown_dim(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if !std::mem::take(&mut app.ui.isolation_dim_shown) && app.ui.isolation_dim_drag.take().is_some() {
        ctx.request_repaint();
    }
}

fn read_dim_events<T: Copy>(
    events: &craft::behavior::EditEvents<T>,
    to_f64: impl Fn(T) -> Option<f64>,
    dim_update: &mut Option<(f64, bool)>,
    dim_canceled: &mut bool,
    dim_interacted: &mut bool,
) {
    if let Some(x) = events.committed().and_then(|v| to_f64(*v)) {
        *dim_update = Some((x.clamp(0.0, 100.0), true));
        *dim_interacted = true;
    } else if events.iter().any(|e| matches!(e, craft::behavior::EditEvent::Cancel { .. })) {
        *dim_canceled = true;
    } else if let Some(x) = events.value().and_then(|v| to_f64(*v)) {
        *dim_update = Some((x.clamp(0.0, 100.0), false));
        *dim_interacted = true;
    }
}

/// The isolation mode breadcrumb bar. It is drawn over the top of `area` (the canvas), after the
/// canvas, so entering isolation mode does not change the canvas's size (#3126).
pub fn isolation_bar(app: &mut VectorcraftApp, ui: &mut Ui, area: egui::Rect) {
    let Some(st) = app.session.active() else {
        app.ui.isolation_dim_drag = None;
        return;
    };
    let Some(iso) = st.isolation else {
        app.ui.isolation_dim_drag = None;
        return;
    };
    app.ui.isolation_dim_shown = true;
    let ancestry = st.doc.ancestry(iso).unwrap_or_default();
    // Each crumb's node, whether it is a layer, and its name; a crumb's value in the bar is its index.
    let mut crumbs: Vec<(Option<vectorcraft_doc::NodeId>, bool, String)> =
        ancestry.iter().filter_map(|id| st.doc.node(*id).map(|n| (Some(*id), n.is_layer(), n.display_name()))).collect();
    // Pattern editing mode: the pattern's name, and Save a Copy / Done / Cancel at the right.
    let pattern_edit = st.doc.pattern_edit.as_ref().map(|e| e.pattern.clone());
    if let Some(pn) = &pattern_edit {
        crumbs.push((None, false, pn.clone()));
    }
    // Up one level: the isolated object's parent group, or `object.exitIsolation`, which goes from an
    // isolated sublayer to its parent layer, from a group in a symbol's art to the symbol's layer, and
    // otherwise leaves isolation mode. While a pattern is edited the back arrow is Done. Screen readers
    // call it by what it does.
    let parent_group = ancestry.iter().rev().nth(1).copied().filter(|p| st.doc.node(*p).is_some_and(|n| !n.is_layer()));
    let up = match parent_group {
        Some(parent) => ("object.isolate", json!({ "id": parent.0 })),
        None => ("object.exitIsolation", json!({})),
    };
    let symbol_layer = st.doc.symbol_edit.as_ref().map(|e| e.layer);
    let up_one = parent_group.is_some()
        || symbol_layer.is_some_and(|l| l != iso && ancestry.contains(&l))
        || (st.doc.mask_edit.is_none()
            && symbol_layer.is_none()
            && st.doc.node(iso).is_some_and(|n| n.is_layer())
            && st.doc.parent_of(iso).is_some_and(|p| st.doc.is_editable(p)));
    let back_name = if pattern_edit.is_some() {
        tl!("Done")
    } else if up_one {
        tl!("Back One Level")
    } else if symbol_layer == Some(iso) {
        tl!("Exit Symbol Editing Mode")
    } else {
        tl!("Exit Isolation Mode")
    };
    let mask_editing = st.doc.mask_edit.is_some();
    let pattern_tile_isolated = st.doc.pattern_edit.as_ref().is_some_and(|e| e.layer == iso);
    let hide_dim = mask_editing || pattern_tile_isolated;
    let entries: Vec<Entry<usize>> = crumbs.iter().enumerate().map(|(i, (_, _, name))| Entry::new(i, name.clone())).collect();
    let mut nav: Option<(&str, serde_json::Value)> = None;
    let mut pattern_cmd: Option<&str> = None;
    let dim_now = app.ui.isolation_dim_drag.unwrap_or(app.session.prefs.isolation_dim_opacity).clamp(0.0, 100.0);
    let mut dim_update: Option<(f64, bool)> = None;
    let mut dim_canceled = false;
    let mut dim_interacted = false;
    // A child of `ui` that allocates nothing in it, so the bar takes no layout space from the canvas.
    let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(area));
    // The bar must own empty-space presses ahead of the canvas beneath it.
    // In a canvas too narrow for one line, the controls go under the path, and on more lines when they need them.
    let bar = Bar::new(tl!("Isolation mode"), BarKind::Options).wrap().align(RowAlign::SpaceBetween).background_press(BarBackgroundPress::Absorb);
    let bar = bar.show(&mut bar_ui, |ui, _| {
        Row::new().wrap(false).align(RowAlign::Center).show(ui, |ui, _| {
            if IconButton::new(craft::behavior::IconId::new("chevron_left")).label(back_name).show(ui).clicked() {
                if pattern_edit.is_some() {
                    pattern_cmd = Some("object.pattern.done");
                } else {
                    nav = Some(up.clone());
                }
            }
            if let Some(i) = BreadcrumbBar::new(tl!("Isolation path"), &entries).show(ui).picked
                && let Some(&(Some(target), is_layer, _)) = crumbs.get(i)
            {
                // The top-level layer's crumb leaves isolation mode; a sublayer's or a group's crumb
                // isolates that level.
                nav = Some(if is_layer && i == 0 {
                    ("object.exitIsolation", json!({ "all": true }))
                } else {
                    ("object.isolate", json!({ "id": target.0 }))
                });
            }
        });
        if hide_dim && pattern_edit.is_none() {
            return;
        }
        bar_lines(ui, |ui| {
            if !hide_dim {
                let dim_row = Field::new(tl!("Dim others")).side(SideLabel::new()).show(ui, |ui, _| {
                    Row::new().wrap(false).align(RowAlign::Center).show(ui, |ui, _| {
                        let slid = Slider::new(Bind::given(dim_now), 0.0..=100.0)
                            .short(true)
                            .step(1.0)
                            .label(tl!("Dim others"))
                            .id_salt("isolation-dim-slider")
                            .show(ui);
                        read_dim_events(&slid.events, Some, &mut dim_update, &mut dim_canceled, &mut dim_interacted);
                        if slid.response.clicked() || slid.response.dragged() || slid.response.hovered() {
                            dim_interacted = true;
                        }
                        let pct = NumberField::new(tl!("Dim others"), Bind::given(Some(dim_now)))
                            .size(ControlSize::Sm)
                            .range(0.0..=100.0)
                            .unit("%")
                            .id_salt("isolation-dim-pct")
                            .show(ui);
                        read_dim_events(&pct.edit.events, |v| v, &mut dim_update, &mut dim_canceled, &mut dim_interacted);
                        if pct.response.clicked() || pct.response.dragged() || pct.response.hovered() {
                            dim_interacted = true;
                        }
                    });
                });
                if dim_row.output.hovered() || dim_row.output.clicked() || dim_row.output.dragged() {
                    dim_interacted = true;
                }
            }
            if pattern_edit.is_some() {
                for (label, cmd) in [("Save a Copy", "object.pattern.saveCopy"), ("Done", "object.pattern.done"), ("Cancel", "object.pattern.cancel")]
                {
                    if Button::new(tl!(label)).show(ui).clicked() {
                        pattern_cmd = Some(cmd);
                    }
                }
            }
        });
    });
    if hide_dim || dim_canceled {
        app.ui.isolation_dim_drag = None;
    } else if let Some((val, save)) = dim_update {
        if save {
            app.ui.isolation_dim_drag = None;
            app.run("prefs.set", json!({ "key": "isolationDimOpacity", "value": val })).ok();
            app.prefs_changed = true;
        } else {
            app.ui.isolation_dim_drag = Some(val);
        }
    }
    // A click on the background leaves isolation mode altogether, symbol editing mode included.
    // While a pattern is edited it does nothing: Save a Copy, Done and Cancel end pattern editing.
    let leave = bar.output.response.clicked() && nav.is_none() && pattern_cmd.is_none() && pattern_edit.is_none() && !dim_interacted;
    if let Some((cmd, params)) = nav {
        app.run(cmd, params).ok();
    }
    if let Some(cmd) = pattern_cmd {
        app.run(cmd, json!({})).ok();
    }
    if leave {
        leave_isolation(app);
    }
}

/// Runs `object.exitIsolation` until the current document is out of isolation mode. Leaving symbol
/// editing mode from a group isolated inside the symbol's art first goes back to the art, and leaving
/// the mode restores the isolation it was entered from; each of these is left in turn. It stops at
/// pattern editing, which only its own buttons end, and when a step fails or changes nothing.
fn leave_isolation(app: &mut VectorcraftApp) {
    // Each step leaves one level; a document has far fewer levels than this.
    const MAX_STEPS: usize = 64;
    let state = |app: &VectorcraftApp| {
        app.session
            .active()
            .map(|d| (d.isolation, d.doc.symbol_edit.as_ref().map(|e| e.layer), d.doc.mask_edit.is_some(), d.doc.pattern_edit.is_some()))
    };
    for _ in 0..MAX_STEPS {
        let Some(before) = state(app) else { return };
        if before.0.is_none() || before.3 || app.run("object.exitIsolation", json!({})).is_err() || state(app) == Some(before) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers, vec2};

    use super::*;
    use crate::tests::panel_harness::Panel;

    fn isolated_app() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({ "width": 300, "height": 200 })).unwrap();
        let rect_id = app.run("shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 40 })).unwrap()["id"].as_u64().unwrap();
        let group_id = app.run("object.group", json!({ "ids": [rect_id] })).unwrap()["id"].as_u64().unwrap();
        app.run("object.isolate", json!({ "id": group_id })).unwrap();
        assert!(app.session.active().unwrap().isolation.is_some());
        app.prefs_changed = false;
        app
    }

    fn draw_bar(app: &mut VectorcraftApp, ui: &mut Ui) {
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 600.0));
        isolation_bar(app, ui, area);
    }

    /// Pattern editing mode, with a group in the tile isolated when `in_group`.
    fn pattern_app(in_group: bool) -> VectorcraftApp {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({ "width": 400, "height": 200 })).unwrap();
        let art = app.run("shape.rectangle", json!({ "x": 10, "y": 10, "width": 30, "height": 20 })).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({ "ids": [art] })).unwrap();
        app.run("object.pattern.make", json!({ "name": "Dots", "width": 40, "height": 40 })).unwrap();
        if in_group {
            let member = app.run("shape.rectangle", json!({ "x": 12, "y": 12, "width": 8, "height": 8 })).unwrap()["id"].as_u64().unwrap();
            let group = app.run("object.group", json!({ "ids": [member] })).unwrap()["id"].as_u64().unwrap();
            app.run("object.isolate", json!({ "id": group })).unwrap();
        }
        assert!(app.session.active().unwrap().doc.pattern_edit.is_some());
        app
    }

    /// Every control of the bar lies whole and apart from the others inside the canvas, whatever the canvas's width.
    #[test]
    fn every_control_of_the_bar_is_in_reach_in_a_narrow_canvas() {
        for in_group in [false, true] {
            for width in [260.0, 300.0, 360.0, 420.0, 500.0, 640.0, 1200.0] {
                let case = format!("{width} wide, in a group: {in_group}");
                let area = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 600.0));
                let mut panel = Panel::showing(pattern_app(in_group), move |app, ui| isolation_bar(app, ui, area));
                panel.room(area.size());
                panel.frame();
                panel.frame();
                // The back arrow is Done too while a pattern is edited.
                let mut controls: Vec<(&str, egui::Rect)> =
                    ["Save a Copy", "Done", "Cancel"].into_iter().flat_map(|name| panel.rects(name).into_iter().map(move |r| (name, r))).collect();
                assert_eq!(controls.len(), 4, "{case}: {controls:?}");
                if in_group {
                    controls.push(("slider", panel.rect_role("Dim others", Role::SLIDER)));
                    controls.push(("percentage", panel.rect_role("Dim others", Role::SPIN_BUTTON)));
                }
                for (i, (name, rect)) in controls.iter().enumerate() {
                    assert!(rect.is_positive() && area.contains_rect(*rect), "{case}: {name} at {rect:?}");
                    for (other, at) in &controls[..i] {
                        assert!(!rect.shrink(1.0).intersects(at.shrink(1.0)), "{case}: {name} at {rect:?} and {other} at {at:?}");
                    }
                }
                panel.click_role("Cancel", Role::BUTTON);
                assert!(panel.app().session.active().unwrap().doc.pattern_edit.is_none(), "{case}: Cancel ends pattern editing");
            }
        }
    }

    /// With room for the whole bar, the path and the buttons share one line, the buttons at its end.
    #[test]
    fn a_wide_bar_keeps_its_controls_on_one_line() {
        let mut panel = Panel::new(pattern_app(true), draw_bar);
        panel.room(vec2(1200.0, 600.0));
        panel.frame();
        let cancel = panel.rect_role("Cancel", Role::BUTTON);
        let slider = panel.rect_role("Dim others", Role::SLIDER);
        let path = panel.rect("Isolation path");
        assert!(path.y_range().contains(cancel.center().y) && path.y_range().contains(slider.center().y), "{path:?}, {slider:?}, {cancel:?}");
        assert!(path.right() <= slider.left() && slider.right() < cancel.left() && cancel.right() > 1100.0, "{path:?}, {slider:?}, {cancel:?}");
    }

    /// When the bar stops showing during a wheel edit of Dim others, as in Presentation Mode, the canvas goes back to
    /// the saved opacity.
    #[test]
    fn dim_others_clears_pending_wheel_preview_when_the_bar_is_not_drawn() {
        let mut panel = Panel::new(isolated_app(), VectorcraftApp::ui);
        panel.exact_window(vec2(1400.0, 900.0)).room(vec2(1400.0, 900.0));
        panel.frame();
        panel.frame();
        let saved = panel.app().session.prefs.isolation_dim_opacity;
        panel.focus_role("Dim others", Role::SLIDER);
        let slider = panel.rect_role("Dim others", Role::SLIDER);
        panel.frame_with(vec![egui::Event::PointerMoved(slider.center()), craft::ui::testing::pointer::wheel_lines(1.0)]);
        panel.frame();
        assert!(panel.app().ui.isolation_dim_drag.is_some(), "the wheel edit is pending");

        panel.app().run("view.presentation", json!({})).unwrap();
        panel.frame();
        assert!(!panel.shows_role("Dim others", Role::SLIDER), "Presentation Mode hides the bar");
        assert!(panel.app().session.active().unwrap().isolation.is_some(), "the group stays isolated");
        assert_eq!(panel.app().ui.isolation_dim_drag, None, "the canvas shows the saved opacity");
        assert!((panel.app().session.prefs.isolation_dim_opacity - saved).abs() < 1e-6, "the preference keeps its value");
    }

    #[test]
    fn dim_others_control_saves_preference_and_stays_in_isolation_mode() {
        let mut panel = Panel::new(isolated_app(), draw_bar);
        panel.room(vec2(1200.0, 600.0));
        panel.frame();

        assert!(panel.shows_role("Dim others", Role::SLIDER));
        assert!(panel.shows_role("Dim others", Role::SPIN_BUTTON));

        // Clicking the slider stays in isolation mode and updates the preference.
        let slider = panel.rect_role("Dim others", Role::SLIDER);
        panel.click_at(egui::pos2(slider.left() + slider.width() * 0.2, slider.center().y));
        {
            let app = panel.app();
            assert!(app.session.active().unwrap().isolation.is_some(), "clicking the slider stays in isolation mode");
            assert!(app.session.prefs.isolation_dim_opacity < 45.0, "slider click updates isolationDimOpacity");
        }

        // Clicking and editing the percentage field stays in isolation mode and saves the preference.
        panel.app().prefs_changed = false;
        panel.click_role("Dim others", Role::SPIN_BUTTON);
        assert!(panel.app().session.active().unwrap().isolation.is_some(), "clicking the field stays in isolation mode");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("25");
        panel.key(Key::Enter, Modifiers::NONE);
        let app = panel.app();
        assert!(app.session.active().unwrap().isolation.is_some(), "committing the field stays in isolation mode");
        assert!((app.session.prefs.isolation_dim_opacity - 25.0).abs() < 1e-6, "got {}", app.session.prefs.isolation_dim_opacity);
        assert!(app.prefs_changed, "committing the field marks prefs_changed");
    }

    #[test]
    fn dim_others_drag_stays_out_of_prefs_until_released() {
        let mut panel = Panel::new(isolated_app(), draw_bar);
        panel.room(vec2(1200.0, 600.0));
        panel.frame();

        let slider = panel.rect_role("Dim others", Role::SLIDER);
        let from = egui::pos2(slider.center().x, slider.center().y);
        let to = egui::pos2(slider.left() + slider.width() * 0.2, slider.center().y);
        panel.drag_hold_between(from, to);
        {
            let app = panel.app();
            assert!(app.ui.isolation_dim_drag.is_some_and(|v| v < 45.0), "drag updates preview state: {:?}", app.ui.isolation_dim_drag);
            assert!((app.session.prefs.isolation_dim_opacity - 50.0).abs() < 1e-6, "drag must not mutate session.prefs");
            assert!(!app.prefs_changed, "drag must not mark prefs_changed");
        }

        panel.release();
        let app = panel.app();
        assert!(app.ui.isolation_dim_drag.is_none(), "release clears drag preview");
        assert!(app.session.prefs.isolation_dim_opacity < 45.0, "release commits to session.prefs");
        assert!(app.prefs_changed, "release marks prefs_changed");
    }

    #[test]
    fn bar_background_click_exits_isolation_even_when_pct_field_has_focus() {
        let mut panel = Panel::new(isolated_app(), draw_bar);
        panel.room(vec2(1200.0, 600.0));
        panel.frame();

        panel.click_role("Dim others", Role::SPIN_BUTTON);
        assert!(panel.app().session.active().unwrap().isolation.is_some(), "clicking field stays in isolation mode");

        let slider = panel.rect_role("Dim others", Role::SLIDER);
        // Click empty bar space well to the left of the controls.
        panel.click_at(egui::pos2(slider.left() - 250.0, slider.center().y));
        assert!(panel.app().session.active().unwrap().isolation.is_none(), "clicking empty bar exits isolation mode");
    }

    #[test]
    fn dim_others_hidden_while_editing_opacity_mask() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({ "width": 300, "height": 200 })).unwrap();
        let art = app.run("shape.rectangle", json!({ "x": 10, "y": 10, "width": 50, "height": 50 })).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({ "ids": [art] })).unwrap();
        app.run("transparency.makeOpacityMask", json!({})).unwrap();
        assert!(app.session.active().unwrap().doc.mask_edit.is_some());

        let mut panel = Panel::new(app, draw_bar);
        panel.room(vec2(1200.0, 600.0));
        panel.frame();
        assert!(!panel.shows_role("Dim others", Role::SLIDER), "hidden during opacity mask editing");
        assert!(!panel.shows_role("Dim others", Role::SPIN_BUTTON), "hidden during opacity mask editing");
    }

    #[test]
    fn dim_others_wheel_keeps_preview_between_frames_until_commit() {
        let mut panel = Panel::new(isolated_app(), draw_bar);
        panel.room(vec2(1200.0, 600.0));
        panel.frame();

        panel.focus_role("Dim others", Role::SLIDER);
        panel.app().prefs_changed = false;
        let saved_before = panel.app().session.prefs.isolation_dim_opacity;

        let slider = panel.rect_role("Dim others", Role::SLIDER);
        panel.frame_with(vec![egui::Event::PointerMoved(slider.center()), craft::ui::testing::pointer::wheel_lines(1.0)]);
        panel.frame();
        let preview = panel.app().ui.isolation_dim_drag;
        assert!(preview.is_some(), "wheel turn opens drag preview instead of committing immediately");
        panel.frame();
        assert_eq!(panel.app().ui.isolation_dim_drag, preview, "idle frame must not clear pending wheel preview");
        assert!((panel.app().session.prefs.isolation_dim_opacity - saved_before).abs() < 1e-6, "wheel preview stays out of prefs until commit");

        panel.end_wheel();
        assert!(panel.app().ui.isolation_dim_drag.is_none(), "ending wheel gesture clears preview");
        assert_eq!(Some(panel.app().session.prefs.isolation_dim_opacity), preview, "ending wheel gesture commits preview to prefs");
    }

    #[test]
    fn dim_others_pct_field_drag_stays_out_of_prefs_until_released() {
        use craft::ui::runtime::env::{ScrubDrags, with_env};
        fn draw_bar_with_field_scrub(app: &mut VectorcraftApp, ui: &mut Ui) {
            with_env(
                ui,
                |env| {
                    env.values.set(ScrubDrags::FieldAndLabel);
                },
                |ui| draw_bar(app, ui),
            );
        }
        let mut panel = Panel::new(isolated_app(), draw_bar_with_field_scrub);
        panel.room(vec2(1200.0, 600.0));
        panel.frame();

        panel.drag_hold_role("Dim others", Role::SPIN_BUTTON, egui::vec2(-40.0, 0.0));
        {
            let app = panel.app();
            assert!(app.ui.isolation_dim_drag.is_some_and(|v| v < 50.0), "field drag updates preview state: {:?}", app.ui.isolation_dim_drag);
            assert!((app.session.prefs.isolation_dim_opacity - 50.0).abs() < 1e-6, "field drag must not mutate session.prefs");
            assert!(!app.prefs_changed, "field drag must not mark prefs_changed");
        }

        panel.release();
        let app = panel.app();
        assert!(app.ui.isolation_dim_drag.is_none(), "release clears field drag preview");
        assert!(app.session.prefs.isolation_dim_opacity < 50.0, "release commits field drag to session.prefs");
        assert!(app.prefs_changed, "release marks prefs_changed");
    }

    #[test]
    fn dim_others_clears_pending_wheel_preview_when_leaving_isolation() {
        let mut panel = Panel::new(isolated_app(), draw_bar);
        panel.room(vec2(1200.0, 600.0));
        panel.frame();

        panel.focus_role("Dim others", Role::SLIDER);
        panel.app().prefs_changed = false;
        let saved_before = panel.app().session.prefs.isolation_dim_opacity;
        let group_id = panel.app().session.active().unwrap().isolation.unwrap().0;

        let slider = panel.rect_role("Dim others", Role::SLIDER);
        panel.frame_with(vec![egui::Event::PointerMoved(slider.center()), craft::ui::testing::pointer::wheel_lines(1.0)]);
        panel.frame();
        assert!(panel.app().ui.isolation_dim_drag.is_some(), "wheel turn opens preview");

        // Exit isolation before the wheel gesture commits.
        panel.app().run("object.exitIsolation", json!({})).unwrap();
        panel.frame();
        assert!(panel.app().ui.isolation_dim_drag.is_none(), "leaving isolation clears pending wheel preview");
        assert!((panel.app().session.prefs.isolation_dim_opacity - saved_before).abs() < 1e-6, "pending wheel preview must not commit on exit");

        // Re-entering isolation sees the saved preference, not the discarded wheel preview.
        panel.app().run("object.isolate", json!({ "id": group_id })).unwrap();
        panel.frame();
        assert!(panel.app().ui.isolation_dim_drag.is_none(), "re-entering isolation keeps preview cleared");
        assert!((panel.app().session.prefs.isolation_dim_opacity - saved_before).abs() < 1e-6, "re-entering isolation keeps saved preference");
    }
}
