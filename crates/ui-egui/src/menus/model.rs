//! The menu model: the tree built into a `craft::menu::MenuBar`, the commands' states and the
//! catalog the framework resolves menu rows, shortcuts and the palette from. The states are read again only
//! when what the rows depend on changes ([`state_key`]), and the tree is built again only when what it lists
//! changes ([`TreeInputs`]) or a row comes or goes ([`Build::restate`]).

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use craft::keymap::{
    Active, Binding, CommandDef, CommandKind, CommandRef, Dispatch, Keymap, Lookup, ModalRule, Mods, Overrides, Platform, Scope, Scopes, Trigger,
    TypingRule,
};
use craft::menu::{Item, LayoutOptions, Menu, MenuBar, MenuRole, Node, Target, layout};
use craft::tracked::Tracked;
use craft::ui::list::ThumbAspect;
use craft::ui::menu::Alternate;
use craft::ui::runtime::commands::{AppCatalog, CommandGate, CommandInput, CommandSet as _, CommandState, CommandStates, EditCommands};
use craft::ui::runtime::windows::WindowHost;
use serde_json::{Value, json};

use super::labels::holds_plugin_commands;
use super::state::why_off_with_graph_selection;
use super::{Listed, PLACEHOLDER, TODO, display_label, menu_tree_named, plugin_revision, recorded, shown_label, shown_state_with, why_off};
use crate::i18n::LangExt as _;
use crate::icons::ToolIcons;
use crate::{UiState, VectorcraftApp};

/// The application's name in the application menu and in the layout's own rows.
pub(crate) const APP_NAME: &str = "VectorCraft";

/// The English labels of the rows a Mac layout writes itself, which the catalogs translate.
pub(crate) const MAC_LABELS: &[&str] =
    &["Settings", "Appearance", "Services", "Hide VectorCraft", "Hide Others", "Show All", "Minimize", "Zoom", "Bring All to Front"];

/// The tooltip of a row that is not built yet.
pub(crate) const TODO_TOOLTIP: &str = "Coming soon — tracked in the parity plan";

/// The menus as the frame reads them.
#[derive(Default)]
pub(crate) struct Menus {
    key: Option<u64>,
    target: Option<Target>,
    /// The root and current floating document pass last classified by [`last_press`].
    last_input_pass: [Option<InputPass>; 2],
    /// The app-wide wrapping counter advanced when [`pressed_pass`] counts input, or `None` before the first count.
    pressed: Option<u64>,
    /// One bit per pointer button with a press away from the canvas waiting for its release ([`pressed_pass`]).
    presses_away_from_canvas: u8,
    /// The window's keymap that the panel rows took their shortcuts from ([`window_keymap`]), `None` before the window
    /// has one. Holding it keeps its address ([`same_keymap`]) from going to a later keymap.
    keymap: Option<Arc<Keymap>>,
    /// What the rows read from the Type tool's text as the last rebuild found it ([`TextFacts`]).
    text_facts: Option<TextFacts>,
    /// Whether the coming frame's input can leave older states in place ([`note_input`]), until [`refresh_for_frame`]
    /// reads it.
    input_can_wait: bool,
    /// How many frames in a row, up to now, [`refresh_for_frame`] left the states older than the app.
    held_back: u8,
    /// Whether the frame [`refresh_for_frame`] last ran for draws states older than the app. A [`refresh`] after that
    /// frame, which the system menu bar makes, leaves it: what the frame drew stays as it is.
    draws_older: bool,
    /// Whether this frame or the one before it draws states older than the app ([`Menus::behind`]).
    behind: bool,
    /// How many times [`refresh`] read the rows' states again, with the tree kept or built.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) rebuilds: u64,
    /// How many times [`rebuild`] built the tree, not only the rows' states.
    #[cfg(test)]
    pub(crate) tree_builds: u64,
    /// How many times the bar was laid out ([`lay_out`]).
    #[cfg(test)]
    pub(crate) layouts: u64,
    /// How many times [`refresh`] set the keymap's shortcuts again without building the model ([`refresh_shortcuts`]).
    #[cfg(test)]
    pub(crate) shortcut_refreshes: u64,
    /// The rows `bar` was built from, kept while what the tree lists stays the same.
    tree: Option<KeptTree>,
    /// What the rows of Edit › Recorded Operations in `bar` were made from ([`recorded`]).
    recorded: Option<recorded::Key>,
    /// How many times [`place_recorded`] made the rows of Edit › Recorded Operations.
    #[cfg(test)]
    pub(crate) recorded_builds: u64,
    /// The menus as built, before a layout.
    pub(crate) bar: MenuBar,
    /// `bar` laid out for the shell's target: what the in-window bar shows.
    pub(crate) laid: Tracked<MenuBar>,
    /// The states of the catalogued commands and of every menu item's reference.
    pub(crate) states: Tracked<CommandStates>,
    catalog: Option<AppCatalog>,
    /// The user's shortcuts that `catalog` was made with, and those the window's keymap takes for them
    /// ([`window_overrides`]).
    window_keys: Option<(Arc<Overrides>, Arc<Overrides>)>,
    /// The rows `catalog` was made from, kept while what they are made from stays the same.
    rows: Option<CatalogRows>,
    /// The answers the last rebuild got, for [`refreshed_checks`].
    checks: Checks,
    /// The active document's revision, a preview's included, when `checks` was answered.
    checks_revision: Option<u64>,
}

impl Menus {
    /// The generation of the catalog the last rebuild made, 0 before the first: what the palette's
    /// index is built for.
    pub(crate) fn catalog_generation(&self) -> u64 {
        self.catalog.as_ref().map_or(0, AppCatalog::generation)
    }

    /// Whether this frame's states, or the ones the last frame drew, are from before a change to the app: a control
    /// request waits until a frame has drawn the new ones.
    pub(crate) fn behind(&self) -> bool {
        self.behind
    }

    /// Makes [`Self::behind`] answer `behind` until the next frame.
    #[cfg(test)]
    pub(crate) fn set_behind(&mut self, behind: bool) {
        self.behind = behind;
    }
}

/// What the Home screen remembers when it opens (`app.home`): the active document and the
/// document count. When either changes, the Home screen gives way to the document.
pub(crate) fn home_key(app: &VectorcraftApp) -> (Option<u64>, usize) {
    (app.session.active().map(|d| d.uid), app.session.documents().len())
}

/// Whether the Home screen is up: chosen with the Home button (`app.home`), or no document is open
/// and Preferences › General › Show The Home Screen When No Documents Are Open is on (#394). Off,
/// an app with no document shows an empty window, and the Home button still opens the screen. With
/// the Application Frame off ([`crate::application_frame`]) only the Home button opens it, so that
/// it does not cover the desktop.
pub(crate) fn home_showing(app: &VectorcraftApp) -> bool {
    app.ui.home == Some(home_key(app))
        || (app.session.active().is_none() && app.session.prefs.show_home_screen && !crate::application_frame::see_through(app))
}

/// A label the layout writes itself, in the UI language: `{app}` is filled in before the lookup
/// because the catalog's rows read `Hide VectorCraft`, and the layout fills it in only afterwards.
pub(crate) fn translate_label(english: &'static str) -> String {
    let source = english.replace("{app}", APP_NAME);
    crate::i18n::tr(crate::i18n::current(), &source).to_owned()
}

/// What the menus' rows depend on, cheaply (no allocation): commands run, the active document,
/// its revision (edits, selection and view changes), history and clipboard, the filter plug-in that ran last, the language,
/// shortcuts, plug-ins, the Scripts folder's listing, an open file dialog and the fonts (Type › Font lists the loaded fonts
/// until the installed ones are scanned, then all of them, #5483), the tool, whether the panels show, the open panel
/// flyout, the dock workspace's identity and revision, the current window, whether a dialog is open or a shortcut
/// is being recorded and whether the Home screen was chosen with the Home button. `input` ([`last_press`]) changes for
/// each pass with counted input, such as a click away from the canvas or a key a field or a dialog took. This covers
/// what the hash doesn't list (a panel's own state, a dialog's fields). While an interaction is open (for example a
/// move, scale or shape drag, a dialog's or the font menu's
/// preview, or a typing session), the hash takes the revision the interaction began from in place of the current one,
/// which each of its previews changes, and changes as it ends. The hash stays the same as a tool's drag begins. An
/// interaction that a dialog, a panel or the font menu begins changes the hash as it begins, since commands that check
/// for an open interaction change state then and the menus stay open while it previews. The window's keymap, which the
/// shown shortcuts are read from, is in the hash too, and whether the Type tool types, when an item can lose its
/// shortcut to one of the tool's own commands.
pub(crate) fn state_key(app: &VectorcraftApp, input: Option<u64>) -> u64 {
    let mut h = DefaultHasher::new();
    (rows_key(app, input), window_keymap(app).map(|k| Arc::as_ptr(&k).addr()), crate::type_editing::keeps_own_keys(app)).hash(&mut h);
    h.finish()
}

/// [`state_key`] without the window's keymap: what the model's rows are built from. A new keymap alone changes only
/// the shortcuts of the rows that read it, which [`refresh`] sets again without a rebuild ([`refresh_shortcuts`]).
fn rows_key(app: &VectorcraftApp, input: Option<u64>) -> u64 {
    let mut h = DefaultHasher::new();
    input.hash(&mut h);
    app.run_count.hash(&mut h);
    // The user's shortcuts, which the catalog's rows are made from.
    std::sync::Arc::as_ptr(&app.shortcut_overrides).addr().hash(&mut h);
    let s = &app.session;
    (s.journal.len(), s.active_index(), s.clipboard.is_empty(), s.tool_composing()).hash(&mut h);
    if let Some(d) = s.active() {
        let revision = d.interaction.as_ref().map_or(d.revision, |it| it.revision);
        let previewing = d.interaction.as_ref().is_some_and(|it| !it.by_tool());
        let grid = d.transparency_grid_enabled(s.prefs.transparency_grid_by_default);
        (d.uid, revision, previewing, d.history.undo.len(), d.history.redo.len(), grid, d.print_tiling).hash(&mut h);
    }
    (app.system_paste, app.last_effect.is_some(), app.ui.recent_files.len(), app.ui.recent_files.first(), app.recent_fonts()).hash(&mut h);
    crate::closed_docs::menu_key(app).for_each(|closed| closed.hash(&mut h));
    // Apply Last Filter and Last Filter… are named after the filter that ran last.
    app.last_filters.last_id().hash(&mut h);
    app.file_dialog_open().hash(&mut h);
    crate::place::selection_can_edit_original(app).hash(&mut h);
    // What a click on the canvas or a key no field takes changes without a command: the tool (a tool's key, a held
    // Space), the panels shown (Tab), the open panel flyout and what the menus read from the dock (panels shown,
    // hidden or moved), the current window, the view's rotation (Rotate View's checks) and active artboard (a
    // selection tool's press on one), and a dialog opened or closed (Escape, Enter).
    (s.tool_id(), crate::panel_docking::panels_shown(app), crate::doc_windows::current(app)).hash(&mut h);
    (&app.ui.open_panel, crate::panel_docking::menu_key(&app.ui)).hash(&mut h);
    app.view().map(|v| (v.rotation.to_bits(), v.artboard)).hash(&mut h);
    // A drawing tool's value box opened or closed by a click or Escape, which Select All, Copy, Cut and Paste act on.
    crate::canvas::value_box::menu_key(app).hash(&mut h);
    (app.any_dialog_open(), recording_shortcut(app), app.ui.palette_open, app.ui.home.is_some()).hash(&mut h);
    (crate::i18n::current().code(), plugin_revision(), crate::scripts_menu::revision(), crate::dialogs::proof_setup::saved_revision()).hash(&mut h);
    hash_listed_names(&app.ui, &mut h);
    let fonts = vectorcraft_text::FontDb::global();
    (fonts.generation(), fonts.installed_fonts_ready()).hash(&mut h);
    // What the in-window labels read.
    let (prefs, v) = (&s.prefs, &app.ui.view);
    (prefs.font_preview, prefs.font_samples_on_white, prefs.font_names_in_english, crate::workspaces::current_name(&app.ui)).hash(&mut h);
    // The second one decides whether Ungroup is on for a selected clip group.
    (prefs.repeat_options_on_make, prefs.ungroup_keeps_clipping_masks).hash(&mut h);
    crate::application_frame::menu_key(app).hash(&mut h);
    (prefs.menu_toggle_checkmarks, prefs.window_panels_in_one_list).hash(&mut h);
    // View › Smart Guides and View › Snapping: their checks, and the tooltip of a row that needs Smart Guides on.
    (super::smart_guides::states(prefs), super::smart_guides::angle_set(prefs), v.smart_guides).hash(&mut h);
    super::smart_guides::steps(prefs).map(f64::to_bits).hash(&mut h);
    (v.edges, v.templates, v.corner_widgets, v.shape_widgets, v.text_threads, v.hidden_chars, v.gradient_annotator).hash(&mut h);
    (v.live_paint_gaps, v.curvature_comb, v.font_metric_guides, v.artboards, v.rulers, v.video_rulers).hash(&mut h);
    (v.object_centers, v.bounding_box, v.guides, v.grid).hash(&mut h);
    (app.outline_view(), s.guides_locked(), s.slices_hidden()).hash(&mut h);
    // The Align To choice: Object › Align's checks and the Distribute buttons with the Artboard tool.
    app.ui.align_to.hash(&mut h);
    crate::panels::actions::menu::key(app).hash(&mut h);
    crate::panels::script_console::key(app).hash(&mut h);
    crate::whats_new::state_key(app).hash(&mut h);
    // Edit › Replay and Recorded Operations follow Action Studio's list and its panel's selection.
    crate::panels::action_studio::menu_key(app).hash(&mut h);
    h.finish()
}

/// How many frames in a row can keep states older than the app: a pointer that never rests has the new ones in the
/// next frame.
const MOST_HELD_BACK: u8 = 2;

/// Notes whether the states can wait through the coming frame, whose input is `raw`: it only moves the pointer, turns
/// the wheel or ends the primary button's gesture on the canvas. A key, text or a request from an assistive technology
/// can run a command, and a press or any other release can open a menu or click a button, so each of those needs the
/// states as they are now. So does a frame with no input, which has the time to read them, and one while another window
/// has the keyboard: that window's keys are not in `raw`.
pub(crate) fn note_input(app: &mut VectorcraftApp, raw: &egui::RawInput) {
    let on_canvas = app.canvas.grab.is_some();
    app.menus.input_can_wait = raw.focused
        && !raw.events.is_empty()
        && raw.events.iter().all(|event| match event {
            egui::Event::PointerMoved(_)
            | egui::Event::MouseMoved(_)
            | egui::Event::PointerGone
            | egui::Event::MouseWheel { .. }
            | egui::Event::Zoom(_)
            | egui::Event::Rotate(_)
            | egui::Event::Touch { .. }
            | egui::Event::ModifiersChanged(_) => true,
            egui::Event::PointerButton { button: egui::PointerButton::Primary, pressed: false, .. } => on_canvas,
            _ => false,
        });
}

/// Whether nothing open or under way reads the states in the coming frame apart from its input: no menu or palette is
/// open, no key is held (a hold shortcut runs on time, with no event), and automation has no input, request or capture
/// waiting.
fn nothing_reads_states(app: &VectorcraftApp, ctx: &egui::Context) -> bool {
    !app.ui.palette_open
        && ctx.input(|i| i.keys_down.is_empty())
        && craft::ui::runtime::overlay::open_popups(ctx).is_empty()
        && WindowHost::of(ctx).injected_idle()
        && !app.control_waits()
}

/// [`refresh`] for the coming frame. A change to the app marks the states stale, and the first frame with no input
/// reads them again, so a click's own frames don't. They are read at once when the frame's input ([`note_input`]) or
/// what is open ([`nothing_reads_states`]) needs them, and after [`MOST_HELD_BACK`] frames in any case.
pub(crate) fn refresh_for_frame(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let can_wait = std::mem::take(&mut app.menus.input_can_wait);
    refresh_or_hold_back(app, ctx, can_wait && app.menus.held_back < MOST_HELD_BACK);
    let draws_older = app.menus.held_back > 0;
    let drew_older = std::mem::replace(&mut app.menus.draws_older, draws_older);
    app.menus.behind = drew_older || draws_older;
}

/// Brings the menus up to date with the app now: the rows' states are read again
/// when what they depend on ([`rows_key`]) or the shell's target changed ([`rebuild`]). When the tree was
/// kept and the window's keymap changed (the framework builds the first one after the first frame's menus),
/// the rows that read their shortcuts from it get them again ([`refresh_shortcuts`]). Each frame calls it through
/// [`refresh_for_frame`], before the frame's input.
pub(crate) fn refresh(app: &mut VectorcraftApp, ctx: &egui::Context) {
    refresh_or_hold_back(app, ctx, false);
}

/// [`refresh`], with the answers of the commands' checks: all of them when this call rebuilt the model, else those of the
/// last rebuild that read only the document and its selection ([`checks_the_selection`]), while the document is as it
/// was then. Each rebuild's answers are given once. The caller asks the commands without an answer.
pub(super) fn refreshed_checks(app: &mut VectorcraftApp, ctx: &egui::Context) -> Checks {
    if app.menus.checks_revision == app.session.active().map(|d| d.revision) {
        app.menus.checks.by_command.retain(|id, _| checks_the_selection(id));
    } else {
        app.menus.checks = Checks::default();
    }
    refresh(app, ctx);
    std::mem::take(&mut app.menus.checks)
}

/// Whether the check of command `id` reads the selected objects and nothing that changes without a new revision or
/// [`rows_key`]. These are the checks that take long with many objects selected.
fn checks_the_selection(id: &str) -> bool {
    id == "ui.expandDialog" || ["object.", "path.", "effect."].iter().any(|area| id.starts_with(area))
}

/// [`refresh`], or with `can_wait` and nothing that reads the states ([`nothing_reads_states`]), leaves states older
/// than the app as they are for one more frame and asks for the next.
fn refresh_or_hold_back(app: &mut VectorcraftApp, ctx: &egui::Context, can_wait: bool) {
    let target = Target::of_shell(&WindowHost::of(ctx).shell());
    let press = last_press(app, ctx);
    let key = rows_key(app, press);
    if can_wait && app.menus.key != Some(key) && app.menus.target == Some(target) && nothing_reads_states(app, ctx) {
        app.menus.held_back += 1;
        // The frame that reads them comes even if the input ends here.
        ctx.request_repaint();
        return;
    }
    let keymap = window_keymap(app);
    let mut tree_built = false;
    app.menus.held_back = 0;
    if app.menus.key != Some(key) || app.menus.target != Some(target) {
        tree_built = rebuild(app, target);
        #[cfg(any(test, feature = "testing"))]
        {
            app.menus.rebuilds += 1;
        }
        app.menus.text_facts = TextFacts::of(app);
        app.menus.key = Some(key);
        app.menus.target = Some(target);
    }
    if !same_keymap(&app.menus.keymap, &keymap) {
        if !tree_built {
            refresh_shortcuts(app, target);
        }
        app.menus.keymap = keymap;
    }
}

/// The window's keymap, which the panel rows read their shortcuts from ([`reads_keymap`]): the framework
/// builds it after the first frame's menus, and builds a new one when the bindings or the catalog change.
fn window_keymap(app: &VectorcraftApp) -> Option<Arc<Keymap>> {
    app.ui_ctx.as_ref().and_then(craft::ui::runtime::commands::keymap)
}

/// Whether `a` and `b` are one keymap, or both none.
fn same_keymap(a: &Option<Arc<Keymap>>, b: &Option<Arc<Keymap>>) -> bool {
    a.as_ref().map(Arc::as_ptr) == b.as_ref().map(Arc::as_ptr)
}

/// Whether the row running `id` with `params` shows a shortcut read from the window's keymap ([`Build::decorate`]).
fn reads_keymap(id: &str, params: &Value) -> bool {
    matches!(id, "window.panel" | "edit.preferences") && !params.is_null()
}

/// Sets the shortcuts of the rows that read the window's keymap ([`reads_keymap`]) again and lays the bar out again.
/// The rows' states and the catalog stay as the last rebuild made them.
fn refresh_shortcuts(app: &mut VectorcraftApp, target: Target) {
    let mut bar = std::mem::take(&mut app.menus.bar);
    each_item_mut(&mut bar, &mut |item| {
        if reads_keymap(&item.command.id, &item.command.params) {
            item.shortcut = super::labels::item_shortcut(app, &item.command.id, &item.command.params);
        }
    });
    app.menus.bar = bar;
    lay_out(app, target);
    #[cfg(test)]
    {
        app.menus.shortcut_refreshes += 1;
    }
}

/// Lays `app.menus.bar` out for `target` into `app.menus.laid`, which is edited only when the laid-out bar differs.
fn lay_out(app: &mut VectorcraftApp, target: Target) {
    let options = LayoutOptions::new(APP_NAME).label(&translate_label);
    let laid = layout(&app.menus.bar, target, &options).bar;
    if *app.menus.laid != laid {
        app.menus.laid.edit(|l| *l = laid);
    }
    #[cfg(test)]
    {
        app.menus.layouts += 1;
    }
}

/// Calls `f` with every item of `bar`, depth first, as [`MenuBar::items`] lists them.
fn each_item_mut(bar: &mut MenuBar, f: &mut dyn FnMut(&mut Item)) {
    fn walk(nodes: &mut [Node], f: &mut dyn FnMut(&mut Item)) {
        for node in nodes {
            match node {
                Node::Item(item) => f(item),
                Node::Submenu { children, .. } => walk(children, f),
                _ => {}
            }
        }
    }
    for menu in &mut bar.menus {
        walk(&mut menu.children, f);
    }
}

/// Puts `patches`, the items whose text changed with their places among the bar's items, in order, in `app.menus.bar`
/// and, where the layout shows them as they are, in `app.menus.laid`. Returns whether the laid-out bar took them all:
/// it has to be laid out again when the layout left one of them out or shows it in another form. The layout places
/// items by their role, platforms and shortcut, never by the label and tooltip a patch changes.
fn patch_bar(app: &mut VectorcraftApp, patches: Vec<(usize, Item)>) -> bool {
    if patches.is_empty() {
        return true;
    }
    let mut patches = patches.into_iter().peekable();
    let mut replaced: Vec<(Item, Item)> = Vec::new();
    let mut at = 0;
    // The places are those of the tree's rows, which Edit › Recorded Operations's list is not among.
    let recorded = recorded::place_in_bar(&mut app.menus.bar, Vec::new());
    each_item_mut(&mut app.menus.bar, &mut |item| {
        if let Some((_, new)) = patches.next_if(|(place, _)| *place == at) {
            replaced.push((std::mem::replace(item, new.clone()), new));
        }
        at += 1;
    });
    recorded::place_in_bar(&mut app.menus.bar, recorded);
    let laid = app.menus.laid.items();
    if !replaced.iter().all(|(old, _)| laid.contains(&old)) {
        return false;
    }
    app.menus.laid.edit(|laid| {
        each_item_mut(laid, &mut |item| {
            if let Some((_, new)) = replaced.iter().find(|(old, _)| old == item) {
                *item = new.clone();
            }
        });
    });
    true
}

/// Puts the active document's list in Edit › Recorded Operations of `app.menus.bar` when the bar was built without it
/// (`built`) or the list changed, and in `app.menus.laid` too when `laid` says that it is not laid out again after this.
fn place_recorded(app: &mut VectorcraftApp, built: bool, laid: bool) {
    let key = recorded::key(app);
    if !built && app.menus.recorded == Some(key) {
        return;
    }
    let rows = recorded::rows(app);
    if laid {
        app.menus.laid.edit(|bar| drop(recorded::place_in_bar(bar, rows.clone())));
    }
    recorded::place_in_bar(&mut app.menus.bar, rows);
    app.menus.recorded = Some(key);
    #[cfg(test)]
    {
        app.menus.recorded_builds += 1;
    }
}

/// Identifies a pass across egui contexts and viewports: by the pass number [`MenuInputPass`] recorded and the input
/// time, or by the input time alone when the context has no [`MenuInputPass`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InputPass {
    context: u64,
    viewport: egui::ViewportId,
    number: Option<u64>,
    time: u64,
}

/// Records each viewport's pass identity at the start of the pass, before egui advances the number at the end.
pub(crate) struct MenuInputPass;

impl egui::Plugin for MenuInputPass {
    fn debug_name(&self) -> &'static str {
        "VectorCraft menu input pass"
    }

    fn on_begin_pass(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx();
        let viewport = ctx.viewport_id();
        let id = menu_input_pass_id(viewport);
        let number = ctx.cumulative_pass_nr();
        ctx.data_mut(|data| data.insert_temp(id, number));
    }
}

fn menu_input_pass_id(viewport: egui::ViewportId) -> egui::Id {
    egui::Id::unique(("vectorcraft-menu-input-pass", viewport))
}

/// The identity of the pass whose input `ctx` holds: the same during the pass and after it ends, until the next pass
/// begins.
pub(crate) fn input_pass(ctx: &egui::Context) -> InputPass {
    let viewport = ctx.viewport_id();
    let id = menu_input_pass_id(viewport);
    let number = ctx.data(|data| data.get_temp::<u64>(id));
    InputPass { context: crate::graphics::context_tag(ctx), viewport, number, time: ctx.input(|i| i.time.to_bits()) }
}

/// The app-wide input counter used as the `input` of [`state_key`], or `None` before [`pressed_pass`] first counts input.
/// It advances with wrapping for each pass with counted input, including across context replacements.
/// The first read of a pass's input classifies its events. Later reads of the same pass ([`input_pass`]) reuse the
/// result and leave the waiting presses alone.
pub(crate) fn last_press(app: &mut VectorcraftApp, ctx: &egui::Context) -> Option<u64> {
    let pass = input_pass(ctx);
    let index = usize::from(pass.viewport != egui::ViewportId::ROOT);
    if app.menus.last_input_pass[index] == Some(pass) {
        return app.menus.pressed;
    }
    app.menus.last_input_pass[index] = Some(pass);
    let (pressed, in_text, presses_away_from_canvas) = pressed_pass(app, ctx, pass, app.menus.presses_away_from_canvas);
    app.menus.presses_away_from_canvas = presses_away_from_canvas;
    // Input in the edited text counts only when it changed what the rows read from the text since the last rebuild.
    if pressed || (in_text && !text_facts_hold(app)) {
        app.menus.pressed = Some(app.menus.pressed.unwrap_or_default().wrapping_add(1));
    }
    app.menus.pressed
}

/// Classify the active floating document after its canvas handled input. Only a changed menu
/// input counter needs to wake the root window.
pub(crate) fn floating_input(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let before = app.menus.pressed;
    if last_press(app, ctx) != before {
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

/// Classifies the pass's events when [`last_press`] needs a fresh result. Returns whether the input counts, whether
/// the pass had input in the text the tool edits, and which buttons still wait for release after a press away from the
/// canvas (`presses_away_from_canvas` holds their bits before the pass). A key counts if the canvas did not take it or
/// if a text field, dialog or panel control has the keys. A click away from the canvas counts at its release, so a
/// click whose press and release come in two frames rebuilds the rows once. A release on the canvas counts when its
/// button was pressed away from it. A click on the canvas changes the rows only through the document, the tool or a
/// command, and a key the canvas or the app's shortcuts take only through those, the panels shown (Tab) or a dialog it
/// opens or closes, which [`rows_key`] reads. While the tool edits text, a key the canvas or the edit takes, a release on the
/// canvas and a press that lands on the canvas rather than on a panel over it are input in the text: they can move the
/// caret or the selected range, which [`last_press`] compares through [`TextFacts`].
fn pressed_pass(app: &VectorcraftApp, ctx: &egui::Context, pass: InputPass, mut presses_away_from_canvas: u8) -> (bool, bool, u8) {
    let editing = app.session.tool_wants_text();
    let dialog = app.any_dialog_open();
    let typing = editing || WindowHost::of(ctx).typing() || dialog;
    // A pass's input holds at most one pointer press, as its last pointer event; releases may come before it. `pressed_at`
    // is set only when every button event of the pass lands on the canvas, so a release in a mixed pass counts even when
    // it lands on the canvas: an extra rebuild, never a missed one.
    let on_canvas = app.canvas.pressed_at == Some(pass);
    let canvas_presses = app.canvas.pointer_presses_at.filter(|&(marked, _)| marked == pass).map_or(0, |(_, mask)| mask);
    let keys_on_canvas = app.canvas.keys_at == Some(pass);
    let canvas_keys = !typing && keys_on_canvas;
    let text_keys = editing && !dialog && (keys_on_canvas || app.canvas.type_keys_at == Some(pass));
    ctx.input(|i| {
        let (mut pressed, mut in_text) = (false, false);
        for event in &i.events {
            match event {
                egui::Event::PointerButton { button, pressed: down, .. } => {
                    let bit = 1_u8 << (*button as usize);
                    if *down {
                        if canvas_presses & bit != 0 {
                            presses_away_from_canvas &= !bit;
                            in_text |= editing;
                        } else {
                            presses_away_from_canvas |= bit;
                        }
                    } else {
                        pressed |= !on_canvas || (presses_away_from_canvas & bit) != 0;
                        in_text |= editing;
                        presses_away_from_canvas &= !bit;
                    }
                }
                egui::Event::Key { pressed: true, .. } if text_keys => in_text = true,
                egui::Event::Key { pressed: true, .. } => pressed |= !canvas_keys,
                _ => {}
            }
        }
        (pressed, in_text, presses_away_from_canvas)
    })
}

/// What the rows read from the text the Type tool edits while its previews leave the document's revision in the
/// menus' key as it was: the edited object, the selected range (only whether it is empty at a caret), whether Select
/// All took a threaded story, whether the document has unsaved changes (File › Save), the character and paragraph
/// style at the caret or of the range, the paragraph and character styles of all the text the rows check at a caret
/// (the object, or every frame of the story after Select All) in text order with repeats next to each other left out,
/// whether that text is empty, the face whose glyph categories the Glyphs panel menu lists, and, with Show East Asian
/// Options on, the states of the Glyphs panel menu's glyph form rows, which read all the text of the object at a caret.
/// A character typed at a caret, or a caret move inside text of one style, leaves them as they were, so the rows are
/// not built again for it. The document's revision is kept as well: while it holds, only the facts that read the caret
/// are compared again.
#[derive(Clone, Debug, PartialEq)]
struct TextFacts {
    revision: Option<u64>,
    id: vectorcraft_doc::NodeId,
    range: Option<(usize, usize)>,
    story: bool,
    unsaved: bool,
    style: Option<(vectorcraft_doc::CharStyle, vectorcraft_doc::ParaStyle)>,
    styles: Vec<(vectorcraft_doc::ParaStyle, vectorcraft_doc::CharStyle)>,
    empty: bool,
    browsed_face: Option<u32>,
    glyph_forms: Vec<(vectorcraft_doc::GlyphForm, bool, bool)>,
}

impl TextFacts {
    /// The facts now, or `None` while the tool edits no text.
    fn of(app: &mut VectorcraftApp) -> Option<Self> {
        let (id, range, story) = text_caret(app)?;
        let mut styles: Vec<(vectorcraft_doc::ParaStyle, vectorcraft_doc::CharStyle)> = Vec::new();
        let empty = each_text_style(app, id, |para, style| {
            if styles.last().is_none_or(|(p, s)| p != para || s != style) {
                styles.push((para.clone(), style.clone()));
            }
        });
        // The glyph form rows read the faces that draw the text, which a rebuild refreshes first too.
        crate::panels::glyphs::refresh_form_faces(app);
        let glyph_forms = crate::panels::glyphs::form_states(app);
        let (unsaved, style) = (has_unsaved_changes(app), crate::panels::character::text_style(app));
        let browsed_face = crate::panels::glyphs::browsed_face_id(app);
        let revision = app.session.active().map(|d| d.revision);
        Some(TextFacts { revision, id, range, story, unsaved, style, styles, empty, browsed_face, glyph_forms })
    }

    /// Whether the facts now are `self`, compared without copying the text's styles. With the document's revision as it
    /// was, the facts that read only the document and the caret's style are left alone: a caret move inside text of one
    /// style lays nothing out.
    fn holds(&self, app: &mut VectorcraftApp) -> bool {
        if text_caret(app) != Some((self.id, self.range, self.story))
            || has_unsaved_changes(app) != self.unsaved
            || crate::panels::character::text_style(app) != self.style
            || crate::panels::glyphs::browsed_face_id(app) != self.browsed_face
        {
            return false;
        }
        if app.session.active().map(|d| d.revision) == self.revision {
            return true;
        }
        let (mut at, mut same) = (0usize, true);
        let empty = each_text_style(app, self.id, |para, style| {
            let is = |(p, s): &(vectorcraft_doc::ParaStyle, vectorcraft_doc::CharStyle)| p == para && s == style;
            if !same || at.checked_sub(1).and_then(|i| self.styles.get(i)).is_some_and(is) {
                return;
            }
            match self.styles.get(at) {
                Some(entry) if is(entry) => at += 1,
                _ => same = false,
            }
        });
        if !same || at != self.styles.len() || empty != self.empty {
            return false;
        }
        crate::panels::glyphs::refresh_form_faces(app);
        crate::panels::glyphs::form_states(app) == self.glyph_forms
    }
}

/// Whether what the rows read from the edited text is as the last rebuild found it ([`TextFacts`]).
fn text_facts_hold(app: &mut VectorcraftApp) -> bool {
    let facts = app.menus.text_facts.take();
    let holds = match &facts {
        Some(facts) => facts.holds(app),
        None => text_caret(app).is_none(),
    };
    app.menus.text_facts = facts;
    holds
}

/// The edited object, its selected range and whether Select All took a threaded story ([`text_caret`]).
type TextCaret = (vectorcraft_doc::NodeId, Option<(usize, usize)>, bool);

/// The text the Type tool edits: its object, its selected range (`None` at a caret) and whether Select All took a
/// threaded story.
fn text_caret(app: &VectorcraftApp) -> Option<TextCaret> {
    let (id, start, end) = crate::panels::character::text_editing(app)?;
    let story = app.session.tool_options().get("story").and_then(Value::as_array).is_some_and(|frames| !frames.is_empty());
    Some((id, (start != end).then_some((start.min(end), start.max(end))), story))
}

/// Whether the active document has unsaved changes, which File › Save reads.
fn has_unsaved_changes(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|d| crate::unsaved::has_unsaved_changes(app, d))
}

/// Calls `f` with the paragraph and character style of each piece of all the text that rows such as Superscript and the
/// OpenType features check at a caret: object `id`, or every frame of the story after Select All. Returns whether that
/// text is empty.
fn each_text_style(
    app: &VectorcraftApp,
    id: vectorcraft_doc::NodeId,
    mut f: impl FnMut(&vectorcraft_doc::ParaStyle, &vectorcraft_doc::CharStyle),
) -> bool {
    let mut empty = true;
    let Some(st) = app.session.active() else { return empty };
    for frame in crate::panels::character::text_story(app).unwrap_or_else(|| vec![id]) {
        if let Some(vectorcraft_doc::NodeKind::Text(t)) = st.doc.node(frame).map(|n| &n.kind) {
            empty &= t.runs.iter().all(|r| r.text.is_empty());
            crate::panels::character::each_paragraph_run(t, None, |para, style, _| f(para, style));
        }
    }
    empty
}

/// Whether Keyboard Shortcuts records a chord: menu commands wait meanwhile. A window stopped after an error does not
/// show the dialog, which takes no chord then.
pub(crate) fn recording_shortcut(app: &VectorcraftApp) -> bool {
    !app.window_stopped() && app.shortcuts_dialog.as_ref().is_some_and(|d| d.state.is_recording())
}

/// The command input of the frame: the catalog, the states, the user's shortcuts with the hold
/// shortcuts while they are on (kb.C14), and the gate that refuses commands while a file dialog is
/// open or the shortcuts dialog records a chord, and in Presentation Mode every command but
/// leaving it.
pub(crate) fn command_input(app: &VectorcraftApp) -> CommandInput {
    let prefs = &app.session.prefs;
    let mut input =
        CommandInput::new().states(&app.menus.states).overrides(window_overrides(app)).holds(prefs.hold_shortcuts.then(|| prefs.key_hold_delay()));
    if let Some(catalog) = &app.menus.catalog {
        input = input.catalog(catalog.clone());
    }
    input.gate(CommandGate::new(gate_state(app), gate_open))
}

/// The user's shortcuts as the window's keymap takes them, with Select All and Clear showing the keys their framework
/// copies win ([`build_catalog`]).
pub(crate) fn window_overrides(app: &VectorcraftApp) -> Arc<Overrides> {
    match &app.menus.window_keys {
        Some((set, window_keys)) if Arc::ptr_eq(set, &app.shortcut_overrides) => window_keys.clone(),
        _ => app.shortcut_overrides.clone(),
    }
}

/// What the commands' gate reads: whether a file dialog is open or a shortcut is being recorded, whether the app
/// presents, and whether the window is stopped after an error.
fn gate_state(app: &VectorcraftApp) -> (bool, bool, bool) {
    (app.file_dialog_open() || recording_shortcut(app), app.ui.screen_mode == 3, app.window_stopped())
}

/// Whether `command` may run now: nothing while a file dialog is open or a shortcut is being recorded, only
/// Presentation Mode's own toggle while presenting, and only what saves or closes while the window is stopped, as it
/// shows neither the document nor what another command opens.
fn gate_open(&(blocked, presenting, stopped): &(bool, bool, bool), command: &CommandRef) -> bool {
    if blocked {
        false
    } else if stopped {
        matches!(command.id.as_ref(), "file.save" | "file.saveAs" | "file.close" | "app.quit")
    } else {
        !presenting || command.id == "view.presentation"
    }
}

/// [`gate_open`] for `command` in the app's state now.
pub(crate) fn gate_lets(app: &VectorcraftApp, command: &CommandRef) -> bool {
    gate_open(&gate_state(app), command)
}

pub(crate) fn role(title: &str) -> MenuRole {
    match title {
        "VectorCraft" => MenuRole::App,
        "File" => MenuRole::File,
        "Edit" => MenuRole::Edit,
        "Window" => MenuRole::Window,
        "Help" => MenuRole::Help,
        _ => MenuRole::Other,
    }
}

/// The hash of what the catalog's rows depend on, which moves its generation: `plays` are the
/// actions' function keys, a row each, `copy_keys` the chords the copies of app commands take and `tools` the set the
/// tool rows' icons come from. The rows the scripts and the fonts add are compared as rows ([`CatalogInputs`]) and
/// hashed into the catalog's generation as rows ([`rows_generation`]), so a new listing or font scan that leaves them
/// as they were keeps the catalog and the window's keymap.
fn generation(listed: &Listed, plays: &[(String, craft::keymap::Chord)], copy_keys: &[(&str, Vec<Binding>)], tools: ToolIcons) -> u64 {
    let mut h = DefaultHasher::new();
    (crate::i18n::current().code(), plugin_revision()).hash(&mut h);
    (listed, plays, copy_keys, tools).hash(&mut h);
    h.finish()
}

/// The catalog's generation: `base` ([`generation`]) with each row's key, label, kind, menu paths, the parts of them
/// that are the user's own names and who runs its shortcuts, so it moves when a row comes, goes, is renamed or moves to
/// another menu, and not when a menu shows or hides an item the rows already had.
fn rows_generation(base: u64, defs: &[CommandDef]) -> u64 {
    let mut h = DefaultHasher::new();
    base.hash(&mut h);
    for def in defs {
        (def.command.key(), &def.label, &def.kind, &def.paths, &def.own_names, &def.dispatch).hash(&mut h);
    }
    h.finish()
}

/// Hashes the names of the saved workspaces and the custom toolbars, which the Window menu lists as rows.
fn hash_listed_names(ui: &UiState, h: &mut DefaultHasher) {
    for w in &ui.workspaces.set.saved {
        w.name.hash(h);
    }
    for t in &ui.custom_toolbars {
        t.name.hash(h);
    }
}

/// The prefixes of linked command sets made for other apps, which VectorCraft does not route: their keys (Shift+=
/// and Alt+Shift+letters for blend modes, Cmd+[ and Cmd+] for layer order, Cmd+G and F3 for a find bar, Insert for
/// warp pins, a rich text editor's Cmd+Enter and Cmd+Shift+B, which the Type tool's editor has, digits and Shift+digits
/// for a painting tool's opacity, the shell's F and Shift+F screen-mode cycle, which `view.screenMode` is, Cmd+A, Cmd+C
/// and Cmd+V for a raw develop window) are VectorCraft's own commands' keys, so the catalog drops them.
const UNROUTED_SETS: [&str; 9] =
    ["blendMode.", "layersPanel.", "find.", "pinWarp.", "perspectiveWarp.", "textEditor.", "toolOpacity.", "screenMode.", "rawDevelop."];

/// The commands of [`UNROUTED_SETS`] that come with default keys.
static UNROUTED: std::sync::LazyLock<Vec<String>> = std::sync::LazyLock::new(|| {
    craft::ui::runtime::commands::sets()
        .into_iter()
        .flat_map(|set| (set.defs)().unwrap_or_default())
        .filter(|def| !def.defaults.is_empty() && UNROUTED_SETS.iter().any(|prefix| def.command.id.starts_with(prefix)))
        .map(|def| def.command.id)
        .collect()
});

/// What the menu tree is built from, apart from the state of its rows: the names it lists ([`Listed`]), the interface
/// language and the languages it offers, the plug-ins, the Scripts folder's listing, the saved proof setups, the fonts
/// with the preferences their rows follow, and the user's shortcuts, which the panel rows show until the window's
/// keymap takes them. Whether a row shows, its label and its tooltip can follow anything in the app:
/// [`Build::restate`] compares them with the built rows at each state change, and this holds none of what they read.
#[derive(PartialEq)]
struct TreeInputs {
    listed: Listed,
    lang: crate::i18n::Lang,
    languages: Vec<crate::i18n::Lang>,
    /// The revisions of the plug-ins, the scripts and the proof setups, and the fonts' generation.
    revisions: [u64; 4],
    fonts_ready: bool,
    /// Font Preview, its samples on white, and font names in English.
    font_prefs: [bool; 3],
    /// Construction Guides and Angle Ticks While Rotating, which their submenus of angles are dimmed without
    /// ([`super::smart_guides::dims_submenu`]).
    angle_guides: [bool; 2],
    overrides: Arc<craft::keymap::Overrides>,
}

impl TreeInputs {
    fn of(app: &VectorcraftApp) -> Self {
        let (prefs, fonts) = (&app.session.prefs, vectorcraft_text::FontDb::global());
        TreeInputs {
            listed: Listed::of(app),
            lang: crate::i18n::current(),
            languages: crate::i18n::Lang::for_picker(),
            revisions: [plugin_revision(), crate::scripts_menu::revision(), crate::dialogs::proof_setup::saved_revision(), fonts.generation()],
            fonts_ready: fonts.installed_fonts_ready(),
            font_prefs: [prefs.font_preview, prefs.font_samples_on_white, prefs.font_names_in_english],
            angle_guides: [prefs.construction_guides, prefs.rotation_angle_ticks],
            overrides: app.shortcut_overrides.clone(),
        }
    }
}

/// The tree's rows as the last build made them from `inputs`, the ones the menus left out included.
struct KeptTree {
    inputs: TreeInputs,
    rows: Vec<TreeRow>,
    /// The commands of the rows shown ([`row_refs`]).
    refs: Arc<[RowRef]>,
}

/// A row's command, its English label, and whether it is checkable.
type RowRef = (CommandRef, String, bool);

/// A row of the tree: the item as [`menu_tree_named`] lists it and how the bar shows it, `None` while it is left out.
struct TreeRow {
    source: Item,
    shown: Option<Shown>,
}

/// What the bar's item takes from the app's state.
#[derive(PartialEq)]
struct Shown {
    title: String,
    tooltip: Option<String>,
    checkable: bool,
}

/// The catalog's references to the rows `rows` shows. A placeholder has none.
fn row_refs(rows: &[TreeRow]) -> Arc<[RowRef]> {
    rows.iter()
        .filter_map(|row| {
            let (shown, command) = (row.shown.as_ref()?, &row.source.command);
            match command.id.as_str() {
                PLACEHOLDER => None,
                TODO => Some((CommandRef::new(TODO), "Coming Soon".into(), false)),
                _ => Some((command.clone(), row.source.label.clone(), shown.checkable)),
            }
        })
        .collect()
}

/// Reads the state of every row and catalog command again. The tree, its layout and the catalog stay as they are while
/// what they are made from does ([`TreeInputs`], [`CatalogInputs`]): a row whose label or tooltip changed is replaced in
/// place ([`patch_bar`]), and the tree is built again when a row comes or goes. Returns whether the tree was built.
fn rebuild(app: &mut VectorcraftApp, target: Target) -> bool {
    // A plug-in effect installed or removed, or back with other options, keeps its shortcut under what its item runs now.
    let in_use = crate::keymap::overrides_in_use(&app.shortcut_overrides, &crate::shortcut_editor::snapshot().effects);
    if in_use != *app.shortcut_overrides {
        app.shortcut_overrides = std::sync::Arc::new(in_use);
        crate::shortcut_editor::clean_script_paths(&mut app.ui.shortcut_sets);
    }
    // A script with a shortcut or a button has a row in the catalog before the first listing and while its file is away.
    crate::scripts_menu::note_saved(app);
    // The Symbols panel menu's states read the selection's instances from the walk this keeps.
    crate::panels::symbols::cache_instances(app);
    // The Glyphs panel menu's East Asian glyph forms read the faces that draw the selected text from the layout this keeps.
    crate::panels::glyphs::refresh_form_faces(app);
    let inputs = TreeInputs::of(app);
    let kept = app.menus.tree.take().filter(|tree| tree.inputs == inputs);
    let mut build = Build { app, lang: crate::i18n::current(), states: States::default(), rows: Vec::new(), checks: Checks::default() };
    let restated = kept.and_then(|mut tree| build.restate(&mut tree.rows).map(|patches| (tree, patches)));
    let (tree, bar) = match restated {
        Some((tree, patches)) => (tree, Bar::Kept(patches)),
        None => {
            // The answers [`Build::restate`] got before it found a row to add or leave out hold for the build.
            (build.states, build.rows) = (States::default(), Vec::new());
            let menus = build.menus(&inputs);
            let rows = std::mem::take(&mut build.rows);
            (KeptTree { inputs, refs: row_refs(&rows), rows }, Bar::Built(menus))
        }
    };
    let Build { states: mut built, mut checks, .. } = build;

    // The catalog is built again only when what its rows are made from changed; edits and selection changes change
    // the rows' states alone.
    let listed = &tree.inputs.listed;
    let inputs = CatalogInputs {
        snapshot: crate::shortcut_editor::snapshot(),
        platform: crate::keymap::platform(),
        plays: crate::panels::actions::function_keys(&app.ui.actions),
        refs: tree.refs.clone(),
        overrides: app.shortcut_overrides.clone(),
        tools: ToolIcons::of(&app.session.prefs),
        generation: generation(listed, &[], &[], ToolIcons::of(&app.session.prefs)),
    };
    let rows = match app.menus.rows.take().filter(|rows| rows.accepted && rows.inputs == inputs) {
        // The inputs are kept as they are now, so equal references of a tree built again are compared by value once.
        Some(rows) => CatalogRows { inputs, ..rows },
        None => {
            let (defs, known) = catalog_defs(&inputs);
            let built = build_catalog(app, listed, &inputs.plays, defs.clone());
            let accepted = built.is_some();
            if let Some((catalog, window_keys)) = built {
                app.menus.catalog = Some(catalog);
                app.menus.window_keys = Some((inputs.overrides.clone(), window_keys));
            }
            CatalogRows { inputs, defs, known, accepted }
        }
    };
    row_states(app, &rows.defs, &rows.known, &mut built, &mut checks);
    let mut states = built.states;
    crate::panels::panel_menu_states(app, &mut states);
    toolbar_item_states(app, &mut states, &mut checks);
    quick_action_item_states(app, &mut states, &mut checks);

    app.menus.checks = checks;
    app.menus.checks_revision = app.session.active().map(|d| d.revision);
    app.menus.rows = Some(rows);
    app.menus.tree = Some(tree);
    let (tree_built, laid) = match bar {
        Bar::Built(menus) => {
            app.menus.bar = MenuBar::new(menus);
            #[cfg(test)]
            {
                app.menus.tree_builds += 1;
            }
            (true, false)
        }
        Bar::Kept(patches) => (false, patch_bar(app, patches)),
    };
    let laid = laid && app.menus.target == Some(target);
    place_recorded(app, tree_built, laid);
    if !laid {
        lay_out(app, target);
    }
    if *app.menus.states != states {
        app.menus.states.edit(|s| *s = states);
    }
    tree_built
}

/// What [`rebuild`] does to the bar: puts newly built menus in it, or replaces the items whose text changed, each with
/// its place among the bar's items.
enum Bar {
    Built(Vec<Menu>),
    Kept(Vec<(usize, Item)>),
}

/// What the catalog's rows are made from: the editor's entries, the platform, the actions' function keys, the menu
/// references with their labels, the user's shortcuts, the tool icon set, and the language, plug-ins, scripts, fonts
/// and listed names.
struct CatalogInputs {
    snapshot: std::sync::Arc<crate::shortcut_editor::Snapshot>,
    platform: craft::keymap::Platform,
    plays: Vec<(String, craft::keymap::Chord)>,
    refs: Arc<[RowRef]>,
    overrides: std::sync::Arc<craft::keymap::Overrides>,
    tools: ToolIcons,
    generation: u64,
}

impl PartialEq for CatalogInputs {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.snapshot, &other.snapshot)
            && std::sync::Arc::ptr_eq(&self.overrides, &other.overrides)
            && (self.platform, self.tools, self.generation) == (other.platform, other.tools, other.generation)
            && self.plays == other.plays
            && (Arc::ptr_eq(&self.refs, &other.refs) || self.refs == other.refs)
    }
}

/// The catalog's rows as the last rebuild made them from `inputs`, the keys of those rows, and whether the catalog
/// took them (a refused set is made again on the next rebuild).
struct CatalogRows {
    inputs: CatalogInputs,
    defs: Vec<CommandDef>,
    known: HashSet<String>,
    accepted: bool,
}

#[cfg(test)]
thread_local! {
    /// How many times this thread made the catalog's rows.
    pub(crate) static CATALOG_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The catalog's rows: the keymap's, with icons, then a row for every menu reference the keymap
/// does not name (by its key or its bare id), with the keys of every row.
// PLAN: the Shift+Space row for MomentaryCommands::RotateView (S-CV8) is the canvas area's: that
// command is not in the app scope, which `AppCatalog` accepts.
// PLAN: ActionsPanelCommands' defs (area plan X6) are menus-w18's; their signature is not visible here.
fn catalog_defs(inputs: &CatalogInputs) -> (Vec<CommandDef>, HashSet<String>) {
    #[cfg(test)]
    CATALOG_BUILDS.set(CATALOG_BUILDS.get() + 1);
    // An action's function key comes first: it takes priority over the command shortcuts.
    let plays = inputs.plays.iter().map(|(name, chord)| {
        let play = CommandRef::with_params(crate::panels::actions::PLAY_ACTION, json!({ "action": name }));
        CommandDef::new(play, name.clone(), Scope::app()).with_default(Binding::new(*chord))
    });
    let mut defs: Vec<CommandDef> = plays
        .chain(crate::keymap::catalog_defs(inputs.platform, &inputs.snapshot).into_iter().map(|d| {
            match crate::panels::command_icon(&d.command.id, inputs.tools) {
                Some(icon) => d.with_icon(icon),
                None => d,
            }
        }))
        .collect();
    // A menu item with a row of its own in Keyboard Shortcuts is a toggle when the menu shows a check mark for it.
    let checked: HashSet<String> = inputs.refs.iter().filter(|(c, _, on)| *on && c.key_text() != c.id.as_str()).map(|(c, ..)| c.key()).collect();
    for def in &mut defs {
        if checked.contains(def.command.key_text().as_ref()) {
            def.kind = CommandKind::Toggle;
        }
    }
    let mut known: HashSet<String> = defs.iter().map(|d| d.command.key()).collect();
    for (command, label, checkable) in inputs.refs.iter() {
        if known.contains(&command.key()) || known.contains(&command.id) {
            continue;
        }
        known.insert(command.key());
        let def = CommandDef::new(command.clone(), label.clone(), Scope::app());
        defs.push(if *checkable { def.toggle() } else { def });
    }
    (defs, known)
}

/// An action takes its application shortcut before either framework edit command.
pub(crate) fn edit_keys_outside_actions(plays: &[(String, craft::keymap::Chord)], platform: Platform) -> impl Fn(&Binding) -> bool {
    let action_keys: HashSet<_> = plays.iter().map(|(_, chord)| Trigger::single(*chord).effective(platform)).collect();
    move |key| key.scope.is_some() || !action_keys.contains(&key.trigger.effective(platform))
}

/// The bindings that the framework's copies of Select All and Clear win among the application commands of the linked
/// framework sets, in the order in which the window's keymap has those commands. `copy_keys` holds the keys of the copies
/// ([`crate::type_editing::app_keys`]), of which those that `keep` takes count. The other commands have the keys that
/// `overrides` gives them, or else their defaults, those in `defs` included. A command other than an edit command has its
/// defaults only when it has an entry in `overrides` of which the keymap can use nothing: without an entry, the
/// framework's window commands give up a default that another command has. Each binding is matched with its own scope
/// active.
pub(crate) fn shown_framework_edits(
    (defs, overrides): (&[CommandDef], &Overrides),
    copy_keys: &[(&'static str, Vec<Binding>)],
    platform: Platform,
    keep: impl Fn(&Binding) -> bool,
) -> HashMap<&'static str, Vec<Binding>> {
    let with_keys = |mut def: CommandDef| {
        if let Some((_, keys)) = copy_keys.iter().find(|(id, _)| *id == def.command.id) {
            def.defaults = keys.iter().filter(|b| keep(b)).cloned().collect();
        } else if let Some(keys) = crate::type_editing::given_keys(overrides, &def.command.key_text()) {
            def.defaults = keys;
        } else if EditCommands::from_ref(&def.command).is_some() || overrides.get(&def.command.id).is_some() {
            for key in defs.iter().filter(|own| own.command == def.command).flat_map(|own| &own.defaults) {
                // test-lint: allow repeat-scan-in-loop the list holds the few default keys of one edit command
                if !def.defaults.contains(key) {
                    def.defaults.push(key.clone());
                }
            }
        } else {
            def.defaults.clear();
        }
        def
    };
    let linked: Vec<CommandDef> = craft::ui::runtime::commands::sets()
        .into_iter()
        .flat_map(|set| (set.defs)().unwrap_or_default())
        .filter(|def| def.scope.is_app())
        .map(with_keys)
        .collect();
    let scopes = linked
        .iter()
        .flat_map(|def| def.defaults.iter().filter_map(|b| b.scope.as_ref()))
        .fold(Scopes::new(), |scopes, scope| scopes.with_context(scope.as_str()));
    let mut keymap = Keymap::new(linked, scopes, platform);
    keymap.set_holds(true);
    crate::shortcuts::FRAMEWORK_EDITS
        .into_iter()
        .map(|(id, _)| {
            let command = CommandRef::new(id);
            let mut keys = keymap.bindings(&command);
            keys.retain(|key| {
                let Some(chord) = key.trigger.chord() else { return true };
                let contexts = key.scope.as_ref().filter(|scope| !scope.is_app()).map(|scope| [scope.as_str()]);
                let active = Active { contexts: contexts.as_ref().map_or(&[], |scope| &scope[..]), ..Active::NONE };
                if key.trigger.is_hold() {
                    keymap.hold_of(&chord, &active).as_ref() == Some(&command)
                } else {
                    matches!(keymap.lookup(&chord, key.trigger.is_double(), &active), Lookup::Run(winner) if winner == command)
                }
            });
            (id, keys)
        })
        .collect()
}

/// The catalog made from `defs` and the shortcuts the window's keymap takes with it ([`window_overrides`]), or `None` when
/// the catalog refuses them.
fn build_catalog(
    app: &VectorcraftApp,
    listed: &Listed,
    plays: &[(String, craft::keymap::Chord)],
    defs: Vec<CommandDef>,
) -> Option<(AppCatalog, Arc<Overrides>)> {
    let platform = crate::keymap::platform();
    let outside_actions = edit_keys_outside_actions(plays, platform);
    let mut copy_keys = crate::type_editing::app_keys(&defs, &app.shortcut_overrides);
    let shown = shown_framework_edits((&defs, &app.shortcut_overrides), &copy_keys, platform, &outside_actions);
    let mut defs = defs;
    // The framework's Select All and Delete come before the actions in the keymap, so they get no key that plays an action.
    // The app rows show the keys their framework copies win. When all keys play actions, the keymap hides them itself.
    let mut window_keys = None;
    for (id, keys) in &mut copy_keys {
        let Some(command) = crate::shortcuts::engine_id(id) else { continue };
        let given = keys.len();
        keys.retain(&outside_actions);
        if keys.is_empty() && given > 0 {
            continue;
        }
        let display = shown.get(*id).map_or(keys.as_slice(), Vec::as_slice);
        if display.len() < given {
            let window_keys = window_keys.get_or_insert_with(|| Overrides::clone(&app.shortcut_overrides));
            window_keys.insert(command, display.iter().map(Binding::to_string).collect());
        }
        if let Some(def) = defs.iter_mut().find(|def| def.command.id == command) {
            def.dispatch = Dispatch::App;
        }
    }
    let window_keys = window_keys.map_or_else(|| app.shortcut_overrides.clone(), Arc::new);
    // Zoom In and Zoom Out fire while a dialog holds the canvas open, as the canvas's own commands did. Whether a
    // dialog covers the canvas or keeps it open is the framework's call: the zoom keys follow the canvas's own view
    // commands (`shortcuts::run_fired`).
    for id in ["view.zoomIn", "view.zoomOut"] {
        if let Some(def) = defs.iter_mut().find(|d| d.command.id == id) {
            def.modal = ModalRule::InDialogs;
        }
    }
    // Cmd+Shift+= belongs to both Superscript and Zoom In: the keymap runs the one that is enabled, Superscript with
    // type selected and Zoom In otherwise. Both defaults live in the catalog (`keymap::default_aliases`), so Keyboard
    // Shortcuts shows them fixed.
    let (defs, linked_keys) = without_linked(defs);
    let generation = rows_generation(generation(listed, plays, &copy_keys, ToolIcons::of(&app.session.prefs)), &defs);
    match AppCatalog::new(defs, generation) {
        Ok(catalog) => {
            // While a text field has the keys no shortcut runs, as in production; the text-editing chords still edit it,
            // and the Type tool's commands run while it types.
            // The document canvas also defaults to Cmd+0, but its Fit on Screen stops at actual size.
            // Leave that chord to VectorCraft's Fit Artboard in Window.
            let fit_on_screen = CommandRef::from(craft::ui::canvas::ViewCommands::FitOnScreen);
            let catalog = catalog.typing_rule(TypingRule::AllWait).replace_defaults(fit_on_screen.id, Vec::new());
            // The canvas's own Zoom In and Zoom Out zoom about its centre. VectorCraft's commands bring the selection
            // to the middle (Selection & Anchor Display › Zoom to Selection), so they own Cmd+=, Cmd+- and Cmd+Shift+=.
            let canvas_zoom =
                [craft::ui::canvas::ViewCommands::ZoomIn, craft::ui::canvas::ViewCommands::ZoomOut].map(|command| CommandRef::from(command).id);
            let catalog = canvas_zoom.into_iter().fold(catalog, |catalog, id| catalog.replace_defaults(id, Vec::new()));
            let catalog = linked_keys.into_iter().fold(catalog, |catalog, (id, keys)| catalog.replace_defaults(id, keys));
            let catalog = UNROUTED.iter().fold(catalog, |catalog, id| catalog.replace_defaults(id.as_str(), Vec::new()));
            Some((copy_keys.into_iter().fold(catalog, |catalog, (id, keys)| catalog.replace_defaults(id, keys)), window_keys))
        }
        // A refused catalog is a bug in the rows; the last good one keeps the commands working.
        Err(e) => {
            eprintln!("menu catalog refused: {e:?}");
            None
        }
    }
}

/// The state of every catalog row in `defs` the tree did not set, and of the engine commands the palette lists that no
/// row names (`known` holds the rows' keys).
fn row_states(app: &VectorcraftApp, defs: &[CommandDef], known: &HashSet<String>, states: &mut States, checks: &mut Checks) {
    for d in defs {
        if !states.has(&d.command) {
            states.set(d.command.clone(), row_state(app, &d.command, &d.label, checks));
        }
    }
    // The engine commands the palette lists and no row names (Asset Export's Remove and Rename) are dimmed there and say
    // why, as the rows are.
    for c in crate::palette::listed_engine_commands().filter(|c| !known.contains(c.id)) {
        let command = CommandRef::new(c.id);
        if !states.has(&command) {
            states.set(command.clone(), row_state(app, &command, c.label, checks));
        }
    }
}

/// The states the menu tree and the catalog rows get during a rebuild, with the binding key ([`CommandRef::key`]) of
/// each command given one. [`CommandStates::get`] compares a command with the states of the same id until it finds it,
/// and every Type › Font row runs `text.setStyle`: with a large font library, looking up each font row there compares
/// thousands. A command whose key is recorded has a state, since commands with equal keys are equal.
#[derive(Default)]
struct States {
    states: CommandStates,
    keys: HashSet<String>,
}

impl States {
    /// Gives `command` `state`, in place of the state it had.
    fn set(&mut self, command: CommandRef, state: CommandState) {
        self.keys.insert(command.key());
        self.states.set(command, state);
    }

    /// Whether `command` has a state: found by its key, else by [`CommandStates::get`], which also finds a command
    /// equal to one with another key (JSON numbers `0.0` and `-0.0` are equal and write different keys).
    fn has(&self, command: &CommandRef) -> bool {
        self.keys.contains(command.key_text().as_ref()) || self.states.get(command).is_some()
    }
}

/// The state of the menu bar's items that toolbars made with New Toolbar hold, where no row sets it: a "…" item with
/// params of its own, whose button opens its dialog.
fn toolbar_item_states(app: &VectorcraftApp, states: &mut CommandStates, checks: &mut Checks) {
    if app.ui.custom_toolbars.iter().all(|bar| bar.commands.is_empty()) {
        return;
    }
    let items = crate::custom_toolbars::items::menu_bar_items();
    let held = app.ui.custom_toolbars.iter().flat_map(|bar| &bar.commands);
    for item in held.filter_map(|id| items.find(id)).filter(|item| item.built()) {
        let run = item.run();
        if states.get(&run).is_none() {
            states.set(run, row_state(app, &item.command, &item.label, checks));
        }
    }
}

/// The state of each menu bar item added to the selection's Quick Actions, where no row sets it.
fn quick_action_item_states(app: &mut VectorcraftApp, states: &mut CommandStates, checks: &mut Checks) {
    use crate::panels::properties::{default_actions, quick_actions};

    let Some(kind) = quick_actions::kind(app) else { return };
    if app.ui.quick_actions.get(kind).is_none_or(Vec::is_empty) {
        return;
    }
    let defaults = default_actions(app);
    let items = crate::custom_toolbars::items::menu_bar_items();
    let held = app.ui.quick_actions.get(kind).into_iter().flatten().filter(|id| !defaults.iter().any(|(action, _)| action.command == *id));
    for item in held.filter_map(|id| items.find(id)).filter(|item| item.built()) {
        let run = item.run();
        if states.get(&run).is_none() {
            states.set(run, row_state(app, &item.command, &item.label, checks));
        }
    }
}

/// What [`why_off`] answered for each command id during one rebuild. The answer depends on the id and the app's state,
/// not on the row's params, so the rows that share an id (Effect's dialogs, Window's panels, the interface languages)
/// run their command's check once.
#[derive(Default)]
pub(super) struct Checks {
    by_command: std::collections::HashMap<String, Option<Option<String>>>,
    graph_selection: Option<bool>,
}

impl Checks {
    /// [`why_off`] for `id`, asked once.
    pub(super) fn why_off(&mut self, app: &VectorcraftApp, id: &str) -> Option<Option<String>> {
        if let Some(why) = self.by_command.get(id) {
            return why.clone();
        }
        let why = why_off_with_graph_selection(app, id, &mut self.graph_selection);
        self.by_command.insert(id.to_owned(), why.clone());
        why
    }
}

/// `defs` without the commands a linked framework set defines (Undo, Redo, Cut, Copy, Paste, Tab's panels toggles and
/// What's New): the set's definition is the command's. With them, the keys each has beyond the set's, as the set's keys
/// and those (Cut, Copy and Paste's F2, F3 and F4 outside macOS).
fn without_linked(defs: Vec<CommandDef>) -> (Vec<CommandDef>, Vec<(String, Vec<Binding>)>) {
    let mut own = Vec::with_capacity(defs.len());
    let mut keys = Vec::new();
    for def in defs {
        let Some(mut set_keys) = linked_defaults(&def.command) else {
            own.push(def);
            continue;
        };
        let extra: Vec<Binding> = def.defaults.into_iter().filter(|key| !set_keys.contains(key)).collect();
        if !extra.is_empty() {
            set_keys.extend(extra);
            keys.push((def.command.id, set_keys));
        }
    }
    (own, keys)
}

/// The default keys of every command that the linked framework sets define, by its binding key ([`CommandRef::key`]).
static LINKED_DEFAULTS: std::sync::LazyLock<std::collections::HashMap<String, Vec<Binding>>> = std::sync::LazyLock::new(|| {
    craft::ui::runtime::commands::sets()
        .into_iter()
        .flat_map(|set| (set.defs)().unwrap_or_default())
        .map(|def| (def.command.key(), def.defaults))
        .collect()
});

/// The default keys of `command`, with its params, when a linked framework set defines it.
fn linked_defaults(command: &CommandRef) -> Option<Vec<Binding>> {
    LINKED_DEFAULTS.get(&*command.key_text()).cloned()
}

/// What's New's state, for its command `id`: marked with a dot while it has unread entries, with a description that gives
/// their number. `None` for another command.
fn news_state(app: &VectorcraftApp, id: &str) -> Option<CommandState> {
    if id == crate::whats_new::COMMAND { crate::whats_new::command_state(app) } else { None }
}

/// The state of the row `command`, named `label` in the catalog: on or dimmed with its reason, checked, and its title
/// where the app shows another.
fn row_state(app: &VectorcraftApp, command: &CommandRef, label: &str, checks: &mut Checks) -> CommandState {
    let state_id = crate::keymap::state_id(command);
    let (enabled, checked) = shown_state_with(app, state_id, &command.params, &mut |id| checks.why_off(app, id)).unwrap_or((false, None));
    let news = news_state(app, &command.id).filter(|_| enabled);
    let mut state = news.unwrap_or_else(|| CommandState::new().enabled(enabled));
    if let Some(on) = checked {
        state = state.checked(on);
    }
    let shown = display_label(app, &command.id, label);
    if shown != label {
        state = state.title(shown.clone());
    }
    if !enabled {
        state = state.hint(off_reason_with(app, command, &shown, checks.why_off(app, state_id)));
    }
    state
}

/// What the dimmed row `command`, named `label`, says in the interface language: the engine's reason, the panels' in
/// Presentation Mode, else that the command is not available right now.
pub(crate) fn off_reason(app: &VectorcraftApp, command: &CommandRef, label: &str) -> String {
    off_reason_with(app, command, label, why_off(app, crate::keymap::state_id(command)))
}

/// [`off_reason`] from `why`, what [`why_off`] answered for the command's state id.
fn off_reason_with(app: &VectorcraftApp, command: &CommandRef, label: &str, why: Option<Option<String>>) -> String {
    why.flatten()
        .or_else(|| if command.id == "window.panel" { crate::palette::refusal(app, command) } else { None })
        .map_or_else(|| crate::i18n::msg(&format!("command `{label}` is not available right now")), |why| crate::i18n::msg(&why))
}

/// The title a row shows in `lang`: the Settings pages read `Page…`, the other rows their label as the menus draw it.
pub(crate) fn item_title(app: &VectorcraftApp, lang: crate::i18n::Lang, id: &str, params: &Value, label: &str) -> String {
    if id == "edit.preferences"
        && let Some(page) = params.get("category").and_then(Value::as_str)
    {
        return format!("{}…", crate::i18n::tr(lang, page));
    }
    shown_label(app, id, params, label)
}

/// The tree turned into the bar's nodes, with the state of every item it keeps.
struct Build<'a> {
    app: &'a VectorcraftApp,
    lang: crate::i18n::Lang,
    states: States,
    /// The tree's rows in order, the ones the menus leave out included.
    rows: Vec<TreeRow>,
    checks: Checks,
}

impl Build<'_> {
    /// The menus built from `inputs`.
    fn menus(&mut self, inputs: &TreeInputs) -> Vec<Menu> {
        menu_tree_named(self.app.session.prefs.font_names_in_english, &inputs.listed)
            .into_iter()
            .map(|(title, nodes)| {
                let shown = self.title(title, true);
                let translated = shown != title;
                let menu = Menu::new(shown, self.nodes(nodes)).role(role(title));
                if translated { menu.english(title) } else { menu }
            })
            .collect()
    }

    /// Reads the state of each of `rows` again and brings what the bar shows of it up to date. Returns the items whose
    /// label or tooltip changed, each with its place among the bar's items, or `None` when a row comes, goes or starts
    /// or stops being checkable, which takes a new tree.
    fn restate(&mut self, rows: &mut [TreeRow]) -> Option<Vec<(usize, Item)>> {
        let (mut patches, mut place) = (Vec::new(), 0);
        for row in rows {
            match (self.row(&row.source), &mut row.shown) {
                (None, None) => {}
                (Some(now), Some(was)) if now.checkable == was.checkable => {
                    if now != *was {
                        patches.push((place, self.dress(row.source.clone(), &now)));
                        *was = now;
                    }
                    place += 1;
                }
                _ => return None,
            }
        }
        Some(patches)
    }

    /// `source` as shown: translated when `translate` (a plug-in's or folder's name is not).
    fn title(&self, source: &str, translate: bool) -> String {
        if translate { crate::i18n::tr(self.lang, source).to_string() } else { source.to_string() }
    }

    fn nodes(&mut self, nodes: Vec<Node>) -> Vec<Node> {
        nodes.into_iter().filter_map(|n| self.node(n)).collect()
    }

    /// `node` as the bar shows it, or `None` while the menus leave it out ([`shown_state`]).
    fn node(&mut self, node: Node) -> Option<Node> {
        Some(match node {
            Node::Item(item) => Node::Item(self.item(item)?),
            Node::Heading(text) => Node::Heading(self.title(&text, true)),
            // A plug-in's submenu shows its name as it is, as its items do, and so does a subfolder of
            // the Scripts folder.
            Node::Submenu { label, children, role, platforms, open_with_disabled_children, .. } => {
                let named = holds_plugin_commands(&children) || crate::scripts_menu::is_folder(&children);
                let shown = self.title(&label, !named);
                let translated = shown != label;
                // The bar's rows take their states from their commands, so the submenu of the angles is told that its rows
                // are dimmed.
                let enabled = !super::smart_guides::dims_submenu(&self.app.session.prefs, &children);
                let mut submenu = Node::submenu(shown, self.nodes(children))
                    .platforms(platforms)
                    .enabled(enabled)
                    .open_with_disabled_children(open_with_disabled_children);
                if translated {
                    submenu = submenu.english(label);
                }
                match role {
                    Some(role) => submenu.role(role),
                    None => submenu,
                }
            }
            other => other,
        })
    }

    /// The bar's item for `source`, or `None` while the menus leave it out, and the row kept for it.
    fn item(&mut self, source: Item) -> Option<Item> {
        let shown = self.row(&source);
        let item = shown.as_ref().map(|shown| self.dress(source.clone(), shown));
        self.rows.push(TreeRow { source, shown });
        item
    }

    /// The bar's item for `source` with the title and the tooltip of `shown`.
    fn dress(&self, source: Item, shown: &Shown) -> Item {
        let mut item = source;
        if item.command.id == PLACEHOLDER {
            item.enabled = false;
        }
        if shown.tooltip.is_some() {
            item.tooltip.clone_from(&shown.tooltip);
        }
        // The bar draws a row's own label, not its state's title, so a row named after the app's state (Undo
        // Rectangle, Last Effect: Drop Shadow) takes that name as its label, keeping the English one for its letter.
        if shown.title != item.label {
            let english = std::mem::replace(&mut item.label, shown.title.clone());
            item.english.get_or_insert(english);
        }
        let command = item.command.clone();
        self.decorate(item, &command.id, &command.params)
    }

    /// Sets the state of `source`'s command and returns what the bar shows of it, or `None` while the menus leave it
    /// out ([`shown_state`]).
    fn row(&mut self, source: &Item) -> Option<Shown> {
        let command = &source.command;
        if command.id == TODO {
            self.states.set(command.clone(), CommandState::new().enabled(false));
            let tip = crate::i18n::tr(self.lang, TODO_TOOLTIP).to_string();
            return Some(Shown { title: source.label.clone(), tooltip: Some(tip), checkable: false });
        }
        // A placeholder shows its text in the UI language, as a heading does, and runs nothing.
        if command.id == PLACEHOLDER {
            self.states.set(command.clone(), CommandState::new().enabled(false));
            return Some(Shown { title: self.title(&source.label, true), tooltip: None, checkable: false });
        }
        let (id, params) = (command.id.as_str(), &command.params);
        let (app, checks) = (self.app, &mut self.checks);
        let (enabled, checked) = shown_state_with(app, id, params, &mut |id| checks.why_off(app, id))?;
        let title = self.item_title(id, params, &source.label);
        let news = news_state(app, id).filter(|_| enabled);
        let mut state = news.unwrap_or_else(|| CommandState::new().enabled(enabled)).title(title.clone());
        if let Some(on) = checked {
            state = state.checked(on);
        }
        let mut tooltip = None;
        // A Smart Guides choice that has no effect while Smart Guides is off says so.
        let idle = super::smart_guides::idle_reason(id, self.app.ui.view.smart_guides);
        // Expand… dimmed for appearance attributes says so in its tooltip; `why` holds what its check found, kept from
        // the state above.
        let appearance_first = crate::dialogs::expand::appearance_first();
        let why = if id == "ui.expandDialog" { self.checks.why_off(self.app, id) } else { None };
        let tip = if why.as_ref().is_some_and(|w| w.as_deref() == Some(appearance_first)) {
            Some(crate::i18n::tr(self.lang, appearance_first).to_string())
        } else if enabled {
            idle.map(|reason| crate::i18n::tr(self.lang, reason).to_string())
        } else {
            // The reason reads the check of the command's state id, which is `id` but for the framework's own rows.
            let why = self.checks.why_off(self.app, crate::keymap::state_id(command));
            Some(off_reason_with(self.app, command, &title, why))
        };
        if let Some(tip) = tip {
            state = state.hint(tip.clone());
            if id == "ui.expandDialog" || idle.is_some() {
                tooltip = Some(tip);
            }
        }
        self.states.set(command.clone(), state);
        Some(Shown { title, tooltip, checkable: checked.is_some() })
    }

    /// The title a row shows: the Settings pages read `Page…`, the other rows their label as the
    /// menus draw it.
    fn item_title(&self, id: &str, params: &Value, label: &str) -> String {
        item_title(self.app, self.lang, id, params, label)
    }

    /// The alternates (a modifier held as the row is chosen), the font sample and the shortcut of a row.
    fn decorate(&self, item: Item, id: &str, params: &Value) -> Item {
        let run_with = |mods: Mods, p: Value| Alternate::new(mods, CommandRef::with_params(id, p));
        let held = |shift: bool, alt: bool| Mods { cmd: false, ctrl: false, alt, shift };
        match id {
            // A panel row shows the chord of the panel's shortcut (`panel:<id>`), which binds `window.panel {panel}`;
            // a Window row runs it with `toggle: true`, so the framework finds no chord for the row's own command.
            // Settings' first page shows Preferences' shortcut, which binds `edit.preferences` with no page.
            _ if reads_keymap(id, params) => {
                let mut item = item;
                item.shortcut = super::labels::item_shortcut(self.app, id, params);
                item
            }
            "ui.expandDialog" => item.alternate(run_with(held(false, true), json!({ "immediate": true }))),
            crate::addons::select::link_status::COMMAND => {
                item.alternate(run_with(held(true, false), crate::addons::select::link_status::with_shift(params.clone())))
            }
            "text.setStyle" if self.app.session.prefs.font_preview => match params.get("font").and_then(Value::as_str) {
                // The sample's slot after the family's name is 90 by 16, as the in-window bar had it.
                Some(font) => {
                    item.sample(ThumbAspect::new(90, 16), crate::font_menu::menu_sample(font, self.app.session.prefs.font_samples_on_white))
                }
                None => item,
            },
            _ => item,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with_document() -> (VectorcraftApp, egui::Context) {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let ctx = crate::testing::ui_context();
        refresh(&mut app, &ctx);
        (app, ctx)
    }

    /// The catalog's generation moves when a part of a row's menu path becomes a name of the user's own, or when the row
    /// goes to another menu, with the same key and label.
    #[test]
    fn a_rows_menu_path_and_its_own_names_move_the_generation() {
        let row = |menu: &str, own: std::ops::Range<usize>| {
            [CommandDef::new(CommandRef::new("test.row"), "Open", Scope::app()).with_named_path(vec![menu.to_string(), "Open".to_string()], own)]
        };
        let before = rows_generation(0, &row("File", 0..0));
        assert_eq!(rows_generation(0, &row("File", 0..0)), before);
        assert_ne!(rows_generation(0, &row("File", 1..2)), before, "the label is marked as the user's own");
        assert_ne!(rows_generation(0, &row("Object", 0..0)), before, "another menu");
    }

    #[test]
    fn repeat_options_on_make_changes_the_menu_rows_key() {
        let (mut app, _) = app_with_document();
        let before = rows_key(&app, None);
        app.session.execute("prefs.set", &json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        assert_ne!(rows_key(&app, None), before);
    }

    /// Ungroup and Release Clipping Mask are on only while the selection has a group or a clipping mask, and Ungroup
    /// follows Ungroup Keeps Clipping Masks with the same selection.
    #[test]
    fn ungroup_and_release_rows_follow_the_selection_and_the_preference() {
        let (mut app, ctx) = app_with_document();
        let rect = |app: &mut VectorcraftApp, x: i32| {
            app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap()
        };
        let path = rect(&mut app, 0);
        let (a, b) = (rect(&mut app, 30), rect(&mut app, 40));
        let group = app.run("object.group", json!({"ids": [a, b]})).unwrap()["id"].as_u64().unwrap();
        let (art, mask) = (rect(&mut app, 70), rect(&mut app, 80));
        let clip = app.run("object.clippingMask.make", json!({"ids": [art, mask]})).unwrap()["id"].as_u64().unwrap();
        let rows = |app: &mut VectorcraftApp| {
            refresh(app, &ctx);
            ["object.ungroup", "object.clippingMask.release"].map(|id| {
                let on = app.menus.states.get(&CommandRef::new(id)).unwrap().is_enabled();
                assert_eq!(why_off(app, id).is_none(), on, "{id}");
                on
            })
        };
        for (id, expected) in [(path, [false, false]), (group, [true, false]), (clip, [true, true])] {
            app.run("select.set", json!({"ids": [id]})).unwrap();
            assert_eq!(rows(&mut app), expected, "{id}");
        }
        app.session.execute("prefs.set", &json!({"key": "ungroupKeepsClippingMasks", "value": true})).unwrap();
        assert_eq!(rows(&mut app), [false, true], "Ungroup keeps the selected clip group whole");
    }

    /// An app with a document and its window's keymap. The fonts and plug-ins the tree lists are the whole process's, so
    /// each test that uses it runs in a process of its own ([`crate::testing::in_own_process`]).
    fn settled_app() -> (VectorcraftApp, egui::Context) {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
        // The scan of the installed fonts, which the app starts, changes the fonts' generation when it ends: wait for it.
        vectorcraft_text::FontDb::global().family_list();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let ctx = crate::testing::ui_context();
        for _ in 0..3 {
            crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
        }
        assert!(window_keymap(&app).is_some(), "the window has its keymap");
        (app, ctx)
    }

    /// Whether the states hold `id` as a command that can run.
    fn on(app: &VectorcraftApp, id: &str) -> bool {
        app.menus.states.get(&CommandRef::new(id)).is_some_and(CommandState::is_enabled)
    }

    /// The labels of `id`'s row in the bar and in the laid-out bar.
    fn labels(app: &VectorcraftApp, id: &str) -> [Option<String>; 2] {
        [&app.menus.bar, &*app.menus.laid].map(|bar| bar.items().into_iter().find(|it| it.command.id == id).map(|it| it.label.clone()))
    }

    /// Whether the submenu among `nodes`, at any depth, whose first row runs `command` can be opened.
    fn submenu_opens(nodes: &[Node], command: &str) -> Option<bool> {
        nodes.iter().find_map(|node| match node {
            Node::Submenu { children, enabled, .. } => match children.first() {
                Some(Node::Item(it)) if it.command.id == command => Some(*enabled),
                _ => submenu_opens(children, command),
            },
            _ => None,
        })
    }

    /// While Construction Guides is off, the in-window bar dims the submenu of its angles, and the key of a set of
    /// angles says why and leaves the set in use as it is. With Construction Guides on, the submenu opens and the key
    /// sets the angles.
    #[test]
    fn construction_guides_off_dims_the_angles_submenu_and_their_keys() {
        const ANGLES: &str = "view.smartGuides.constructionAngles";
        if !crate::testing::in_own_process("menus::model::tests::construction_guides_off_dims_the_angles_submenu_and_their_keys") {
            return;
        }
        let (mut app, ctx) = settled_app();
        let id = CommandRef::with_params(ANGLES, json!({"angles": "30° Angles"})).key();
        app.run("shortcuts.set", json!({"id": id, "shortcut": "Shift+F11", "force": true})).unwrap();
        app.run("prefs.set", json!({"key": "constructionAngles", "value": "60° Angles"})).unwrap();
        for (on, set) in [(false, "60° Angles"), (true, "30° Angles")] {
            app.run("prefs.set", json!({"key": "constructionGuides", "value": on})).unwrap();
            for _ in 0..2 {
                crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
            }
            let opens = app.menus.laid.menus.iter().find_map(|menu| submenu_opens(&menu.children, ANGLES));
            assert_eq!(opens, Some(on), "the submenu with Construction Guides {on}");

            app.ui.status.clear();
            // The key goes down in one frame and up in the next, so the next press is a new one.
            for pressed in [true, false] {
                let key = egui::Event::Key {
                    key: egui::Key::F11,
                    physical_key: Some(egui::Key::F11),
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::SHIFT,
                };
                crate::testing::app_frame(&mut app, &ctx, egui::RawInput { events: vec![key], ..Default::default() });
            }
            assert_eq!(app.session.prefs.construction_angles, set, "the key with Construction Guides {on}");
            assert_eq!(app.ui.status.contains("turn on Construction Guides first"), !on, "{}", app.ui.status);
        }
    }

    #[test]
    fn the_view_menu_follows_rotation_step_and_angle_ticks_preferences() {
        use super::super::smart_guides::{SHIFT_STEP, TICK_STEP};

        if !crate::testing::in_own_process("menus::model::tests::the_view_menu_follows_rotation_step_and_angle_ticks_preferences") {
            return;
        }
        let (mut app, ctx) = settled_app();
        app.session.prefs.rotation_angle_ticks = true;
        refresh(&mut app, &ctx);
        let checked = |app: &VectorcraftApp, id, angle| {
            let command = CommandRef::with_params(id, json!({"angle": angle}));
            app.menus.states.get(&command).and_then(CommandState::is_checked)
        };
        let opens = |app: &VectorcraftApp| app.menus.laid.menus.iter().find_map(|menu| submenu_opens(&menu.children, TICK_STEP));
        assert_eq!(opens(&app), Some(true));
        let trees = app.menus.tree_builds;
        for (id, before) in [(TICK_STEP, 5), (SHIFT_STEP, 45)] {
            assert_eq!(checked(&app, id, before), Some(true));
            assert_eq!(checked(&app, id, 30), Some(false));
            match id {
                TICK_STEP => app.session.prefs.rotation_tick_step = 30.0,
                _ => app.session.prefs.rotation_shift_step = 30.0,
            }
            refresh(&mut app, &ctx);
            assert_eq!(checked(&app, id, before), Some(false));
            assert_eq!(checked(&app, id, 30), Some(true));
        }
        assert_eq!(app.menus.tree_builds, trees);

        app.session.prefs.rotation_angle_ticks = false;
        refresh(&mut app, &ctx);
        assert_eq!(opens(&app), Some(false));
        assert_eq!(app.menus.tree_builds, trees + 1);
    }

    /// A selection change and an ordinary command read the rows' states again and leave the tree and its layout as
    /// they are. Object › Group goes on in the menu with the selection, and its shortcut runs it in the next frame.
    #[test]
    fn a_selection_change_and_a_command_keep_the_tree() {
        if !crate::testing::in_own_process("menus::model::tests::a_selection_change_and_a_command_keep_the_tree") {
            return;
        }
        let (mut app, ctx) = settled_app();
        for x in [0, 40] {
            app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap();
        }
        app.run("select.none", json!({})).unwrap();
        refresh(&mut app, &ctx);
        assert!(!on(&app, "object.group"), "nothing is selected");
        let counts = |app: &VectorcraftApp| (app.menus.rebuilds, app.menus.tree_builds, app.menus.layouts);
        let (states, trees, layouts) = counts(&app);
        let patched = app.menus.laid.revision();

        app.run("select.all", json!({})).unwrap();
        refresh(&mut app, &ctx);
        assert_eq!(counts(&app), (states + 1, trees, layouts), "a selection change runs the states alone");
        assert!(on(&app, "object.group"), "the row follows the selection");

        app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
        refresh(&mut app, &ctx);
        assert_eq!(counts(&app), (states + 2, trees, layouts), "a command runs the states alone");
        let undo = Some("Undo Fill Color 2 Objects".to_string());
        assert_eq!(labels(&app, "edit.undo"), [undo.clone(), undo], "Edit › Undo names the command and its objects in both bars");
        assert_ne!(app.menus.laid.revision(), patched, "the in-window bar draws the new name");

        // The shortcut in the frame right after a selection change, with no frame between them.
        app.run("select.none", json!({})).unwrap();
        refresh(&mut app, &ctx);
        assert!(!on(&app, "object.group"));
        app.run("select.all", json!({})).unwrap();
        let modifiers = craft::keymap::Mods::CMD.to_egui(crate::keymap::platform());
        let key = egui::Event::Key { key: egui::Key::G, physical_key: Some(egui::Key::G), pressed: true, repeat: false, modifiers };
        crate::testing::app_frame(&mut app, &ctx, egui::RawInput { events: vec![key], ..Default::default() });
        assert_eq!(app.session.active().map(|d| d.selection.objects.len()), Some(1), "the shortcut grouped the two rectangles");
        assert_eq!(app.menus.tree_builds, trees, "no step built the tree");
    }

    /// Each thing the tree lists builds it once when it alone changes, and a row that comes does too.
    #[test]
    fn each_input_of_the_tree_builds_it_once() {
        use crate::i18n::LangExt as _;
        use vectorcraft_plugins::wat as tpl;

        if !crate::testing::in_own_process("menus::model::tests::each_input_of_the_tree_builds_it_once") {
            return;
        }
        let (mut app, ctx) = settled_app();
        fn pref(app: &mut VectorcraftApp, key: &str) {
            let on = app.run("prefs.get", json!({ "key": key })).unwrap();
            let on = on.as_bool().or_else(|| on["value"].as_bool()).unwrap();
            app.run("prefs.set", json!({ "key": key, "value": !on })).unwrap();
        }
        type Change = (&'static str, fn(&mut VectorcraftApp));
        let changes: &[Change] = &[
            ("a plug-in", |app| {
                let module = tpl::module(&tpl::manifest("test.ui.menu.tree", "filter", "{}"), tpl::ECHO, "", 1);
                let module = vectorcraft_format::base64_encode(&wat::parse_str(module).unwrap());
                app.run("plugin.install", json!({ "dataBase64": module })).unwrap();
            }),
            ("a font", |_| {
                let font = vectorcraft_text::test_fonts::named_copy(false, ("Menutree Sans", "Regular", "Version 1.000", "MenutreeSans-Regular"));
                assert_eq!(vectorcraft_text::FontDb::global().add_font(font.unwrap()), 1);
            }),
            ("the scripts", |_| crate::scripts_menu::bump_revision()),
            ("the proof setups", |_| crate::dialogs::proof_setup::bump_revision()),
            ("a workspace", |app| drop(app.run("window.workspace.new", json!({"name": "Mine"})).unwrap())),
            ("a toolbar", |app| drop(app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap())),
            ("an SVG filter", |app| {
                app.run("svgFilter.define", json!({"xml": r#"<filter id="Shift"><feOffset dx="3" dy="3"/></filter>"#})).unwrap();
            }),
            ("a recent font", |app| app.ui.recent_fonts.insert(0, "Menutree Sans".into())),
            ("a shortcut", |app| drop(app.run("shortcuts.set", json!({"id": "panel:layers", "shortcut": "Cmd+Alt+Shift+F9"})).unwrap())),
            ("font previews", |app| pref(app, "fontPreview")),
            ("samples on white", |app| pref(app, "fontSamplesOnWhite")),
            ("English font names", |app| pref(app, "fontNamesInEnglish")),
            ("Construction Guides", |app| pref(app, "constructionGuides")),
            ("the language", |_| crate::i18n::set_current(crate::i18n::Lang::from_code("de").unwrap())),
            ("a row that comes", |app| app.ui.recent_files.insert(0, "/tmp/Drawing.svg".into())),
        ];
        // The changes that did not build the tree once, with the builds after the change and after the next command.
        let mut wrong = Vec::new();
        for (name, change) in changes {
            refresh(&mut app, &ctx);
            let before = app.menus.tree_builds;
            change(&mut app);
            refresh(&mut app, &ctx);
            let changed = app.menus.tree_builds - before;
            app.run("select.none", json!({})).unwrap();
            refresh(&mut app, &ctx);
            let builds = [changed, app.menus.tree_builds - before];
            if builds == [1, 1] {
                assert_as_built_anew(&mut app, name);
            } else {
                wrong.push((name, builds));
            }
        }
        assert!(wrong.is_empty(), "each change builds the tree once and the next command keeps it: {wrong:?}");
    }

    /// Asserts that the menus, their layout, the states and the catalog are what a build from nothing makes of `app`
    /// now, which `after` is said to have led to.
    fn assert_as_built_anew(app: &mut VectorcraftApp, after: &str) {
        let target = app.menus.target.unwrap();
        let kept = std::mem::take(&mut app.menus);
        rebuild(app, target);
        let anew = std::mem::replace(&mut app.menus, kept);
        let kept = &app.menus;
        for (name, kept, anew) in [("bar", &kept.bar, &anew.bar), ("laid-out bar", &*kept.laid, &*anew.laid)] {
            if let Some((kept, anew)) = kept.items().into_iter().zip(anew.items()).find(|(kept, anew)| kept != anew) {
                panic!("after {after}, the {name} kept {kept:?}, and built anew it has {anew:?}");
            }
            assert!(kept == anew, "after {after}, the {name} has other rows than one built anew");
        }
        assert!(*kept.states == *anew.states, "after {after}, the states differ from ones read for a new tree");
        assert_eq!(kept.catalog_generation(), anew.catalog_generation(), "after {after}, the catalog differs");
    }

    /// After each of a run of commands in random order, the kept tree with its patched labels is the tree a full build
    /// makes: the rows that come and go, Undo and Redo, the Show and Hide pairs, the rows named after what ran last.
    #[test]
    fn the_kept_tree_is_the_tree_a_full_build_makes() {
        if !crate::testing::in_own_process("menus::model::tests::the_kept_tree_is_the_tree_a_full_build_makes") {
            return;
        }
        let (mut app, ctx) = settled_app();
        let new = ("file.new", json!({"width": 100, "height": 100}));
        let rectangle = ("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 40}));
        let ellipse = ("shape.ellipse", json!({"x": 40, "y": 20, "width": 50, "height": 50}));
        let text = ("text.create", json!({"x": 20, "y": 90, "text": "Type"}));
        let shadow = ("effect.apply", json!({"effect": "stylize.dropShadow"}));
        let select_all = ("select.all", json!({}));
        // Commands that need art of their own, each with the steps that make it.
        let two_shapes = |id: &'static str| vec![new.clone(), rectangle.clone(), ellipse.clone(), select_all.clone(), (id, json!({}))];
        let mut runs = vec![
            vec![new.clone(), rectangle.clone(), ("edit.undo", json!({})), ("edit.redo", json!({}))],
            two_shapes("object.pathfinder.unite"),
            two_shapes("object.pathfinder.minusFront"),
            vec![new.clone(), rectangle.clone(), shadow.clone(), ("effect.expandAppearance", json!({}))],
            vec![new.clone(), rectangle.clone(), ("object.envelope.makeWithWarp", json!({})), ("object.envelope.release", json!({}))],
            vec![new.clone(), rectangle.clone(), ("object.envelope.makeWithWarp", json!({})), ("object.envelope.editContents", json!({}))],
            vec![new.clone(), rectangle.clone(), rectangle.clone(), ("select.globalEdit", json!({})), ("select.globalEdit", json!({}))],
            vec![new.clone(), text.clone(), ("type.convertToAreaType", json!({})), ("type.convertToPointType", json!({}))],
        ];
        let commands = [
            rectangle,
            ellipse,
            text,
            shadow,
            select_all,
            ("select.save", json!({"name": "Saved"})),
            ("edit.undo", json!({})),
            ("edit.redo", json!({})),
            ("edit.copy", json!({})),
            ("object.group", json!({})),
            ("object.ungroup", json!({})),
            ("object.lock", json!({})),
            ("object.unlockAll", json!({})),
            ("object.envelope.makeWithWarp", json!({})),
            ("object.envelope.editContents", json!({})),
            ("appearance.addFill", json!({})),
            ("select.globalEdit", json!({})),
            ("perspective.grid.show", json!({})),
            ("view.outline", json!({})),
            ("view.rulers", json!({})),
            ("view.guides", json!({})),
            ("view.guides.lock", json!({})),
            ("view.transparencyGrid", json!({})),
            ("view.printTiling", json!({})),
            ("window.panel", json!({"panel": "layers", "toggle": true})),
            ("prefs.set", json!({"key": "showEastAsianOptions", "value": true})),
            ("prefs.set", json!({"key": "showEastAsianOptions", "value": false})),
            ("select.none", json!({})),
            // The rows of Edit › Recorded Operations and the name in Edit › Replay.
            ("actionStudio.setRecording", json!({"paused": false})),
            ("ui.actionStudio.replay", json!({})),
            ("actionStudio.clear", json!({})),
        ];
        runs.extend(commands.map(|command| vec![command]));
        runs.push(vec![
            ("actionStudio.setRecording", json!({"paused": false})),
            new,
            ("ui.actionStudio.toggleRecording", json!({})),
            runs[0][1].clone(),
        ]);
        let (states, trees) = (app.menus.rebuilds, app.menus.tree_builds);
        let mut ran: std::collections::BTreeMap<&str, u32> = runs.iter().flatten().map(|(id, _)| (*id, 0)).collect();
        let mut seed = 0x2545_f491_u64;
        for step in 0..200 {
            // Each entry once in order, then in random order: a linear congruential generator with fixed constants, so
            // each run of the test takes the same steps.
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            let at = if step < runs.len() { step } else { usize::try_from(seed >> 33).unwrap() % runs.len() };
            for (id, params) in &runs[at] {
                // A command that can't run now leaves the app as it is, which the menus have to show too.
                *ran.get_mut(id).unwrap() += u32::from(app.run(id, params.clone()).is_ok());
                refresh(&mut app, &ctx);
                assert_as_built_anew(&mut app, &format!("step {step}, {id} {params}"));
            }
        }
        let never: Vec<&str> = ran.iter().filter(|(_, ran)| **ran == 0).map(|(id, _)| *id).collect();
        assert!(never.is_empty(), "these commands never ran: {never:?}");
        let (states, trees) = (app.menus.rebuilds - states, app.menus.tree_builds - trees);
        assert!(trees > 0 && trees < states / 2, "{trees} tree builds in {states} state runs");
    }

    /// A recorded command puts its row in Edit › Recorded Operations without building or laying out the tree again, and
    /// frames and commands that leave the list as it is do not make the rows again.
    #[test]
    fn a_recorded_command_changes_its_submenu_alone() {
        if !crate::testing::in_own_process("menus::model::tests::a_recorded_command_changes_its_submenu_alone") {
            return;
        }
        let (mut app, ctx) = settled_app();
        app.run("actionStudio.setRecording", json!({"paused": false})).unwrap();
        refresh(&mut app, &ctx);
        let counts = |app: &VectorcraftApp| (app.menus.tree_builds, app.menus.layouts, app.menus.recorded_builds);
        let (trees, layouts, lists) = counts(&app);
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        refresh(&mut app, &ctx);
        assert_eq!(counts(&app), (trees, layouts, lists + 1));
        let row = crate::panels::action_studio::PLAY_ENTRY;
        assert_eq!(labels(&app, row), [Some("Rectangle".to_string()), Some("Rectangle".to_string())]);

        refresh(&mut app, &ctx);
        app.run("select.none", json!({})).unwrap();
        refresh(&mut app, &ctx);
        app.run("edit.undo", json!({})).unwrap();
        refresh(&mut app, &ctx);
        assert_eq!(counts(&app).2, lists + 1, "the list is the same");
        assert_as_built_anew(&mut app, "a recorded command");
    }

    /// The items of the panel rows that show a chord from the window's keymap.
    fn keymap_chords(bar: &MenuBar) -> usize {
        bar.items().into_iter().filter(|it| reads_keymap(&it.command.id, &it.command.params) && it.shortcut.is_some()).count()
    }

    /// A new window keymap that comes with a state change sets the kept tree's shortcuts, as one that comes alone does.
    #[test]
    fn a_new_keymap_with_a_state_change_sets_the_kept_trees_shortcuts() {
        if !crate::testing::in_own_process("menus::model::tests::a_new_keymap_with_a_state_change_sets_the_kept_trees_shortcuts") {
            return;
        }
        let (mut app, ctx) = settled_app();
        refresh(&mut app, &ctx);
        // The laid-out bar leaves out the rows of other platforms.
        let shown = [keymap_chords(&app.menus.bar), keymap_chords(&app.menus.laid)];
        assert!(shown.iter().all(|shown| *shown > 0), "the panel rows show their chords");
        // The menus as a refresh before the window's keymap leaves them.
        app.menus.keymap = None;
        each_item_mut(&mut app.menus.bar, &mut |item| item.shortcut = None);
        app.menus.laid.edit(|laid| each_item_mut(laid, &mut |item| item.shortcut = None));
        let before = app.menus.tree_builds;
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        refresh(&mut app, &ctx);
        assert_eq!(app.menus.tree_builds, before, "the tree is kept");
        assert_eq!([keymap_chords(&app.menus.bar), keymap_chords(&app.menus.laid)], shown);
    }

    /// User Interface › Tool Icons switches the icon each tool's row gives the tool rail, its flyouts and the command
    /// palette: the next refresh makes the rows again with the other set's icons, under a new catalog generation, which
    /// the palette builds its entries again for.
    #[test]
    fn the_tool_icons_preference_switches_the_tool_rows_icons() {
        let (mut app, ctx) = app_with_document();
        let icon = |app: &VectorcraftApp, tool: &str| -> Option<String> {
            let catalog = app.menus.catalog.as_ref().expect("the menus' catalog");
            catalog.defs().iter().find(|d| d.command.id == format!("tool:{tool}")).and_then(|d| d.icon.as_deref().map(str::to_owned))
        };
        assert_eq!(icon(&app, "spiral").as_deref(), Some("dc-spiral"));
        assert_eq!(icon(&app, "rotate").as_deref(), Some("dc-rotate-tool"), "Classic is the default");
        assert_eq!(icon(&app, "selection").as_deref(), Some("dc-selection"), "a tool whose icon did not change keeps it");
        let classic = app.menus.catalog_generation();
        app.run("prefs.set", json!({"key": "uiToolIcons", "value": "current"})).unwrap();
        refresh(&mut app, &ctx);
        assert_eq!(icon(&app, "spiral").as_deref(), Some("dc-spiral"));
        assert_eq!(icon(&app, "rotate").as_deref(), Some("dc-rotate"));
        assert_eq!(icon(&app, "selection").as_deref(), Some("dc-selection"));
        assert_ne!(app.menus.catalog_generation(), classic, "the catalog's generation moves with the set");
        app.run("prefs.set", json!({"key": "uiToolIcons", "value": "classic"})).unwrap();
        refresh(&mut app, &ctx);
        assert_eq!(icon(&app, "spiral").as_deref(), Some("dc-spiral"));
        assert_eq!(icon(&app, "rotate").as_deref(), Some("dc-rotate-tool"));
    }

    /// Edits and selection changes give the rows new states and leave the catalog's rows as they were made.
    #[test]
    fn edits_and_selection_changes_keep_the_catalog_rows() {
        let (mut app, ctx) = app_with_document();
        // The plug-ins, fonts and scripts are the process's, which tests on other threads change, and a row the menus
        // leave out while it is off comes back with the art: a rebuild that made the rows while those moved is not counted.
        let shared = |app: &VectorcraftApp| {
            app.menus.rows.as_ref().map(|r| (std::sync::Arc::as_ptr(&r.inputs.snapshot).addr(), r.inputs.generation, r.inputs.refs.clone()))
        };
        let mut remade = 0;
        let mut step = |app: &mut VectorcraftApp, id: &str, params: Value| {
            app.run(id, params).unwrap();
            let (builds, before) = (CATALOG_BUILDS.get(), shared(app));
            refresh(app, &ctx);
            if CATALOG_BUILDS.get() > builds && shared(app) == before {
                remade += 1;
            }
        };
        for k in 0..5 {
            step(&mut app, "shape.rectangle", json!({"x": k * 20, "y": 0, "width": 10, "height": 10}));
            step(&mut app, "select.none", json!({}));
        }
        step(&mut app, "select.all", json!({}));
        assert_eq!(remade, 0, "11 rebuilds after edits and selection changes made the catalog's rows again");
        assert!(app.menus.states.get(&CommandRef::new("edit.undo")).is_some_and(CommandState::is_enabled), "the states follow the edits");
        assert!(app.menus.states.get(&CommandRef::new("object.group")).is_some_and(CommandState::is_enabled));
    }

    #[test]
    fn rebuilding_the_menu_only_publishes_changed_command_states() {
        let (mut app, _) = app_with_document();
        let fonts = vectorcraft_text::FontDb::global();
        let _steady = (vectorcraft_text::test_fonts::steady_fonts(fonts), vectorcraft_plugins::steady::steady_plugins());
        let target = app.menus.target.unwrap();
        rebuild(&mut app, target);
        let revision = app.menus.states.revision();
        rebuild(&mut app, target);
        assert_eq!(app.menus.states.revision(), revision);

        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        rebuild(&mut app, target);
        assert_ne!(app.menus.states.revision(), revision);
        assert!(app.menus.states.get(&CommandRef::new("edit.undo")).is_some_and(CommandState::is_enabled));
    }

    /// A new Scripts revision that leaves the menu's rows as they were (the note before the first listing, or a read
    /// that finds the same scripts) lays the menus out again and keeps the catalog, so the window's keymap is not
    /// built again. The fonts and plug-ins are held steady against tests running alongside, and the steps run again,
    /// at most 20 times, until the shortcut editor's snapshot (which a test switching languages replaces) held still
    /// through them, starting from the snapshot the app's catalog was built from.
    #[test]
    fn a_scripts_revision_with_the_same_rows_keeps_the_catalog() {
        let fonts = vectorcraft_text::FontDb::global();
        let _steady = (vectorcraft_text::test_fonts::steady_fonts(fonts), vectorcraft_plugins::steady::steady_plugins());
        let snapshot = snapshot_addr;
        for _ in 0..20 {
            let (mut app, ctx) = app_with_document();
            refresh(&mut app, &ctx);
            // The snapshot the app's catalog was built from, not the shared one, which another thread may have
            // replaced since.
            let Some(before) = app.menus.rows.as_ref().map(|r| std::sync::Arc::as_ptr(&r.inputs.snapshot).addr()) else {
                panic!("the first refresh made the catalog's rows");
            };
            let (rebuilds, builds, generation) = (app.menus.rebuilds, CATALOG_BUILDS.get(), app.menus.catalog_generation());
            crate::scripts_menu::bump_revision();
            refresh(&mut app, &ctx);
            if snapshot() != before {
                continue;
            }
            assert_eq!(app.menus.rebuilds, rebuilds + 1, "the new revision lays the menus out again");
            assert_eq!(CATALOG_BUILDS.get(), builds, "the catalog's rows are not made again");
            assert_eq!(app.menus.catalog_generation(), generation, "the catalog, which the keymap is built from, stays");
            return;
        }
        panic!("the shortcut editor's snapshot changed during each of 20 tries");
    }

    /// The address of the shortcut editor's current snapshot.
    fn snapshot_addr() -> usize {
        std::sync::Arc::as_ptr(&crate::shortcut_editor::snapshot()).addr()
    }

    /// A new window keymap with nothing else changed (the framework builds the first one after the first frame's
    /// menus) sets the panel rows' shortcuts from it, in the bar and in the laid-out bar, without building the menus
    /// again. The menus are also built again when a process-wide catalog changes, so the fonts and plug-ins are held
    /// steady against tests running alongside, and the steps run again on a new app, at most 20 times, until the
    /// other catalogs held still through them.
    #[test]
    fn a_new_keymap_alone_sets_the_shortcuts_without_a_rebuild() {
        fn clear(nodes: &mut [Node]) {
            for node in nodes {
                match node {
                    Node::Item(item) if reads_keymap(&item.command.id, &item.command.params) => item.shortcut = None,
                    Node::Submenu { children, .. } => clear(children),
                    _ => {}
                }
            }
        }
        fn panel_chords(bar: &MenuBar) -> usize {
            bar.items()
                .into_iter()
                .filter(|it| it.command.id == "window.panel" && it.command.params["toggle"] == true && it.shortcut.is_some())
                .count()
        }
        let fonts = vectorcraft_text::FontDb::global();
        let _steady = (vectorcraft_text::test_fonts::steady_fonts(fonts), vectorcraft_plugins::steady::steady_plugins());
        let catalogs = || {
            (
                crate::menus::plugin_revision(),
                fonts.generation(),
                fonts.installed_fonts_ready(),
                crate::scripts_menu::revision(),
                crate::dialogs::proof_setup::saved_revision(),
            )
        };
        let run = || {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
            app.run("file.new", json!({})).unwrap();
            let ctx = crate::testing::ui_context();
            for _ in 0..2 {
                crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
            }
            let shown = panel_chords(&app.menus.bar);
            // The menus as a refresh before the window's keymap leaves them.
            app.menus.keymap = None;
            for menu in &mut app.menus.bar.menus {
                clear(&mut menu.children);
            }
            app.menus.laid.edit(|laid| laid.menus.iter_mut().for_each(|menu| clear(&mut menu.children)));
            let (rebuilds, refreshes) = (app.menus.rebuilds, app.menus.shortcut_refreshes);
            refresh(&mut app, &ctx);
            let first = (app.menus.rebuilds - rebuilds, app.menus.shortcut_refreshes - refreshes);
            let chords = (panel_chords(&app.menus.bar), panel_chords(&app.menus.laid));
            refresh(&mut app, &ctx);
            let second = (app.menus.rebuilds - rebuilds, app.menus.shortcut_refreshes - refreshes);
            (shown, first, chords, second)
        };
        let (shown, first, chords, second) = (0..20)
            .find_map(|_| {
                let before = catalogs();
                let out = run();
                (catalogs() == before).then_some(out)
            })
            .unwrap_or_else(|| panic!("tests running alongside kept changing the font and plug-in catalogs"));
        assert!(shown > 0, "the panel rows show their shortcuts' chords");
        assert_eq!(first.0, 0, "a new keymap alone does not build the menus again");
        assert_eq!(first.1, 1, "the new keymap sets the shortcuts");
        assert_eq!(chords.0, shown, "the panel rows show their chords again");
        assert_eq!(chords.1, shown, "the laid-out bar shows them too");
        assert_eq!(second, (0, 1), "the same keymap sets nothing again");
    }

    /// A rebuild runs the check of a command that many rows share once: Effect's dialogs, Window's panels, the
    /// interface languages and Envelope Distort's Release, which decides whether Make or Reset is shown.
    #[test]
    fn a_rebuild_checks_a_shared_command_once() {
        let (mut app, ctx) = app_with_document();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        app.run("shape.rectangle", json!({"x": 20, "y": 0, "width": 10, "height": 10})).unwrap();
        app.run("select.all", json!({})).unwrap();
        super::super::state::WHY_OFF_ASKED.with_borrow_mut(Vec::clear);
        refresh(&mut app, &ctx);
        let asked = super::super::state::WHY_OFF_ASKED.take();
        for id in ["effect.dialog", "window.panel", "app.language", "object.envelope.release"] {
            assert_eq!(asked.iter().filter(|a| *a == id).count(), 1, "{id}");
        }
        assert!(app.menus.states.get(&CommandRef::new("object.group")).is_some_and(CommandState::is_enabled), "the states follow the selection");
    }

    /// A rebuild asks each dimmed row's command once whether it can run, for its state and its reason together.
    #[test]
    fn a_rebuild_checks_each_dimmed_row_once() {
        let (mut app, ctx) = app_with_document();
        // `object.group` is a row of the Object menu; `appearance.addFill` is a catalog row only, dimmed with no subject.
        let ids = ["object.group", "appearance.addFill"];
        for id in ids {
            assert!(!app.menus.states.get(&CommandRef::new(id)).is_some_and(CommandState::is_enabled), "{id} is dimmed");
        }
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        app.run("select.none", json!({})).unwrap();
        super::super::state::WHY_OFF_ASKED.with_borrow_mut(Vec::clear);
        refresh(&mut app, &ctx);
        let asked = super::super::state::WHY_OFF_ASKED.take();
        for id in ids {
            assert_eq!(asked.iter().filter(|a| *a == id).count(), 1, "{id}");
            assert!(app.menus.states.get(&CommandRef::new(id)).is_some_and(|s| !s.is_enabled()), "{id} is still dimmed");
        }
    }

    #[test]
    fn a_rebuild_shares_the_graph_selection_across_graph_rows() {
        let (mut app, ctx) = app_with_document();
        let rows = ["graph.setData", "graph.setType", "graph.column", "graph.marker"];
        let check = |app: &mut VectorcraftApp, walks, enabled| {
            super::super::state::GRAPH_SELECTION_WALKS.set(0);
            refresh(app, &ctx);
            assert_eq!(super::super::state::GRAPH_SELECTION_WALKS.get(), walks);
            for id in rows {
                let row = app.menus.states.get(&CommandRef::new(id)).unwrap();
                assert_eq!(row.is_enabled(), enabled, "{id}");
            }
        };

        let rectangle = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        check(&mut app, 1, false);
        assert_eq!(why_off(&app, "graph.setData"), Some(Some("select a graph".into())));

        let graph = app
            .run("graph.create", json!({"type": "column", "x": 20, "y": 20, "width": 120, "height": 100, "rows": [[3, 2], [5, 4]]}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        check(&mut app, 1, true);
        let series = app
            .session
            .active()
            .unwrap()
            .doc
            .node(vectorcraft_doc::NodeId(graph))
            .unwrap()
            .children()
            .unwrap()
            .iter()
            .find(|child| child.extras().series_index == Some(1))
            .unwrap()
            .id;
        app.run("select.set", json!({"ids": [rectangle, series.0]})).unwrap();
        check(&mut app, 1, true);
        let mixed = vectorcraft_engine::graph_type_subject(&app.session).unwrap();
        assert_eq!(mixed.id.0, graph);
        assert!(mixed.series.is_empty());
        app.run("select.set", json!({"ids": [series.0]})).unwrap();
        check(&mut app, 1, true);
        assert_eq!(vectorcraft_engine::graph_type_subject(&app.session).unwrap().series, [1]);

        app.run("select.none", json!({})).unwrap();
        check(&mut app, 0, false);
        assert_eq!(why_off(&app, "graph.setData"), Some(Some("nothing selected".into())));
    }

    /// The catalog rows the tree set keep the tree's states, and the catalog pass finds them without comparing states:
    /// with 2,000 Type › Font rows, all `text.setStyle`, looking each one up in the states compares about two million.
    /// A row the tree did not set gets the state its command has. The palette's engine commands keep a state already
    /// set, and a command a catalog row names gets none from the palette.
    #[test]
    fn catalog_rows_the_tree_set_are_found_without_comparing_states() {
        use craft::ui::runtime::commands::command_state_comparisons;

        const FAMILIES: usize = 2_000;
        let (app, _ctx) = app_with_document();
        let template = app.menus.rows.as_ref().and_then(|rows| rows.defs.first()).cloned().unwrap();
        let font = |i: usize| CommandRef::with_params("text.setStyle", json!({ "font": format!("Family {i}") }));
        let mut defs: Vec<CommandDef> = (0..FAMILIES).map(|i| CommandDef { command: font(i), ..template.clone() }).collect();
        let unset = CommandRef::with_params("text.setStyle", json!({ "font": "Family Not In The Tree" }));
        defs.push(CommandDef { command: unset.clone(), label: "Family Not In The Tree".into(), ..template.clone() });
        let mut listed = crate::palette::listed_engine_commands().map(|c| CommandRef::new(c.id));
        let (named, preset) = (listed.next().unwrap(), listed.next().unwrap());
        let mut states = States::default();
        let by_tree = CommandState::new().enabled(false).title("Set by the tree");
        for i in 0..FAMILIES {
            states.set(font(i), by_tree.clone());
        }
        states.set(preset.clone(), by_tree.clone());

        let before = command_state_comparisons();
        row_states(&app, &defs, &HashSet::from([named.id.clone()]), &mut states, &mut Checks::default());
        let compared = command_state_comparisons() - before;

        // Looking up and adding the one font row the tree did not set compares it with each font row twice.
        assert!(compared < 3 * FAMILIES as u64, "{compared} comparisons for {FAMILIES} font rows");
        let states = states.states;
        assert_eq!(states.get(&font(0)), Some(&by_tree), "a row the tree set keeps its state");
        assert_eq!(states.get(&font(FAMILIES - 1)), Some(&by_tree));
        let own = row_state(&app, &unset, "Family Not In The Tree", &mut Checks::default());
        assert_ne!(own, by_tree);
        assert_eq!(states.get(&unset), Some(&own), "a row the tree did not set gets its command's state");
        assert_eq!(states.get(&preset), Some(&by_tree), "a palette command keeps the state it has");
        assert_eq!(states.get(&named), None, "a command a catalog row names gets no state from the palette");
    }

    /// A catalog row equal to a row the tree set keeps the tree's state when the two write different binding keys.
    #[test]
    fn a_catalog_row_equal_to_a_tree_row_with_another_key_keeps_the_tree_state() {
        let (app, _ctx) = app_with_document();
        let template = app.menus.rows.as_ref().and_then(|rows| rows.defs.first()).cloned().unwrap();
        let (tree, catalog) = (
            CommandRef::with_params("text.setStyle", json!({ "tracking": 0.0 })),
            CommandRef::with_params("text.setStyle", json!({ "tracking": -0.0 })),
        );
        assert_eq!(tree, catalog);
        assert_ne!(tree.key(), catalog.key());
        let mut states = States::default();
        let by_tree = CommandState::new().enabled(false).title("Set by the tree");
        states.set(tree.clone(), by_tree.clone());

        row_states(&app, &[CommandDef { command: catalog, ..template }], &HashSet::new(), &mut states, &mut Checks::default());

        assert_eq!(states.states.get(&tree), Some(&by_tree));
    }

    /// The catalog holds no command that a linked framework set defines. What's New is one: its row, its icon and its
    /// state stay. A command of a set with params of its own is another command.
    #[test]
    fn the_catalog_leaves_the_commands_of_the_linked_sets_to_them() {
        let linked: Vec<CommandDef> = craft::ui::runtime::commands::sets().into_iter().flat_map(|set| (set.defs)().unwrap()).collect();
        let ids: HashSet<&str> = linked.iter().map(|def| def.command.id.as_str()).collect();
        let (app, _ctx) = app_with_document();
        let catalog = app.menus.catalog.as_ref().unwrap().defs();
        assert!(catalog.iter().any(|def| def.command.id == "object.group"), "the catalog has the menus' rows");
        let twice: Vec<&str> = catalog.iter().map(|def| def.command.id.as_str()).filter(|id| ids.contains(id)).collect();
        assert!(twice.is_empty(), "defined by the catalog and by a linked set: {twice:?}");

        let news = CommandRef::new(crate::whats_new::COMMAND);
        let set = linked.iter().find(|def| def.command == news).unwrap();
        assert_eq!((set.label.as_str(), set.icon.as_deref()), ("What's New…", Some("bell")));
        assert!(app.menus.bar.items().into_iter().any(|item| item.command == news), "the Help menu has the row");
        assert!(on(&app, &news.id), "the row can run");

        let kept = |params: Value| {
            let paste = CommandDef::new(CommandRef::with_params("edit.paste", params), "Paste", Scope::app());
            without_linked(vec![paste]).0.len()
        };
        assert_eq!([kept(json!({})), kept(json!({"times": 2}))], [0, 1]);
    }

    /// A check of the selection that the menus or the panel menus read, by what it looks for.
    type Check = (&'static str, fn(&VectorcraftApp) -> bool);

    /// What the `checks` find in the selection.
    fn found(app: &VectorcraftApp, checks: &[Check]) -> Vec<&'static str> {
        checks.iter().filter(|(_, check)| check(app)).map(|(what, _)| *what).collect()
    }

    /// Squares side by side, by their ids.
    fn squares(app: &mut VectorcraftApp, count: u32) -> Vec<u64> {
        let square = |i: u32| app.run("shape.rectangle", json!({"x": 3 * i, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        (0..count).map(square).collect()
    }

    /// Puts the object that `make` gives into the document, and gives its id.
    fn put(app: &mut VectorcraftApp, make: impl FnOnce(&mut vectorcraft_doc::Document) -> vectorcraft_doc::Node) -> u64 {
        let edited = app.session.edit("Put", |doc, _| {
            let node = make(doc);
            Ok(doc.insert(doc.default_layer(), 0, node)?.0)
        });
        edited.unwrap()
    }

    /// An image without pixels, linked to the file `link`.
    fn picture(link: Option<&str>) -> vectorcraft_doc::NodeKind {
        vectorcraft_doc::NodeKind::Image(Box::new(vectorcraft_doc::ImageObject {
            key: "picture".into(),
            width: 4,
            height: 4,
            xf: craft_geom::Affine::IDENTITY,
            link: link.map(vectorcraft_doc::LinkInfo::new),
            placement: Default::default(),
            pixels: None,
        }))
    }

    /// An object of each kind that the checks of the menus and the panel menus look for, by what it is.
    fn special_objects(app: &mut VectorcraftApp) -> [(&'static str, u64); 9] {
        use vectorcraft_doc::{LinkInfo, Node, NodeId, NodeKind, PlacedDocument};

        let image = put(app, |doc| Node::new(doc.alloc_id(), picture(None)));
        let linked = put(app, |doc| Node::new(doc.alloc_id(), picture(Some("/art/photo.png"))));
        let placed = put(app, |doc| {
            let file = PlacedDocument {
                link: LinkInfo::new("/art/plan.pdf"),
                key: "plan".into(),
                bounding: false,
                page_box: Default::default(),
                width: 20.0,
                height: 20.0,
                xf: craft_geom::Affine::IDENTITY,
                placement: Default::default(),
            };
            Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(file)))
        });
        let traced = put(app, |doc| {
            let source = Node::new(doc.alloc_id(), picture(None));
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(source)]);
            group.name = Some("Image Trace".into());
            group
        });
        let mut made = |command: &str, params: Value| app.run(command, params).unwrap()["id"].as_u64().unwrap();
        let [painted, repeated, warped] = [20, 60, 100].map(|x| made("shape.rectangle", json!({"x": x, "y": 40, "width": 30, "height": 30})));
        let live_paint = made("livePaint.make", json!({"ids": [painted]}));
        let repeat = made("object.repeat.grid", json!({"ids": [repeated], "rows": 2, "cols": 2}));
        let envelope = made("object.envelope.makeWithWarp", json!({"ids": [warped], "style": "arc"}));
        let point_type = made("text.create", json!({"x": 20, "y": 110, "text": "Type"}));
        let area_type = made("text.create", json!({"x": 20, "y": 130, "area": {"width": 100, "height": 40}, "text": "a\tb"}));
        app.run("text.tabs.set", json!({"id": area_type, "stops": [{"position": 36}]})).unwrap();
        app.run("type.dynamicText", json!({"id": area_type, "on": true})).unwrap();
        let edited = app.session.edit("Edit Contents", |doc, _| {
            let NodeKind::Envelope { editing, .. } = &mut doc.node_mut(NodeId(envelope)).unwrap().kind else { panic!("no envelope") };
            *editing = true;
            Ok(())
        });
        edited.unwrap();
        [
            ("image", image),
            ("linked image", linked),
            ("placed document", placed),
            ("traced image", traced),
            ("Live Paint group", live_paint),
            ("repeat", repeat),
            ("edited envelope", envelope),
            ("point type", point_type),
            ("area type", area_type),
        ]
    }

    /// Each check of the menus and the panel menus finds the one object it looks for among many selected squares. None of
    /// them looks up each of the squares again while they stay selected.
    #[test]
    fn the_checks_of_many_objects_look_them_up_once_and_find_the_object_they_look_for() {
        use crate::panels::{align, character, image_trace, links, tabs};

        let on = |app: &VectorcraftApp, id: &str, params: Value| crate::menus::shown_state(app, id, &params).is_some_and(|(enabled, _)| enabled);
        let checks: [Check; _] = [
            ("key object", |app| align::can_choose(app, align::AlignTo::Key)),
            ("image", |app| super::super::state::selected_image(app, |_| true)),
            ("image to clip", |app| app.session.active().is_some_and(|st| crate::canvas::task_bar::images_with_other_art(st, &mut None))),
            ("row of the Links panel", |app| !links::selected_rows_of_app(app).is_empty()),
            ("linked object", |app| !crate::dialogs::find_links::selected_linked(app).is_empty()),
            ("original to edit", |app| app.session.active().is_some_and(|st| crate::place::selected_original_link(st).is_some())),
            ("traced image", image_trace::any_trace_selected),
            ("Live Paint group", |app| crate::dialogs::live_paint_gaps::can_open(app)),
            ("edited envelope", |app| super::super::labels::action_state(app, "object.envelope.editContents") == Some(true)),
            ("type", |app| character::first_selected_text(app).is_some()),
            ("horizontal type", |app| crate::menus::checked(app, "type.orientation.horizontal", &json!({})) == Some(true)),
            ("Dynamic Text", |app| crate::menus::checked(app, "type.dynamicText", &json!({})) == Some(true)),
            ("tab stops", |app| {
                let mut states = CommandStates::new();
                tabs::menu_states(app, &mut states);
                states.get(&CommandRef::new("ui.tabs.clearAll")).is_some_and(CommandState::is_enabled)
            }),
        ];
        let (mut app, _) = app_with_document();
        let plain = squares(&mut app, 50);
        let select = |app: &mut VectorcraftApp, more: &[u64]| {
            let ids = [&plain[..], more].concat();
            app.run("select.set", json!({"ids": ids})).unwrap();
        };
        select(&mut app, &[]);
        assert_eq!(found(&app, &checks), ["key object"], "squares");
        let before = vectorcraft_doc::path_lookups();
        assert_eq!(found(&app, &checks), ["key object"], "the same squares");
        let looked_up = vectorcraft_doc::path_lookups() - before;
        assert!(looked_up < 50, "{looked_up} lookups for 50 squares that were asked about before");

        let special = special_objects(&mut app);
        let rows: [(&str, &[&str]); _] = [
            ("image", &["image", "image to clip", "row of the Links panel"]),
            ("linked image", &["image", "image to clip", "row of the Links panel", "linked object", "original to edit"]),
            ("placed document", &["row of the Links panel", "linked object", "original to edit"]),
            ("traced image", &["traced image"]),
            ("Live Paint group", &["Live Paint group"]),
            ("repeat", &[]),
            ("edited envelope", &["edited envelope"]),
            ("point type", &["type", "horizontal type"]),
            ("area type", &["type", "horizontal type", "Dynamic Text", "tab stops"]),
        ];
        for ((what, id), (named, kinds)) in special.into_iter().zip(rows) {
            assert_eq!(what, named);
            select(&mut app, &[id]);
            assert_eq!(found(&app, &checks), [&["key object"][..], kinds].concat(), "{what} among the squares");
            let linked = matches!(what, "linked image" | "placed document");
            assert_eq!(on(&app, "links.reveal", json!({})), linked, "Show in Folder, {what} among the squares");
            assert_eq!(on(&app, "object.repeat.grid", json!({"nest": true})), what == "repeat", "a repeat to nest, {what} among the squares");
        }
    }

    #[test]
    fn placed_document_and_nested_repeat_rows_reuse_a_late_match() {
        let (mut app, _) = app_with_document();
        let plain = squares(&mut app, 24);
        let special = special_objects(&mut app);
        for (kind, command, params) in [("placed document", "links.reveal", json!({})), ("repeat", "object.repeat.grid", json!({"nest": true}))] {
            let (_, last) = special.iter().find(|(name, _)| *name == kind).unwrap();
            let ids = [&plain[..], &[*last]].concat();
            app.run("select.set", json!({"ids": ids})).unwrap();
            let offered = || crate::menus::shown_state(&app, command, &params).map(|(enabled, _)| enabled);
            assert_eq!(offered(), Some(true), "{command} finds the last object");
            let before = vectorcraft_doc::path_lookups();
            assert_eq!(offered(), Some(true));
            assert_eq!(vectorcraft_doc::path_lookups() - before, 0, "{command} makes no more lookups");
        }
    }

    /// A rebuild of the menus looks up each of many selected objects a few times, however many commands ask about them.
    #[test]
    fn a_rebuild_looks_up_each_of_many_selected_objects_a_few_times() {
        let (mut app, ctx) = app_with_document();
        let ids = squares(&mut app, 200);
        app.run("select.set", json!({"ids": ids})).unwrap();
        let before = vectorcraft_doc::path_lookups();
        refresh(&mut app, &ctx);
        let looked_up = vectorcraft_doc::path_lookups() - before;
        assert_eq!(["object.group", "object.ungroup"].map(|id| on(&app, id)), [true, false], "the states of the squares");
        assert!(looked_up < 30 * 200, "{looked_up} lookups for 200 selected squares");
    }

    /// A rebuild walks the selection's appearance once for Object › Expand…, for its state and its tooltip together.
    #[test]
    fn a_rebuild_walks_the_appearance_once_for_expand() {
        let (mut app, ctx) = app_with_document();
        let expand = CommandRef::new("ui.expandDialog");
        let tooltip = |app: &VectorcraftApp| app.menus.bar.items().into_iter().find(|it| it.command == expand).and_then(|it| it.tooltip.clone());
        let walks = |app: &mut VectorcraftApp| {
            super::super::state::APPEARANCE_WALKS.set(0);
            refresh(app, &ctx);
            super::super::state::APPEARANCE_WALKS.get()
        };
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        assert_eq!(walks(&mut app), 1, "a plain rectangle");
        assert!(app.menus.states.get(&expand).is_some_and(CommandState::is_enabled));
        assert_eq!(tooltip(&app), None);
        app.run("appearance.addFill", json!({})).unwrap();
        assert_eq!(walks(&mut app), 1, "two fills");
        assert!(app.menus.states.get(&expand).is_some_and(|s| !s.is_enabled()));
        assert_eq!(tooltip(&app).as_deref(), Some(crate::dialogs::expand::appearance_first()));
        app.run("select.none", json!({})).unwrap();
        assert_eq!(walks(&mut app), 0, "nothing selected");
        // Dimmed with nothing selected, the row keeps the general reason as its tooltip, as before.
        let tip = tooltip(&app);
        assert!(tip.as_deref().is_some_and(|t| t != crate::dialogs::expand::appearance_first()), "{tip:?}");
    }
}
