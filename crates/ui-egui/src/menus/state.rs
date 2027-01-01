use super::run::{normalize_panel, opt_bool, opt_text, toolbar_double, toolbar_panel};
use super::slots::{perspective_grid, recent_font_slot, recent_slot, saved_selection_name, saved_selection_slot, saved_view, saved_view_slot};
use super::{Brightness, Value, VectorcraftApp};
use crate::i18n::LangExt as _;
use crate::panels::action_studio;
use crate::shortcuts::{FRAMEWORK_EDITS, framework_edit};
use craft::keymap::{Chord, CommandRef, Policy};
use craft::ui::runtime::commands;
use std::sync::Arc;

/// Whether toggle `id` (params `p`) is on, as a button that shows it pressed reads it: the state a Show or Hide item's
/// label follows ([`super::labels::flip_state`]), else its [`checked`] state.
pub(crate) fn toggle_on(app: &VectorcraftApp, id: &str, p: &Value) -> Option<bool> {
    super::labels::flip_state(app, id).or_else(|| checked(app, id, p))
}

/// Checked state for toggle items. An item whose label flips between what it does (Show Rulers and Hide Rulers) is
/// not a check item: its label shows the state ([`toggle_on`] reads it).
pub fn checked(app: &VectorcraftApp, id: &str, p: &Value) -> Option<bool> {
    if super::labels::flips_label(id) {
        return if app.session.prefs.menu_toggle_checkmarks {
            // The Show Slices label describes visibility; the command's own toggle state describes hiding.
            super::labels::flip_state(app, id).map(|state| if id == "view.slices.hide" { !state } else { state })
        } else {
            None
        };
    }
    if id == "app.language" {
        let lang = p.get("lang").and_then(Value::as_str).unwrap_or("");
        let pref = app.session.prefs.interface_language.as_str();
        return Some(if lang.eq_ignore_ascii_case("auto") {
            crate::i18n::Lang::from_code(pref).is_none()
        } else {
            crate::i18n::Lang::from_code(pref).is_some_and(|l| l.code().eq_ignore_ascii_case(lang))
        });
    }
    let v = &app.ui.view;
    // An item that can be on or off is `Some` whatever the document and selection (off with none):
    // the macOS menu bar can't change an item's kind without rebuilding.
    // The first type object of a kind `kinds` takes among the selected objects and the objects
    // inside them, in the order the type commands act on them.
    let selected_text = |kinds: fn(&vectorcraft_engine::doc::TextKind) -> bool| {
        let st = app.session.active()?;
        let mut found = None;
        for n in st.selection.objects.iter().filter_map(|id| st.doc.node(*id)) {
            n.walk(&mut |c| {
                if found.is_none()
                    && let vectorcraft_engine::doc::NodeKind::Text(t) = &c.kind
                    && kinds(&t.kind)
                {
                    found = Some(t);
                }
            });
            if found.is_some() {
                break;
            }
        }
        found
    };
    Some(match id {
        "type.orientation.vertical" | "type.orientation.horizontal" => {
            crate::panels::character::shared_text_flag(app, |t| t.vertical) == Some(id == "type.orientation.vertical")
        }
        "type.opticalMarginAlignment" => crate::panels::character::shared_text_flag(app, |t| t.optical_margin) == Some(true),
        // Dynamic Text of the first selected type, which the item turns the other way (point type
        // counts as off: the item turns it into area type with Block on).
        "type.dynamicText" => selected_text(|_| true).is_some_and(|t| t.dynamic_text && !matches!(t.kind, vectorcraft_engine::doc::TextKind::Point)),
        "view.pixelPreview" => v.pixel_preview,
        "view.printSize" => app.session.prefs.display_print_size,
        "view.trimView" => v.trim_view,
        "view.snapToPixel" => v.snap_to_pixel,
        "view.snapToGlyph" => v.snap_to_glyph,
        id if let Some(option) = super::grid_options::option(id) => option.is_on(&app.session.prefs),
        "file.saveToFileAutomatically" => app.session.prefs.save_to_file_automatically,
        id if let Some(switch) = super::tool_switches::switch(id) => switch.is_on(&app.session.prefs),
        id if let Some(option) = super::point_options::option(id) => option.is_on(&app.session.prefs),
        crate::panels::transform::SQUARE_BOX => app.session.prefs.bounding_box_stays_square,
        id if let Some(option) = super::selection_options::option(id) => option.is_on(&app.session.prefs),
        id if let Some(option) = super::new_type_options::option(id) => option.is_on(&app.session.prefs),
        // Type on a Path effect of the selected path type.
        "type.pathOptions" if p.get("effect").is_some() => selected_text(|k| matches!(k, vectorcraft_engine::doc::TextKind::OnPath { .. }))
            .is_some_and(|t| p.get("effect").and_then(Value::as_str) == Some(t.path_effect.id())),
        "view.smartGuides" => v.smart_guides,
        id if let Some(option) = super::smart_guides::option(id) => option.is_on(&app.session.prefs),
        // With no set named, as on a toolbar button, the command asks for one and has no check.
        super::smart_guides::ANGLES if p.get("angles").is_some() => super::smart_guides::is_angle_set(&app.session.prefs, p),
        id if p.get("angle").is_some()
            && let Some(step) = super::smart_guides::step(id) =>
        {
            super::smart_guides::is_step(&app.session.prefs, step, p)
        }
        "edit.autoSpellCheck" => v.auto_spell_check,
        "view.snapToGrid" => v.snap_to_grid,
        "view.snapToPoint" => v.snap_to_point,
        super::snapping_presets::COMMAND => p.get("preset").and_then(Value::as_str) == Some(super::snapping_presets::current(v)),
        // A View › Rotate View item is checked when the active view is turned to its angle; without
        // a document no item is checked.
        "view.rotate" => app.view().zip(p.get("angle").and_then(Value::as_f64)).is_some_and(|(view, a)| (view.rotation - a).abs() < 1e-9),
        // Object › Align's Align To items: the choice the Align panel shows.
        id if let Some(v) = crate::panels::align::align_to_command(id) => crate::panels::align::shown_align_to(app) == v,
        "window.control" => app.ui.control_bar,
        "window.statusBar" => app.ui.status_bar,
        "window.helpBar" => app.ui.help_bar,
        "window.documentBar" => crate::workspaces::document_bar_on(&app.ui),
        super::window_menu::ONE_LIST => app.session.prefs.window_panels_in_one_list,
        crate::application_frame::FRAME => app.ui.application_frame,
        // With the frame on, the bar is part of the window.
        crate::application_frame::BAR => app.ui.application_frame || app.ui.application_bar,
        "view.statusBarShow" => p.get("show").and_then(Value::as_str) == Some(app.ui.status_bar_show.param()),
        "window.control.dock" => p.get("edge").and_then(Value::as_str) == Some(crate::chrome::control_bar_placement(&app.ui)),
        "window.control.options" => p
            .get("group")
            .and_then(Value::as_str)
            .is_some_and(|g| crate::chrome::CONTROL_BAR_GROUPS.contains(&g) && !app.ui.control_bar_hidden_groups.contains(g)),
        "window.toolbar" => crate::toolbar::shown(&app.ui) && !crate::panel_docking::home_hides_floating_tools(app),
        // With an `advanced` param the item picks that layout (the Edit Toolbar drawer's Basic and Advanced rows), and
        // is checked while the Tools panel has it; omitted or null, it turns Advanced on and off. Any other `advanced`,
        // which the command rejects, is never checked.
        "window.toolbarAdvanced" => match opt_bool(p, "advanced") {
            Ok(None) => app.ui.toolbar_advanced,
            Ok(Some(advanced)) => advanced == app.ui.toolbar_advanced,
            Err(_) => false,
        },
        "window.toolbarCompact" => app.ui.toolbar_compact,
        "window.toolbarColumns" => toolbar_panel(&app.ui, p).is_ok_and(|panel| toolbar_double(&app.ui, &panel)),
        "window.editToolbar" => {
            app.ui.tools_drawer
                && crate::custom_toolbars::drawer_target(&app.ui).map(crate::custom_toolbars::key)
                    == p.get("toolbar").and_then(Value::as_str).map(crate::custom_toolbars::key)
        }
        "window.toolbar.custom" => p
            .get("name")
            .and_then(Value::as_str)
            .and_then(|name| crate::custom_toolbars::find(&app.ui, name))
            .is_some_and(|b| crate::custom_toolbars::is_on(&app.ui, b)),
        "window.floatTools" => {
            let tool = p.get("tool").and_then(Value::as_str).unwrap_or("");
            let toolbar = p.get("toolbar").and_then(Value::as_str);
            crate::toolbar::strips(app, toolbar).iter().any(|strip| strip.contains(&tool))
        }
        "window.taskBar" => app.ui.task_bar,
        "window.pathfinder.compoundShapes" => app.ui.shape_modes_compound,
        "window.taskBar.pin" => app.ui.task_bar_place.place.pinned,
        "window.taskBar.actions" => p
            .get("action")
            .and_then(Value::as_str)
            .is_some_and(|a| crate::canvas::is_task_bar_action(a) && !app.ui.task_bar_hidden_actions.contains(a)),
        "window.quickPenToolbar" => app.ui.quick_pen_bar,
        "window.quickPenToolbar.pin" => app.ui.quick_pen_bar_place.place.pinned,
        "window.learn" => crate::panels::learn::visible(app),
        "window.panel" => {
            let panel = p.get("panel").and_then(Value::as_str).unwrap_or("");
            normalize_panel(panel).is_some_and(|id| crate::panel_docking::visible(app, id))
        }
        "window.collapseDock" => crate::panel_docking::dock_collapsed(&app.ui),
        "window.workspace" => p.get("name").and_then(Value::as_str).is_some_and(|name| crate::workspaces::is_current(&app.ui, name)),
        // The Tile layout the panes show.
        "window.arrange.tile" => app.ui.tiled && crate::canvas::TileLayout::from_params(p) == Ok(app.ui.tile_layout),
        "window.brightness" => p.get("brightness").and_then(Value::as_str).and_then(Brightness::parse) == Some(app.ui.brightness),
        "view.slices.lock" => app.session.slices_locked(),
        "object.slice.clipToArtboard" => app.session.active().is_some_and(|d| d.doc.slices_clip_to_artboard),
        "view.proofColors" => vectorcraft_render::proof::view().proof_colors,
        "view.overprintPreview" => vectorcraft_render::proof::view().overprint,
        "view.proofSetup" => p.get("target").and_then(Value::as_str) == Some(vectorcraft_render::proof::view().setup.target.id().as_str()),
        // Customize… is checked while the proof simulates a profile it chose.
        "ui.proofSetupDialog" => {
            matches!(
                vectorcraft_render::proof::view().setup.target,
                vectorcraft_color::cms::ProofTarget::Cmyk(_) | vectorcraft_color::cms::ProofTarget::Rgb(_)
            )
        }
        "perspective.grid.snap" => perspective_grid(app).is_some_and(|g| g.snap),
        "perspective.grid.lockStation" => perspective_grid(app).is_some_and(|g| g.lock_station),
        "file.documentColorMode" | "object.convertDocumentColorMode" => {
            let cmyk = app.session.active().is_some_and(|d| d.doc.color_mode == vectorcraft_engine::doc::ColorMode::Cmyk);
            p.get("mode").and_then(Value::as_str) == Some(if cmyk { "cmyk" } else { "rgb" })
        }
        // The ruler context menu lists the document units, the current one checked.
        "document.setUnits" => {
            p.get("units").and_then(Value::as_str).and_then(vectorcraft_engine::doc::Unit::named) == Some(app.session.general_unit())
        }
        _ => return None,
    })
}

/// Menu slots that are left out while they have nothing to show (unused saved views, recent files, closed documents,
/// User Defined swatch and graphic style libraries).
pub(super) fn hidden_when_disabled(id: &str) -> bool {
    id.starts_with("view.goto")
        || saved_selection_slot(id).is_some()
        || id.starts_with("file.openRecent")
        || crate::closed_docs::is_slot(id)
        || id.starts_with(crate::panels::swatches::USER_SLOT)
        || id.starts_with(crate::panels::graphic_styles::USER_SLOT)
        || id.starts_with(crate::panels::symbols::USER_SLOT)
        || id.starts_with(crate::panels::brushes::USER_SLOT)
        || id.starts_with(crate::dialogs::perspective_presets::SLOT)
}

/// Menu items another item stands in for right now: Envelope Distort's Reset with Warp and Reset
/// with Mesh take the place of Make with Warp and Make with Mesh while an envelope is selected.
/// `why_off` answers [`why_off`] for Release's id.
fn swapped_out(id: &str, why_off: &mut dyn FnMut(&str) -> Option<Option<String>>) -> bool {
    let reset = match id {
        "object.envelope.makeWithWarp" | "object.envelope.makeWithMesh" => false,
        "object.envelope.resetWithWarp" | "object.envelope.resetWithMesh" => true,
        _ => return false,
    };
    why_off("object.envelope.release").is_none() != reset
}

/// Menu items shown only with Preferences › Type › Show East Asian Options on: Type › Composite
/// Fonts…, Type › Kinsoku Shori Settings… and Type › Mojikumi Settings….
fn east_asian_hidden(app: &VectorcraftApp, id: &str) -> bool {
    [crate::dialogs::composite_fonts::COMMAND, crate::dialogs::kinsoku_sets::COMMAND, crate::dialogs::mojikumi_sets::COMMAND].contains(&id)
        && !app.session.prefs.show_east_asian_options
}

/// How the menus show item `id` (params `p`) now: (enabled, checked: `Some` for an item that is on
/// or off), or `None` while they leave it out: an empty slot ([`hidden_when_disabled`]), a Recent
/// Fonts slot past the fonts listed, an item another stands in for ([`swapped_out`]) or an East
/// Asian item with those options hidden ([`east_asian_hidden`]), or a disabled type conversion.
pub fn shown_state(app: &VectorcraftApp, id: &str, p: &Value) -> Option<(bool, Option<bool>)> {
    shown_state_with(app, id, p, &mut |id| why_off(app, id))
}

/// [`shown_state`] with `why_off` answering [`why_off`] for each command id it asks about: a caller that keeps the
/// answers runs each command's check once.
pub(crate) fn shown_state_with(
    app: &VectorcraftApp,
    id: &str,
    p: &Value,
    why_off: &mut dyn FnMut(&str) -> Option<Option<String>>,
) -> Option<(bool, Option<bool>)> {
    let en = why_off(id).is_none()
        && (id != crate::dialogs::guide_grid::CMD || guide_grid_opens(app))
        && (id != "ui.menuDialog"
            || match opt_text(p, "command") {
                Err(_) => false,
                Ok(Some("addon.arrange.artboardGuides")) => why_off("addon.arrange.artboardGuides").is_none(),
                Ok(Some(crate::dialogs::guide_grid::CMD)) => guide_grid_opens(app),
                Ok(_) => app.session.active().is_some_and(|d| !d.selection.is_empty()),
            })
        && (id != crate::addons::select::link_status::COMMAND || crate::addons::select::link_status::enabled(app, p))
        && !super::snapping_presets::is_status(id, p)
        && (id != "effect.dialog" || crate::dialogs::effect::can_open(app, p.get("effect").and_then(Value::as_str).unwrap_or_default()))
        && (!matches!(id, "object.repeat.radial" | "object.repeat.grid" | "object.repeat.mirror")
            || p.get("nest").and_then(Value::as_bool) != Some(true)
            || app
                .session
                .active()
                .is_some_and(|st| st.selection.objects.iter().any(|id| st.doc.node(*id).is_some_and(vectorcraft_doc::pattern::is_repeat))))
        && (!vectorcraft_engine::cmd::plugin::is_command_id(id) || crate::dialogs::plugin::canvas_item_enabled(app, id, p));
    // Keep conversion labels in the catalog while leaving unavailable rows out of the Type menu.
    let hide_disabled = hidden_when_disabled(id) || matches!(id, "type.convertToAreaType" | "type.convertToPointType");
    // A Recent Fonts slot past the fonts listed is left out; a listed font stays, dimmed, while no document is open.
    let unused_font_slot = id.starts_with("type.recentFont") && recent_font_slot(app, id).is_none();
    if (!en && hide_disabled) || unused_font_slot || swapped_out(id, why_off) || east_asian_hidden(app, id) {
        return None;
    }
    Some((en, checked(app, id, p)))
}

/// Changes whenever a plug-in is installed or removed: Object › Plug-ins and Effect › Plug-ins
/// list them (the command palette's cache follows it).
pub fn plugin_revision() -> u64 {
    vectorcraft_plugins::registry::revision()
}

/// The shortcut entry `key` ([`crate::keymap`]'s entry keys) shows: its first single-press binding in
/// the window's keymap, under the user's set in use (Edit → Keyboard Shortcuts). `None` before the
/// window's first frame.
pub fn shortcut_of(app: &VectorcraftApp, key: &str) -> Option<Chord> {
    command_shortcuts(app)(&crate::keymap::command_of(key))
}

/// Every shortcut of entry `key`, as its hover text lists them: the one [`shortcut_of`] gives, then the others. Empty
/// before the window's first frame.
pub(crate) fn all_shortcuts_of(app: &VectorcraftApp, key: &str) -> Arc<[Chord]> {
    command_chords(app)(&crate::keymap::command_of(key))
}

/// `name` with every shortcut of command `id`, for the hover text of a button that runs it.
pub(crate) fn name_with_keys(app: &VectorcraftApp, name: &str, id: &str) -> String {
    crate::keymap::with_keys(name, &all_shortcuts_of(app, id))
}

/// The hover text of a button named `name` that runs `command` and explains it with `help`: `help` alone while the
/// command has no shortcut, else the name with every shortcut on a line above it.
pub(crate) fn help_with_keys(app: &VectorcraftApp, name: &str, help: &str, command: &CommandRef) -> String {
    let chords = command_chords(app)(command);
    if chords.is_empty() { help.to_owned() } else { format!("{}\n{help}", crate::keymap::with_keys(name, &chords)) }
}

/// The shortcut each command shows, as [`shortcut_of`] reads it, for a caller that asks for many: the
/// keymap is read once. `None` for every command before the window's first frame.
pub(crate) fn command_shortcuts(app: &VectorcraftApp) -> impl Fn(&CommandRef) -> Option<Chord> + '_ {
    let chords = command_chords(app);
    move |command| chords(command).first().copied()
}

/// Every shortcut of each command, as [`all_shortcuts_of`] lists them; the keymap is read once. Those of Select All and
/// Clear are read from the framework's copies of them, which hold them in the keymap ([`FRAMEWORK_EDITS`]).
pub(crate) fn command_chords(app: &VectorcraftApp) -> impl Fn(&CommandRef) -> Arc<[Chord]> + '_ {
    let ctx = app.ui_ctx.as_ref();
    let window = ctx.and_then(commands::keymap);
    // The window's keymap takes a change of the set (`shortcuts.set`) from its next frame; the set is read until then.
    let pending = window.as_ref().and_then(|window| {
        let (now, built) = (&*app.shortcut_overrides, window.overrides());
        if now.len() == built.len() && now.iter().all(|(k, texts)| built.get(k) == Some(texts)) {
            return None;
        }
        let mut keymap = (**window).clone();
        keymap.set_overrides(now.clone());
        // The copies have the app command's new shortcuts from the next frame's catalog.
        for (copy, id) in FRAMEWORK_EDITS {
            let (copy, keys) = (CommandRef::new(copy), keymap.bindings(&CommandRef::new(id)));
            if keymap.bindings(&copy) != keys {
                let _ = keymap.set_bindings(&copy, keys, Policy::Keep);
            }
        }
        Some(keymap)
    });
    move |command| {
        let Some(ctx) = ctx.filter(|_| window.is_some()) else { return Arc::default() };
        let copy = framework_edit(&command.id).map(|copy| CommandRef::with_params(copy, command.params.clone()));
        let command = copy.as_ref().unwrap_or(command);
        match &pending {
            None => commands::chords(ctx, command),
            Some(keymap) => keymap.shown_chords(command),
        }
    }
}

/// Is a command currently enabled?
/// Commands that would act on the text being typed, held back while an IME composes in the Type
/// tool (its marked text isn't committed yet): Undo/Redo — the native menu takes ⌘Z ahead of the
/// IME —, the clipboard and the selection.
/// Clear History and New Document from State also wait: they end the typing session as Undo does.
pub(crate) fn waits_for_ime(app: &VectorcraftApp, id: &str) -> bool {
    app.session.tool_composing()
        && (matches!(
            id,
            "edit.undo" | "edit.redo" | "edit.cut" | "edit.copy" | "edit.clear" | "edit.duplicate" | "select.all" | "select.none" | "select.inverse"
        ) || matches!(id, "edit.clearHistory" | "edit.newDocumentFromState")
            || id.starts_with("edit.paste"))
}

/// Whether the Home screen covers the active document (`app.home` with a document open): the document is not shown,
/// so the commands that act on it are off, as with no document open ([`hidden_by_home`]).
pub(crate) fn home_covers_document(app: &VectorcraftApp) -> bool {
    app.ui.home.is_some() && app.session.active().is_some()
}

/// Whether there is an active document and the Home screen leaves it visible.
fn document_shown(app: &VectorcraftApp) -> bool {
    shown_document(app).is_some()
}

/// Whether the Guide Grid dialog can open: a document shows, and Trim View does not hide its guides.
fn guide_grid_opens(app: &VectorcraftApp) -> bool {
    document_shown(app) && !app.ui.view.trim_view
}

/// The active document ([`vectorcraft_engine::DocState::uid`]) while the Home screen leaves it visible.
pub(crate) fn shown_document(app: &VectorcraftApp) -> Option<u64> {
    app.session.active().filter(|_| app.ui.home.is_none()).map(|d| d.uid)
}

/// Whether command `id` requires the active document to be shown, so that the Home screen holds it back while it
/// covers one ([`hidden_by_home`]): an Align panel button, an engine command that can't run with no document open
/// outside the File menu, and a UI command whose check in [`ui_enabled`] asks whether a document is shown. `file.`
/// and `window.` commands still run under the Home screen. A command that runs and changes the covered document
/// closes the Home screen ([`reveal_changed`]).
fn needs_document(app: &VectorcraftApp, id: &str) -> bool {
    thread_local! {
        /// A session with no document open, which the engine's checks run against.
        static NO_DOCUMENT: vectorcraft_engine::Session = vectorcraft_engine::Session::new();
    }
    if crate::panels::align::button(id).is_some() {
        return true;
    }
    if id.starts_with("file.") || id.starts_with("window.") {
        return false;
    }
    if let Some(c) = vectorcraft_engine::find_command(id) {
        return c.menu.first() != Some(&"File") && NO_DOCUMENT.with(|s| (c.enabled)(s).is_err());
    }
    // Only commands that require a visible document call the supplied check.
    let mut required = false;
    ui_enabled(app, id, || {
        required = true;
        false
    });
    required
}

/// The document the Home screen covers now ([`home_covers_document`]): its id and its contents. [`reveal_changed`]
/// compares them after a command or a script slice.
pub(crate) fn covered_document(app: &VectorcraftApp) -> Option<(u64, std::sync::Arc<vectorcraft_doc::Document>)> {
    home_covers_document(app).then(|| app.session.active().map(|d| (d.uid, std::sync::Arc::clone(&d.doc)))).flatten()
}

/// Closes the Home screen when the document it covered ([`covered_document`], taken before) has changed since, so an
/// edit made by a panel's control, the toolbar, a script or an agent shows instead of being made out of sight. A run
/// that changed nothing leaves the Home screen up, and so does one that made only changes that are not edits, such as
/// the date a save stamps ([`vectorcraft_engine::DocState::same_content`]).
pub(crate) fn reveal_changed(app: &mut VectorcraftApp, covered: Option<(u64, std::sync::Arc<vectorcraft_doc::Document>)>) {
    if let Some((uid, doc)) = covered
        && app.ui.home.is_some()
        && app.session.active().is_some_and(|d| d.uid == uid && !d.same_content(&doc))
    {
        app.ui.home = None;
    }
}

/// Once a frame: closes the Home screen when the document it covered when it was shown (`app.ui.home_document`) has
/// changed ([`reveal_changed`]), and drops that copy once the Home screen is closed.
pub(crate) fn reveal_covered_changes(app: &mut VectorcraftApp) {
    if app.ui.home.is_some() {
        let covered = app.ui.home_document.clone();
        reveal_changed(app, covered);
    }
    if app.ui.home.is_none() {
        app.ui.home_document = None;
    }
}

/// Whether the Home screen covers the active document and command `id` requires it to be shown.
/// Menu, palette, and shortcut dispatch use this check before running a command.
pub(crate) fn hidden_by_home(app: &VectorcraftApp, id: &str) -> bool {
    home_covers_document(app) && needs_document(app, id)
}

/// Engine commands that take `ids` and otherwise act on the Appearance panel's subject (the
/// targeted layer, group or object, else the selection). Without `ids` (or with an empty list) and
/// without a subject they are off, as the panel's buttons are: in menus, in the command palette and
/// on their keys.
pub(super) const SUBJECT_COMMANDS: [&str; 4] = ["appearance.addFill", "appearance.addStroke", "effect.apply", "svgFilter.apply"];

/// Is there an Appearance panel subject: a targeted layer, group or object, or a selected one?
pub(super) fn has_subject(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| !st.selection.subjects().is_empty())
}

/// Can command `id` run now? An engine command asks the engine, a UI command the app's state;
/// none that would act on text an input method is still composing.
pub fn enabled(app: &VectorcraftApp, id: &str) -> bool {
    why_off(app, id).is_none()
}

/// Can a panel's or the toolbar's control run engine command `id` now? As [`enabled`], except that the Home screen
/// covering the document leaves the control on: its edit shows the document ([`reveal_changed`]).
pub(crate) fn control_enabled(app: &VectorcraftApp, id: &str) -> bool {
    match vectorcraft_engine::find_command(id) {
        Some(c) if home_covers_document(app) => c.offered(&app.session).is_ok(),
        _ => enabled(app, id),
    }
}

#[cfg(test)]
thread_local! {
    /// The ids [`why_off`] was asked about on this thread, in order.
    pub(crate) static WHY_OFF_ASKED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    /// How many times this thread looked for a graph in the current selection.
    pub(crate) static GRAPH_SELECTION_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Why command `id` can't run now ([`enabled`]): `None` while it can, else `Some` with the
/// engine's reason when the engine's check of an engine command fails, and with the reason of
/// [`crate::panels::align::why_off`] for an Align panel button. The engine's check runs at most
/// once. While the Home screen covers the active document, a command that acts on it is off ([`hidden_by_home`]).
pub(crate) fn why_off(app: &VectorcraftApp, id: &str) -> Option<Option<String>> {
    why_off_with_graph_selection(app, id, &mut None)
}

/// The same check, sharing the Graph rows' selection lookup during one menu rebuild.
pub(super) fn why_off_with_graph_selection(app: &VectorcraftApp, id: &str, graph_selection: &mut Option<bool>) -> Option<Option<String>> {
    #[cfg(test)]
    WHY_OFF_ASKED.with_borrow_mut(|asked| asked.push(id.to_string()));
    if waits_for_ime(app, id) || hidden_by_home(app, id) {
        return Some(None);
    }
    if let Some(why) = crate::application_frame::off_reason(app, id).or_else(|| super::smart_guides::off_reason(&app.session.prefs, id)) {
        return Some(Some(why.to_string()));
    }
    // Select All, Copy, Cut and Paste act on a drawing tool's open value box while it has the keys, whatever is
    // selected or on the clipboard ([`crate::canvas::value_box::menu_takes`]).
    if crate::canvas::value_box::menu_takes(app, id) {
        return None;
    }
    if SUBJECT_COMMANDS.contains(&id) {
        return (!has_subject(app)).then_some(None);
    }
    // The Artboard tool's canvas menu measured this when it opened.
    if id == "artboard.deleteEmpty"
        && let Some(facts) = crate::panels::artboards::open_menu_facts(app)
    {
        return (!facts.any_empty).then_some(None);
    }
    if let Some(b) = crate::panels::align::button(id) {
        return crate::panels::align::why_off(app, &b);
    }
    if id == "path.join" {
        return vectorcraft_engine::cmd::can_join_selection(&app.session).err().map(Some);
    }
    // The paired export needs a native folder picker. Engine commands return before ui_enabled.
    if cfg!(target_arch = "wasm32") && id == crate::dialogs::paired_pdf::CMD {
        return Some(None);
    }
    if let Some(c) = vectorcraft_engine::find_command(id) {
        return match c.offered(&app.session) {
            Ok(()) if matches!(id, "graph.setData" | "graph.setType" | "graph.column" | "graph.marker") => {
                let has_graph = *graph_selection.get_or_insert_with(|| {
                    #[cfg(test)]
                    GRAPH_SELECTION_WALKS.set(GRAPH_SELECTION_WALKS.get() + 1);
                    vectorcraft_engine::has_graph_selection(&app.session)
                });
                (!has_graph).then(|| Some("select a graph".into()))
            }
            Ok(()) => None,
            // The system clipboard's contents can be pasted into an open document with an empty
            // internal clipboard.
            Err(_) if app.system_paste && app.session.active().is_some() && id.starts_with("edit.paste") => None,
            Err(why) => Some(Some(why)),
        };
    }
    if id == "ui.expandDialog" {
        return expand_dialog_off(app);
    }
    if id == action_studio::REPLAY && document_shown(app) {
        return action_studio::replay_off_reason(app).map(Some);
    }
    (!ui_enabled(app, id, || document_shown(app))).then_some(None)
}

#[cfg(test)]
thread_local! {
    /// How many times [`expand_dialog_off`] walked the selection's appearance on this thread.
    pub(crate) static APPEARANCE_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Why Object › Expand… can't open now: dimmed with nothing selected, with `object.expand`'s refusal of an object
/// selected in a dynamic symbol instance's art, with [`crate::dialogs::expand::appearance_first`] for appearance attributes, which Expand Appearance expands first
/// (#3089), and with `object.expand`'s own reason when none of Object, Fill and Stroke has anything to expand in the
/// selection, as the dialog's options say (#11253). The selection is checked once, for the row's state and its tooltip
/// together.
fn expand_dialog_off(app: &VectorcraftApp) -> Option<Option<String>> {
    use vectorcraft_engine::cmd::expand;
    if !app.session.active().is_some_and(|d| !d.selection.is_empty()) {
        return Some(None);
    }
    if let Some(why) = expand::selection_refused(&app.session) {
        return Some(Some(why));
    }
    #[cfg(test)]
    APPEARANCE_WALKS.set(APPEARANCE_WALKS.get() + 1);
    if expand::has_appearance(&app.session) {
        return Some(Some(crate::dialogs::expand::appearance_first().to_string()));
    }
    (!expand::has_expandable(&app.session)).then(|| Some(expand::NOTHING_TO_EXPAND.to_string()))
}

/// Can UI command `id` run now? Commands that require a visible document ask `document_shown`
/// before checking their other conditions. This also lets [`needs_document`] query the requirement.
fn ui_enabled(app: &VectorcraftApp, id: &str, document_shown: impl FnOnce() -> bool) -> bool {
    match id {
        // Presentation Mode shows no panel.
        "window.panel" | "ui.threeDMaterials" | action_studio::OPEN_PANEL => app.ui.screen_mode < 3,
        action_studio::PLAY_ENTRY => document_shown() && !action_studio::still_playing(app),
        action_studio::REPLAY | action_studio::TOGGLE_RECORDING | action_studio::LIMIT => document_shown(),
        // Save is off for a clean document that already has its own file.
        "file.save" => app.session.active().is_some_and(|d| d.path.is_none() || d.converted || crate::unsaved::has_unsaved_changes(app, d)),
        // Also with no type selected, for new type.
        "type.bold" | "type.italic" | "type.underline" | "type.highlightFontSize" => {
            document_shown() && crate::panels::character::char_style(app).is_some()
        }
        // Superscript's default shortcut is Zoom In's with no type selected: the Character panel sets the position of
        // new type.
        "type.superscript" | "type.subscript" | "type.lineComposer" | "type.hyphenate" => {
            document_shown() && crate::panels::character::text_style(app).is_some()
        }
        id if crate::panels::paragraph::ALIGN_COMMANDS.iter().any(|c| c.0 == id) => {
            document_shown() && crate::panels::character::text_style(app).is_some()
        }
        "type.applyBullets" | "type.applyNumbers" | "type.convertListToText" => {
            document_shown() && crate::panels::character::text_style(app).is_some()
        }
        id if let Some(v) = crate::panels::align::align_to_command(id) => document_shown() && crate::panels::align::can_choose(app, v),
        "file.reveal" => crate::io::can_reveal(app) && app.session.active().is_some_and(|d| d.path.is_some()),
        // A package that waits for its document's save can be canceled before it runs.
        "file.cancelExport" if crate::io::save::followed(app) => true,
        "file.cancelExport" | "file.exportInBackground" => app.background.running(crate::background::Kind::Export),
        "file.cancelSave" | "file.saveInBackground" => app.background.running(crate::background::Kind::Save),
        "file.cancelOpen" => crate::opening::can_cancel(app),
        "file.openInBackground" => crate::opening::any_shown(app),
        "file.cancelPlace" => crate::placing::can_cancel(app),
        crate::dialogs::failed_plugins::COMMAND => vectorcraft_engine::cmd::plugin::failed_load_count(&app.session) > 0,
        "plugin.cancelRuns" => crate::plugin_runs::any_running(app),
        "plugin.hideRuns" => crate::plugin_runs::any_shown(app),
        "imageTrace.cancelRuns" => crate::trace_runs::any_running(app),
        "imageTrace.hideRuns" => crate::trace_runs::any_shown(app),
        "retype.cancelSearch" => crate::retype_runs::any_running(app),
        "file.place" | "file.export.svg" | "file.export.png" | "file.exportAs" | "file.exportForScreens" | "file.documentSetup" => {
            app.session.active().is_some()
        }
        "view.zoomIn" | "view.zoomOut" | "view.fitArtboard" | "view.fitAll" | "view.actualSize" | "view.outline" | "view.rotate" => document_shown(),
        // On with no document open, as they were; off while the Home screen covers one.
        "view.rotateReset"
        | "view.setZoom"
        | "view.goToArtboard"
        | "view.firstArtboard"
        | "view.previousArtboard"
        | "view.nextArtboard"
        | "view.lastArtboard"
        | "type.findFont"
        | "ui.bulletsAndNumbering" => document_shown() || app.session.active().is_none(),
        "view.rotateToSelection" | crate::addons::arrange::ZOOM | crate::font_studio::add_art::CMD => {
            document_shown() && app.session.active().is_some_and(|d| !d.selection.objects.is_empty())
        }
        crate::dialogs::compare_fonts::CMD => {
            document_shown() && !app.ui.presenting() && vectorcraft_engine::cmd::comparefonts::selected_text(&app.session).is_some()
        }
        id if id.starts_with("file.openRecent") => recent_slot(app, id).is_some(),
        id if id == crate::closed_docs::LAST || crate::closed_docs::is_slot(id) => crate::closed_docs::of_command(app, id).is_some(),
        "file.clearRecent" => !app.ui.recent_files.is_empty() || !app.session.closed_documents().is_empty(),
        "help.clearRecentCommands" => !app.ui.recent_commands.is_empty() || !app.ui.command_uses.is_empty(),
        id if id.starts_with("type.recentFont") => {
            document_shown() && id["type.recentFont".len()..].parse::<usize>().is_ok_and(|n| n >= 1 && n <= app.recent_fonts().len())
        }
        id if saved_selection_slot(id).is_some() => document_shown() && saved_selection_name(app, id).is_some(),
        id if saved_view_slot(id).is_some() => document_shown() && saved_view(app, id).is_some(),
        // Read only by [`needs_document`]: `why_off` answers for Expand from [`expand_dialog_off`].
        "ui.expandDialog" => document_shown(),
        "ui.livePaintGapOptions" => document_shown() && crate::dialogs::live_paint_gaps::can_open(app),
        "effect.dialog" | "ui.effectGalleryDialog" => document_shown() && has_subject(app),
        "ui.recolorDialog" => document_shown() && app.session.active().is_some_and(|d| !d.selection.is_empty()),
        "ui.cropImage" => document_shown() && selected_image(app, |_| true),
        crate::panels::concept_vector::OPEN => document_shown() && crate::panels::concept_vector::eligible(app).is_ok(),
        crate::panels::concept_vector::GENERATE => document_shown() && crate::panels::concept_vector::eligible(app).is_ok(),
        crate::panels::concept_vector::CANCEL => app.concept_runs.busy(),
        "effect.applyLast" => document_shown() && app.last_effect.is_some() && has_subject(app),
        "effect.last" => {
            document_shown() && app.last_effect.as_ref().is_some_and(|(effect, _)| has_subject(app) && crate::dialogs::effect::can_open(app, effect))
        }
        "pathfinder.repeat" => {
            document_shown()
                && app.last_pathfinder.as_ref().is_some_and(|op| {
                    let min = crate::panels::pathfinder::minimum_operands(op);
                    crate::panels::pathfinder::operands_for(app, op) >= min
                })
        }
        "file.export.pdf" | "ui.savePdfDialog" | "ui.fileInfoDialog" => app.session.active().is_some(),
        "ui.rasterEffectsSettingsDialog" | "ui.svgFilterDialog" | "ui.importSvgFilter" => document_shown(),
        crate::dialogs::save_pdf::SAVE_SUMMARY => crate::dialogs::save_pdf::summary_open(app),
        "ui.missingFontsDialog" => document_shown() && !cfg!(target_arch = "wasm32"),
        "ui.findFontsInFolder" => document_shown(),
        "ui.swatchOptions" | "ui.newSwatch" | "ui.newColorGroup" | "ui.colorGroupOptions" => document_shown(),
        "ui.graphicStyleOptions" | "ui.charStyleOptions" | "ui.paraStyleOptions" | "ui.newCharStyle" | "ui.newParaStyle" => document_shown(),
        "ui.charStyleOptions.resetPanel" => document_shown() && style_tab_resets(app, false),
        "ui.paraStyleOptions.resetPanel" => document_shown() && style_tab_resets(app, true),
        "ui.newArtboard" | "artboard.selectAll" | crate::dialogs::check_spelling::COMMAND => document_shown(),
        "ui.sampleScreenColor" => crate::screen_color::available(app),
        // As the Fill and Stroke wells that open it, it stays on while Home covers a document.
        "ui.colorPicker" => app.session.active().is_some(),
        "ui.newBrush" => document_shown(),
        "ui.brushOptions" => document_shown() && crate::dialogs::brush_options::available(app),
        "ui.brushObjectOptions" => document_shown() && crate::dialogs::brush_options::object_available(app),
        "ui.hyphenation" | "ui.justification" => document_shown() && crate::panels::character::text_style(app).is_some(),
        "ui.tateChuYokoSettings" | "ui.warichuSettings" => document_shown() && crate::panels::character::char_style(app).is_some(),
        "ui.colorBalanceDialog" | "ui.saturateDialog" | "ui.indexedColorDialog" => {
            document_shown() && app.session.active().is_some_and(|d| !d.selection.is_empty())
        }
        "ui.saveSwatchLibrary" => app.session.active().is_some(),
        id if id.starts_with(crate::panels::swatches::USER_SLOT) => crate::panels::swatches::user_library(app, id).is_some(),
        "ui.flattenTransparencyDialog" => document_shown() && app.session.active().is_some_and(|d| !d.selection.is_empty()),
        "ui.saveGraphicStyleLibrary" => app.session.active().is_some(),
        id if id.starts_with(crate::panels::graphic_styles::USER_SLOT) => crate::panels::graphic_styles::user_library(app, id).is_some(),
        "ui.saveSymbolLibrary" => app.session.active().is_some_and(|d| !d.doc.symbols.is_empty()),
        id if id.starts_with(crate::panels::symbols::USER_SLOT) => crate::panels::symbols::user_library(app, id).is_some(),
        "ui.saveBrushLibrary" => crate::panels::brushes::has_brushes(app),
        id if id.starts_with(crate::panels::brushes::USER_SLOT) => crate::panels::brushes::user_library(app, id).is_some(),
        "ui.spotColors" => document_shown(),
        "ui.menuDialog" => document_shown() && app.session.active().is_some_and(|d| !d.selection.is_empty() || !d.doc.artboards.is_empty()),
        "ui.simplifyAuto" | "ui.simplifyMoreOptions" => document_shown() && crate::dialogs::simplify_slider::showing(app),
        "ui.smoothAuto" => document_shown() && crate::dialogs::smooth_slider::showing(app),
        "ui.recolorUndo" => document_shown() && crate::dialogs::recolor::can_step(app, true),
        "ui.recolorRedo" => document_shown() && crate::dialogs::recolor::can_step(app, false),
        "ui.dialogReset" => crate::dialogs::host::can_reset_top(app),
        "ui.dxfOptionsDialog" => app.session.active().is_some(),
        "links.editOriginal" => document_shown() && crate::place::selection_can_edit_original(app),
        "links.reveal" => selected_image(app, |im| im.link.is_some()) || selected_placed(app),
        "ui.placementOptionsDialog" => document_shown() && !crate::panels::links::selected_rows_of_app(app).is_empty(),
        "links.copyInfo" => !crate::panels::links::selected_rows_of_app(app).is_empty(),
        "ui.relinkDialog" => document_shown() && crate::dialogs::relink::can_ask(app) && (selected_image(app, |_| true) || selected_placed(app)),
        "ui.findLinksInFolder" => document_shown(),
        "ui.packageDialog" | "docInfo.save" | "ui.cutDialog" => app.session.active().is_some(),
        "ui.cutDryRun" => crate::dialogs::cut::is_open(app),
        "ui.batchDialog" => !app.ui.actions.actions().is_empty(),
        "ui.epsOptionsDialog" | "ui.hpglOptionsDialog" => app.session.active().is_some(),
        "file.saveForWeb" => app.session.active().is_some(),
        // A browser preview opens a file, and the web build has none to open.
        "file.saveForWeb.browser" | "file.export.svg.browser" => app.session.active().is_some() && !crate::io::is_web(app),
        // The web saves by downloading: it makes no automatic saves.
        "file.saveToFileAutomatically" => !crate::io::is_web(app),
        "type.addSessionFonts" | crate::dialogs::added_fonts::COMMAND => crate::io::is_web(app),
        "file.exportSelection" | "file.exportSelectionMultiple" => app.session.active().is_some_and(|d| !d.selection.is_empty()),
        "ui.collectForExport" => document_shown(),
        // On with no document open, as they were; off while the Home screen covers one.
        "ui.symbolOptions" | "ui.newLayer" => document_shown() || app.session.active().is_none(),
        "css.copy" | "css.exportFile" => app.session.active().is_some(),
        "print.printerSetup" => app.services.print.as_ref().is_some_and(|s| s.has_setup()),
        // Trim View hides the guides and the grid while it is on, so their Show/Hide items wait
        // until it is off (#8363).
        "view.guides" | "view.grid" => (document_shown() || app.session.active().is_none()) && !app.ui.view.trim_view,
        "view.trimView" => document_shown() || app.session.active().is_none(),
        "view.refreshMonitorProfile" => app.session.prefs.monitor_profile_display && app.display_profile.has_reader(),
        "plugin.dialog" => document_shown(),
        crate::dialogs::plugin::EDIT_COMMAND => document_shown() && crate::dialogs::plugin::one_generated_selected(app),
        // A filter may take no objects and add new ones, so no selection is needed.
        crate::dialogs::plugin::APPLY_LAST | crate::dialogs::plugin::LAST => document_shown() && crate::dialogs::plugin::last_filter(app).is_some(),
        "ui.perspectiveGridDialog" | "ui.savePerspectivePreset" => document_shown(),
        id if id.starts_with(crate::dialogs::perspective_presets::SLOT) => {
            document_shown() && crate::dialogs::perspective_presets::slot_preset(app, id).is_some()
        }
        "ui.perspectivePlane" | "ui.findAndReplace" | "ui.retype" => document_shown(),
        "window.newWindow" => app.session.active().is_some(),
        // Tile and Cascade with two windows or more (documents, or views of one from New Window);
        // Float in Window for a current window under the tabs; Float All in Windows while a window
        // is under the tabs; Consolidate All Windows while windows are tiled or floating.
        "window.arrange.tile" | "window.arrange.cascade" => crate::doc_windows::windows(app).len() > 1,
        "window.arrange.floatInWindow" => crate::doc_windows::current(app).is_some_and(|w| !crate::doc_windows::floats(app, w)),
        "window.arrange.floatAllInWindows" => !crate::doc_windows::docked_windows(app).is_empty(),
        "window.arrange.consolidateAllWindows" => {
            let n = crate::doc_windows::windows(app).len();
            n > 0 && (app.ui.tiled || crate::doc_windows::docked_windows(app).len() < n)
        }
        "window.nextDocument" | "window.previousDocument" => !app.session.documents().is_empty(),
        _ => true,
    }
}

/// Is a placed document selected?
fn selected_placed(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| {
        st.selection.objects.iter().any(|id| st.doc.node(*id).is_some_and(|n| matches!(n.kind, vectorcraft_doc::NodeKind::PlacedDocument(_))))
    })
}

/// Is an image `keep` accepts selected?
pub(super) fn selected_image(app: &VectorcraftApp, keep: impl Fn(&vectorcraft_doc::ImageObject) -> bool) -> bool {
    app.session.active().is_some_and(|st| {
        st.selection.objects.iter().any(|id| st.doc.node(*id).is_some_and(|n| matches!(&n.kind, vectorcraft_doc::NodeKind::Image(im) if keep(im))))
    })
}

/// Whether the open paragraph (`para`) or character style dialog, its options or a new style, has settings on its
/// shown tab for Reset Panel to clear.
fn style_tab_resets(app: &VectorcraftApp, para: bool) -> bool {
    use crate::dialogs::char_style_options::CharStyleOptions;
    use crate::dialogs::new_text_style::NewTextStyle;
    use crate::dialogs::para_style_options::ParaStyleOptions;
    app.dialogs().is_some_and(|dialogs| {
        dialogs.with(|host| {
            let options = if para {
                host.get_mut::<ParaStyleOptions>().map(|d| d.hosted_mut().can_reset_tab())
            } else {
                host.get_mut::<CharStyleOptions>().map(|d| d.hosted_mut().can_reset_tab())
            };
            options.or_else(|| host.get_mut::<NewTextStyle>().filter(|d| d.para == para).map(|d| d.hosted_mut().can_reset_tab())).unwrap_or(false)
        })
    })
}
