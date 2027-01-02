//! The window's panels, tool rails and the canvas as one workspace of the framework dock.
//!
//! `ui.dock_workspace` holds the layout and where closed and floated panels go back. Its default
//! ([`default_workspace`]) is the Tools rail docked at the window's start edge, the canvas, and a
//! dock at the end edge: the Properties · Layers · Libraries column, then the icon column (one
//! group per row of [`ICON_PANEL_GROUPS`]). Floating panels open in OS windows of their own where
//! the platform has them and inside the main window elsewhere; the framework decides.
//!
//! The dock area draws the workspace and applies the user's gestures to it ([`show`]). Commands
//! change it through [`apply`], which hands the change to the area when a body runs the command in
//! the area's pass and applies it at once otherwise. Tab and Shift+Tab hide the panels through the
//! window's shell ([`panels_shown`], [`show_panels`]).

use craft::behavior::dock::{
    Action, Column, DockEdge, DockPlacement, Floating, Group, Layout, MAX_PANELS, Node, PanelPlace, PanelState, Permissions, SplitSize, Target,
    Workspace, node_at,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use craft::behavior::placement::Placement;
use craft::behavior::{Axis, DockSide, IconId};
use craft::color_ui::ui::ColorPanel;
use craft::ui::buttons::IconButton;
use craft::ui::contract::{Bind, BodyCx, Pad, PlainData, Props as _, Revision, Show as _, SizeLimits, Tracked};
use craft::ui::docking::{
    DividerKind, DockCommands, DockConfig, DockEvent, DockGrid, DockHeights, DockPanels, DockScene, DockSizes, DockSource, DockTo, DragUnit,
    FloatSpace, GroupAt, GroupDrag, HeaderPlace, HidePanels, PanelDrag, PanelKey, PanelSpec, PanelSpecs, SourceKind, actions as command_actions,
    move_actions, request_actions,
};
use craft::ui::menu::PanelRow;
use craft::ui::patterns::dock::DockArea;
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::commands::CommandRef;
use craft::ui::runtime::drag;
use craft::ui::runtime::env::{BodyMode, Env, PaneEdge, RevealEdge, ShellCx};
use craft::ui::runtime::focus::{self, FocusTarget};
use craft::ui::runtime::frame::{ChromeToggle, request_chrome_toggle};
use craft::ui::runtime::windows::WindowHost;
use craft::ui::shell::{ChromeState, chrome_state};
use craft::ui::style::StyleCx;
use craft::ui::tabs::PanelTabLook;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::VectorcraftApp;
use crate::i18n::LangExt as _;
use crate::state::{DockTab, ICON_PANEL_GROUPS, UiState};
use crate::theme;
use crate::toolbar::Owner;

/// The panel that holds the document area. It never moves, floats, closes or takes tabs.
pub(crate) const CANVAS: &str = "canvas";
/// The common minimum width of a docked or floating panel.
pub(crate) const PANEL_MIN_WIDTH: f32 = 220.0;
/// Appearance needs room for the row label beside its swatch and stroke weight, including the spaces between them.
pub(crate) const APPEARANCE_MIN_WIDTH: f32 = 232.0;
/// The panels that show rows of a list above a footer of buttons.
pub(crate) const LIST_PANELS: &[&str] = &["swatches", "appearance", "artboards", "history", "actionStudio", "variables"];
/// The least body height of a [`LIST_PANELS`] panel, docked or floating: room for its footer and a few rows. This is
/// VectorCraft's own value. A dock column whose groups need more height than it has scrolls them.
pub(crate) const LIST_PANEL_MIN_HEIGHT: f32 = 160.0;
/// Glyphs needs space for its font controls, recent glyphs, footer and the scrolling grid; Fonts for its tabs, search,
/// sample controls and the scrolling list.
const GLYPHS_MIN_HEIGHT: f32 = 260.0;
/// The initial Glyphs or Fonts group and icon flyout height, before the user resizes it.
const GLYPHS_DEFAULT_HEIGHT: f32 = 360.0;
/// The panels whose body is a framework `Panel`, which has the panel padding itself. The library panels are too.
const FRAMED_PANELS: [&str; 5] = ["colorGuide", "graphicStyles", "libraries", "symbols", crate::panels::links::ID];

// PLAN: the sheet deletes HEADLESS_AREA, but a command run before the dock first drew (headless, or before the first frame) still needs an area to float into.
/// The area a command floats into before the dock area ever drew.
const HEADLESS_AREA: egui::Rect = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1400.0, 900.0));

/// The share a split beside a dock records. A dock's width comes from its columns, so the split never reads it.
const BESIDE_DOCK: SplitSize = SplitSize::Ratio(0.5);

/// Docking state that lives for the session only.
#[derive(Default)]
pub(crate) struct Runtime {
    /// Where the dock area floats panels, as it was last drawn.
    space: Option<FloatSpace<String>>,
    /// A panel a command showed: its floating window comes forward in the first pass that shows it ([`take_raise`]).
    raise: Option<String>,
    /// The panel last taken from `raise`, with the number of the frame that took it ([`take_raise`]).
    raising: Option<(u64, String)>,
    /// A click whose press and release came in one pass opened a flyout: the next pass takes the focus off its icon.
    release_keys: bool,
    /// Where the keyboard was when the user last picked a tab of the open flyout ([`give_keys_back`]).
    tab_keys: Option<TabKeys>,
    /// A closed panel that a command run inside the dock pass opens: it comes into view once the pass has ended and its
    /// change to the layout applies ([`reveal_now`]).
    reveal: Option<String>,
    /// The changes that commands have asked the running dock pass for so far ([`apply`]).
    queued: Vec<Action<String>>,
    /// A docked panel that a command showed while a flyout was open, until the dock has drawn both
    /// ([`close_flyout_over_panel`]).
    beside_flyout: Option<BesideFlyout>,
    /// The panel the user last clicked or pressed in (a tab, a panel body, a drop).
    focused: Option<String>,
    /// Where each dock column was placed last pass, named by a panel of its first group.
    columns: Vec<(String, egui::Rect)>,
    /// The revision of the workspace that the last pass drew.
    drawn: Option<Revision>,
    /// The number of the last pass that drew another workspace, other column places or other panel layers than the drawing
    /// before it.
    changed_in: Option<u64>,
    /// The OS windows the floating windows showed in last pass, each named by its first panel.
    windows: Vec<(String, egui::ViewportId)>,
    /// Whether the shell allowed floating windows last pass, and the screen mode it read.
    /// Absent before the first draw.
    floating_visible: Option<(u8, bool)>,
    /// The shell visibility the current dock pass uses, also read by the floating document canvases.
    shell: Option<ShellCx>,
    /// What the main window hides, while its shell's pass runs ([`chrome`]).
    pass_chrome: Option<ChromeState>,
    /// A command of the shell pass that runs now queued a chrome toggle, which the shell takes in its next pass.
    queued_in_pass: bool,
    /// A queued chrome toggle must reach the shell before a capture reads its visibility.
    visibility_pending: bool,
    /// The queued chrome toggles hold a Tab, which may hide the bars in the next pass ([`note_tab`]).
    tab_pending: bool,
    /// What the dock reads of the panels, kept up to date by [`refresh_specs`].
    specs: Tracked<Specs>,
    /// The tool rails of the layout, which Shift+Tab keeps shown, kept up to date by [`refresh_specs`].
    rails: Tracked<BTreeSet<PanelKey>>,
    /// The panels kept when Home hides the floating Tools palette, or full screen shows the panels without the rails.
    kept_panels: Option<Tracked<BTreeSet<PanelKey>>>,
    /// What each tool rail of the layout reads across passes, by its panel.
    pub(crate) rail_models: HashMap<String, crate::toolbar::RailModel>,
    /// Automatic tool strip closures requested during the dock pass.
    pub(crate) pending_strip_closures: Vec<String>,
    /// The layout was switched while plug-ins loaded, so its torn-off groups are checked once they have
    /// ([`check_switched_strips`]).
    strips_unchecked: bool,
    /// A panel just floated out of a tool rail, whose window takes over the held press on the next
    /// pass, with the pointer at this point inside it ([`continue_move`]).
    hand_over: Option<(String, egui::Vec2)>,
    /// The panel and the point last taken from `hand_over`, with the number of the frame that took them
    /// ([`take_hand_over`]).
    handing: Option<(u64, String, egui::Vec2)>,
    /// A dock tab or group was being dragged as the last pass started ([`dock_drag`]).
    dragged: bool,
    /// The overlay layers panel bodies showed in during the last pass: an icon column's flyout, a floating window in the
    /// main window ([`panel_layer`]).
    panel_layers: Vec<egui::Id>,
    /// The layers panel bodies show in during this pass, which become `panel_layers` once the dock area is drawn.
    drawing_layers: Vec<egui::Id>,
    /// A [`MEASURED_FLOATS`] panel a command floated at its default height, until its window has been drawn and has grown
    /// where its content needs more.
    float_growth: Option<FloatGrowth>,
}

/// The keyboard as the user picked a tab of the open flyout.
struct TabKeys {
    /// The panel of the tab. Another panel that a command opens as the flyout keeps the focus it takes.
    panel: String,
    /// The number of the frame of the pick.
    frame: u64,
    /// The stop outside the flyout that had the focus; `None` when a control of the flyout or nothing had it.
    keys: Option<FocusTarget>,
}

/// A docked panel that a command showed beside an open flyout.
struct BesideFlyout {
    panel: String,
    /// The panel whose flyout was open.
    flyout: String,
}

/// The panels whose new floating window grows once from its [`floating_size`] to the room their content asks for
/// ([`ask_float_room`]): how much they show above the part to scroll to depends on the language and the settings.
const MEASURED_FLOATS: &[&str] = &["imageTrace"];

/// A floating panel whose window grows once to the room its content asks for.
struct FloatGrowth {
    panel: String,
    /// The default height its window opened at, in the float area of that moment.
    height: f32,
    /// The command gave the window's top, which stays where it is.
    keeps_top: bool,
    /// How much taller the content asked the window to be when it was last drawn (0 or less: it fits). `None` until the
    /// panel has been drawn.
    more: Option<f32>,
}

/// Asks that the new floating window of `panel` show its content down to `bottom`, a y in `ui`, which is in the panel's
/// scrolling part. The window grows after the pass ([`grow_new_float`]). A window that is not new keeps its height, and a
/// panel drawn where it was before the pass floats it alone asks for nothing yet.
pub(crate) fn ask_float_room(app: &mut VectorcraftApp, ui: &egui::Ui, panel: &str, bottom: f32) {
    if ui.is_sizing_pass() || craft::ui::runtime::measure::active(ui.ctx()) {
        return;
    }
    if floating_window(layout_of(&app.ui), panel).is_none_or(|window| window.panels().count() > 1) {
        return;
    }
    if let Some(growth) = app.dock_rt.float_growth.as_mut().filter(|growth| growth.panel == panel) {
        growth.more = Some(bottom - ui.clip_rect().bottom());
    }
}

/// Ends what commands still ask of the panels when another workspace layout replaces the one they are in: the
/// [`FloatGrowth`] of a floating window, since a window of the new layout keeps the height it was saved with, the request
/// to bring a window forward ([`take_raise`]), and the request to close a flyout that covers a docked panel
/// ([`close_flyout_over_panel`]), since the new layout opens the flyout it was saved with.
pub(crate) fn end_panel_requests(app: &mut VectorcraftApp) {
    app.dock_rt.float_growth = None;
    app.dock_rt.beside_flyout = None;
    app.dock_rt.raise = None;
    app.dock_rt.raising = None;
}

/// Makes the window of a [`MEASURED_FLOATS`] panel that was just floated as much taller as its content asked for, inside
/// the float area: at most as tall as the area, and moved up where it would pass the bottom, unless the command gave its
/// top. A window outside the area, or one that was given another height since, stays as it is.
fn grow_new_float(app: &mut VectorcraftApp) {
    /// Less than this is rounding.
    const SETTLED: f32 = 0.5;
    let Some(growth) = &app.dock_rt.float_growth else { return };
    let panel = growth.panel.clone();
    let Some(window) = floating_window(layout_of(&app.ui), &panel).filter(|window| window.panels().count() == 1) else {
        // It was closed first, or it docked or joined a window, which ends the growth in `settle`.
        return;
    };
    let Some(more) = growth.more else { return };
    // An OS window takes a new size once its place is recorded, which is after its first pass.
    if more > SETTLED && float_host(app) && window.native.is_none() {
        return;
    }
    let ctx = app.ui_ctx.clone();
    let rect = shown_rect(ctx.as_ref(), window);
    let area = float_area(app);
    let new = (window.rect.height() - growth.height).abs() <= SETTLED && area.expand(SETTLED).contains_rect(rect);
    let room = if growth.keeps_top { area.bottom() - rect.top() } else { area.height() };
    let height = (rect.height() + more).min(room);
    let actions = (new && more > SETTLED && height > rect.height() + SETTLED).then(|| {
        let top = rect.top().min(area.bottom() - height);
        let to = egui::Rect::from_min_size(egui::pos2(rect.left(), top), egui::vec2(rect.width(), height));
        std::iter::once(Action::move_floating(panel, to)).chain(native_moved(ctx.as_ref(), window, to)).collect()
    });
    app.dock_rt.float_growth = None;
    let Some(actions) = actions else { return };
    if let Err(error) = apply(app, None, actions) {
        app.status(error);
    }
    if let Some(ctx) = ctx {
        ctx.request_repaint();
    }
}

/// The overlay layers that panel bodies showed in during the last pass (an icon column's flyout).
pub(crate) fn panel_layers(app: &VectorcraftApp) -> &[egui::Id] {
    &app.dock_rt.panel_layers
}

/// `ui.docking`: the layout in use, the hidden panels, the open flyout, the focused panel, the
/// Auto-Collapse preference, whether the panels show, the window edge whose panels are revealed
/// while they are hidden, and where the dock columns and floating windows were last drawn.
pub(crate) fn inspect(app: &VectorcraftApp, ctx: &egui::Context) -> Value {
    let workspace = &app.ui.dock_workspace;
    let layout = workspace.layout();
    let rect = |r: &egui::Rect| [r.left(), r.top(), r.width(), r.height()];
    let peek = chrome_state(ctx, egui::ViewportId::ROOT).revealed.and_then(peek::Edge::of_reveal).map(peek::Edge::id);
    let columns: Vec<Value> = app.dock_rt.columns.iter().map(|(panel, r)| json!({"panel": panel, "rect": rect(r)})).collect();
    let windows: Vec<Value> = app.dock_rt.windows.iter().map(|(panel, viewport)| json!({"panel": panel, "viewport": viewport.0.value()})).collect();
    json!({
        "layout": layout,
        "hidden": workspace.hidden().iter().map(|(panel, _)| panel).filter(|panel| registered(panel) && !rail_gone(app, panel)).collect::<Vec<_>>(),
        "flyout": app.ui.open_panel,
        "focused": app.dock_rt.focused.as_ref().filter(|p| layout.contains(p)),
        "autoCollapse": app.session.prefs.auto_collapse_icon_panels,
        "panelsShown": panels_shown(app) && !bars_alone(app),
        "peek": peek,
        "columns": columns,
        "windows": windows,
    })
}

fn normalize(raw: &str) -> Option<&str> {
    crate::menus::normalize_panel(raw)
}

/// Is `id` a tool rail: the Tools panel, a toolbar made with New Toolbar, or a group torn off
/// either of them?
fn is_rail(id: &str) -> bool {
    id == crate::toolbar::TOOLS || id.starts_with("toolbar:") || id.starts_with("strip:")
}

/// Does the app know panel `id`: the canvas, a Window-menu panel, a tool rail, a library panel or a
/// plug-in panel? Rail, library and plug-in keys are made at run time, so they are known by their
/// form.
pub(crate) fn registered(id: &str) -> bool {
    id == CANVAS
        || is_rail(id)
        || crate::panels::library_panel::parse(id).is_some()
        || crate::panels::plugin_panel::parse(id).is_some()
        || normalize(id) == Some(id)
}

/// The registered id `raw` names: a Window-menu panel by its id or English name in any case, or a
/// panel id made at run time.
fn panel_id(raw: &str) -> Option<String> {
    normalize(raw).map(str::to_owned).or_else(|| registered(raw).then(|| raw.to_owned()))
}

/// What may happen to panel `id`: the canvas is protected; a tool rail neither collapses to icons
/// nor shares its column; any other panel may do everything.
fn permissions(id: &str) -> Permissions {
    if id == CANVAS {
        Permissions::PROTECTED
    } else if is_rail(id) {
        Permissions::ALL.collapses(false).shares_column(false)
    } else {
        Permissions::ALL
    }
}

/// The rail panel `id` draws: the Tools panel, a toolbar of `ui.custom_toolbars`, or a group torn
/// off one of them.
fn rail_owner(ui: &UiState, id: &str) -> Option<Owner> {
    rail_owner_among(ui.custom_toolbars.iter().map(|bar| bar.id), id)
}

// PLAN: the strip key's form belongs to `toolbar::strip_id` (chrome-w10), which offers no parse; the owner is found by building each candidate's key with `Owner::panel`.
/// [`rail_owner`] among the toolbars with ids `toolbars`.
fn rail_owner_among(toolbars: impl Iterator<Item = u32>, id: &str) -> Option<Owner> {
    if !is_rail(id) {
        return None;
    }
    let first = id.rsplit(':').next().unwrap_or_default().to_owned();
    std::iter::once(Owner::Tools)
        .chain(toolbars.map(Owner::Toolbar))
        .flat_map(|parent| [Owner::Strip(Box::new(parent.clone()), first.clone()), parent])
        .find(|owner| owner.panel() == id)
}

/// Is `panel` a tool rail with nothing to draw: its toolbar is gone, or its toolbar does not have the group torn off?
fn rail_gone(app: &VectorcraftApp, panel: &str) -> bool {
    is_rail(panel) && !rail_owner(&app.ui, panel).is_some_and(|owner| crate::toolbar::has_rail(app, &owner))
}

/// The workspace a fresh window starts with: the Tools rail one column wide at the start edge, the
/// canvas, and at the end edge the Properties · Layers · Libraries column and the icon column.
/// Each of `fronts` comes to the front of the group that holds it.
pub(crate) fn default_workspace(fronts: &[&str]) -> Workspace<String> {
    builtin_workspace(fronts, 1)
}

/// [`default_workspace`] with the Tools panel laying its tools out in `tools_steps` columns, as a
/// built-in workspace defines it.
pub(crate) fn builtin_workspace(fronts: &[&str], tools_steps: u16) -> Workspace<String> {
    let mut placed: Vec<String> = Vec::new();
    let mut group = |ids: &[&str]| {
        let fresh: Vec<String> = ids.iter().filter(|id| registered(id) && !placed.iter().any(|p| p == *id)).map(|id| (*id).to_owned()).collect();
        placed.extend(fresh.iter().cloned());
        let active = fresh.iter().position(|p| fronts.contains(&p.as_str())).unwrap_or(0);
        (!fresh.is_empty()).then(|| Group::new(fresh, active))
    };
    let main: Vec<&str> = DockTab::ALL.iter().map(|tab| tab.info().0).collect();
    let mut columns: Vec<Column<String>> = group(main.as_slice()).into_iter().map(|g| Column::new(vec![g])).collect();
    let icons: Vec<Group<String>> = ICON_PANEL_GROUPS.iter().filter_map(|row| group(row)).collect();
    if !icons.is_empty() {
        columns.push(Column::new(icons).with_iconic(true));
    }
    let tools = Column::new(vec![Group::new(vec![crate::toolbar::TOOLS.to_owned()], 0)]).with_steps(tools_steps);
    let centre = Node::split(Axis::X, BESIDE_DOCK, Node::tabs(vec![CANVAS.to_owned()], 0), Node::dock(DockEdge::End, columns));
    let root = Node::split(Axis::X, BESIDE_DOCK, Node::dock(DockEdge::Start, vec![tools]), centre);
    Workspace::new(Layout::new(Some(root), Vec::new()))
}

/// Fits the loaded layout of `ui` to the panels the app knows now ([`registered`]) and to the toolbars `ui` holds: a
/// toolbar that is gone, and the groups torn off it, go back to hidden with the unknown panels ([`fit_layout`]). The
/// other torn-off groups stay, since the plug-ins whose tools they may hold have not loaded yet.
pub(crate) fn reconcile(ui: &mut UiState) {
    let bars: Vec<u32> = ui.custom_toolbars.iter().map(|bar| bar.id).collect();
    fit_layout(&mut ui.dock_workspace, |panel| registered(panel) && (!is_rail(panel) || rail_owner_among(bars.iter().copied(), panel).is_some()));
}

/// [`reconcile`] for the layout of a workspace switched to or reset: a torn-off group that its toolbar does not have now
/// goes back to hidden too ([`rail_gone`]). Returns how many open strips this call hid: 0 while plug-ins load, when
/// [`check_switched_strips`] hides them later.
pub(crate) fn reconcile_switched(app: &mut VectorcraftApp) -> usize {
    let loading = app.session.plugins_loading();
    reconcile_switched_with(app, loading)
}

/// [`reconcile_switched`], with `loading` whether plug-ins still load in the background: a group is then known in full
/// only once their tools have loaded, so the layout is fitted as a loaded one is until [`check_switched_strips`] runs.
fn reconcile_switched_with(app: &mut VectorcraftApp, loading: bool) -> usize {
    app.dock_rt.strips_unchecked = loading;
    if loading {
        reconcile(&mut app.ui);
        return 0;
    }
    let ws = &app.ui.dock_workspace;
    let mut gone: Vec<String> = ws.layout().panels().into_iter().filter(|panel| rail_gone(app, panel)).cloned().collect();
    let closed_strips = gone.iter().filter(|panel| panel.starts_with("strip:")).count();
    gone.extend(ws.hidden().iter().map(|(panel, _)| panel).filter(|panel| rail_gone(app, panel)).cloned());
    fit_layout(&mut app.ui.dock_workspace, |panel| registered(panel) && !gone.iter().any(|p| p == panel));
    closed_strips
}

/// Per frame, before the panels are drawn: once the plug-ins that loaded during a workspace switch are in, hides the
/// torn-off groups that their toolbars do not have.
pub(crate) fn check_switched_strips(app: &mut VectorcraftApp) {
    if app.dock_rt.strips_unchecked && !app.session.plugins_loading() {
        let count = reconcile_switched(app);
        crate::toolbar::announce_closed_strips(app, count);
    }
}

/// Fits `ws` to the panels `known` accepts: the others go back to hidden, missing default panels come back, the canvas
/// always shows. A tab closed together with a panel that is not known reopens without it, in the place it had.
fn fit_layout(ws: &mut Arc<Workspace<String>>, known: impl Fn(&str) -> bool) {
    let ws = Arc::make_mut(ws);
    ws.reconcile(|p: &String| known(p), |p: &String| permissions(p), &default_workspace(&[]));
    if ws.hidden().iter().any(|(_, place)| place.closed_with.iter().any(|p| !known(p))) {
        // The unknown panel's own record stays: the place of a tab beside it can refer to it.
        let mut hidden = ws.hidden().to_vec();
        for (_, place) in &mut hidden {
            place.closed_with.retain(|p| known(p));
        }
        ws.replace(Workspace::from_parts(ws.layout().clone(), hidden, ws.floated().to_vec()));
    }
}

/// Changes the workspace by `actions`, all or none. While a dock pass runs on `ctx` (a panel body
/// ran the command) the area takes them and applies them when its pass ends, and this returns no
/// closed panels; otherwise they apply at once and this returns the panels they closed.
pub(crate) fn apply(app: &mut VectorcraftApp, ctx: Option<&egui::Context>, actions: Vec<Action<String>>) -> Result<Vec<String>, String> {
    let actions = match ctx {
        Some(ctx) => {
            let actions = after_queued(app, actions);
            let queued = actions.clone();
            match request_actions(ctx, actions) {
                Ok(()) => {
                    app.dock_rt.queued.extend(queued);
                    return Ok(Vec::new());
                }
                Err(actions) => actions,
            }
        }
        None => actions,
    };
    let closed = change_workspace(app, ctx, actions)?;
    settle(app);
    Ok(closed)
}

/// The workspace as the changes that the running dock pass holds leave it. `None` while it holds none, and when the
/// workspace refuses them.
fn queued_workspace(app: &VectorcraftApp) -> Option<Workspace<String>> {
    if app.dock_rt.queued.is_empty() {
        return None;
    }
    let mut workspace = app.ui.dock_workspace.as_ref().clone();
    workspace.apply_all(app.dock_rt.queued.iter().cloned(), false, |p: &String| permissions(p)).ok()?;
    Some(workspace)
}

/// `actions` as they can follow the changes that the running dock pass holds. The layout still has a panel that one of
/// those changes closes, so a command asks only for its tab. That request alone would make the workspace refuse every
/// change of the pass, so the panel opens again first, where it was.
fn after_queued(app: &VectorcraftApp, actions: Vec<Action<String>>) -> Vec<Action<String>> {
    let Some(queued) = queued_workspace(app) else { return actions };
    let closed = |panel: &String| layout_of(&app.ui).contains(panel) && !queued.layout().contains(panel);
    let mut out = Vec::with_capacity(actions.len());
    for action in actions {
        if let Action::Activate { panel, .. } = &action
            && closed(panel)
        {
            out.extend(dock_actions(&queued, panel));
        }
        out.push(action);
    }
    out
}

/// Whether a dock pass runs, which holds the changes that its commands ask for until it ends ([`apply`]). The layout does
/// not have them yet, so a command that shows a panel asks for its tab also when the tab is in front: an earlier command of
/// the pass can have asked for another tab of the group.
fn dock_pass_runs(app: &VectorcraftApp) -> bool {
    app.ui_ctx.as_ref().is_some_and(|ctx| request_actions(ctx, Vec::<Action<String>>::new()).is_ok())
}

/// Applies the changes that commands asked a dock pass for, all or none, and returns the panels they closed. `reveal`,
/// the panel that the last of the commands showed, comes into view ([`reveal_now`]) before [`settle`], which drops a
/// request for the keyboard focus in a panel that does not show.
fn apply_requested(app: &mut VectorcraftApp, actions: Vec<Action<String>>, reveal: Option<String>) -> Result<Vec<String>, String> {
    app.dock_rt.queued.clear();
    let closed = change_workspace(app, None, actions)?;
    if let Some(panel) = reveal {
        reveal_now(app, panel);
    }
    settle(app);
    Ok(closed)
}

/// Changes the workspace by `actions`, all or none, and returns the panels they closed. A moved tool rail is sized with the
/// theme of `ctx`. The caller runs [`settle`] after it.
fn change_workspace(app: &mut VectorcraftApp, ctx: Option<&egui::Context>, actions: Vec<Action<String>>) -> Result<Vec<String>, String> {
    let moved: BTreeSet<String> = actions
        .iter()
        .filter_map(|action| match action {
            Action::Move { panel, .. }
            | Action::Float { panel, .. }
            | Action::MoveGroup { panel, .. }
            | Action::StepGroup { panel, .. }
            | Action::MoveColumn { panel, .. }
            | Action::MoveWindow { panel, .. }
            | Action::MovePanel { panel, .. }
            | Action::Restore { panel, .. }
                if is_rail(panel) =>
            {
                Some(panel.clone())
            }
            _ => None,
        })
        .collect();
    let rights = |p: &String| permissions(p);
    let closed = if moved.is_empty() {
        Arc::make_mut(&mut app.ui.dock_workspace).apply_all(actions, false, rights).map_err(|e| e.to_string())?
    } else {
        // Commands outside a dock pass must do the same sizing as moves handled by the DockArea.
        let before = layout_of(&app.ui);
        let mut next = (*app.ui.dock_workspace).clone();
        let closed = next.apply_all(actions, false, rights).map_err(|e| e.to_string())?;
        let sizes = ctx.map_or_else(|| DockSizes::of(&egui::Context::default()), DockSizes::of);
        let after = next.layout();
        let spec = |panel: &String| match rail_owner(&app.ui, panel) {
            Some(owner) => PanelSpec::new(panel.clone()).grid(crate::toolbar::dock_grid(app, &owner)),
            None => PanelSpec::new(panel.clone()),
        };
        let shown = |panel: &String| after.panel_state(panel) == PanelState::Front;
        let steps: Vec<_> = moved.iter().filter_map(|panel| sizes.missing_steps(before, after, panel, &spec, &shown)).collect();
        next.apply_all(steps, false, rights).map_err(|e| e.to_string())?;
        app.ui.dock_workspace = Arc::new(next);
        closed
    };
    Ok(closed)
}

/// Whether the dock is drawing on the app's window, so that [`apply`] puts off a change of the panels
/// until its pass ends.
pub(crate) fn puts_off_changes(app: &VectorcraftApp) -> bool {
    app.ui_ctx.as_ref().is_some_and(|ctx| request_actions::<String>(ctx, Vec::new()).is_ok())
}

/// Drops what no longer fits the layout after a change: F-key group memory of panels shown again,
/// a flyout of a panel no longer in a column collapsed to icons, a raise of a panel now closed and
/// the models of closed rails. A [`FloatGrowth`] ends when its panel docks or shares a window, and waits while the panel
/// is closed. Records where each floating panel is ([`remember_float_rects`]).
fn settle(app: &mut VectorcraftApp) {
    let ui = &mut app.ui;
    let ws = &ui.dock_workspace;
    for group in &mut ui.docking_hidden_groups {
        group.retain(|panel| ws.hidden().iter().any(|(hidden, _)| hidden == panel));
    }
    ui.docking_hidden_groups.retain(|group| !group.is_empty());
    if ui.open_panel.as_ref().is_some_and(|panel| !ws.layout().opens_in_flyout(panel)) {
        ui.open_panel = None;
    }
    let layout = app.ui.dock_workspace.layout();
    if app.dock_rt.raise.as_ref().is_some_and(|panel| !layout.contains(panel)) {
        app.dock_rt.raise = None;
    }
    app.dock_rt.rail_models.retain(|panel, _| layout.contains(panel));
    if app.dock_rt.float_growth.as_ref().is_some_and(|growth| {
        layout.contains(&growth.panel) && floating_window(layout, &growth.panel).is_none_or(|window| window.panels().count() > 1)
    }) {
        app.dock_rt.float_growth = None;
    }
    remember_float_rects(app);
    crate::panels::properties::cancel_inactive_focus(app);
}

/// What Tab, Shift+Tab and an edge reveal hide and show in the main window: as its shell's last pass left it or, while the
/// shell draws, as this pass has it. [`chrome_state`] reads nothing as hidden during the shell's pass, so the commands that
/// a bar or a panel runs while it is drawn ask here. With no window yet nothing is hidden.
pub(crate) fn chrome(app: &VectorcraftApp) -> ChromeState {
    app.dock_rt.pass_chrome.unwrap_or_else(|| app.ui_ctx.as_ref().map(|ctx| chrome_state(ctx, egui::ViewportId::ROOT)).unwrap_or_default())
}

/// Starts the pass of the main window's shell. Until [`end_shell_pass`], [`chrome`] answers with what the last pass left,
/// and from the first bar on with the visibility of this pass ([`note_shell`]).
pub(crate) fn begin_shell_pass(app: &mut VectorcraftApp, ctx: &egui::Context) {
    app.dock_rt.pass_chrome = Some(chrome_state(ctx, egui::ViewportId::ROOT));
    app.dock_rt.queued_in_pass = false;
}

/// Ends the pass of the main window's shell: [`chrome`] reads what the pass left.
pub(crate) fn end_shell_pass(app: &mut VectorcraftApp) {
    app.dock_rt.pass_chrome = None;
}

/// Records the visibility that `shell` gives its bars and the dock in this pass, which [`chrome`] then answers with. Each
/// bar and the dock calls it before it draws, so the commands that their controls run know what shows. The shell took the
/// toggles queued before its pass, and takes one that a command of this pass queues in the next.
pub(crate) fn note_shell(app: &mut VectorcraftApp, shell: Option<&ShellCx>) {
    let body_only = crate::application_frame::shell_mode(app).body_only();
    let runtime = &mut app.dock_rt;
    if let (Some(chrome), Some(shell)) = (&mut runtime.pass_chrome, shell) {
        // The screen mode can show the body only too, and then Tab hides nothing.
        chrome.hidden = shell.body_mode() == BodyMode::Only && !body_only;
        chrome.chrome_hidden = shell.chrome_hidden();
        chrome.panels_hidden = shell.panels_hidden();
        chrome.revealed = [RevealEdge::Top, RevealEdge::Start, RevealEdge::End].into_iter().find(|edge| shell.edge_revealed(*edge));
    }
    runtime.shell = shell.cloned();
    runtime.floating_visible = Some((app.ui.screen_mode, shell.is_none_or(|shell| shell.panels_hidden() || shell.floating_visible())));
    runtime.visibility_pending = runtime.queued_in_pass;
    runtime.tab_pending &= runtime.queued_in_pass;
}

/// Do the panels show: neither Tab nor Shift+Tab hides them in the main window ([`chrome`]), and
/// Presentation Mode is off?
pub(crate) fn panels_shown(app: &VectorcraftApp) -> bool {
    let chrome = chrome(app);
    !chrome.hidden && !chrome.chrome_hidden && !chrome.panels_hidden && app.ui.screen_mode < 3
}

/// Whether Tab hides the main window's panels, toolbars and Control bar (Shift+Tab leaves the
/// toolbars).
pub(crate) fn tab_hidden(app: &VectorcraftApp) -> bool {
    let chrome = chrome(app);
    chrome.hidden || chrome.chrome_hidden
}

/// Whether Shift+Tab hides the panels that Tab shows over the full-screen canvas: the bars stay, and so do the panels
/// docked at the start edge, such as the Tools panel.
pub(crate) fn bars_alone(app: &VectorcraftApp) -> bool {
    app.ui.screen_mode().body_only() && app.dock_rt.shell.as_ref().is_some_and(|shell| shell.dock_flipped() && tab_reveals(shell))
}

/// Ends Tab and Shift+Tab hiding the panels in the main window; nothing while they show. A toggle still queued may hide
/// them, so then it always asks.
pub(crate) fn show_panels(app: &mut VectorcraftApp) {
    let chrome = chrome(app);
    let hidden = chrome.hidden || chrome.chrome_hidden || chrome.panels_hidden || bars_alone(app);
    let Some(ctx) = &app.ui_ctx else { return };
    if hidden || app.dock_rt.visibility_pending {
        request_chrome_toggle(ctx, egui::ViewportId::ROOT, ChromeToggle::ShowPanels);
        // The shell takes the toggle in its next pass.
        ctx.request_repaint_of(egui::ViewportId::ROOT);
        invalidate_visibility(app);
    }
}

/// Whether Tab and Shift+Tab leave the place of `panel` in view: its dock, its floating window or the space beside the
/// canvas. While they hide the panels, a command that runs as the main window draws finds the docks of a revealed window
/// edge and the tool rails that Shift+Tab keeps in view; outside the pass none is.
fn place_in_view(app: &VectorcraftApp, panel: &str) -> bool {
    let bars_alone = bars_alone(app);
    if panels_shown(app) && !bars_alone {
        return true;
    }
    (bars_alone || app.dock_rt.pass_chrome.is_some()) && app.dock_rt.shell.as_ref().is_some_and(|shell| place_shown(layout_of(&app.ui), shell, panel))
}

/// Ends Tab and Shift+Tab hiding the panels ([`show_panels`]) when they hide the place of `panel` ([`place_in_view`]), so a
/// command run from a revealed window edge or from a tool rail leaves the other panels hidden when its panel is there too.
fn show_panels_for(app: &mut VectorcraftApp, panel: &str) {
    if app.dock_rt.visibility_pending || !place_in_view(app, panel) {
        show_panels(app);
    }
}

/// Shows the main window's Control bar and toolbars, and the panels with them, where Tab or Full Screen Mode hides the
/// bars; nothing while the bars show. A Tab still queued may hide them, so then it always asks.
pub(crate) fn show_bars(app: &mut VectorcraftApp) {
    let pending = app.dock_rt.tab_pending;
    let toggles: &[ChromeToggle] = if app.ui.screen_mode().body_only() {
        if !pending && app.dock_rt.shell.as_ref().is_some_and(tab_reveals) {
            return;
        }
        // One Tab would hide the bars if a queued one shows them. After the first two toggles the panels differ from
        // the bars, and there Tab always shows both.
        &[ChromeToggle::ShowPanels, ChromeToggle::PanelsKeepTools, ChromeToggle::Panels]
    } else {
        if !pending && !tab_hidden(app) {
            return;
        }
        &[ChromeToggle::ShowPanels]
    };
    let Some(ctx) = &app.ui_ctx else { return };
    for toggle in toggles {
        request_chrome_toggle(ctx, egui::ViewportId::ROOT, *toggle);
    }
    invalidate_visibility(app);
}

/// Whether Tab shows the bars of `shell`, which shows the body only. Shift+Tab flips the docks against that reveal.
fn tab_reveals(shell: &ShellCx) -> bool {
    shell.body_mode() == BodyMode::Only && shell.dock_visible(PaneEdge::Top) != shell.dock_flipped()
}

/// A Tab that the next shell pass applies was queued: until then [`show_bars`] does not trust the last pass.
pub(crate) fn note_tab(app: &mut VectorcraftApp) {
    app.dock_rt.tab_pending = true;
}

/// A command queued a visibility change that the next shell pass will apply.
pub(crate) fn invalidate_visibility(app: &mut VectorcraftApp) {
    app.dock_rt.visibility_pending = true;
    app.dock_rt.queued_in_pass = app.dock_rt.pass_chrome.is_some();
}

/// Whether a command queued a visibility change that the next shell pass has still to apply.
pub(crate) fn visibility_pending(app: &VectorcraftApp) -> bool {
    app.dock_rt.visibility_pending
}

/// The layout in use.
pub(crate) fn layout_of(ui: &UiState) -> &Layout<String> {
    ui.dock_workspace.layout()
}

/// Every dock column of panels, from each dock's window edge inwards. Tool rail columns are left
/// out: no panel joins them and they never collapse to icons.
fn dock_columns(layout: &Layout<String>) -> Vec<&Column<String>> {
    let mut out = Vec::new();
    let mut visit: Vec<&Node<String>> = layout.root.iter().collect();
    let mut seen = 0usize;
    while let Some(node) = visit.pop() {
        seen = seen.saturating_add(1);
        if seen > 2 * MAX_PANELS {
            break;
        }
        match node {
            Node::Split { first, second, .. } => {
                visit.push(second);
                visit.push(first);
            }
            Node::Dock { columns, .. } => out.extend(columns.iter().filter(|c| !c.panels().any(|p| is_rail(p)))),
            _ => {}
        }
    }
    out
}

/// The columns of the dock on `edge`, from the window edge inwards; none when that edge has no dock.
pub(crate) fn edge_columns(layout: &Layout<String>, edge: DockEdge) -> &[Column<String>] {
    let dock = layout.dock_path(edge).and_then(|path| node_at(layout.root.as_ref()?, &path));
    match dock {
        Some(Node::Dock { columns, .. }) => columns,
        _ => &[],
    }
}

/// A dock column's window edge and its index from that edge; `None` for a floating window's column.
pub(crate) type DockSlot = Option<(DockEdge, usize)>;

/// The column holding `panel`, with its [`DockSlot`].
pub(crate) fn column_of<'a>(layout: &'a Layout<String>, panel: &str) -> Option<(DockSlot, &'a Column<String>)> {
    let place = layout.place(&panel.to_owned())?;
    let column = layout.column(&place)?;
    let edge = match &place {
        PanelPlace::Dock { path, column, .. } => match layout.root.as_ref().and_then(|root| node_at(root, path)) {
            Some(Node::Dock { side, .. }) => Some((*side, *column)),
            _ => None,
        },
        _ => None,
    };
    Some((edge, column))
}

/// Where the dock last drew the docked column holding `panel`; none until the dock has drawn it, and while `panel`
/// floats or is closed.
pub(crate) fn column_rect(app: &VectorcraftApp, panel: &str) -> Option<egui::Rect> {
    column_rect_in(layout_of(&app.ui), &app.dock_rt.columns, panel)
}

/// Where `columns`, the dock columns as a pass placed them, has the docked column of `layout` that holds `panel`.
fn column_rect_in(layout: &Layout<String>, columns: &[(String, egui::Rect)], panel: &str) -> Option<egui::Rect> {
    let (Some(_), column) = column_of(layout, panel)? else { return None };
    columns.iter().find(|(first, _)| column.panels().any(|p| p == first)).map(|(_, rect)| *rect)
}

/// The part of the docked column of `layout` holding `panel` that the group of `panel` takes: from the group's header down
/// to the header of the next group, inside the column. `columns` and `sources` are the dock columns, and the tabs, group
/// bars and dividers, as a pass drew them. A group whose tabs are hidden draws no header, so it starts at the divider above
/// it or under the header of a minimized group above it. The result is not positive for a group scrolled out of the column.
fn group_rect_in(layout: &Layout<String>, columns: &[(String, egui::Rect)], sources: &[DockSource<String>], panel: &str) -> Option<egui::Rect> {
    let rect = column_rect_in(layout, columns, panel)?;
    let (_, column) = column_of(layout, panel)?;
    let header = |group: &Group<String>| {
        let parts = sources.iter().filter_map(|source| match &source.kind {
            SourceKind::Tab(p) | SourceKind::GroupBar(p) if group.panels.contains(p) => Some(source.rect),
            _ => None,
        });
        parts.reduce(|a, b| a.union(b))
    };
    let header_top = |group: &Group<String>| header(group).map(|rect| rect.top());
    let divider_under = |group: &Group<String>| {
        sources.iter().find_map(|source| match &source.kind {
            SourceKind::Divider(DividerKind::Groups(first)) if group.panels.first() == Some(first) => Some(source.rect.center().y),
            _ => None,
        })
    };
    let at = column.groups.iter().position(|group| group.panels.iter().any(|p| p == panel))?;
    let (above, below) = (&column.groups[..at], &column.groups[at + 1..]);
    let group = &column.groups[at];
    // A minimized group is its header alone, with no divider under it.
    let end_of = |group: &Group<String>| if group.minimized { header(group).map(|rect| rect.bottom()) } else { divider_under(group) };
    let top = header_top(group).or_else(|| above.iter().rev().find_map(end_of));
    let next = below.first().and_then(header_top).or_else(|| divider_under(group)).or_else(|| below.iter().find_map(header_top));
    let top = top.map_or(rect.top(), |top| top.max(rect.top()));
    let bottom = next.map_or(rect.bottom(), |next| next.min(rect.bottom()));
    Some(egui::Rect::from_min_max(egui::pos2(rect.left(), top), egui::pos2(rect.right(), bottom)))
}

/// The top left a new floating window of `panel` takes beside the docked column holding `beside`: level with the
/// column's top, the cascade inset away from it on the side toward the middle of the float space. None until the dock
/// has drawn that column.
pub(crate) fn float_origin_beside(app: &VectorcraftApp, panel: &str, beside: &str) -> Option<egui::Pos2> {
    let column = column_rect(app, beside)?;
    let space = command_space(app);
    let x = if column.center().x <= space.area.center().x {
        column.right() + space.inset
    } else {
        let width = space.size_of(&DragUnit::Panel(panel.to_owned()), None).x;
        column.left() - space.inset - width
    };
    Some(egui::pos2(x, column.top()))
}

/// Is the dock's outer column of panels (Properties · Layers · Libraries) collapsed to icons?
pub(crate) fn dock_collapsed(ui: &UiState) -> bool {
    dock_columns(layout_of(ui)).first().is_some_and(|c| c.iconic)
}

/// What the menus read from the dock: which panels show ([`showing`]), how many columns each
/// panel's column lays out (a toolbar's) and whether the dock is collapsed. A floating window's
/// place isn't part of it, so moving or resizing one doesn't rebuild the menus.
pub(crate) fn menu_key(ui: &UiState) -> u64 {
    let layout = layout_of(ui);
    let mut hasher = DefaultHasher::new();
    for panel in layout.panels() {
        (panel, showing(ui, panel), column_of(layout, panel).map(|(_, column)| column.steps)).hash(&mut hasher);
    }
    dock_collapsed(ui).hash(&mut hasher);
    hasher.finish()
}

/// A floating window's panels, first to last.
pub(crate) fn window_panels(window: &Floating<String>) -> Vec<String> {
    window.panels().cloned().collect()
}

/// The floating window holding `panel`.
pub(crate) fn floating_window<'a>(layout: &'a Layout<String>, panel: &str) -> Option<&'a Floating<String>> {
    layout.floating.iter().find(|w| w.contains(panel))
}

/// The top left a new floating window `height` tall takes beside the window floated last: a cascade
/// step from it, inside the float space. None while nothing floats.
pub(crate) fn cascaded_float_origin(app: &VectorcraftApp, height: f32) -> Option<egui::Pos2> {
    let space = command_space(app);
    let size = egui::vec2(space.default_size.x, height);
    cascaded_float_rect(layout_of(&app.ui), &space, size).map(|rect| rect.min)
}

fn cascaded_float_rect(layout: &Layout<String>, space: &FloatSpace<String>, size: egui::Vec2) -> Option<egui::Rect> {
    let last = layout.floating.last()?.rect;
    Some(craft::behavior::placement::cascade(last, size, space.area, space.inset))
}

/// Checks a rect against the position and size limits in Craft's `dock::limits::valid_rect`.
fn valid_float_rect(rect: egui::Rect) -> bool {
    const MAX_EXTENT: f32 = 1_000_000.0;
    let size = rect.size();
    [rect.min.x, rect.min.y, size.x, size.y].iter().all(|v| v.is_finite() && v.abs() <= MAX_EXTENT) && size.x > 0.0 && size.y > 0.0
}

/// Whether the host opens floating panels as OS windows and reports their positions.
fn float_host(app: &VectorcraftApp) -> bool {
    app.ui_ctx.as_ref().is_some_and(|ctx| {
        let host = WindowHost::of(ctx);
        host.opens_windows() && host.positions_reported()
    })
}

/// The area floats show in when they show in the main window: the dock area as last drawn, else [`HEADLESS_AREA`].
fn float_area(app: &VectorcraftApp) -> egui::Rect {
    app.dock_rt.space.as_ref().map_or(HEADLESS_AREA, |space| space.area)
}

/// A panel's last floating `[x, y, width, height]` in main-window points and its placement if it floated in an OS window.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct FloatRect {
    rect: [f32; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    native: Option<Placement>,
}

impl FloatRect {
    /// Records a valid rect and its optional native placement.
    fn new(rect: egui::Rect, native: Option<Placement>) -> Option<Self> {
        valid_float_rect(rect).then(|| Self { rect: [rect.min.x, rect.min.y, rect.width(), rect.height()], native })
    }

    /// The saved rect, when the dock can float a panel at it ([`valid_float_rect`]).
    pub(crate) fn rect(&self) -> Option<egui::Rect> {
        let [x, y, width, height] = self.rect;
        Some(egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(width, height))).filter(|rect| valid_float_rect(*rect))
    }
}

/// Records the geometry of each panel in a single-group float and clears records for panels in stacked floats.
/// In-app floats record their layout rect and clear the saved native placement. Tool rails and the canvas are skipped,
/// and records for unregistered panels are dropped.
fn remember_float_rects(app: &mut VectorcraftApp) {
    let os_windows = float_host(app);
    let ctx = app.ui_ctx.as_ref();
    let ui = &mut app.ui;
    for window in &ui.dock_workspace.layout().floating {
        if window.groups().len() > 1 {
            for panel in window.panels() {
                ui.float_rects.remove(panel);
            }
            continue;
        }
        let (rect, native) = if os_windows { (shown_rect(ctx, window), window.native.clone()) } else { (window.rect, None) };
        let Some(saved) = FloatRect::new(rect, native) else { continue };
        for panel in window.panels().filter(|panel| !is_rail(panel) && panel.as_str() != CANVAS) {
            if ui.float_rects.get(panel) != Some(&saved) {
                ui.float_rects.insert(panel.clone(), saved.clone());
            }
        }
    }
    if ui.float_rects.keys().any(|panel| !registered(panel)) {
        ui.float_rects.retain(|panel, _| registered(panel));
    }
}

/// Records the dock's native viewport placement for panels that leave a single-group float during the pass.
/// Falls back to the last placement action for the window when the dock has no viewport placement.
fn remember_departed_native_floats(
    records: &mut BTreeMap<String, FloatRect>,
    ctx: &egui::Context,
    before: &Layout<String>,
    after: &Layout<String>,
    windows: &[(String, egui::ViewportId)],
    actions: &[Action<String>],
) {
    for window in before.floating.iter().filter(|window| window.groups().len() == 1) {
        let mut departed =
            window.panels().filter(|panel| !is_rail(panel) && panel.as_str() != CANVAS && floating_window(after, panel).is_none()).peekable();
        if departed.peek().is_none() {
            continue;
        }
        let native = windows
            .iter()
            .find(|(panel, _)| window.contains(panel))
            .and_then(|(_, viewport)| craft::ui::docking::native::native_place(ctx, window, *viewport))
            .or_else(|| {
                actions
                    .iter()
                    .rev()
                    .find_map(|action| match action {
                        Action::SetNative { panel, placement, .. } if window.contains(panel) => Some(placement),
                        _ => None,
                    })
                    .cloned()
                    .flatten()
            });
        let Some(native) = native.as_ref().and_then(Placement::repaired) else { continue };
        let rect = native_rect_in_app(Some(ctx), &native).unwrap_or(window.rect);
        let Some(saved) = FloatRect::new(rect, Some(native)) else { continue };
        for panel in departed {
            records.insert(panel.clone(), saved.clone());
        }
    }
}

/// Fits `rect` inside `area` at its current size.
fn fit_float_rect(rect: egui::Rect, area: egui::Rect) -> Option<egui::Rect> {
    let size = rect.size();
    if size.x > area.width() || size.y > area.height() {
        return None;
    }
    Some(egui::Rect::from_min_size(rect.min.max(area.min).min(area.max - size), size))
}

/// Returns the last usable floating rect for `panel` in main-window points. In-app floats fit inside `area` at their
/// saved size, with oversized rects ignored.
pub(crate) fn remembered_float_rect(ui: &UiState, panel: &str, area: egui::Rect, os_windows: bool) -> Option<egui::Rect> {
    let rect = ui.float_rects.get(panel)?.rect()?;
    if os_windows { Some(rect) } else { fit_float_rect(rect, area).filter(|rect| valid_float_rect(*rect)) }
}

/// [`remembered_float_rect`] of an in-app float at the `width` and `height` a command gives, its saved place moved the
/// least that fits that size inside `area`. A given size larger than `area` starts at the area's top-left.
fn remembered_float_rect_sized(ui: &UiState, panel: &str, area: egui::Rect, width: Option<f32>, height: Option<f32>) -> Option<egui::Rect> {
    let saved = ui.float_rects.get(panel)?.rect()?;
    if width.is_none() && saved.width() > area.width() || height.is_none() && saved.height() > area.height() {
        return None;
    }
    let size = egui::vec2(width.unwrap_or(saved.width()), height.unwrap_or(saved.height()));
    Some(egui::Rect::from_min_size(saved.min.min(area.max - size).max(area.min), size)).filter(|rect| valid_float_rect(*rect))
}

/// Returns the panel's saved native placement, repaired as the dock does, when floats open as OS windows.
fn remembered_native(ui: &UiState, panel: &str, os_windows: bool) -> Option<Placement> {
    if os_windows { ui.float_rects.get(panel)?.native.as_ref()?.repaired() } else { None }
}

/// [`remembered_float_rect`] of `panel` in the area floats show in now.
fn refloat_rect(app: &VectorcraftApp, panel: &str) -> Option<egui::Rect> {
    remembered_float_rect(&app.ui, panel, float_area(app), float_host(app))
}

/// Whether `rect` is the spot `space` gives a float of its size, within the rounding of placing it again.
fn at_default_spot(space: &FloatSpace<String>, rect: egui::Rect) -> bool {
    const ROUNDING: f32 = 0.01;
    let spot = space.place(rect.size());
    (rect.min - spot.min).abs().max_elem() <= ROUNDING && (rect.max - spot.max).abs().max_elem() <= ROUNDING
}

/// Restores the last floating geometry when Undock gives a panel or group the default spot. Drops and splits
/// from floating windows keep the dock's rect.
fn refloat_at_remembered(
    app: &mut VectorcraftApp,
    before: &Layout<String>,
    actions: &[Action<String>],
    space: Option<&FloatSpace<String>>,
    dragging: bool,
    os_windows: bool,
) {
    if dragging {
        return;
    }
    let Some(space) = space.or(app.dock_rt.space.as_ref()) else { return };
    let mut moves = Vec::new();
    for action in actions {
        let (panel, rect) = match action {
            Action::Float { panel, rect, .. } | Action::MoveGroup { panel, to: Target::Float { rect, .. }, .. } => (panel, *rect),
            _ => continue,
        };
        if !at_default_spot(space, rect)
            || floating_window(before, panel).is_some()
            || !floating_window(layout_of(&app.ui), panel).is_some_and(|window| window.groups().len() == 1)
        {
            continue;
        }
        if let Some(to) = remembered_float_rect(&app.ui, panel, space.area, os_windows) {
            if to != rect {
                moves.push(Action::move_floating(panel.clone(), to));
            }
            if let Some(native) = remembered_native(&app.ui, panel, os_windows) {
                moves.push(Action::set_native(panel.clone(), Some(native)));
            }
        }
    }
    if moves.is_empty() {
        return;
    }
    if let Err(error) = apply(app, None, moves) {
        app.status(error);
    }
}

/// Is `panel` showing: in front of its group and not in a column collapsed to icons, or in the
/// open flyout of an iconic column? The Window menu checks these.
pub(crate) fn showing(ui: &UiState, panel: &str) -> bool {
    let layout = layout_of(ui);
    let id = panel.to_owned();
    if layout.opens_in_flyout(&id) { ui.open_panel.as_deref() == Some(panel) } else { layout.panel_state(&id) == PanelState::Front }
}

/// Is `panel` open: anywhere in the layout, behind another tab or collapsed to its icon included?
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn open(ui: &UiState, panel: &str) -> bool {
    layout_of(ui).panel_state(&panel.to_owned()) != PanelState::Hidden
}

/// Can `panel` be seen: in front of its group, which is not minimized, or in the open flyout? The Window menu's check marks
/// follow this. Tab and Shift+Tab hide the panels as [`place_in_view`] says.
pub(crate) fn visible(app: &VectorcraftApp, panel: &str) -> bool {
    app.ui.screen_mode < 3 && showing(&app.ui, panel) && !(panel == "tools" && home_hides_floating_tools(app)) && place_in_view(app, panel)
}

/// Home omits the floating Tools palette from the dock frame without closing its layout entry.
pub(crate) fn home_hides_floating_tools(app: &VectorcraftApp) -> bool {
    crate::menus::home_showing(app) && floating_window(layout_of(&app.ui), "tools").is_some()
}

/// Why a command cannot reveal Tools. A closed palette returns to its remembered floating place.
pub(crate) fn tools_reveal_unavailable(app: &VectorcraftApp) -> Option<&'static str> {
    let was_floating = || app.ui.dock_workspace.hidden().iter().any(|(id, place)| id == "tools" && place.floating.is_some());
    (home_hides_floating_tools(app) || (crate::menus::home_showing(app) && was_floating()))
        .then_some("Home hides the floating Tools panel: open a document to make it visible")
}

/// A reveal keeps the saved placement, which Home can prevent from being shown.
fn check_panel_reveal(app: &VectorcraftApp, panel: &str) -> Result<(), String> {
    if panel == "tools"
        && let Some(reason) = tools_reveal_unavailable(app)
    {
        return Err(reason.into());
    }
    Ok(())
}

/// Whether Shift+Tab shows the docked panels over the full-screen canvas, without the bars.
fn shows_panels_alone(shell: &ShellCx) -> bool {
    shell.dock_flipped() && shell.dock_visible(PaneEdge::Top)
}

/// Whether the shell hides the tool rail `panel` while it shows the panels alone. A docked rail shows while its window
/// edge is revealed.
fn hides_rail(layout: &Layout<String>, shell: &ShellCx, panel: &str) -> bool {
    if !is_rail(panel) || !shows_panels_alone(shell) {
        return false;
    }
    match column_of(layout, panel).and_then(|(slot, _)| slot) {
        Some((DockEdge::Start, _)) => !shell.edge_revealed(RevealEdge::Start),
        Some((DockEdge::End, _)) => !shell.edge_revealed(RevealEdge::End),
        _ => true,
    }
}

/// Whether the dock draws the body of a panel, including during a temporary edge reveal.
pub(crate) fn panel_body_shown(app: &VectorcraftApp, panel: &str) -> bool {
    in_front(app, panel) && app.dock_rt.shell.as_ref().map_or_else(|| panels_shown(app), |shell| place_shown(layout_of(&app.ui), shell, panel))
}

/// Whether the dock draws the body of a panel, or draws it once the shell has taken the chrome toggle that a command queued
/// ([`visibility_pending`]).
pub(crate) fn panel_body_expected(app: &VectorcraftApp, panel: &str) -> bool {
    panel_body_shown(app, panel) || (visibility_pending(app) && in_front(app, panel))
}

/// Whether `panel` has a body to draw where its place is in view: it is in front of its group or in the open flyout, its
/// group is not minimized to the title bar, and Presentation Mode is off.
fn in_front(app: &VectorcraftApp, panel: &str) -> bool {
    app.ui.screen_mode < 3 && showing(&app.ui, panel) && !group_minimized(layout_of(&app.ui), panel)
}

/// Whether `shell` shows the place that `layout` gives `panel`: its dock, its floating window or the space beside the
/// canvas. The panel can still be behind another tab there.
fn place_shown(layout: &Layout<String>, shell: &ShellCx, panel: &str) -> bool {
    // Shift+Tab keeps the tool rails, and closes flyouts from icon columns, even on a revealed edge.
    if shell.panels_hidden() && is_rail(panel) {
        return true;
    }
    if shell.panels_hidden() && layout.opens_in_flyout(&panel.to_owned()) {
        return false;
    }
    if hides_rail(layout, shell, panel) {
        return false;
    }
    let Some(place) = layout.place(&panel.to_owned()) else { return false };
    match place {
        PanelPlace::Dock { path, .. } => match layout.root.as_ref().and_then(|root| node_at(root, &path)) {
            Some(Node::Dock { side: DockEdge::Start, .. }) => shell.dock_visible(PaneEdge::Start),
            Some(Node::Dock { side: DockEdge::End, .. }) => shell.dock_visible(PaneEdge::End),
            _ => false,
        },
        PanelPlace::Floating { .. } => shell.floating_visible(),
        _ => shell.dock_visible(PaneEdge::Top),
    }
}

/// Where a panel with no other destination goes: a panel of the first expanded dock column,
/// else of any column.
fn first_dock_panel(layout: &Layout<String>, except: &str) -> Option<String> {
    let usable = |p: &&String| p.as_str() != except && p.as_str() != CANVAS;
    let columns = dock_columns(layout);
    let in_columns =
        |iconic: bool| columns.iter().filter(|c| c.iconic == iconic).flat_map(|c| &c.groups).flat_map(|g| &g.panels).find(usable).cloned();
    in_columns(false).or_else(|| in_columns(true))
}

/// The actions that show `panel`, which is not in the layout, docked: back where it was when it is hidden, else as a
/// tab beside [`first_dock_panel`]. A tool rail shares no column, so one with no place to go back to gets
/// [`rail_column`], one step wide.
fn dock_actions(ws: &Workspace<String>, panel: &str) -> Vec<Action<String>> {
    let id = panel.to_owned();
    if !is_rail(panel) {
        return vec![Action::open(id, first_dock_panel(ws.layout(), panel))];
    }
    // The canvas takes no tabs, so this opens the rail only where it was.
    let back = Action::open(id.clone(), Some(CANVAS.to_owned()));
    if ws.clone().apply_all([back.clone()], false, |p: &String| permissions(p)).is_ok() {
        return vec![back];
    }
    vec![Action::open(id.clone(), None), Action::move_panel(id.clone(), rail_column(ws.layout())), Action::set_column_steps(id, 1)]
}

/// Where a tool rail with no place in the dock goes: a new innermost column at the start edge, where the Tools panel
/// docks.
fn rail_column(layout: &Layout<String>) -> Target<String> {
    match edge_columns(layout, DockEdge::Start).last().and_then(|column| column.panels().next()) {
        Some(beside) => Target::at(beside.clone(), DockPlacement::column(true)),
        None => Target::new_dock(DockEdge::Start),
    }
}

/// The docking commands VectorCraft handles here: `window.panel` (the Window menu), its own
/// `window.panel.collapse`, `window.panel.cycleOptions`, `window.panels.peek` and
/// `window.collapseDock`, and the shared panel commands. Workspaces stay [`crate::workspaces`]'.
pub(crate) fn command(app: &mut VectorcraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    Some(match id {
        "window.panel" => show_panel(app, params),
        "window.collapseDock" => crate::menus::opt_bool(params, "collapsed").and_then(|c| collapse_dock(app, c)),
        "window.panels.peek" => peek::command(app, params),
        "window.panel.cycleOptions" => sizes::command(app, params),
        "window.panel.collapse" => {
            let minimized = match crate::menus::opt_bool(params, "collapsed") {
                Ok(c) => c,
                Err(e) => return Some(Err(e)),
            };
            let raw = params.get("panel").and_then(Value::as_str).unwrap_or_default();
            let Some(panel) = normalize(raw) else { return Some(Err(format!("unknown panel `{raw}`"))) };
            shared_command(app, "window.panel.minimize", &json!({"panel": panel, "minimized": minimized})).map(|mut value| {
                value["panel"] = json!(panel);
                value["collapsed"] = json!(group_minimized(layout_of(&app.ui), panel));
                value
            })
        }
        "ui.dock.reset" => app.run("window.workspace.reset", json!({})),
        "ui.dock" => ui_dock(app, params),
        "window.panel.float" | "window.panel.dock" => float_or_dock(app, id, params),
        "window.panel.layout" | "window.panel.move" | "window.panel.activate" | "window.panel.close" | "window.panel.minimize" => {
            shared_command(app, id, params)
        }
        _ => return None,
    })
}

/// Resolves the move zone, using tab placement for a center move with `before`.
fn move_zone(params: &Value) -> Result<&str, String> {
    let zone = match params.get("zone") {
        None | Some(Value::Null) => "center",
        Some(zone) => zone.as_str().ok_or_else(|| format!("zone must be a string, not `{zone}`"))?,
    };
    if zone.eq_ignore_ascii_case("tab") || (zone.eq_ignore_ascii_case("center") && params.get("before").is_some_and(|value| !value.is_null())) {
        return Ok("tab");
    }
    Ok(zone)
}

/// Reads a floating rect and checks that its components are finite as `f32`.
fn float_rect_param(params: &Value) -> Result<[f32; 4], String> {
    let rect: [f32; 4] =
        serde_json::from_value(params.get("rect").cloned().unwrap_or_default()).map_err(|e| format!("rect must be [x, y, width, height]: {e}"))?;
    if !rect.iter().all(|value| value.is_finite()) {
        return Err("rect holds a number that is too large".into());
    }
    Ok(rect)
}

/// `ui.dock`, the other shape of the docking commands: `{action}` is `window.panel.layout`, and
/// `{operation, …}` runs the `window.panel` command the operation names. `move` puts the panel in
/// `target`'s `zone` (center when none), as a tab before `before` when one is given; `float` and
/// `moveFloating` take `rect`, `[x, y, width, height]`; `setStackOpen` restores or minimizes.
fn ui_dock(app: &mut VectorcraftApp, params: &Value) -> Result<Value, String> {
    if params.get("action").is_some() {
        return shared_command(app, "window.panel.layout", params);
    }
    let panel = params.get("panel").cloned().unwrap_or(Value::Null);
    let operation = params.get("operation").and_then(Value::as_str).unwrap_or_default();
    match operation {
        "open" | "activate" => shared_command(app, "window.panel.activate", &json!({"panel": panel})),
        "close" => shared_command(app, "window.panel.close", &json!({"panel": panel})),
        "move" => {
            let zone = move_zone(params)?;
            let move_params = json!({"panel": panel, "anchor": params.get("target"), "zone": zone, "before": params.get("before")});
            shared_command(app, "window.panel.move", &move_params)
        }
        "float" | "moveFloating" => {
            let [x, y, width, height] = float_rect_param(params)?;
            float_or_dock(app, "window.panel.float", &json!({"panel": panel, "x": x, "y": y, "width": width, "height": height}))
        }
        "setStackOpen" => {
            let open = params.get("open").and_then(Value::as_bool).ok_or("open must be true or false")?;
            shared_command(app, "window.panel.minimize", &json!({"panel": panel, "minimized": !open}))
        }
        "resizeStack" | "resizeSplit" => Err(format!("ui.dock `{operation}` is not available in VectorCraft")),
        other => Err(format!("unknown ui.dock operation `{other}`")),
    }
}

/// Refuses to open panel `panel` when it would show no content: the app does not know the id ([`registered`]), its
/// toolbar or tool group is gone, or its panel plug-in is not installed. A panel the layout holds already is not opened,
/// so it passes, and so does a library panel: [`crate::panels::library_panel::tidy`] closes one whose library is gone.
fn check_opens(app: &VectorcraftApp, panel: &str) -> Result<(), String> {
    if layout_of(&app.ui).contains(&panel.to_owned()) {
        return Ok(());
    }
    if !registered(panel) || rail_gone(app, panel) {
        return Err(format!("unknown panel `{panel}`"));
    }
    crate::panels::plugin_panel::parse(panel).map_or(Ok(()), crate::panels::plugin_panel::check_panel_plugin)
}

/// The panel `action` puts in the layout when the layout does not hold it; every other action refuses such a panel.
fn opened_by(action: &Action<String>) -> Option<&str> {
    match action {
        Action::Open { panel, .. } | Action::OpenAt { panel, .. } | Action::Float { panel, .. } => Some(panel),
        _ => None,
    }
}

/// `window.panel {panel}`: show a panel. One in an icon column opens (or puts away) its flyout;
/// one in front of its floating window hides; one in a group comes to the front; one closed with a remembered place comes back there; a
/// library panel or a panel the dock has no place for floats. A flyout or floating panel is put
/// away only while it can be seen ([`visible`]): with the dock hidden by Tab or Shift+Tab, the
/// dock shows again with the panel where it was, and the toolbar and Control bar stay as they are.
/// Presentation Mode hides every panel, so there the command fails and changes nothing.
fn show_panel(app: &mut VectorcraftApp, params: &Value) -> Result<Value, String> {
    let raw = params.get("panel").and_then(Value::as_str).unwrap_or_default();
    let panel = normalize(raw).ok_or_else(|| format!("unknown panel `{raw}`"))?;
    // A plug-in panel shows only for an installed panel plug-in; closing one is left to
    // `window.panel.close`, which also closes the panel of a plug-in that is gone.
    if let Some(id) = crate::panels::plugin_panel::parse(panel) {
        crate::panels::plugin_panel::check_panel_plugin(id)?;
    }
    if app.ui.screen_mode >= 3 {
        return Err("panels can't be shown in Presentation Mode".into());
    }
    place_panel(app, panel)
}

/// [`show_panel`] for a known panel, in any screen mode.
fn place_panel(app: &mut VectorcraftApp, panel: &str) -> Result<Value, String> {
    check_panel_reveal(app, panel)?;
    // The last panel a pass shows is the one in view after it, and only a tool's options ask for the focus.
    app.dock_rt.reveal = None;
    app.addon_panels.options_focus = None;
    let was_visible = visible(app, panel);
    let id = panel.to_owned();
    let layout = layout_of(&app.ui);
    if layout.opens_in_flyout(&id) {
        if was_visible {
            app.ui.open_panel = None;
            return Ok(json!({"open": null}));
        }
        if dock_pass_runs(app) || flyout_tab(layout, panel).as_deref() != Some(panel) {
            // The flyout binding shows the requested panel, but does not update the workspace's active tab.
            let ctx = app.ui_ctx.clone();
            apply(app, ctx.as_ref(), vec![Action::activate(id.clone())])?;
        }
        reveal_now(app, id);
        return Ok(json!({"open": app.ui.open_panel}));
    }
    // A floating panel in front of its window hides again, as an icon panel's flyout does: its
    // shortcut shows and hides it.
    if was_visible && floating_window(layout, panel).is_some() {
        return shared_command(app, "window.panel.close", &json!({"panel": panel}));
    }
    let hidden = app.ui.dock_workspace.hidden().iter().any(|(p, _)| p == panel);
    if !layout.contains(&id) && !hidden && crate::panels::library_panel::parse(panel).is_some() {
        return crate::panels::library_panel::float(app, panel);
    }
    if !layout.contains(&id) && !hidden && crate::panels::plugin_panel::parse(panel).is_some() {
        return crate::panels::plugin_panel::float(app, panel);
    }
    let value = if hidden { restore_hidden_group(app, panel)? } else { shared_command(app, "window.panel.activate", &json!({"panel": panel}))? };
    Ok(match floating_window(layout_of(&app.ui), panel) {
        Some(window) => json!({"floating": window_panels(window)}),
        None => value,
    })
}

/// Hides the group holding an active panel and records each tab's return location.
pub(crate) fn hide_group(app: &mut VectorcraftApp, panel: &str) -> Result<Value, String> {
    let action = Action::close_group(panel.to_owned());
    let group = layout_of(&app.ui).closed_by(&action).map_err(|e| e.to_string())?;
    let ctx = app.ui_ctx.clone();
    let closed = apply(app, ctx.as_ref(), vec![action])?;
    if !group.is_empty() {
        app.ui.docking_hidden_groups.push(group);
    }
    Ok(result(app, closed))
}

/// A tab a panel shortcut hid with its group comes back alone when a command shows it: the
/// workspace would bring back the tabs closed with it, which only the shortcut restores
/// ([`restore_hidden_group`]).
fn show_alone(app: &mut VectorcraftApp, panel: &str) {
    let ws = &app.ui.dock_workspace;
    let grouped = app.ui.docking_hidden_groups.iter().any(|group| group.iter().any(|p| p == panel));
    if !grouped || !ws.hidden().iter().any(|(p, place)| p == panel && !place.closed_with.is_empty()) {
        return;
    }
    let hidden = ws.hidden().iter().map(|(p, place)| {
        let mut place = place.clone();
        if p == panel {
            place.closed_with.clear();
        }
        (p.clone(), place)
    });
    let next = Workspace::from_parts(ws.layout().clone(), hidden.collect(), ws.floated().to_vec());
    Arc::make_mut(&mut app.ui.dock_workspace).replace(next);
}

/// Returns a move for a newly reopened single-group float to its remembered rect. In in-app mode without a usable
/// remembered rect, a reopened rect outside the dock area moves inside it, and one larger than the area moves to the
/// default rect.
fn reopened_float_move(
    before: &Layout<String>,
    after: &Layout<String>,
    panel: &str,
    space: &FloatSpace<String>,
    remembered: Option<egui::Rect>,
    os_windows: bool,
) -> Option<Action<String>> {
    let window = floating_window(after, panel)?;
    if window.groups().len() != 1 || window.panels().any(|tab| floating_window(before, tab).is_some()) {
        return None;
    }
    if let Some(rect) = remembered {
        return Some(Action::move_floating(panel.to_owned(), rect));
    }
    if os_windows {
        return None;
    }
    let rect = fit_float_rect(window.rect, space.area).unwrap_or_else(|| space.place(space.size_of(&DragUnit::Panel(panel.to_owned()), None)));
    (rect != window.rect).then(|| Action::move_floating(panel.to_owned(), rect))
}

/// Reopens the tabs hidden together with `panel`, places a newly reopened float, and brings the panel to the front.
fn restore_hidden_group(app: &mut VectorcraftApp, panel: &str) -> Result<Value, String> {
    let members =
        app.ui.docking_hidden_groups.iter().find(|group| group.iter().any(|id| id == panel)).cloned().unwrap_or_else(|| vec![panel.to_owned()]);
    let ws = &app.ui.dock_workspace;
    let mut actions: Vec<Action<String>> = members
        .into_iter()
        .filter(|member| registered(member) && !rail_gone(app, member) && ws.hidden().iter().any(|(id, _)| id == member))
        .flat_map(|member| dock_actions(ws, &member))
        .collect();
    actions.push(Action::activate(panel.to_owned()));
    let os_windows = float_host(app);
    let remembered = remembered_float_rect(&app.ui, panel, float_area(app), os_windows);
    if remembered.is_some() || !os_windows {
        let space = command_space(app);
        let mut trial = ws.as_ref().clone();
        trial.apply_all(actions.clone(), false, |p: &String| permissions(p)).map_err(|e| e.to_string())?;
        if let Some(action) = reopened_float_move(ws.layout(), trial.layout(), panel, &space, remembered, os_windows) {
            actions.push(action);
            if let Some(native) = remembered_native(&app.ui, panel, os_windows) {
                actions.push(Action::set_native(panel.to_owned(), Some(native)));
            }
        }
    }
    let value = run(app, actions, Some(panel.to_owned()))?;
    app.ui.docking_hidden_groups.retain(|group| !group.iter().any(|id| id == panel));
    Ok(value)
}

/// The tab in front of the group that holds `panel` in a dock column collapsed to icons.
pub(crate) fn flyout_tab(layout: &Layout<String>, panel: &str) -> Option<String> {
    dock_columns(layout)
        .into_iter()
        .filter(|column| column.iconic)
        .flat_map(|column| &column.groups)
        .find(|group| group.panels.iter().any(|p| p == panel))
        .and_then(|group| group.active_panel())
        .map(|front| front.to_string())
}

/// Brings `panel` into view for a command that opens it to work in (Edit › Color Settings…, a tool's options). The panel
/// shows as `window.panel` shows it, and a group minimized to its title bar opens. One that can be seen already
/// ([`visible`]) stays open: an open flyout that lies over it closes ([`reveal_now`]), and a floating panel comes in
/// front of the others. A flyout keeps the name of the icon that opened it after another of its tabs is clicked, so a
/// panel whose flyout is open with another tab in front comes to the front of it. Presentation Mode and Full Screen Mode
/// stay on: the panel comes to the front of its group and shows when the mode ends, and in Full Screen Mode also once Tab
/// shows the panels.
pub(crate) fn reveal_panel(app: &mut VectorcraftApp, panel: &str) -> Result<Value, String> {
    // A tool rail (the Tools panel, a toolbar made with New Toolbar) comes back as a Window-menu panel does.
    let id = panel_id(panel).ok_or_else(|| format!("unknown panel `{panel}`"))?;
    let shown = if visible(app, &id) {
        if dock_pass_runs(app) || flyout_tab(layout_of(&app.ui), &id).is_some_and(|front| front != id) {
            let ctx = app.ui_ctx.clone();
            apply(app, ctx.as_ref(), vec![Action::activate(id.clone())])?;
        }
        reveal_now(app, id.clone());
        json!({"open": id})
    } else {
        place_panel(app, &id)?
    };
    expand_group(app, &id)?;
    Ok(shown)
}

/// Whether the layout alone tells that the open flyout can lie over `panel`, which is not in it. A flyout opens from its
/// icon column towards the canvas, over the floating panels and over the dock columns further in on its side. In a narrow
/// window it can also reach the dock on the other side of the canvas, which [`close_flyout_over_panel`] finds out.
fn flyout_covers(app: &VectorcraftApp, panel: &str) -> bool {
    let layout = layout_of(&app.ui);
    let slot = |panel: &str| column_of(layout, panel).and_then(|(slot, _)| slot);
    match (app.ui.open_panel.as_deref().and_then(slot), slot(panel)) {
        (_, None) => true,
        (Some((edge, icons)), Some((side, column))) => edge == side && column > icons,
        (None, Some(_)) => false,
    }
}

/// Records what the pass numbered `pass` drew: the workspace at `revision` with its dock columns at `columns`, and the
/// layers of the panels. Returns whether all of it is as the last pass drew it ([`close_flyout_over_panel`]). A pass can
/// draw the dock several times, so once one of its drawings differs from the one before, the pass counts as changed.
fn note_drawing(runtime: &mut Runtime, pass: u64, revision: Revision, columns: &[(String, egui::Rect)]) -> bool {
    let layers = std::mem::take(&mut runtime.drawing_layers);
    let same_workspace = runtime.drawn.replace(revision) == Some(revision);
    if !same_workspace || runtime.columns != columns || runtime.panel_layers != layers {
        runtime.changed_in = Some(pass);
    }
    runtime.panel_layers = layers;
    runtime.changed_in != Some(pass)
}

/// The overlay layer of the open flyout and where the last pass drew it; `None` when it drew none.
fn shown_flyout(app: &VectorcraftApp, ctx: &egui::Context) -> Option<(egui::Id, egui::Rect)> {
    let popups = craft::ui::runtime::overlay::open_popups(ctx);
    popups.iter().find(|(layer, _, _)| app.dock_rt.panel_layers.contains(layer)).map(|(layer, _, rect)| (*layer, *rect))
}

/// Where the last pass drew the open flyout; `None` when it drew none.
fn open_flyout_rect(app: &VectorcraftApp, ctx: &egui::Context) -> Option<egui::Rect> {
    shown_flyout(app, ctx).map(|(_, rect)| rect)
}

/// Decides who has the keyboard after the user opened a flyout or picked another panel for it in this pass. A click on an
/// icon gives the keys back to the canvas or the type being edited, as a focused icon would take Space and the arrows. A
/// tab of the open flyout leaves the focus where it is: [`give_keys_back`] takes it from the flyout of the picked panel.
fn settle_keys_of_pick(app: &mut VectorcraftApp, ctx: &egui::Context, panel: &str) {
    let last_button = |event: &egui::Event| match event {
        egui::Event::PointerButton { pos, pressed, .. } => Some((*pos, *pressed)),
        _ => None,
    };
    let Some((at, pressed)) = ctx.input(|i| i.events.iter().rev().find_map(last_button)) else { return };
    if flyout_on_top(app, ctx, at) {
        // A control of the flyout goes with the panel that it is in. Released here, the focus doesn't go to the icon that
        // opened the flyout.
        let in_flyout = shown_flyout(app, ctx).is_some_and(|(layer, _)| focus::focus_in_scope(ctx, layer) == Some(true));
        if in_flyout {
            focus::release_keyboard(ctx);
        }
        let stop = focus::focused_rec(ctx).filter(|_| !in_flyout).map(|rec| rec.stop);
        let keys = stop.map(|stop| stop.part.map_or(FocusTarget::Id(stop.id), |part| FocusTarget::Part(stop.id, part)));
        app.dock_rt.tab_keys = Some(TabKeys { panel: panel.to_owned(), frame: ctx.cumulative_frame_nr(), keys });
    } else if !pressed {
        // A press of this pass focuses the icon only as the pass ends. A press after the click moves the focus itself.
        app.dock_rt.release_keys = ctx.input(|i| i.pointer.any_pressed());
        if app.dock_rt.release_keys {
            ctx.request_repaint();
        } else {
            focus::release_keyboard(ctx);
        }
    }
}

/// Gives the keyboard back to the stop that had it when the user picked a tab of the open flyout ([`TabKeys`]), or to none
/// when none had it. The picked panel shows in a layer of its own, which focuses its first control as it opens, in the
/// pass after the pick. A list that kept the focus would read the letters of the tool shortcuts. In a pass with a press,
/// the press decides where the focus goes. Call it in the pass that moved the focus: with Auto-Collapse Iconic Panels, a
/// flyout that the focus leaves in a later pass closes.
fn give_keys_back(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(&TabKeys { ref panel, frame, keys }) = app.dock_rt.tab_keys.as_ref() else { return };
    if ctx.cumulative_frame_nr() > frame + 1 || app.ui.open_panel.as_ref() != Some(panel) {
        app.dock_rt.tab_keys = None;
        return;
    }
    let in_panel = |layer: &egui::Id| focus::focus_in_scope(ctx, *layer) == Some(true);
    if !focus::focus_came_with_open(ctx) || !app.dock_rt.panel_layers.iter().any(in_panel) {
        return;
    }
    match keys.filter(|_| !ctx.input(|i| i.pointer.any_pressed())) {
        Some(stop) => {
            focus::request(ctx, stop);
        }
        None => focus::release_keyboard(ctx),
    }
}

/// Whether the open flyout is on top at `at`: it reaches the point, and the egui layer there is the one that its middle
/// shows. The id of that egui layer is not the overlay id that [`panel_layers`] holds.
fn flyout_on_top(app: &VectorcraftApp, ctx: &egui::Context, at: egui::Pos2) -> bool {
    open_flyout_rect(app, ctx).is_some_and(|flyout| flyout.contains(at) && ctx.layer_id_at(at) == ctx.layer_id_at(flyout.center()))
}

/// Closes the open flyout when it lies over the group of the docked panel that a command showed last
/// ([`BesideFlyout`]), as it does in a window too narrow for both. A flyout that reaches only other groups of the column
/// stays open. `columns` and `sources` are where this pass placed the dock columns and their tabs ([`group_rect_in`]).
/// `settled` tells that this pass drew the same workspace as the last one, with the columns in the same places and the
/// panels in the same layers, so the place the last pass gave the flyout still holds. The answer waits for such a pass, and
/// while the panel or the flyout is hidden. A panel that is docked no more and a flyout that closed end the wait.
fn close_flyout_over_panel(
    app: &mut VectorcraftApp,
    ctx: &egui::Context,
    columns: &[(String, egui::Rect)],
    sources: &[DockSource<String>],
    settled: bool,
) {
    let Some(shown) = app.dock_rt.beside_flyout.take() else { return };
    let layout = layout_of(&app.ui);
    let docked = column_of(layout, &shown.panel).is_some_and(|(slot, _)| slot.is_some());
    if !docked || app.ui.open_panel.as_ref() != Some(&shown.flyout) {
        return;
    }
    let group = group_rect_in(layout, columns, sources, &shown.panel);
    if group.is_some() && !settled {
        ctx.request_repaint();
    }
    match (group, open_flyout_rect(app, ctx)) {
        (Some(group), Some(flyout)) if settled => {
            if group.intersect(flyout).is_positive() {
                app.ui.open_panel = None;
                ctx.request_repaint();
            }
        }
        _ => app.dock_rt.beside_flyout = Some(shown),
    }
}

/// Expand the group holding `panel` if it is minimized, or if a change that the running dock pass holds minimizes it.
pub(crate) fn expand_group(app: &mut VectorcraftApp, panel: &str) -> Result<(), String> {
    let queued = queued_workspace(app);
    if group_minimized(queued.as_ref().map_or_else(|| layout_of(&app.ui), Workspace::layout), panel) {
        let ctx = app.ui_ctx.clone();
        apply(app, ctx.as_ref(), vec![Action::set_minimized(panel.to_owned(), false)])?;
    }
    Ok(())
}

/// `window.collapseDock {collapsed?}`: collapse every dock column of panels to icons, or expand the
/// outer one; without `collapsed` it toggles the outer column.
pub(crate) fn collapse_dock(app: &mut VectorcraftApp, collapsed: Option<bool>) -> Result<Value, String> {
    let iconic = collapsed.unwrap_or(!dock_collapsed(&app.ui));
    show_panels(app);
    let columns = dock_columns(layout_of(&app.ui));
    let firsts = |c: &&Column<String>| c.groups.first().and_then(|g| g.panels.first()).cloned();
    let targets: Vec<String> = if iconic {
        columns.iter().filter(|c| !c.iconic).filter_map(firsts).collect()
    } else {
        columns.first().filter(|c| c.iconic).and_then(firsts).into_iter().collect()
    };
    let actions = targets.into_iter().map(|panel| Action::set_iconic(panel, iconic)).collect();
    let ctx = app.ui_ctx.clone();
    apply(app, ctx.as_ref(), actions)?;
    Ok(json!(iconic))
}

/// Where `window.panel.float` and `window.panel.dock` put a panel by the parameters VectorCraft
/// gave them before its panels moved to the framework's layout.
enum Legacy {
    /// `onto` (a tab of the group holding `anchor`, which floats unless the panel docks), `above`
    /// or `below` (a group of its own there, in that group's floating window or dock column).
    Join { anchor: String, placement: DockPlacement<String>, key: &'static str, floats: bool },
    /// `icon: true`: a group of its own at the end of the icon column (the innermost column of
    /// the end dock collapsed to icons), or a new icon column when the dock has none.
    Icons,
    /// `column: n` of `window.panel.dock`: a dock column of its own at place `n` of the end dock, 1
    /// next to the icon column, counting inwards; `column: true` with no destination: the
    /// innermost place.
    Column(usize),
}

/// The VectorCraft-only parameters of `window.panel.float` / `window.panel.dock`, taken out of
/// `fields` so the shared parser reads the rest.
#[derive(Default)]
struct Extra {
    /// Where the panel goes.
    legacy: Option<Legacy>,
    /// `collapsed`: minimize (true) or restore (false) its group afterwards.
    minimized: Option<bool>,
    /// `side` of `window.panel.dock`: a new innermost column of the dock on that window edge.
    side: Option<DockEdge>,
}

fn take_legacy(id: &str, fields: &mut serde_json::Map<String, Value>) -> Result<Extra, String> {
    let dock = id == "window.panel.dock";
    let minimized = match fields.remove("collapsed") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(c)) => Some(c),
        Some(_) => return Err("collapsed must be true or false".into()),
    };
    let mut joins = Vec::new();
    for (key, placement) in
        [("onto", DockPlacement::tab(None)), ("above", DockPlacement::group(false, None)), ("below", DockPlacement::group(true, None))]
    {
        if let Some(value) = fields.remove(key) {
            let anchor = value.as_str().and_then(panel_id).ok_or_else(|| format!("{key} must name a registered panel"))?;
            joins.push(Legacy::Join { anchor, placement, key, floats: !dock && key == "onto" });
        }
    }
    let icon = match fields.remove("icon") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) if dock => true,
        Some(Value::Bool(true)) => return Err("icon docks a panel in the icon column: use window.panel.dock".into()),
        Some(_) => return Err("icon must be true or false".into()),
    };
    let destination = ["anchor", "side", "zone", "before"].iter().any(|k| fields.get(*k).is_some_and(|v| !v.is_null()));
    let column = match fields.get("column") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => None,
        // `column: true`: the panel's whole dock column or floating window.
        Some(Value::Bool(true)) if !dock || destination => None,
        Some(Value::Bool(true)) => Some(usize::MAX),
        Some(value) => match value.as_u64().filter(|n| *n >= 1) {
            Some(n) if dock => Some(usize::try_from(n).unwrap_or(usize::MAX)),
            // On float a place means nothing: it floats the whole column, as `true` does.
            Some(_) => {
                fields.insert("column".into(), Value::Bool(true));
                None
            }
            None => return Err("column must be true or a number from 1".into()),
        },
    };
    if column.is_some() {
        fields.remove("column");
    }
    let mut legacy: Vec<Legacy> = joins;
    if icon {
        legacy.push(Legacy::Icons);
    }
    if let Some(n) = column {
        legacy.push(Legacy::Column(n));
    }
    if legacy.len() > 1 {
        return Err("give only one of onto, above, below, icon and a column place".into());
    }
    let legacy = legacy.pop();
    if legacy.is_some() && destination {
        return Err("onto, above, below, icon and a column place take no anchor, side, zone or before".into());
    }
    if legacy.is_some() && ["x", "y", "width", "height"].iter().any(|k| fields.contains_key(*k)) {
        return Err("onto, above, below, icon and a column place take no x, y, width or height".into());
    }
    if legacy.is_some() && fields.get("column") == Some(&Value::Bool(true)) {
        return Err("column: true floats the whole column and takes no onto, above or below".into());
    }
    // Saved actions and scripts name the window edge the old ways: left and right, Start and End.
    let side = match fields.remove("side").filter(|_| dock) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.eq_ignore_ascii_case("left") || s.eq_ignore_ascii_case("start") => Some(DockEdge::Start),
        Some(Value::String(s)) if s.eq_ignore_ascii_case("right") || s.eq_ignore_ascii_case("end") => Some(DockEdge::End),
        Some(Value::String(s)) => return Err(format!("side is left or right, not `{s}`")),
        Some(other) => return Err(format!("side is left or right, not `{other}`")),
    };
    Ok(Extra { legacy, minimized, side })
}

/// `window.panel.float` and `window.panel.dock`: the shared commands, with VectorCraft's own
/// parameters ([`Legacy`], `collapsed`, `side`) done in the same change.
fn float_or_dock(app: &mut VectorcraftApp, id: &str, params: &Value) -> Result<Value, String> {
    let mut params = if params.is_null() { json!({}) } else { params.clone() };
    let fields = params.as_object_mut().ok_or("params must be an object")?;
    let extra = take_legacy(id, fields)?;
    shared_command_with(app, id, &params, extra)
}

/// Is the group holding `panel` minimized to its title bar?
pub(crate) fn group_minimized(layout: &Layout<String>, panel: &str) -> bool {
    layout.place(&panel.to_owned()).and_then(|place| layout.group(&place).map(|g| g.minimized)).unwrap_or(false)
}

/// The panels of the group holding `panel` (an accordion entry is a group of one).
fn mates(layout: &Layout<String>, panel: &str) -> Vec<String> {
    let Some(place) = layout.place(&panel.to_owned()) else { return Vec::new() };
    match (layout.group(&place), layout.node_of(&place)) {
        (Some(group), _) => group.panels.clone(),
        (None, Some(Node::Tabs { panels, .. })) => panels.clone(),
        _ => vec![panel.to_owned()],
    }
}

/// The icon column among `columns`: the iconic column holding the most panels of the icon groups.
fn icon_column(columns: &[Column<String>]) -> Option<usize> {
    let in_rows = |p: &&String| ICON_PANEL_GROUPS.iter().any(|row| row.contains(&p.as_str()));
    columns
        .iter()
        .enumerate()
        .filter(|(_, c)| c.iconic)
        .map(|(k, c)| (c.groups.iter().flat_map(|g| &g.panels).filter(in_rows).count(), k))
        .filter(|(count, _)| *count > 0)
        .max()
        .map(|(_, k)| k)
}

/// The action that moves `unit` to `to`.
fn unit_action(unit: &DragUnit<String>, to: Target<String>) -> Action<String> {
    match unit {
        DragUnit::Group(panel) => Action::move_group(panel.clone(), to),
        DragUnit::Column(panel) => Action::move_column(panel.clone(), to),
        DragUnit::Window(panel) => Action::move_window(panel.clone(), to),
        _ => Action::move_panel(unit.lead().clone(), to),
    }
}

impl Legacy {
    /// The actions that put `panel` (with `group`, its whole group) where `self` says, on the
    /// layout with the panel shown; none when it is there already.
    fn actions(&self, layout: &Layout<String>, panel: &str, group: bool) -> Result<Vec<Action<String>>, String> {
        let id = panel.to_owned();
        let mates = mates(layout, panel);
        let unit = if group { DragUnit::Group(id.clone()) } else { DragUnit::Panel(id.clone()) };
        match self {
            Self::Join { anchor, placement, key, floats } => {
                if !layout.contains(anchor) {
                    return Err(format!("{key} must name a panel that shows"));
                }
                let tab = matches!(placement, DockPlacement::Tab { .. });
                if anchor == panel || ((group || tab) && mates.contains(anchor)) {
                    return Err(format!("{key} must name a panel in another group"));
                }
                // Float Panel stacks onto floating groups only; Dock Panel's `onto` is its `anchor`.
                if *floats && floating_window(layout, anchor).is_none() {
                    return Err(format!("{key} must name a floating panel"));
                }
                Ok(vec![unit_action(&unit, Target::at(anchor.clone(), placement.clone()))])
            }
            Self::Icons => {
                let columns = edge_columns(layout, DockEdge::End);
                let moving = if group { mates } else { vec![id.clone()] };
                if let Some(column) = icon_column(columns).and_then(|k| columns.get(k)) {
                    if column.panels().any(|p| p == panel) {
                        return Ok(Vec::new());
                    }
                    if let Some(anchor) = column.groups.iter().rev().flat_map(|g| &g.panels).find(|p| !moving.contains(p)) {
                        return Ok(vec![unit_action(&unit, Target::at(anchor.clone(), DockPlacement::group(true, None)))]);
                    }
                }
                // No icon column: a new one inside the outer column, collapsed to icons.
                let to = match columns.iter().flat_map(|c| c.panels()).find(|p| !moving.contains(p)) {
                    Some(anchor) => Target::at(anchor.clone(), DockPlacement::column(true)),
                    None => Target::new_dock(DockEdge::End),
                };
                Ok(vec![unit_action(&unit, to), Action::set_iconic(id, true)])
            }
            Self::Column(place) => {
                let columns = edge_columns(layout, DockEdge::End);
                let window = floating_window(layout, panel);
                // Its group, or alone in its group anyway: the group, or the whole floating
                // window it floats in (a stack of groups docks as one column).
                let whole = group || mates.len() == 1;
                let moving = match window {
                    Some(window) if whole => window_panels(window),
                    _ if whole => mates,
                    _ => vec![id.clone()],
                };
                // The dock as it is without what moves: each column that keeps a panel, with one
                // of them as the anchor.
                let staying: Vec<(usize, &String)> =
                    columns.iter().enumerate().filter_map(|(k, c)| c.panels().find(|p| !moving.contains(p)).map(|p| (k, p))).collect();
                // Place 1 is next to the icon column, inwards; without one, next to the outer column.
                let base = match icon_column(columns) {
                    Some(icons) => staying.iter().filter(|(k, _)| *k <= icons).count(),
                    None => staying.len().min(1),
                };
                let at = base.saturating_add(place.saturating_sub(1)).min(staying.len());
                // What moves is a whole column at that place already.
                let alone = columns.iter().position(|c| {
                    let panels: Vec<&String> = c.panels().collect();
                    panels.len() == moving.len() && panels.iter().all(|p| moving.contains(p))
                });
                if alone.is_some_and(|k| staying.iter().filter(|(j, _)| *j < k).count() == at) {
                    return Ok(Vec::new());
                }
                let to = match staying.get(at) {
                    Some((_, anchor)) => Target::at((*anchor).clone(), DockPlacement::column(false)),
                    None => {
                        let (_, anchor) = staying.last().ok_or("the window has no dock")?;
                        Target::at((*anchor).clone(), DockPlacement::column(true))
                    }
                };
                // Taken out of an icon column, the new column keeps that column's icons: it opens expanded.
                let expand = layout.opens_in_flyout(&id).then(|| Action::set_iconic(id.clone(), false));
                let unit = match window {
                    Some(_) if whole => DragUnit::Window(id),
                    _ if whole => DragUnit::Group(id),
                    _ => DragUnit::Panel(id),
                };
                Ok(std::iter::once(unit_action(&unit, to)).chain(expand).collect())
            }
        }
    }
}

/// Command params with VectorCraft's panel names resolved (a panel id or English name, in any
/// case, or a panel id made at run time).
fn resolve_panels(params: &Value) -> Result<Value, String> {
    let mut params = if params.is_null() { json!({}) } else { params.clone() };
    let fields = params.as_object_mut().ok_or("params must be an object")?;
    for key in ["panel", "anchor", "target", "before"] {
        let Some(value) = fields.get_mut(key) else { continue };
        if key == "before" && value.is_null() {
            continue;
        }
        let id = value.as_str().and_then(panel_id).ok_or_else(|| format!("{key} must name a registered panel"))?;
        *value = Value::String(id);
    }
    Ok(params)
}

/// The params of the shared panel commands, as JSON gives them.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct Params {
    /// The panel the command acts on.
    panel: Option<String>,
    /// The panel whose group a move or dock goes to.
    anchor: Option<String>,
    /// Where beside `anchor`: tab, center, left, right, top, bottom, above or below.
    zone: Option<String>,
    /// The tab a move into a group goes before.
    before: Option<String>,
    /// A serialized placement beside `anchor`, in place of `zone` and `before`.
    placement: Option<DockPlacement<String>>,
    /// The serialized action of `window.panel.layout`.
    action: Option<Action<String>>,
    /// The panel's whole group.
    group: bool,
    /// The panel's whole dock column or floating window.
    column: bool,
    /// `window.panel.minimize`: minimized (true) or restored; none toggles.
    minimized: Option<bool>,
    x: Option<f32>,
    y: Option<f32>,
    width: Option<f32>,
    height: Option<f32>,
}

/// A shared panel command (`window.panel.layout`, `.move`, `.activate`, `.close`, `.minimize`,
/// `.float`, `.dock`) on the workspace, all or nothing. VectorCraft resolves panel names, shows a
/// hidden or new panel before moving, floating or docking it, and returns a floated panel to its
/// dock place on Dock Panel.
fn shared_command(app: &mut VectorcraftApp, id: &str, params: &Value) -> Result<Value, String> {
    shared_command_with(app, id, params, Extra::default())
}

/// `window.panel.layout`: runs the layout `action` and shows the panel it opens or activates. An action that opens a
/// panel with no content to show is refused ([`check_opens`]).
fn layout_command(app: &mut VectorcraftApp, action: Action<String>) -> Result<Value, String> {
    if let Some(panel) = opened_by(&action) {
        check_opens(app, panel)?;
    }
    let reveal = match &action {
        Action::Activate { panel, .. } | Action::Open { panel, .. } => {
            check_panel_reveal(app, panel)?;
            Some(panel.clone())
        }
        Action::OpenAt { panel, .. } => Some(panel.clone()),
        _ => None,
    };
    // A whole rect is a height and a place of the window's own, and so is the placement of an OS window.
    let placed = match &action {
        Action::Float { panel, .. }
        | Action::MoveFloating { panel, .. }
        | Action::MovePanel { panel, to: Target::Float { .. }, .. }
        | Action::MoveGroup { panel, to: Target::Float { .. }, .. }
        | Action::MoveColumn { panel, to: Target::Float { .. }, .. }
        | Action::MoveWindow { panel, to: Target::Float { .. }, .. } => Some(panel.clone()),
        Action::SetNative { panel, placement: Some(_), .. } if float_host(app) => Some(panel.clone()),
        Action::Restore { panel, location, .. } if location.floating.is_some() => Some(panel.clone()),
        _ => None,
    };
    let value = run(app, vec![action], reveal)?;
    if placed.is_some() && app.dock_rt.float_growth.as_ref().map(|growth| &growth.panel) == placed.as_ref() {
        app.dock_rt.float_growth = None;
    }
    Ok(value)
}

/// [`shared_command`], with the panel put where `extra.legacy` says instead of where the command
/// puts it, and its group then minimized or restored (`extra.minimized`). Places a newly reopened float
/// before the command uses its geometry.
fn shared_command_with(app: &mut VectorcraftApp, id: &str, params: &Value, extra: Extra) -> Result<Value, String> {
    let p: Params = serde_json::from_value(resolve_panels(params)?).map_err(|e| e.to_string())?;
    if id == "window.panel.layout" {
        return layout_command(app, p.action.ok_or("action is required")?);
    }
    let panel = p.panel.clone().ok_or("panel is required")?;
    if id == "window.panel.activate" {
        check_panel_reveal(app, &panel)?;
    }
    if !matches!(id, "window.panel.close" | "window.panel.minimize") {
        check_opens(app, &panel)?;
        show_alone(app, &panel);
    }
    let os_windows = float_host(app);
    let use_remembered = !(os_windows && id == "window.panel.float" && [p.x, p.y, p.width, p.height].iter().any(Option::is_some));
    let ws: &Workspace<String> = &app.ui.dock_workspace;
    let space = command_space_for_layout(app, ws.layout(), use_remembered);
    let remembered = match id {
        _ if !use_remembered => None,
        "window.panel.float" if !os_windows => remembered_float_rect_sized(&app.ui, &panel, space.area, p.width, p.height),
        _ => remembered_float_rect(&app.ui, &panel, space.area, os_windows),
    };
    let native = remembered.and_then(|_| remembered_native(&app.ui, &panel, os_windows));
    let shown = ws.layout().contains(&panel);
    let mut actions = match id {
        _ if shown => Vec::new(),
        "window.panel.close" | "window.panel.minimize" => Vec::new(),
        // Only Dock and Move put a panel with no place in the dock; showing it (`window.panel.activate`) floats it.
        _ => show_actions(ws, &space, &panel, matches!(id, "window.panel.dock" | "window.panel.move"), remembered),
    };
    if matches!(actions.first(), Some(Action::Float { .. }))
        && let Some(native) = &native
    {
        actions.push(Action::set_native(panel.clone(), Some(native.clone())));
    }
    // The command's own actions read the layout with the panel shown.
    let trial = if actions.is_empty() {
        None
    } else {
        let mut trial = ws.clone();
        trial.apply_all(actions.clone(), false, |p: &String| permissions(p)).map_err(|e| e.to_string())?;
        if ws.hidden().iter().any(|(hidden, _)| hidden == &panel)
            && let Some(action) = reopened_float_move(ws.layout(), trial.layout(), &panel, &space, remembered, os_windows)
        {
            let restore = std::iter::once(action).chain(native.as_ref().map(|native| Action::set_native(panel.clone(), Some(native.clone()))));
            trial.apply_all(restore.clone(), false, |p: &String| permissions(p)).map_err(|e| e.to_string())?;
            actions.extend(restore);
        }
        Some(trial)
    };
    let current = trial.as_ref().unwrap_or(ws);
    let layout = current.layout();
    let space = trial.as_ref().map_or(space, |trial| command_space_for_layout(app, trial.layout(), use_remembered));
    let rights = |p: &String| permissions(p);
    let scene = DockScene::new(layout, &space, false, &rights).floated(current.floated());
    let unit = match (p.column, floating_window(layout, &panel)) {
        (true, Some(_)) => DragUnit::Window(panel.clone()),
        (true, None) => DragUnit::Column(panel.clone()),
        _ if p.group => DragUnit::Group(panel.clone()),
        _ => DragUnit::Panel(panel.clone()),
    };
    // Whether this floats the panel alone in a new window at its default height: no height is given or remembered. A
    // panel that was closed comes back at the height it had. A tab split off a floating window opens at the default
    // height whatever is remembered for it, which is the rect of the window it shared.
    let joins = extra.legacy.is_some();
    let one_panel = matches!(unit, DragUnit::Panel(_));
    let shown_with = floating_window(layout, &panel).map_or(0, |window| window.panels().count());
    let reopens = id == "window.panel.activate" && ws.hidden().iter().any(|(hidden, _)| hidden == &panel);
    let floats_new = remembered.is_none() && !reopens && floating_window(ws.layout(), &panel).is_none();
    // Only this command gives a window a height or a top.
    let sizes = id == "window.panel.float";
    let (height_given, top_given) = (sizes && p.height.is_some(), sizes && p.y.is_some());
    let grows = MEASURED_FLOATS.contains(&panel.as_str())
        && !height_given
        && match id {
            "window.panel.activate" => floats_new && shown_with == 1,
            "window.panel.float" => !joins && ((one_panel && shown_with > 1) || (floats_new && (one_panel || shown_with == 1))),
            _ => false,
        };
    let dock_error = |e: craft::behavior::dock::DockError| e.to_string();
    let mut more = match (id, &extra.legacy) {
        ("window.panel.float" | "window.panel.dock", Some(legacy)) => legacy.actions(layout, &panel, p.group)?,
        (_, Some(_)) => return Err("onto, above, below, icon and a column place belong to window.panel.float and window.panel.dock".into()),
        // Showing it was the whole command.
        ("window.panel.activate", _) if !shown => Vec::new(),
        ("window.panel.activate", _) => vec![Action::activate(panel.clone())],
        ("window.panel.close", _) => {
            // The panel can be shown again before the pass ends, by a command that leaves the focus alone.
            app.addon_panels.options_focus.take_if(|request| request.is_for(&panel));
            vec![Action::close(panel.clone())]
        }
        ("window.panel.minimize", _) => {
            vec![Action::set_minimized(panel.clone(), p.minimized.unwrap_or(!group_minimized(layout, &panel)))]
        }
        ("window.panel.move", _) => {
            let anchor = p.anchor.clone().ok_or("anchor is required")?;
            moved_to(&scene, &unit, anchor, &p)?
        }
        ("window.panel.float", _) => float_actions(app.ui_ctx.as_ref(), &scene, layout, &space, &unit, &p, (remembered, native))?,
        ("window.panel.dock", _) => match (extra.side, p.anchor.clone()) {
            (Some(_), Some(_)) => return Err("give anchor or side, not both".into()),
            (Some(edge), None) => move_actions(&scene, &unit, DockTo::Dock(edge)).map_err(dock_error)?,
            (None, Some(anchor)) => moved_to(&scene, &unit, anchor, &p)?,
            (None, None) if p.zone.is_some() => {
                return Err("zone needs an anchor: dock beside a panel with anchor, or in a new dock column with side (Start or End)".into());
            }
            // Showing it was the whole command.
            (None, None) if !shown => Vec::new(),
            (None, None) => {
                let docked =
                    if p.group { move_actions(&scene, &unit, DockTo::Docked) } else { command_actions(&scene, DockCommands::DockPanel, &panel) };
                match docked {
                    // A floating rail that was never docked: no group takes it as a tab.
                    Err(_) if is_rail(&panel) => vec![Action::move_panel(panel.clone(), rail_column(layout))],
                    docked => docked.map_err(dock_error)?,
                }
            }
        },
        _ => return Err(format!("unknown docking command `{id}`")),
    };
    if let Some(minimized) = extra.minimized {
        more.push(Action::set_minimized(panel.clone(), minimized));
    }
    actions.extend(more);
    let height = floating_size(&panel).y.min(space.area.height());
    let growth = grows.then(|| FloatGrowth { panel: panel.clone(), height, keeps_top: top_given, more: None });
    let growing = app.dock_rt.float_growth.as_ref().is_some_and(|growth| growth.panel == panel);
    let reveal = (!matches!(id, "window.panel.close" | "window.panel.minimize")).then_some(panel);
    let value = run(app, actions, reveal)?;
    if grows || (growing && height_given) {
        app.dock_rt.float_growth = growth;
    } else if growing
        && top_given
        && let Some(growth) = &mut app.dock_rt.float_growth
    {
        growth.keeps_top = true;
    }
    Ok(value)
}

/// The actions that show `panel`, which is not in the layout: back where it was when it is hidden,
/// else beside the first of its [`ICON_PANEL_GROUPS`] row that is placed, else where the dock
/// opens a panel when the command `docks` it, else floating: at `remembered`, where it last floated, when given, else
/// a cascade step from the window floated last.
fn show_actions(ws: &Workspace<String>, space: &FloatSpace<String>, panel: &str, docks: bool, remembered: Option<egui::Rect>) -> Vec<Action<String>> {
    let id = panel.to_owned();
    let layout = ws.layout();
    if ws.hidden().iter().any(|(p, _)| p == panel) {
        let mut actions = dock_actions(ws, panel);
        actions.push(Action::activate(id));
        return actions;
    }
    let mate = ICON_PANEL_GROUPS
        .iter()
        .find(|row| row.contains(&panel))
        .and_then(|row| row.iter().find(|p| **p != panel && layout.contains(&(**p).to_owned())));
    match (mate, docks) {
        (Some(mate), _) => vec![Action::open_at(id, (*mate).to_owned(), DockPlacement::tab(None))],
        (None, true) => dock_actions(ws, panel),
        (None, false) => {
            let rect = remembered.unwrap_or_else(|| {
                let size = space.size_of(&DragUnit::Panel(id.clone()), None);
                let placed = space.place(size);
                cascaded_float_rect(layout, space, placed.size()).unwrap_or(placed)
            });
            vec![Action::float(id, rect)]
        }
    }
}

/// The actions that move `unit` beside `anchor`: at `placement` when the params give one, else
/// in the zone they name (a tab before `before` when they name none).
fn moved_to(scene: &DockScene<'_, String>, unit: &DragUnit<String>, anchor: String, p: &Params) -> Result<Vec<Action<String>>, String> {
    if let Some(placement) = &p.placement {
        return Ok(vec![unit_action(unit, Target::at(anchor, placement.clone()))]);
    }
    let side = match p.zone.as_deref().map(str::to_ascii_lowercase).as_deref() {
        None | Some("tab") => None,
        Some("center") => Some(DockSide::Center),
        Some("left") => Some(DockSide::Start),
        Some("right") => Some(DockSide::End),
        Some("top" | "above") => Some(DockSide::Top),
        Some("bottom" | "below") => Some(DockSide::Bottom),
        Some(other) => return Err(format!("zone is tab, center, left, right, top, bottom, above or below, not `{other}`")),
    };
    let to = match side {
        Some(side) => DockTo::beside(anchor, side),
        None => DockTo::tabs(anchor, p.before.clone()),
    };
    move_actions(scene, unit, to).map_err(|e| e.to_string())
}

/// The actions that float `unit`: where a drag of it would float it when the params give no
/// geometry, else at `x`, `y`, `width` and `height`, each defaulting to the rect of the window it
/// already floats alone in, or to where the float space puts it. A panel or group that fills its
/// floating window stays in place when no geometry is given. For native windows, `ctx` provides
/// the conversion from the OS placement to main-window points. A docked panel or group with a
/// `remembered` rect floats there on a request with no geometry, using any saved native placement.
/// In-app floats also fill omitted geometry from the remembered rect, which the caller fits at the size given
/// ([`remembered_float_rect_sized`]).
fn float_actions(
    ctx: Option<&egui::Context>,
    scene: &DockScene<'_, String>,
    layout: &Layout<String>,
    space: &FloatSpace<String>,
    unit: &DragUnit<String>,
    p: &Params,
    (remembered, native): (Option<egui::Rect>, Option<Placement>),
) -> Result<Vec<Action<String>>, String> {
    let panel = unit.lead();
    let geometry = [p.x, p.y, p.width, p.height];
    if geometry.iter().flatten().any(|v| !v.is_finite()) {
        return Err("x, y, width and height must be finite".into());
    }
    if [p.width, p.height].iter().flatten().any(|v| *v <= 0.0) {
        return Err("width and height must be positive".into());
    }
    let framework = match unit {
        DragUnit::Panel(_) => Some(DockCommands::FloatPanel),
        DragUnit::Group(_) => Some(DockCommands::FloatGroup),
        _ => None,
    };
    let window = floating_window(layout, panel);
    // A panel or group floated out of an icon column opens expanded; the dock floats a dragged icon collapsed.
    let expand = (framework.is_some() && window.is_none() && layout.opens_in_flyout(panel)).then(|| Action::set_iconic(panel.clone(), false));
    let whole = match unit {
        DragUnit::Panel(_) => window.is_some_and(|w| w.panels().count() == 1),
        DragUnit::Group(_) => window.is_some_and(|w| w.groups().len() == 1),
        _ => window.is_some(),
    };
    let remembered = remembered.filter(|_| framework.is_some() && window.is_none());
    if let Some(rect) = remembered.filter(|_| geometry.iter().all(Option::is_none)) {
        let float = match unit {
            DragUnit::Panel(_) => Action::float(panel.clone(), rect),
            _ => unit_action(unit, Target::float(rect)),
        };
        let native = native.map(|placement| Action::set_native(panel.clone(), Some(placement)));
        return Ok(std::iter::once(float).chain(native).chain(expand).collect());
    }
    if let Some(command) = framework.filter(|_| geometry.iter().all(Option::is_none)) {
        if whole {
            return Ok(expand.into_iter().collect());
        }
        let mut actions = command_actions(scene, command, panel).map_err(|e| e.to_string())?;
        actions.extend(expand);
        return Ok(actions);
    }
    let kept = window.filter(|_| whole).map(|w| shown_rect(ctx, w));
    let base = kept.or(remembered).unwrap_or_else(|| space.place(space.size_of(unit, None)));
    let min = egui::pos2(p.x.unwrap_or(base.min.x), p.y.unwrap_or(base.min.y));
    let rect = egui::Rect::from_min_size(min, egui::vec2(p.width.unwrap_or(base.width()), p.height.unwrap_or(base.height())));
    let float = match (kept, unit) {
        (Some(_), _) => Action::move_floating(panel.clone(), rect),
        (None, DragUnit::Panel(_)) => Action::float(panel.clone(), rect),
        (None, _) => unit_action(unit, Target::float(rect)),
    };
    let native = window.filter(|_| kept.is_some()).and_then(|w| native_moved(ctx, w, rect));
    Ok(std::iter::once(float).chain(native).chain(expand).collect())
}

/// The record of where the OS window of `window` (on `ctx`) is, moved to `rect` in the main window's points: an open OS
/// window stays where the dock recorded it, so a command that moves the window moves the record with it.
fn native_moved(ctx: Option<&egui::Context>, window: &Floating<String>, rect: egui::Rect) -> Option<Action<String>> {
    let mut native = window.native.clone()?;
    let main = craft::ui::runtime::windows::WindowHost::of(ctx?).facts(egui::ViewportId::ROOT)?;
    let at = rect.min + main.inner.min.to_vec2();
    native.normal.pos = at.into();
    native.normal.size = rect.size().into();
    native.position_px = Some([(at.x * native.scale).round() as i32, (at.y * native.scale).round() as i32]);
    Some(Action::set_native(window.panels().next()?.clone(), Some(native)))
}

/// Where floating `window` is, in the main window's points: where the OS put its own window when it has one (on `ctx`),
/// else its rect in the main window.
fn shown_rect(ctx: Option<&egui::Context>, window: &Floating<String>) -> egui::Rect {
    window.native.as_ref().and_then(|native| native_rect_in_app(ctx, native)).unwrap_or(window.rect)
}

/// Converts a known native placement to main-window points.
fn native_rect_in_app(ctx: Option<&egui::Context>, native: &Placement) -> Option<egui::Rect> {
    let rect = egui::Rect::from_min_size(native.position()?.into(), native.normal.size.into());
    craft::ui::docking::native::in_app(ctx?, rect)
}

/// Applies `actions` ([`apply`]) and brings `reveal`, the panel the command showed, into view ([`reveal_now`]). A closed
/// panel that the actions open in a dock pass is in the layout only after the pass, and comes into view then.
pub(crate) fn run(app: &mut VectorcraftApp, actions: Vec<Action<String>>, reveal: Option<String>) -> Result<Value, String> {
    let ctx = app.ui_ctx.clone();
    let changes = !actions.is_empty();
    let closed = apply(app, ctx.as_ref(), actions)?;
    if let Some(panel) = reveal {
        if layout_of(&app.ui).contains(&panel) {
            reveal_now(app, panel);
        } else if changes {
            app.dock_rt.reveal = Some(panel);
        }
    }
    Ok(result(app, closed))
}

/// Brings `panel` into view when the layout holds it: the panels show when Tab or Shift+Tab hides its place
/// ([`show_panels_for`]), and its flyout opens or its floating window comes forward. An open flyout that can lie over it
/// closes, at once where the layout tells ([`flyout_covers`]) and otherwise once the dock has drawn both
/// ([`close_flyout_over_panel`]).
fn reveal_now(app: &mut VectorcraftApp, panel: String) {
    if !layout_of(&app.ui).contains(&panel) {
        return;
    }
    app.dock_rt.reveal = None;
    app.dock_rt.beside_flyout = None;
    show_panels_for(app, &panel);
    if layout_of(&app.ui).opens_in_flyout(&panel) {
        app.ui.open_panel = Some(panel);
    } else {
        // An open flyout is a popup layer of the main window. It covers a floating window there and hides a palette
        // window that it overlaps (a built-in workspace opens its panel's flyout), so it closes.
        if flyout_covers(app, &panel) {
            app.ui.open_panel = None;
        }
        app.dock_rt.beside_flyout = app.ui.open_panel.clone().map(|flyout| BesideFlyout { panel: panel.clone(), flyout });
        app.dock_rt.raise = Some(panel);
    }
    // The next pass draws the flyout and raises the window.
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
}

/// A docking command's answer: the layout, the panels it closed and the floating panels.
fn result(app: &VectorcraftApp, closed: Vec<String>) -> Value {
    let layout = layout_of(&app.ui);
    let floating: Vec<&String> = layout.floating.iter().flat_map(|w| w.panels()).collect();
    json!({"layout": layout, "closed": closed, "floating": floating})
}

/// Builds the command float space for the current layout.
fn command_space(app: &VectorcraftApp) -> FloatSpace<String> {
    command_space_for_layout(app, layout_of(&app.ui), true)
}

/// Places command-driven floats in the last drawn dock area or [`HEADLESS_AREA`]. When `use_remembered` is set,
/// docked or closed panels use their remembered sizes. Other Window-menu panels use their [`floating_size`],
/// and tool rails use the theme's float size.
fn command_space_for_layout(app: &VectorcraftApp, layout: &Layout<String>, use_remembered: bool) -> FloatSpace<String> {
    let sizes = match &app.ui_ctx {
        Some(ctx) => DockSizes::of(ctx),
        None => DockSizes::of(&egui::Context::default()),
    };
    let mut space = FloatSpace::new(float_area(app), &sizes);
    if let Some(cached) = &app.dock_rt.space {
        space.inset = cached.inset;
        space.chrome = cached.chrome;
        space.default_size = cached.default_size;
        space = space.with_side_edge_zones(cached.side_edge_zones());
    }
    // The space takes the first size given for a panel, so the remembered sizes go first.
    let (area, os_windows) = (space.area, float_host(app));
    let space = app
        .ui
        .float_rects
        .keys()
        .filter(|panel| use_remembered && floating_window(layout, panel).is_none())
        .filter_map(|panel| remembered_float_rect(&app.ui, panel, area, os_windows).map(|rect| (panel.clone(), rect.size())))
        .fold(space, |space, (panel, size)| space.with_panel_size(panel, size));
    crate::state::all_panels().fold(space, |space, (id, _)| space.with_panel_size(id.to_owned(), floating_size(id)))
}

/// The size a Window-menu panel opens at when a command floats it.
pub(crate) fn floating_size(panel: &str) -> egui::Vec2 {
    match panel {
        "properties" | "layers" | "libraries" => egui::vec2(300.0, 420.0),
        // Tall enough to show its Corners and Shared Edges sections, last in it, which the Corner
        // Tool's and Shared Edge Merge Tool's menu items open.
        crate::addons::pathtools::ID => egui::vec2(260.0, 660.0),
        // Tall enough to show every control above its Advanced section, and that section's heading, in English. Its window
        // grows where they need more ([`MEASURED_FLOATS`]).
        "imageTrace" => egui::vec2(260.0, 460.0),
        // Tall enough to show the CMYK sliders and the room of a full list of Recent Colors.
        "color" => egui::vec2(260.0, 440.0),
        // Wide enough for two fields beside each other, and for the size buttons of Glyphs beside its slider.
        "character" | "transform" | "glyphs" => egui::vec2(300.0, 360.0),
        // Wide enough for its three buttons on one line in English.
        "colorEffects" => egui::vec2(280.0, 360.0),
        crate::addons::packaging::preview::ID => egui::vec2(520.0, 440.0),
        // Tall enough to show its asset list and, in the lower half it gives them, the export settings of a 3D asset
        // above the Export button. A shorter dock area caps the window at its height.
        crate::panels::asset_export::ID => egui::vec2(320.0, 600.0),
        // Wide enough for the Lighting page's sliders to stand on their labels' lines, and tall enough to show an extruded
        // object's Object page, whose longer sliders sit under their labels at this width, down to the Export 3D Object
        // button. A shorter dock area caps the window at its height, and the panel scrolls.
        crate::panels::three_d::ID => egui::vec2(310.0, 900.0),
        _ => egui::vec2(260.0, 360.0),
    }
}

/// The height of `panel`'s window while it floats, else the height [`place_floating`] gives a new one.
pub(crate) fn floating_height(app: &VectorcraftApp, panel: &str) -> f32 {
    match floating_window(layout_of(&app.ui), panel) {
        Some(window) => window.rect.height(),
        None => command_space(app).size_of(&DragUnit::Panel(panel.to_owned()), None).y,
    }
}

/// Float `panel` (open or not) as a window of its own with its top-left corner at `pos`, `width`
/// wide (the float space's width when `width` is not positive) and [`floating_height`] high: the
/// Tabs panel over the text it sets, a new toolbar. A panel alone in its window moves there. A
/// panel whose spec lays its content in a grid keeps whole grid steps; the dock sizes its window.
pub(crate) fn place_floating(app: &mut VectorcraftApp, panel: &str, pos: egui::Pos2, width: f32) -> Result<(), String> {
    let id = panel_id(panel).ok_or("unknown panel")?;
    if !(pos.x.is_finite() && pos.y.is_finite() && width.is_finite()) {
        return Err("panel position must be finite".into());
    }
    let width = if width > 0.0 { width } else { command_space(app).size_of(&DragUnit::Panel(id.clone()), None).x };
    let rect = egui::Rect::from_min_size(pos, egui::vec2(width, floating_height(app, &id)));
    let layout = layout_of(&app.ui);
    let mut actions = Vec::new();
    // A hidden panel goes back to its place first, so Dock Panel returns it there; any other panel floats without joining a
    // docked group, which would change that group's front tab.
    if !layout.contains(&id) && app.ui.dock_workspace.hidden().iter().any(|(p, _)| p == &id) {
        actions.push(Action::open(id.clone(), None));
    }
    // A rail's window is a stepped column, which the dock fits to the rail's grid; it keeps the steps it had.
    let steps = is_rail(&id).then(|| column_of(layout, &id).and_then(|(_, column)| column.steps).unwrap_or(1));
    let ctx = app.ui_ctx.clone();
    match floating_window(layout, &id) {
        // An open OS window moves with its window: the dock keeps it where its record says.
        Some(window) if window.panels().count() == 1 => {
            actions.push(Action::move_floating(id.clone(), rect));
            actions.extend(native_moved(ctx.as_ref(), window, rect));
        }
        _ => actions.push(Action::float(id.clone(), rect)),
    }
    if let Some(steps) = steps {
        actions.push(Action::set_column_steps(id, steps));
    }
    apply(app, ctx.as_ref(), actions).map(drop)
}

/// What the dock reads of the app's panels besides their fixed names and icons: the language the
/// names are in, the names of the toolbars made with New Toolbar, the titles of the library
/// panels in the layout, the grids of its tool rails and how far the Color panel grows. Plain data,
/// edited only when one of them changes ([`refresh_specs`]), so the dock reads no spec in a pass
/// where none changed.
#[derive(Clone, Debug, Default, PartialEq, PlainData)]
pub(crate) struct Specs {
    /// The UI language's code.
    lang: &'static str,
    /// Each toolbar made with New Toolbar: its id and name.
    toolbars: Vec<(u32, String)>,
    /// Each library or plug-in panel of the layout: its id and tab text.
    libraries: Vec<(String, String)>,
    /// Each tool rail of the layout: its id and the grid its column steps in ([`crate::toolbar::dock_grid`]).
    #[plain_data(assume = "a dock grid is plain numbers")]
    grids: Vec<(String, DockGrid)>,
    /// How much taller than its rows the Color panel's flyout may be made under the theme: what its spectrum grows by.
    color_growth: f32,
    /// The Swatch Strip's least `[width, height]` under the theme ([`crate::panels::swatch_strip::least_size`]).
    strip_least: [f32; 2],
    /// The widest minimum of the panels that share the Swatch Strip's floating window, 0 where there are none and while
    /// the window is collapsed to icons: a flyout shows one group.
    strip_beside: f32,
    /// The panels of the Swatch Strip's group, the strip included, while its column is collapsed to icons: their flyout
    /// may have kept the width of a slim strip.
    strip_flyout: Vec<String>,
    /// Each panel that does not float now and has a [`remembered_float_rect`]: its id and the `[width, height]` it
    /// floats at when undocked. During a drag, each panel with a usable saved rect: the dock caps the size of a drop to
    /// its area.
    float_sizes: Vec<(String, [f32; 2])>,
}

impl Specs {
    /// The specs as the app shows them now, without what the theme sets ([`refresh_specs`]). `dragging` is whether a
    /// dock tab or group is being dragged or dropped in this pass.
    fn of(app: &VectorcraftApp, dragging: bool) -> Specs {
        let libraries = layout_of(&app.ui)
            .panels()
            .into_iter()
            .filter_map(|panel| {
                crate::panels::library_panel::tab_label(app, panel)
                    .or_else(|| crate::panels::plugin_panel::tab_label(panel))
                    .map(|label| (panel.clone(), label))
            })
            .collect();
        let grids = layout_of(&app.ui)
            .panels()
            .into_iter()
            .filter_map(|panel| rail_owner(&app.ui, panel).map(|owner| (panel.clone(), crate::toolbar::dock_grid(app, &owner))))
            .collect();
        let layout = layout_of(&app.ui);
        let float_sizes = app
            .ui
            .float_rects
            .iter()
            .filter(|(panel, _)| floating_window(layout, panel).is_none())
            .filter_map(|(panel, saved)| {
                let rect = if dragging { saved.rect() } else { refloat_rect(app, panel) }?;
                Some((panel.clone(), [rect.width(), rect.height()]))
            })
            .collect();
        let strip = crate::panels::swatch_strip::ID;
        let strip_beside = floating_window(layout, strip)
            .filter(|window| !window.column.iconic)
            .map_or(0.0, |window| window.panels().filter(|panel| *panel != strip).fold(0.0, |widest: f32, panel| widest.max(least_width(panel))));
        let strip_id = strip.to_owned();
        let strip_group = layout.place(&strip_id).filter(|_| layout.opens_in_flyout(&strip_id)).and_then(|place| layout.group(&place));
        let strip_flyout = strip_group.map(|group| group.panels.clone()).unwrap_or_default();
        Specs {
            lang: crate::i18n::current().code(),
            toolbars: app.ui.custom_toolbars.iter().map(|bar| (bar.id, bar.name.clone())).collect(),
            libraries,
            grids,
            color_growth: 0.0,
            strip_least: [0.0; 2],
            strip_beside,
            strip_flyout,
            float_sizes,
        }
    }

    /// The tab text of `panel`.
    fn label(&self, panel: &str) -> String {
        if panel == CANVAS {
            return tl!("Canvas").to_string();
        }
        match rail_owner_among(self.toolbars.iter().map(|(id, _)| *id), panel) {
            Some(owner) => {
                owner.name(&|id| self.toolbars.iter().find(|(bar, _)| *bar == id).map(|(_, name)| name.clone())).unwrap_or_else(|| panel.to_owned())
            }
            None => self
                .libraries
                .iter()
                .find(|(library, _)| library == panel)
                .map(|(_, label)| label.clone())
                .or_else(|| crate::state::all_panels().find(|p| p.0 == panel).map(|p| tl!(p.1).to_string()))
                .unwrap_or_else(|| panel.to_owned()),
        }
    }
}

/// The minimum width of a panel other than the Swatch Strip.
fn least_width(panel: &str) -> f32 {
    if panel == "appearance" { APPEARANCE_MIN_WIDTH } else { PANEL_MIN_WIDTH }
}

impl PanelSpecs<String> for Specs {
    fn spec(&self, panel: &String) -> PanelSpec {
        let spec = PanelSpec::new(self.label(panel));
        if panel == CANVAS {
            return spec.canvas();
        }
        // A toolbar's column is as wide as its grid's steps; other panels use their minimum width, and a
        // list panel at least LIST_PANEL_MIN_HEIGHT tall.
        let browser = panel == "glyphs" || panel == crate::panels::FONTS_ID;
        let height = if browser {
            GLYPHS_MIN_HEIGHT
        } else if LIST_PANELS.contains(&panel.as_str()) {
            LIST_PANEL_MIN_HEIGHT
        } else if panel == crate::panels::swatch_strip::ID {
            self.strip_least[1]
        } else {
            0.0
        };
        // A dock column takes the widest minimum of its panels, a floating window that of its first panel.
        let width = if panel == crate::panels::swatch_strip::ID { self.strip_least[0].max(self.strip_beside) } else { least_width(panel) };
        let spec = match self.grids.iter().find(|(rail, _)| rail == panel) {
            Some((_, grid)) => spec.grid(*grid),
            None => spec.limits(SizeLimits::at_least(egui::vec2(width, height))),
        };
        let spec =
            if browser { spec.heights(DockHeights::new(GLYPHS_DEFAULT_HEIGHT).compact(GLYPHS_MIN_HEIGHT).fill(GLYPHS_DEFAULT_HEIGHT)) } else { spec };
        // The Fonts panel pads its own parts and draws its rules to the group's edges. A framed panel's frame pads its
        // body and its footer.
        let pads_itself =
            panel == crate::panels::FONTS_ID || FRAMED_PANELS.contains(&panel.as_str()) || crate::panels::library_panel::parse(panel).is_some();
        let spec = if pads_itself { spec.body_pad(Pad::None) } else { spec };
        let spec = if panel == "color" { spec.flyout_growth(self.color_growth) } else { spec };
        // A flyout holds the shown panel's minimum width only when that panel asks for a flyout width.
        let spec = if self.strip_flyout.contains(panel) { spec.flyout_width(width) } else { spec };
        let spec = match self.float_sizes.iter().find(|(floated, _)| floated == panel) {
            Some((_, [width, height])) => spec.float_size(egui::vec2(*width, *height)),
            None => spec,
        };
        let icon = crate::state::rail_panel(panel)
            .map(|p| p.2)
            .or_else(|| crate::panels::library_panel::parse(panel).map(|_| "library"))
            .or_else(|| crate::panels::plugin_panel::parse(panel).map(|_| "layout-grid"));
        match icon {
            Some(icon) => spec.icon(IconSpec::svg(IconId::new(icon))),
            None => spec,
        }
    }

    fn permissions(&self, panel: &String) -> Permissions {
        permissions(panel)
    }
}

/// Whether a dock tab or group is being dragged. The session outlasts the release: the dock takes the drop in the pass
/// after it.
fn dock_drag(ctx: &egui::Context) -> bool {
    drag::active::<PanelDrag>(ctx).is_some() || drag::active::<GroupDrag<String>>(ctx).is_some()
}

/// Brings the dock's spec model and rail set up to date: each edited, which moves its revision,
/// only when it changed. `dragging` is as for [`Specs::of`].
fn refresh_specs(app: &mut VectorcraftApp, ui: &egui::Ui, dragging: bool) {
    let env = Env::of(ui);
    let color_growth = ColorPanel::growth(env.tokens.tokens());
    let strip_least = crate::panels::swatch_strip::least_size(&StyleCx::of_env(ui.ctx(), &env)).into();
    let now = Specs { color_growth, strip_least, ..Specs::of(app, dragging) };
    if *app.dock_rt.specs != now {
        app.dock_rt.specs.edit(|specs| *specs = now);
    }
    let rails: BTreeSet<PanelKey> = layout_of(&app.ui).panels().into_iter().filter(|p| is_rail(p)).map(PanelKey::of).collect();
    if *app.dock_rt.rails != rails {
        app.dock_rt.rails.edit(|kept| *kept = rails);
    }
}

/// The app's panels as the dock shows them: their bodies, and the canvas and tool rails it hands
/// back to the app to draw.
pub(crate) struct Panels<'a> {
    /// The app whose panels these are.
    app: &'a mut VectorcraftApp,
    /// The context of the window the dock shows in.
    ctx: egui::Context,
}

impl Panels<'_> {
    /// The version of what `panel` shows, as [`DockPanels::content`] gives it.
    fn version(&self, panel: &str) -> Option<u64> {
        let app = &*self.app;
        // A docked panel has a version: not the canvas, and not a panel in a floating window, whose body takes the keys
        // its own window's pass leaves, in every pass.
        if floating_window(layout_of(&app.ui), panel).is_some() {
            return None;
        }
        let (_, column) = column_of(layout_of(&app.ui), panel)?;
        let flyout_open = app.ui.open_panel.is_some();
        // A flyout's body records the overlay layer it draws in, in every pass: an icon column runs in every pass while
        // it holds the open flyout. A closed one shows each panel's icon from its spec, which the dock keys itself, and
        // no body; input at it reaches it and runs it.
        if column.iconic {
            let holds_flyout = app.ui.open_panel.as_ref().is_some_and(|open| column.panels().any(|held| held == open));
            return Some(if holds_flyout { crate::dock::every_pass(&self.ctx) } else { 0 });
        }
        // A panel that stopped after an error shows the error and its Try Again button.
        if app.caught.stopped(panel) {
            return Some(crate::dock::every_pass(&self.ctx));
        }
        // A tool rail has a version of its own.
        let rail = match rail_owner(&app.ui, panel) {
            Some(owner) => Some(crate::toolbar::rail_version(app, &self.ctx, &owner)?),
            None => None,
        };
        // While a flyout is open or the user is at the dock, the expanded columns run in every pass and stay keyed, so
        // what they hold keeps its place and size. A tool rail replays while a popup opened away from it is open.
        if rail.is_some() || crate::dock::is_memoized(panel) {
            let engaged = dock_engaged(app, &self.ctx);
            let popup_elsewhere = rail.is_some() && engaged.any() && popup_away_from_rail(app, &self.ctx, panel, engaged);
            if flyout_open || (engaged.any() && !popup_elsewhere) {
                return Some(crate::dock::every_pass(&self.ctx));
            }
        }
        if rail.is_some() {
            return rail;
        }
        // An expanded column's panel has a version only where its body is memoized.
        crate::dock::is_memoized(panel).then(|| crate::dock::body_version(app, &self.ctx, panel))
    }
}

/// Whether the user is at the dock in this pass or was in the last one ([`Engaged::any`]): a press that began outside the
/// canvas is held or ends in this pass, a widget outside the canvas has the keyboard focus, or a popup or a modal layer
/// is open. The columns then run in every pass, as a version holds through what their own replay does not follow (a scrub
/// that ends a pass after its release, a list a column opened, the focus coming back to a control); a tool rail replays
/// while that is a popup opened away from it ([`popup_away_from_rail`]). A pointer over the dock with no press does not
/// count: a move there reaches the column, which runs. The focus of the Type tool's editor does not count either, also
/// while the caret is outside the canvas view. Without a canvas laid out, the dock counts as engaged.
fn dock_engaged(app: &VectorcraftApp, ctx: &egui::Context) -> Engaged {
    use craft::ui::runtime::overlay::{self, OpenFilter, Rank};
    let pass = ctx.cumulative_pass_nr();
    let id = egui::Id::unique(("vectorcraft-dock-engaged", ctx.viewport_id()));
    let kept = ctx.data(|data| data.get_temp::<Engaged>(id));
    if let Some(kept) = kept
        && kept.pass == pass
    {
        return kept;
    }
    let canvas = app.canvas_view().map(|view| view.rect);
    let outside = |pos: egui::Pos2| canvas.is_none_or(|canvas| !canvas.contains(pos));
    let (press, press_outside, pressing) = ctx.input(|input| {
        let pointer = &input.pointer;
        let (press, press_outside) = match pointer.press_origin().filter(|_| pointer.any_pressed()) {
            Some(origin) => (Some(origin), outside(origin)),
            None => kept.map_or((None, false), |kept| (kept.press, kept.press_outside)),
        };
        (press, press_outside, pointer.any_down() || pointer.any_pressed() || pointer.any_released())
    });
    // The Type tool's editor is at the caret, which can be outside the canvas view. A focused widget the last pass did
    // not show has no rect to place it by, and counts.
    let typing = app.canvas.type_editor.is_some_and(|editor| craft::ui::runtime::focus::has(ctx, editor));
    let focused =
        !typing && ctx.memory(|memory| memory.focused()).is_some_and(|focused| ctx.read_response(focused).is_none_or(|r| outside(r.rect.center())));
    let popup = overlay::top(ctx).and_then(|layer| overlay::entry(ctx, layer)).is_some_and(|entry| entry.rank == Rank::Popup)
        || overlay::any_open(ctx, OpenFilter::AnyModal);
    let now = canvas.is_none() || (pressing && press_outside) || focused || popup;
    let last = kept.filter(|kept| kept.pass + 1 == pass);
    let before = last.is_some_and(|last| last.now);
    let press = press.filter(|_| pressing || last.is_some_and(|last| last.pressing));
    let engaged = Engaged { pass, now, before, pressing, press, press_outside };
    ctx.data_mut(|data| data.insert_temp(id, engaged));
    engaged
}

/// What [`dock_engaged`] found in one pass, kept for the passes after it.
#[derive(Clone, Copy, Default)]
struct Engaged {
    pass: u64,
    /// The dock is engaged in this pass.
    now: bool,
    /// The dock was engaged in the pass before.
    before: bool,
    /// A press is held or ends in this pass.
    pressing: bool,
    /// Where the press held in this pass or the one before began.
    press: Option<egui::Pos2>,
    /// The last press began outside the canvas.
    press_outside: bool,
}

impl Engaged {
    /// Whether the user is at the dock in this pass or was in the last one.
    fn any(self) -> bool {
        self.now || self.before
    }
}

/// Whether the user is at a popup that the docked tool rail `rail` did not open, as the font menu of the Properties
/// panel: a popup is open, no modal layer is, every open popup hangs from a place outside the rail's column, and neither
/// a press held in this pass or the one before nor the keyboard focus is in that column. A focused widget the last pass
/// did not show has no rect to place it by, and counts as in the column.
fn popup_away_from_rail(app: &VectorcraftApp, ctx: &egui::Context, rail: &str, engaged: Engaged) -> bool {
    use craft::ui::runtime::overlay::{self, OpenFilter};
    let Some(column) = column_rect(app, rail) else { return false };
    let popups = overlay::open_popups(ctx);
    !popups.is_empty()
        && !overlay::any_open(ctx, OpenFilter::AnyModal)
        && popups.iter().all(|(_, opener, _)| !opener.intersects(column))
        && engaged.press.is_none_or(|press| !column.contains(press))
        && ctx.memory(|memory| memory.focused()).is_none_or(|focused| ctx.read_response(focused).is_some_and(|r| !r.rect.intersects(column)))
}

/// The display-size button in the header of `panel`'s group: whether it is enabled and its tooltip's text.
pub(crate) fn size_button(app: &VectorcraftApp, panel: &str) -> Option<(bool, &'static str)> {
    sizes::button_state(app, panel)
}

impl DockPanels<String> for Panels<'_> {
    /// The version of what `panel` shows ([`Panels::version`]). A column whose shown panels all have one replays while
    /// none of them changes and no input reaches it. It is read afresh each time the dock asks: a body that ran earlier
    /// in the pass can change what a later column shows.
    fn content(&self, panel: &String) -> Option<u64> {
        self.version(panel)
    }

    fn body(&mut self, panel: &String, ui: &mut egui::Ui, _cx: &mut BodyCx<'_>) {
        if let Some(layer) = craft::ui::runtime::overlay::drawing_parent(ui.ctx())
            && !self.app.dock_rt.drawing_layers.contains(&layer)
        {
            self.app.dock_rt.drawing_layers.push(layer);
        }
        // Before the body, which can take the press or the Escape.
        crate::color_fields::follow_window(self.app, ui.ctx());
        crate::caught::dock_part(self.app, ui, panel, |app, ui| crate::dock::panel_body(app, ui, panel));
        // A floating panel's OS window runs a pass of its own, whose leftover keys the main window's pass never sees.
        if ui.ctx().viewport_id() != egui::ViewportId::ROOT {
            crate::shortcuts::palette_window_keys(self.app, ui.ctx());
        }
    }

    fn group_view(&mut self, panels: &[String], _active: usize, ui: &mut egui::Ui, at: GroupAt, cx: &mut BodyCx<'_>) -> Option<f32> {
        if panels.iter().any(|p| p == CANVAS) {
            return Some(match at {
                GroupAt::Measure(_) => 0.0,
                GroupAt::Show(rect) => {
                    crate::caught::dock_part(self.app, ui, CANVAS, VectorcraftApp::canvas_area);
                    rect.height()
                }
            });
        }
        // A rail shares its column with nothing, so its group is the rail alone. Its view draws
        // the Edit Toolbar drawer while the drawer targets it.
        let owner = panels.iter().find_map(|p| rail_owner(&self.app.ui, p))?;
        // A floating toolbar draws during size measurement and again in its own window. Only the
        // real run may consume keys; measuring leaves the same Escape ready for the real run.
        let native =
            matches!(at, GroupAt::Show(_)) && ui.ctx().viewport_id() != egui::ViewportId::ROOT && !craft::ui::runtime::measure::active(ui.ctx());
        if native {
            crate::shortcuts::leave_to_labels(self.app, ui.ctx());
            crate::panels::layers::end_on_press(self.app, ui.ctx());
        }
        let height = crate::caught::rail_part(self.app, ui, &owner.panel(), at, |app, ui| crate::toolbar::rail_view(app, ui, owner, at, cx));
        if native {
            crate::shortcuts::escape(self.app, ui.ctx());
        }
        Some(height)
    }

    /// The display-size button sits after the tabs. The header keeps one control's width for it whichever panel of the
    /// group is in front, so the tabs do not move over when only some of the panels have sizes, and the tab strip has
    /// the rest of the line, where a drag moves the group.
    fn header_place(&self, panels: &[String], _active: usize) -> HeaderPlace {
        if panels.iter().any(|panel| sizes::has_sizes(panel)) { HeaderPlace::end_capped(0.0) } else { HeaderPlace::Start }
    }

    fn group_header(&mut self, panels: &[String], active: usize, ui: &mut egui::Ui, _cx: &mut BodyCx<'_>) {
        #[cfg(test)]
        tests::count_group_header();
        let Some(panel) = panels.get(active) else { return };
        let Some((enabled, tooltip)) = sizes::button(self.app, panel) else { return };
        IconButton::command(IconId::new("dc-cycle-sizes"), CommandRef::with_params("window.panel.cycleOptions", json!({"panel": panel})))
            .label(tl!("Cycle Display Sizes"))
            .enabled(enabled)
            .tooltip(tooltip)
            .show(ui);
    }

    fn panel_rows(&mut self, panel: &String) -> Vec<PanelRow> {
        #[cfg(test)]
        tests::count_panel_rows();
        // A toolbar docks and floats by dragging: its menu has only the dock's own rows.
        if matches!(rail_owner(&self.app.ui, panel), Some(Owner::Toolbar(_))) {
            return Vec::new();
        }
        crate::panels::panel_rows(self.app, panel)
    }
}

/// The OS window the floating window holding `panel` showed in last pass.
pub(crate) fn window_viewport(app: &VectorcraftApp, panel: &str) -> Option<egui::ViewportId> {
    let first = floating_window(layout_of(&app.ui), panel)?.panels().next()?;
    app.dock_rt.windows.iter().find(|(p, _)| p == first).map(|(_, viewport)| *viewport)
}

/// Can the floating window draw under the main window's shell? Shift+Tab keeps floating tool rails.
/// A changed screen mode or queued chrome toggle needs a shell pass before its visibility can be read.
pub(crate) fn floating_window_shown(app: &VectorcraftApp, panel: &str) -> Option<bool> {
    let Some(window) = floating_window(layout_of(&app.ui), panel) else { return Some(false) };
    // Home hides the floating Tools palette without closing its saved layout entry. A
    // floating group can share that viewport with other panels, which remain visible.
    if home_hides_floating_tools(app) && window.panels().any(|window_panel| window_panel == "tools") {
        let shift_tab_hides_panels = app.dock_rt.shell.as_ref().is_some_and(|shell| shell.panels_hidden());
        let visible_sibling = window.panels().any(|window_panel| window_panel != "tools" && (!shift_tab_hides_panels || is_rail(window_panel)));
        if !visible_sibling {
            return Some(false);
        }
    }
    if app.dock_rt.visibility_pending || app.dock_rt.floating_visible.is_some_and(|(mode, _)| mode != app.ui.screen_mode) {
        return None;
    }
    let chrome = chrome(app);
    Some(
        app.ui.screen_mode < 3
            && app.dock_rt.floating_visible.is_none_or(|(_, visible)| visible)
            && !chrome.hidden
            && !chrome.chrome_hidden
            && (!chrome.panels_hidden || window.panels().any(|panel| is_rail(panel))),
    )
}

/// Whether another OS window lies in front of the running one at `pos`, a point of the running window: a floating
/// panel's, or a window with a document that came to the front after this one. A hidden or minimized window lies in
/// front of nothing, and a running window that is minimized shows nowhere, so every point of it counts as covered.
/// Where the platform tells no window position, none does.
pub(crate) fn os_window_at(app: &VectorcraftApp, ctx: &egui::Context, pos: egui::Pos2) -> bool {
    if app.dock_rt.windows.is_empty() && app.ui.floating.is_empty() {
        return false;
    }
    // A dialog takes the pointer from the canvas. It hides the palette windows a few passes after it opens (on Windows
    // they can stay behind it), and `WindowHost::covered_at` counts the shown ones: while a dialog is open, none counts.
    if app.any_dialog_open() {
        return false;
    }
    WindowHost::of(ctx).covered_at(ctx.viewport_id(), pos)
}

/// The floating window holding `panel` takes over the held primary press on the next pass, with the
/// pointer at `grab` inside it: a panel floated out of a tool rail mid-drag follows the pointer and
/// docks where the release lands.
pub(crate) fn continue_move(app: &mut VectorcraftApp, panel: &str, grab: egui::Vec2) {
    app.dock_rt.hand_over = Some((panel.to_owned(), grab));
}

/// Takes the panel whose floating window a command asked to bring forward ([`reveal_now`]), in the first pass that shows
/// the window. The request waits while a full screen mode hides the window, and while a bar that is drawn before the dock
/// has asked for the hidden panels, which the next pass shows. The shell can draw the dock several times in one frame, as
/// when the bars come back, and only the last drawing counts, so each drawing of the frame numbered `frame` gets the panel.
fn take_raise(app: &mut VectorcraftApp, shell: Option<&ShellCx>, frame: u64) -> Option<String> {
    let in_view = |panel: &String| app.ui.screen_mode < 3 && shell.is_none_or(|shell| place_shown(layout_of(&app.ui), shell, panel));
    if app.dock_rt.raise.as_ref().is_some_and(in_view) {
        app.dock_rt.raising = app.dock_rt.raise.take().map(|panel| (frame, panel));
    }
    app.dock_rt.raising.as_ref().filter(|(taken, _)| *taken == frame).map(|(_, panel)| panel.clone())
}

/// Takes the panel whose floating window takes over the held press ([`continue_move`]), with the point of the window that
/// the pointer holds. Each drawing of the frame numbered `frame` gets them, as [`take_raise`] does for the panel to bring
/// forward. A window that holds the press already takes nothing more.
fn take_hand_over(runtime: &mut Runtime, frame: u64) -> Option<(String, egui::Vec2)> {
    if let Some((panel, grab)) = runtime.hand_over.take() {
        runtime.handing = Some((frame, panel, grab));
    }
    runtime.handing.as_ref().filter(|(taken, _, _)| *taken == frame).map(|(_, panel, grab)| (panel.clone(), *grab))
}

/// Draw the canvas, the tool rails and the panels below the bars, and apply what the user did to
/// them. Tab and Shift+Tab hide the panels through the window's shell; Shift+Tab keeps the rails.
/// Presentation Mode hides every panel and rail; the canvas stays. `shell` gives the visibility of this pass, which
/// [`chrome`] answers with from here on.
pub(crate) fn show(app: &mut VectorcraftApp, ui: &mut egui::Ui, shell: Option<&ShellCx>) {
    let keeps_tools = shell.is_some_and(|shell| shell.panels_hidden());
    note_shell(app, shell);
    let ctx = ui.ctx().clone();
    if std::mem::take(&mut app.dock_rt.release_keys) {
        focus::release_keyboard(&ctx);
    }
    let raise = take_raise(app, shell, ctx.cumulative_frame_nr());
    // A tab let go outside the window floats in the pass after its session ended.
    let drag_now = dock_drag(&ctx);
    let dragging = std::mem::replace(&mut app.dock_rt.dragged, drag_now) || drag_now;
    refresh_specs(app, ui, dragging);
    // The area is given the workspace's `Arc`, so panel bodies that read the layout in the pass
    // (`visible`, `showing`) see it; their changes go through `apply`.
    let workspace = Arc::clone(&app.ui.dock_workspace);
    // The workspace as the pass starts: an Undock that floats a panel out of the dock goes where it last floated.
    let before = Arc::clone(&workspace);
    let revision = workspace.revision();
    let flyout_before = app.ui.open_panel.clone();
    let presenting = app.ui.screen_mode >= 3;
    // Shift+Tab, from its key, a menu or automation, closes a panel popped out of the icon column.
    let mut flyout = flyout_before.clone().filter(|_| !keeps_tools);
    let auto_collapse = app.session.prefs.auto_collapse_icon_panels;
    // The specs and rails leave the app for the pass, which lends the app to the panel bodies.
    let specs = std::mem::take(&mut app.dock_rt.specs);
    let rails = std::mem::take(&mut app.dock_rt.rails);
    // Home leaves a floating Tools palette out of the frame without changing its saved placement.
    // Shift+Tab can still restrict the other visible panels to rails.
    // In full screen Shift+Tab shows the panels and no rail.
    let mut kept_panels = app.dock_rt.kept_panels.take();
    let home_hides = home_hides_floating_tools(app);
    let hide = if presenting {
        HidePanels::All
    } else if home_hides || shell.is_some_and(shows_panels_alone) {
        let layout = workspace.layout();
        let kept = layout
            .panels()
            .into_iter()
            .filter(|panel| !(home_hides && panel.as_str() == "tools") && (!keeps_tools || is_rail(panel)))
            .filter(|panel| !shell.is_some_and(|shell| hides_rail(layout, shell, panel)))
            .map(PanelKey::of)
            .collect();
        let kept_panels = kept_panels.get_or_insert_with(Tracked::default);
        if **kept_panels != kept {
            kept_panels.edit(|panels| *panels = kept);
        }
        HidePanels::Except(kept_panels)
    } else if keeps_tools {
        HidePanels::Except(&rails)
    } else {
        HidePanels::None
    };
    let hand_over = take_hand_over(&mut app.dock_rt, ctx.cumulative_frame_nr());
    app.dock_rt.queued.clear();
    app.dock_rt.drawing_layers.clear();
    let mut config = DockConfig::default()
        .panel_menu_always(true)
        .panel_menu_icon(IconId::new("menu"))
        .floating_rounded_body(true)
        .tab_look(PanelTabLook::Block)
        .flush_docks(true)
        // A select or list that took the focus would read the letters of the tool shortcuts.
        .flyout_pointer_keeps_focus(true);
    // Beside block tabs an icon column marks its open panel with the tab's faint fill. Contrast: High marks it as it
    // does every other icon button that is on.
    if theme::high_contrast(&app.session.prefs, Some(&ctx)) {
        config = config.rail_active_look(theme::active_look(&app.session.prefs, Some(&ctx)));
    }
    let body = ui.max_rect();
    let around = crate::application_frame::reserve_around(app, ui);
    let output = {
        let mut panels = Panels { app: &mut *app, ctx: ctx.clone() };
        // The label is part of the area's egui id, which the panels' memory hangs on: it stays in English.
        let mut area = DockArea::new("Dock", Bind::given(workspace), &specs, &mut panels, config).hide(hide).flyout(Bind::bound(&mut flyout));
        if let Some((panel, grab)) = hand_over {
            area = area.continue_move((panel, grab));
        }
        if let Some(panel) = raise {
            area = area.raise(panel);
        }
        if auto_collapse { area.auto_collapse().show(ui) } else { area.show(ui) }
    };
    if let Some(at) = around {
        crate::application_frame::paint_around(app, ui, body, at);
    }
    app.dock_rt.specs = specs;
    app.dock_rt.rails = rails;
    app.dock_rt.kept_panels = kept_panels;
    let settled = note_drawing(&mut app.dock_rt, ctx.cumulative_pass_nr(), revision, &output.columns);
    // A workspace a command switched to or changed in this pass (`Workspace::replace`) stays; the
    // pass's edits were to the one it replaced. Installing them acknowledges the floating windows'
    // native placement reports, so a pass whose edits are dropped leaves its reports for the next
    // pass to apply instead of moving the windows back.
    if app.ui.dock_workspace.revision() == revision {
        let os_windows = float_host(app);
        // Read the departing windows' placements while the reports still belong to the workspace the dock drew.
        if os_windows && let Some(after) = output.edit.landed() {
            remember_departed_native_floats(&mut app.ui.float_rects, &ctx, before.layout(), after.layout(), &output.windows, &output.actions);
        }
        output.install_edit(&mut app.ui.dock_workspace);
        refloat_at_remembered(app, before.layout(), &output.actions, output.float_space.as_ref(), dragging, os_windows);
    }
    drop(before);
    give_keys_back(app, &ctx);
    // A command of this pass that opened or closed a flyout wins over the area's own change, and so does one that shows the
    // hidden panels again: the flyout it names opens in the next pass, also when this pass closed it.
    if app.ui.open_panel == flyout_before && !app.dock_rt.queued_in_pass {
        if let Some(panel) = flyout.as_deref().filter(|_| flyout != flyout_before) {
            settle_keys_of_pick(app, &ctx, panel);
        }
        app.ui.open_panel = flyout;
    }
    // Before the changes that the pass's commands asked for, which the next pass draws.
    close_flyout_over_panel(app, &ctx, &output.columns, &output.sources, settled);
    if output.error.is_some() {
        Arc::make_mut(&mut app.ui.dock_workspace).replace(default_workspace(&[]));
        app.status("Invalid panel layout; restored the default dock");
    }
    let pending_strip_closures = std::mem::take(&mut app.dock_rt.pending_strip_closures);
    // A refused change shows no panel, now or later.
    let reveal = app.dock_rt.reveal.take();
    if !output.requested.is_empty() {
        let before_requested = float_host(app).then(|| Arc::clone(&app.ui.dock_workspace));
        match apply_requested(app, output.requested, reveal) {
            Ok(closed) => {
                if let Some(before_requested) = before_requested {
                    remember_departed_native_floats(
                        &mut app.ui.float_rects,
                        &ctx,
                        before_requested.layout(),
                        app.ui.dock_workspace.layout(),
                        &output.windows,
                        &output.actions,
                    );
                }
                let count = closed.iter().filter(|panel| pending_strip_closures.contains(panel)).count();
                crate::toolbar::announce_closed_strips(app, count);
            }
            Err(error) => app.status(error),
        }
    }
    for event in &output.events {
        if matches!(event, DockEvent::ToggleAutoCollapse) {
            app.session.prefs.auto_collapse_icon_panels = !app.session.prefs.auto_collapse_icon_panels;
        }
        // PLAN: `DockEvent::PanelCommand` (Move Panel To…, Move Group To…) needs a destination picker over `Layout::move_targets`; no sheet row builds it.
    }
    if !output.window_files.is_empty() {
        // Shift as the frame holds it: the window system sends a file drag no key events, and a second pass of the
        // frame reads the same state.
        let shift = ctx.input(|i| i.modifiers.shift);
        // The panel each drop landed on is not a target here: every dropped file opens, as before.
        let files = output.window_files.into_iter().flat_map(|drop| drop.files).collect();
        crate::place::os_drop(app, files, crate::place::DropSpot::Unknown, shift);
    }
    if output.float_space.is_some() {
        app.dock_rt.space = output.float_space;
    }
    if let Some(panel) = output.focused {
        app.dock_rt.focused = Some(panel);
    }
    app.dock_rt.columns = output.columns;
    app.dock_rt.windows = output.windows;
    grow_new_float(app);
    settle(app);
}

/// Is a modal window open in this pass: a modal dialog, Preferences, Keyboard Shortcuts or a file
/// dialog? A popup (a menu, a dropdown, a slider strip) is no window, so it does not close itself;
/// nor is the open palette's own box, so a modal layer of the last pass counts only while the
/// palette is closed.
pub(crate) fn modal_window_up(app: &VectorcraftApp) -> bool {
    use craft::ui::runtime::overlay::{OpenFilter, any_open};
    (!app.ui.palette_open && app.ui_ctx.as_ref().is_some_and(|ctx| any_open(ctx, OpenFilter::Modal)))
        || app.dialogs().is_some_and(|d| d.with(|h| h.shows_modal()))
        || crate::prefs_dialog::is_open(app)
        || app.shortcuts_dialog.is_some()
        || app.file_dialog_open()
}

/// The key of whether a modal window was up in the last pass ([`close_overlays_for_modal`]).
fn modal_window_up_id() -> egui::Id {
    egui::Id::unique("modal-window-up")
}

/// While a modal window is up ([`modal_window_up`]), keeps the command palette closed, so a palette
/// opened over it from the macOS menu bar or by an automation command does not take the keyboard
/// from the window. In the pass the window opens, also closes the All Tools drawer and every open
/// popup (a tool group's flyout among them), whatever opened the window: a press in the window, a
/// pick in the macOS menu bar, an automation command or a run that ends in a dialog. Popups the
/// window itself opens later stay open. Called after every window of the pass has drawn.
pub(crate) fn close_overlays_for_modal(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let up = modal_window_up(app);
    let was = ctx.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<bool>(modal_window_up_id()), up));
    if up {
        app.ui.palette_open = false;
    }
    if up && !was {
        app.ui.tools_drawer = false;
        craft::ui::runtime::overlay::close_popups(ctx);
    }
}

mod peek;
mod sizes;

#[cfg(test)]
mod tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod native_tests;
