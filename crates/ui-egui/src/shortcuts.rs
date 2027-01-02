//! What the app does with the commands the key stage fires: tool keys and their holds, the Escape chain,
//! nudges and the window's panel and artboard shortcuts.

use craft::keymap::{CommandRef, Mods};
use craft::ui::canvas::ViewCommands;
use craft::ui::runtime::commands::{ChromeCommand, CommandSet as _, FirePhase, FireSource, Fired};
use craft::ui::runtime::keys::{self, Intent};
use craft::ui::runtime::windows::WindowHost;
use serde_json::json;
use vectorcraft_tools::ToolKey;

use crate::VectorcraftApp;

pub(crate) mod held_tool;
mod labels;
mod presentation;
pub(crate) mod switches;

pub(crate) use held_tool::{HeldTool, note_tool_use};
pub(crate) use labels::{leave_to_labels, run_left_by_labels};
pub(crate) use presentation::{RotationEscape, presentation_step};
use presentation::{escape_resets_rotation, rotation_escape, take_rotation_escape};
pub(crate) use switches::end as end_held_switches;

/// The commands that the repeats of a held key do not run again.
const ONCE_PER_PRESS: [&str; 4] =
    [crate::panels::actions::PLAY_ACTION, switches::TOGGLE, crate::scripts_menu::COMMAND, crate::shortcut_halo::CMD_OPEN];

/// Runs one command the key stage fired. A tool key chooses its tool (and starts or ends a hold), `Select All`
/// with the Artboard tool selects artboards, Paste, Select All, Copy and Cut act on an open value box, and every other
/// command runs as its menu item does. While the window is stopped after an error, only the commands their gate lets
/// through run. The command of a key whose text was typed ([`crate::caches::CanvasCache::typed_first_text`]) does not run.
pub(crate) fn run_fired(app: &mut VectorcraftApp, ctx: &egui::Context, fired: &Fired) {
    if fired.source == FireSource::Key
        && fired.phase != FirePhase::Release
        && app.canvas.typed_first_text.as_ref().is_some_and(|first| first.took(fired))
    {
        return;
    }
    // A command waits for the next frame, and the window may have stopped since it was fired. A release still ends the
    // hold of its key.
    if app.window_stopped() && fired.phase != FirePhase::Release && !crate::menus::model::gate_lets(app, &fired.command) {
        return;
    }
    // A key that inverts a setting while it is held acts at once, during a drag too ([`switches::run_held`]).
    // Paste while a drawing tool's on-canvas value box has the keys types in its value instead of pasting objects
    // ([`crate::canvas::value_box::paste_command`]); Select All, Copy and Cut act on its value instead of on the
    // document ([`crate::canvas::value_box::edit_command`]).
    if switches::run_held(app, ctx, fired) || intercept_halo_pick(app, ctx, fired) || handle_value_box(app, ctx, fired) {
        return;
    }
    // A menu's Select All (the macOS menu bar's, or the window's menu that gave the keys back) selects the text of the
    // field that has the keys, as Cmd+A does: it goes to the field as the framework's edit command. The Type tool's
    // text is selected by the app's own Select All.
    if fired.command.id == "select.all" && fired.source == FireSource::Menu && WindowHost::of(ctx).typing() && !app.session.tool_wants_text() {
        craft::ui::runtime::commands::fire(ctx, CommandRef::new("edit.select_all"), FireSource::Menu);
        return;
    }
    if fired.source == FireSource::Menu && menu_clipboard_to_field(app, ctx, &fired.command.id) {
        return;
    }
    let renamed;
    let command = match engine_id(&fired.command.id) {
        Some(id) => {
            renamed = CommandRef::with_params(id, fired.command.params.clone());
            &renamed
        }
        None => &fired.command,
    };
    // Zoom In and Zoom Out bring the selection to the middle, so they run only where the document canvas can take
    // them: a dialog that covers the canvas drops the key here, while one that keeps the canvas open for a live
    // preview still takes it. The key stage has already consumed the chord.
    if fired.source == FireSource::Key
        && matches!(command.id.as_str(), "view.zoomIn" | "view.zoomOut")
        && app.any_dialog_open()
        && let Some(ctx) = app.ui_ctx.as_ref()
        && !canvas_zoom_reachable(ctx)
    {
        return;
    }
    // A palette pick of a dimmed result runs nothing and says why; one that ran, opened its dialog
    // or chose its tool is counted.
    let picked = fired.source == FireSource::Palette;
    if picked && let Some(why) = crate::palette::refusal(app, command) {
        app.status(why);
        return;
    }
    // Tab's Panels toggle fired from the palette, a menu or automation: the framework toggles the panels itself, in the
    // next pass. The key's toggle ran in the pass its key went down.
    if let Some(chrome) = ChromeCommand::from_ref(command) {
        if chrome == ChromeCommand::TogglePanels && fired.source != FireSource::Key {
            crate::panel_docking::note_tab(app);
        }
        if picked {
            crate::palette::record_pick(app, command);
        }
        return;
    }
    // Changing only the borrowed tool is safe between a drawing tool's clicks. Use the
    // firing chord so a Cmd/Ctrl release before dispatch cannot turn it into a permanent switch.
    if fired.source == FireSource::Key
        && fired.phase != FirePhase::Release
        && command.id == "tool.switchSelectionTools"
        && fired.mods.cmd
        && app.session.prefs.keep_drawing_tool_during_selection_hold
    {
        let mods = vectorcraft_tools::Mods { cmd: true, ctrl: fired.mods.ctrl, shift: fired.mods.shift, alt: fired.mods.alt, space: false };
        let hold_is_current = ctx.input(|input| {
            input.focused
                && input.modifiers.command
                && !input.events.iter().skip(fired.place.map_or(0, |place| place.saturating_add(1))).any(selection_hold_ended)
        });
        if app.session.switch_lent_selection_tool(&mods, hold_is_current && fired.phase == FirePhase::Press).is_some() {
            app.canvas.hover_cursor = None;
            ctx.request_repaint();
            return;
        }
    }
    // While a tool's gesture runs, keys run no command; the active tool's own shortcut, between clicks, chooses it
    // again, which ends the gesture. The view's own zoom keys navigate without ending the gesture, as the canvas's
    // commands did. A window stopped after an error draws no canvas to end the gesture on: its commands save and close.
    // Behind an error in place of the canvas no Escape reaches the gesture, which a client started: the key ends it.
    // Text that a client loaded there from a port holds up no key, and the key drops it.
    let may_wait = fired.source == FireSource::Key
        && fired.phase != FirePhase::Release
        && !app.window_stopped()
        && !matches!(command.id.as_str(), "view.zoomIn" | "view.zoomOut");
    let waits = |app: &VectorcraftApp| may_wait && (crate::canvas::busy_tool(app) || crate::panels::retype::scan::dragging(app));
    if may_wait && (waits(app) || app.session.tool_holds_loaded_text()) && crate::doc_windows::current_stopped(app) {
        app.end_canvas_work();
        if crate::panels::retype::scan::dragging(app) {
            crate::panels::retype::scan::escape(app);
        }
    }
    if waits(app) {
        let active = app.session.tool_id().to_owned();
        if command.id.strip_prefix("tool:") == Some(active.as_str()) && !crate::canvas::press_held(app) {
            app.select_tool(&active);
        }
        return;
    }
    // Cmd+Shift+= is Superscript with type selected and Zoom In otherwise: both defaults are in the catalog, so the
    // keymap fires the command that is enabled.
    if let Some(tool) = command.id.strip_prefix("tool:") {
        match fired.phase {
            FirePhase::Release => held_tool::release(app, ctx, fired),
            FirePhase::Press | FirePhase::Repeat => held_tool::choose(app, ctx, fired),
        }
        if picked && app.session.tool_id() == tool {
            crate::palette::record_pick(app, command);
        }
        return;
    }
    // The end of a momentary key is the board's; no command of the app acts on it.
    if fired.phase == FirePhase::Release {
        return;
    }
    // A held action, preference or script key plays the action, toggles the preference or runs the script once.
    if fired.phase == FirePhase::Repeat && ONCE_PER_PRESS.contains(&command.id.as_str()) {
        return;
    }
    // A panel's pick shows the panel, where `window.panel` would put a showing one away.
    if picked
        && command.id == "window.panel"
        && let Some(panel) = command.params.get("panel").and_then(serde_json::Value::as_str)
    {
        let shown = match crate::prefs_dialog::moved::of_command(command) {
            Some(setting) => crate::prefs_dialog::moved::open(app, setting),
            None => crate::panel_docking::reveal_panel(app, panel).map(drop),
        };
        match shown {
            Ok(()) => crate::palette::record_pick(app, command),
            Err(e) => app.status(e),
        }
        return;
    }
    // While the Home screen covers the document, a key that acts on the document does nothing, and neither does the
    // command that would run in its place.
    if crate::menus::hidden_by_home(app, &command.id) {
        return;
    }
    // A key on a command that needs values a key press doesn't give runs the command that asks for them, as the
    // command's menu item does, or runs nothing and says why ([`crate::shortcut_editor::key_press_target`]).
    let asks;
    let command = match key_press_target(fired.source, command) {
        Some(Ok(stand_in)) => {
            // It runs only where its own menu item does, whatever the engine's check of the key's command says.
            if let Some(why) = crate::palette::refusal(app, &stand_in) {
                app.status(why);
                return;
            }
            asks = stand_in;
            &asks
        }
        Some(Err(why)) => {
            app.status(why);
            return;
        }
        None => command,
    };
    if command.id == "select.all" && crate::panels::artboards::selects_all(app, ctx) {
        // With the Artboard tool, Select All's keys after a click on an Artboards panel row select every artboard
        // instead of the art.
        crate::panels::artboards::select_all(app);
        return;
    }
    // The keyboard's zoom is the view's own: it does not wait for a tool edit to finish, as a menu pick does.
    if fired.source == FireSource::Key && matches!(command.id.as_str(), "view.zoomIn" | "view.zoomOut") {
        if let Err(e) = crate::menus::run::zoom_view(app, command.id == "view.zoomIn", true) {
            app.status(e);
        }
        return;
    }
    #[cfg(windows)]
    let original_read = if fired.source == FireSource::Key && command.id.starts_with("edit.paste") {
        crate::sysclip::shortcut_offer(ctx, fired.time).map(|offer| app.services.clipboard_read_later.replace(offer))
    } else {
        None
    };
    let status_sets = app.ui.status_sets;
    match menu_target(command).or_else(|| clicked_row(app, fired.source, command)) {
        Some((id, params)) => crate::menus::invoke(app, &id, params),
        None => crate::menus::invoke(app, &command.id, shortcut_params(command)),
    }
    note_halo_key_open(app, ctx, command, fired);
    #[cfg(windows)]
    if let Some(original_read) = original_read {
        app.services.clipboard_read_later = original_read;
    }
    if picked {
        crate::palette::record_pick(app, command);
        crate::palette::say_state(app, ctx, command, status_sets);
    }
}

/// Returns true when the current pass opens a toolbar flyout via right-click or the Menu key / Shift+F10.
fn is_flyout_context_open(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        i.pointer.button_pressed(egui::PointerButton::Secondary)
            || i.pointer.button_released(egui::PointerButton::Secondary)
            || i.pointer.button_down(egui::PointerButton::Secondary)
            || i.events.iter().any(|e| match e {
                egui::Event::PointerButton { button: egui::PointerButton::Secondary, .. } => true,
                egui::Event::Key { key, pressed: true, modifiers, .. } => {
                    let is_shift_f10 = *key == egui::Key::F10 && modifiers.shift && !modifiers.alt && !modifiers.ctrl && !modifiers.command;
                    let is_menu_key =
                        !cfg!(target_os = "macos") && modifiers.is_none() && craft::keymap::Key::from_egui(*key) == Some(craft::keymap::Key::Menu);
                    is_shift_f10 || is_menu_key
                }
                _ => false,
            })
            || (cfg!(target_os = "macos")
                && i.modifiers.ctrl
                && i.events.iter().any(|e| matches!(e, egui::Event::PointerButton { button: egui::PointerButton::Primary, .. })))
    })
}

fn clicked_row_label(app: &VectorcraftApp, c: &CommandRef) -> Option<String> {
    let row = crate::menus::menu_entries(app)
        .into_iter()
        .chain(crate::menus::context_entries(app))
        .find(|e| e.command.as_deref() == Some(c.id.as_str()) && e.params == c.params)?;
    let label = row.label.trim().trim_end_matches('…').trim();
    (!label.is_empty()).then(|| label.to_owned())
}

/// Intercepts a menu click or toolbar pointer tool pick while Shortcut Halo pick mode is active, resolving the
/// normalized menu action first so rows like Clean Up capture their options dialog action instead of raw defaults.
fn intercept_halo_pick(app: &mut VectorcraftApp, ctx: &egui::Context, fired: &Fired) -> bool {
    if !crate::shortcut_halo::is_picking(app) {
        return false;
    }
    if fired.source == FireSource::Pointer
        && let Some(tool) = fired.command.id.strip_prefix("tool:")
    {
        if is_flyout_context_open(ctx) {
            return true;
        }
        return crate::shortcut_halo::intercept_pick_tool(app, tool);
    }
    if fired.source != FireSource::Menu {
        return false;
    }
    let row_label = clicked_row_label(app, &fired.command);
    let (pick_id, pick_params) = menu_target(&fired.command)
        .or_else(|| clicked_row(app, fired.source, &fired.command))
        .unwrap_or_else(|| (fired.command.id.clone(), shortcut_params(&fired.command)));
    crate::shortcut_halo::intercept_pick_command(app, &pick_id, &pick_params, row_label.as_deref())
}

/// Records the activation chord when Shortcut Halo opens via a key press so Flick-to-Fire tracks that binding.
fn note_halo_key_open(app: &mut VectorcraftApp, ctx: &egui::Context, command: &CommandRef, fired: &Fired) {
    if command.id == crate::shortcut_halo::CMD_OPEN && fired.source == FireSource::Key && fired.phase == FirePhase::Press {
        crate::shortcut_halo::note_key_open(app, ctx, fired.mods, fired.shortcut_chord);
    }
}

fn handle_value_box(app: &mut VectorcraftApp, ctx: &egui::Context, fired: &Fired) -> bool {
    crate::canvas::value_box::paste_command(app, ctx, fired) || crate::canvas::value_box::edit_command(app, ctx, fired)
}

/// A menu's Cut, Copy or Paste that no framework part took, while an egui text field has the keys, goes to that
/// field as its clipboard event, as its keys would; Paste pastes the text of a Copy's formats, written first, or
/// nothing when they could not be written and have no text ([`VectorcraftApp::field_paste_text`]). While another app
/// holds the clipboard open, the status bar says why nothing is pasted. Returns whether the command is done.
fn menu_clipboard_to_field(app: &mut VectorcraftApp, ctx: &egui::Context, id: &str) -> bool {
    let Some(field) = ctx.memory(|m| m.focused()).filter(|&id| egui::TextEdit::load_state(ctx, id).is_some()) else {
        return false;
    };
    let event = match id {
        "edit.copy" => Some(egui::Event::Copy),
        "edit.cut" => Some(egui::Event::Cut),
        "edit.paste" | "edit.pasteWithoutFormatting" => match app.field_paste_text() {
            Ok(text) => text.map(egui::Event::Paste),
            busy => {
                app.text_or_paste_error(busy);
                return true;
            }
        },
        _ => None,
    };
    let Some(event) = event else { return false };
    ctx.memory_mut(|m| m.request_focus(field));
    ctx.input_mut(|i| i.events.push(event));
    true
}

/// The right Alt key during one pass.
#[derive(Clone, Debug)]
pub(crate) struct RightAlt {
    /// Whether a chord with Ctrl and Alt may be AltGr's. A browser on Windows reports AltGr as Ctrl and Alt held, with
    /// the right Alt key down. A desktop window reports AltGr as no modifier.
    pub(crate) as_ctrl_alt: bool,
    /// Its presses (`true`) and releases, each with its place among the pass's events.
    pub(crate) changes: Vec<(usize, bool)>,
    /// Whether it was down after them.
    pub(crate) down_after: bool,
}

impl RightAlt {
    /// The key during the running pass.
    pub(crate) fn in_pass(ctx: &egui::Context) -> RightAlt {
        let change = |(place, event): (usize, egui::Event)| match event {
            egui::Event::Key { physical_key: Some(egui::Key::AltRight), pressed, .. } => Some((place, pressed)),
            _ => None,
        };
        RightAlt {
            as_ctrl_alt: cfg!(target_arch = "wasm32") && !crate::keymap::platform().is_mac(),
            changes: keys::pass_events(ctx).into_iter().filter_map(change).collect(),
            down_after: ctx.input(|i| i.key_down(egui::Key::AltRight)),
        }
    }

    /// Whether the key was down at `chord_place` among the pass's events, or at the pass's end without a place.
    pub(crate) fn held_at(&self, chord_place: Option<usize>) -> bool {
        let mut held = None;
        for (place, pressed) in &self.changes {
            if chord_place.is_none_or(|at| *place < at) {
                held = Some(*pressed);
            } else {
                // The first press or release after the chord tells what the key was before it.
                return held.unwrap_or(!*pressed);
            }
        }
        held.unwrap_or(self.down_after)
    }
}

/// The keys of the pass that typed the first text of an edit ([`crate::type_editing::show`]).
#[derive(Clone, Debug)]
pub(crate) struct FirstText {
    pub(crate) right_alt: RightAlt,
    /// The places, among the pass's events, of the presses that typed and deleted nothing there, of those keys' releases and
    /// of the clipboard events sent in place of a key.
    pub(crate) idle: Vec<usize>,
}

impl FirstText {
    /// Whether the key or the text that fired `fired` typed or deleted text, so the command does not run. A chord with Cmd
    /// or Ctrl types only while AltGr is held. A shortcut at the place of no key event came from text, as an on-screen
    /// keyboard sends it.
    fn took(&self, fired: &Fired) -> bool {
        if fired.mods.cmd || fired.mods.ctrl {
            fired.mods.alt && self.right_alt.as_ctrl_alt && self.right_alt.held_at(fired.place)
        } else {
            fired.place.is_none_or(|place| !self.idle.contains(&place))
        }
    }
}

/// A physical release or loss of focus ends the current temporary selection-tool choice.
pub(crate) fn selection_hold_ended(event: &egui::Event) -> bool {
    match event {
        egui::Event::WindowFocused(false) => true,
        egui::Event::ModifiersChanged(mods) => !mods.command,
        _ => false,
    }
}

/// Whether the document canvas can take a view command under the modal layers: false while a modal covers the canvas,
/// true while a dialog keeps it open. Fit on Screen is available whenever a document shows, so its reach is the
/// canvas's alone: unlike Zoom In at the top of the zoom ladder, a covered canvas alone disables it.
pub(crate) fn canvas_zoom_reachable(ctx: &egui::Context) -> bool {
    craft::ui::runtime::commands::resolve(ctx, CommandRef::from(ViewCommands::FitOnScreen)).enabled
}

/// A key bound only to commands that can't run now (`FrameOutput::dimmed`) does what production's key did, its menu
/// item's action, which says why it can't run or does nothing; nothing while a dialog or a text field has the keys or the
/// gate holds the commands (a file dialog, a shortcut being recorded, Presentation Mode). A focused control that types
/// no text (a document tab, a button) and an icon column's flyout leave the key to the window, as nothing focused does.
/// The key of a framework component's own command, such as the raw develop dialog's rating keys 0 to 5, does nothing
/// while that component is not shown or can't take it.
pub(crate) fn run_dimmed(app: &mut VectorcraftApp, ctx: &egui::Context, fired: &Fired) {
    if app.menus.states.get(&fired.command).is_none() && engine_id(&fired.command.id).is_none() {
        return;
    }
    if !app.dialog_has_keys() && !text_has_keys(app, ctx) && crate::menus::model::gate_lets(app, &fired.command) {
        run_fired(app, ctx, fired);
    }
}

/// Whether a text field of the key window or the Type tool has the keys. Focus on a control that types no text (a
/// document tab, a button, a checkbox) does not count.
pub(crate) fn text_has_keys(app: &VectorcraftApp, ctx: &egui::Context) -> bool {
    WindowHost::of(ctx).typing() || app.session.tool_wants_text()
}

/// The engine's id of a framework edit command that no focused part took: Select All and Delete. Cut, Copy, Paste,
/// Undo and Redo have the same id in both.
pub(crate) fn engine_id(id: &str) -> Option<&'static str> {
    match id {
        "edit.select_all" => Some("select.all"),
        "edit.delete" => Some("edit.clear"),
        _ => None,
    }
}

/// Once per pass: the returns of held tools that a gesture or a dialog deferred, and those of the settings that held
/// keys invert.
pub(crate) fn follow_holds(app: &mut VectorcraftApp, ctx: &egui::Context) {
    switches::follow(app, ctx);
    held_tool::follow(app, ctx);
}

/// On a Mac, Cmd+, opens Settings as in every Mac app (#663), beside Preferences' own shortcut, unless a shortcut
/// has the chord.
pub(crate) fn settings_on_a_mac(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if ctx.os() != egui::os::OperatingSystem::Mac {
        return;
    }
    let pressed = ctx.input(|i| {
        i.events.iter().any(|e| {
            matches!(e, egui::Event::Key { key: egui::Key::Comma, pressed: true, repeat: false, modifiers, .. } if modifiers.matches_exact(egui::Modifiers::COMMAND))
        })
    });
    let chord = craft::keymap::Chord::new(Mods::CMD, craft::keymap::Key::Comma);
    if pressed
        && !is_shortcut(ctx, chord)
        && let Err(e) = app.run("edit.preferences", json!({}))
    {
        app.status(e);
    }
}

/// Whether a command's shortcut has `chord` wherever the focus is, in the shortcut set in use.
pub(crate) fn is_shortcut(ctx: &egui::Context, chord: craft::keymap::Chord) -> bool {
    craft::ui::runtime::commands::keymap(ctx)
        .is_some_and(|keymap| !matches!(keymap.lookup(&chord, false, &craft::keymap::Active::NONE), craft::keymap::Lookup::None))
}

/// An Escape the window took (nothing focused, no popup or session took it) leaves Presentation Mode, or else goes to
/// the tool when the tool claims it, or else ends the first thing on: pattern editing, isolation, Global Edit, a
/// rotated view or, for an unmodified Escape, a full screen mode. With a tool other than Rotate View, a rotated view
/// comes after the full screen mode and resets on the second of two Escape presses in a row: the first does what Escape
/// does with that tool or ends what is on, wherever it was taken. A click, another key, a change of document, tool
/// or angle, or loss of window focus starts the count again. With Escape Deselects on, a plain Escape that ends
/// none of these deselects. An active tool edit keeps both the rotation and selection when Escape reaches the window.
/// While Home covers the document, Escape exits Presentation Mode or, when unmodified, a full screen mode.
pub(crate) fn escape(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let pass = take_rotation_escape(app, ctx);
    window_escape(app, ctx, pass.first);
    if pass.arm {
        app.ui.rotation_escape = rotation_escape(app);
    }
}

/// An Escape pressed while the menu bar is open or has the keys: the menu takes it, and it counts as the first of the
/// two Escape presses in a row that reset a rotated view ([`escape`]).
pub(crate) fn menu_bar_escape(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if take_rotation_escape(app, ctx).arm {
        app.ui.rotation_escape = rotation_escape(app);
    }
}

/// The Escape of [`escape`], after the press before it (`first_escape`) was read.
fn window_escape(app: &mut VectorcraftApp, ctx: &egui::Context, first_escape: Option<RotationEscape>) {
    // Cancel reads the same in either reading direction.
    if !keys::with_window_intents(ctx, false, |window| window.take(Intent::Cancel)) {
        return;
    }
    if app.ui.screen_mode == 3 {
        let _ = app.run("view.presentation", json!({}));
        return;
    }
    // Shortcut Halo pick mode, open sub-folder fan, or overlay closes on Escape even when Home covers a document.
    if crate::shortcut_halo::escape(app) {
        return;
    }
    if crate::menus::home_covers_document(app) {
        if matches!(app.ui.screen_mode, 1 | 2) && keys::escape_mods(ctx).is_some_and(|mods| mods.is_none()) {
            let _ = app.run("view.screenMode", json!({ "mode": 0 }));
        }
        return;
    }
    // Compare Fonts, whose copies hold the focus, ends before the tool gets the key.
    if crate::canvas::font_comparison::cancel(app) {
        return;
    }
    if crate::canvas::context_widget::close(app) {
        return;
    }
    // The Retype panel's scan mode runs in place of the tool, so it ends before the tool gets the key.
    if crate::panels::retype::scan::escape(app) {
        return;
    }
    // An Escape the tool claims (the Type tool ends its edit and goes back to the tool used before) is only the tool's.
    let view = app.view_info();
    if app.session.tool_claims_key(ToolKey::Escape, view) {
        let r = app.session.tool_key(ToolKey::Escape, vectorcraft_tools::Mods::default(), view);
        crate::canvas::apply_requests(app, r);
        return;
    }
    escape_ends_one_thing(app, ctx, first_escape);
}

/// In a floating panel's OS window, the keys none of its controls took, which production's palette windows passed
/// on to the main window: Escape ends one thing as there ([`escape`]), Enter goes to the canvas tool unless
/// Presentation Mode is on or Home covers the document, and a Copy or Cut that the window's labels leave unused
/// can run on the art ([`leave_to_labels`]). The keys the Layers panel holds after a click in its rows, and an arrow
/// pressed then, run first ([`crate::panels::layers::keys`]).
pub(crate) fn palette_window_keys(app: &mut VectorcraftApp, ctx: &egui::Context) {
    leave_to_labels(app, ctx);
    crate::panels::layers::keys(app, ctx);
    escape(app, ctx);
    if keys::with_window_intents(ctx, false, |window| window.take(Intent::Submit))
        && app.ui.screen_mode != 3
        && !crate::menus::home_covers_document(app)
    {
        let view = app.view_info();
        crate::canvas::tool_enter(app, vectorcraft_tools::Mods::default(), view);
    }
}

/// An Escape that nothing else took ends the first of these that is on. `first_escape` is the state the Escape press
/// before it left, when no other input or loss of window focus came between. An active tool edit keeps the rotation
/// and selection when Escape reaches the window.
fn escape_ends_one_thing(app: &mut VectorcraftApp, ctx: &egui::Context, first_escape: Option<RotationEscape>) {
    if app.session.active().is_some_and(|d| d.doc.pattern_edit.is_some()) {
        let _ = app.run("object.pattern.done", json!({}));
    } else if app.session.active().is_some_and(|d| d.isolation.is_some()) {
        // From an isolated sublayer, Escape leaves isolation mode rather than going up one layer.
        let _ = app.run("object.exitIsolation", json!({ "all": true }));
    } else if app.session.active().is_some_and(|d| d.global_edit.is_some()) {
        let _ = app.run("select.globalEdit", json!({}));
    } else if app.session.tool_id() == "rotateView" && escape_resets_rotation(app, ctx) {
        // With the Rotate View tool, the view resets before a full screen mode ends.
        let _ = app.run("view.rotateReset", json!({}));
    } else if matches!(app.ui.screen_mode, 1 | 2) && keys::escape_mods(ctx).is_some_and(|mods| mods.is_none()) {
        let _ = app.run("view.screenMode", json!({ "mode": 0 }));
    } else if escape_resets_rotation(app, ctx)
        && first_escape.is_some()
        && first_escape == rotation_escape(app)
        && !app.session.tool_busy()
        && !app.session.tool_ends_on_escape(app.view_info())
    {
        // With another tool, the second of two Escape presses in a row resets a rotated view, in the same document,
        // with the same tool and at the same angle as the first left. A modified Escape does not leave a full screen
        // mode, so it counts there. The first press keeps the view's angle and goes on to Escape Deselects.
        let _ = app.run("view.rotateReset", json!({}));
    } else if app.session.prefs.escape_deselects
        && keys::escape_mods(ctx).is_some_and(|mods| mods.is_none())
        && !ctx.input(|i| i.pointer.any_down() || i.pointer.any_released())
        && !app.session.tool_busy()
        && !app.session.tool_ends_on_escape(app.view_info())
        && app.session.active().is_some_and(|d| something_to_deselect(&d.selection))
    {
        // Escape Deselects: a plain Escape with nothing else to end deselects. A path being drawn or a tool's
        // gesture that reaches here (an Escape from a floating panel's window) keeps the selection. With nothing
        // selected it runs nothing.
        let _ = app.run("select.none", json!({}));
    }
}

/// Does `select.none` change `selection`: are objects, ruler guides or slices selected, or an object or layer
/// targeted (an empty layer's target selects no art)?
fn something_to_deselect(selection: &vectorcraft_doc::Selection) -> bool {
    selection.has_objects_or_guides() || !selection.slices.is_empty() || selection.target.is_some()
}

/// An arrow nudge of the window or of a tool that left it. `direction` points the way of the arrow. In
/// Presentation Mode Left and Right step the artboard and nothing moves; with only type selected, Alt without
/// `patterns_only` steps the type's spacing; otherwise the selection moves (Shift ×10, Ctrl/Cmd ÷10, Alt copies,
/// `patterns_only` moves pattern fills only and copies nothing).
/// Mixed nudges with picked mesh points use the keyboard increment unless path anchors are selected.
pub(crate) fn nudge(app: &mut VectorcraftApp, direction: egui::Vec2, mods: Mods, patterns_only: bool) {
    if app.ui.screen_mode == 3 {
        if direction.x != 0.0 {
            presentation_step(app, direction.x > 0.0);
        }
        return;
    }
    if mods.alt
        && !patterns_only
        && let Some(vertical) = selected_type_is_vertical(app)
    {
        let key = match (direction.x, direction.y) {
            (x, _) if x < 0.0 => ToolKey::Left,
            (x, _) if x > 0.0 => ToolKey::Right,
            (_, y) if y < 0.0 => ToolKey::Up,
            _ => ToolKey::Down,
        };
        if let Some((attribute, by)) = vectorcraft_tools::text::step_key(key, mods.shift, false, vertical) {
            let by = if mods.cmd { by * 5.0 } else { by };
            let _ = app.run("type.step", json!({"attribute": attribute, "by": by}));
        }
        return;
    }
    if app.session.active().is_some_and(|d| d.selection.has_objects_or_guides()) {
        let copy = mods.alt && !patterns_only;
        let mut params = json!({"dx": f64::from(direction.x), "dy": f64::from(direction.y), "big": mods.shift, "fine": mods.cmd, "copy": copy});
        let anchors = app.session.active().is_some_and(|d| !d.selection.anchors.is_empty());
        let view = app.view_info();
        // Alt copies whole objects when there are no selected anchors.
        let points = if !patterns_only && (!mods.alt || anchors) { app.session.tool_nudged_mesh_points(view) } else { vec![] };
        if patterns_only {
            params["objects"] = json!(false);
            params["patterns"] = json!(true);
        } else if mods.is_none()
            && (anchors || points.is_empty())
            && let Some(delta) = keyboard_grid_delta(app, direction)
        {
            params["gridDelta"] = json!([delta.x, delta.y]);
        }
        // With the Shared Points tool, what a drag of the points or shapes would take along moves with them.
        if !patterns_only && (!mods.alt || anchors) {
            let with = app.session.tool_nudged_along(view);
            if !with.is_empty() {
                params["with"] = json!(with);
            }
        }
        if !points.is_empty() {
            params["meshPoints"] = json!(points);
        }
        let params = crate::panels::transform::on_canvas(app, params);
        let _ = app.run("object.nudge", params);
    }
}

/// The displacement to the next gridline from the center of the selected anchors or the Transform
/// panel's reference point on the whole selection box.
fn keyboard_grid_delta(app: &mut VectorcraftApp, direction: egui::Vec2) -> Option<craft_geom::Vec2> {
    let prefs = &app.session.prefs;
    if !prefs.snap_keyboard_nudges_to_grid || !prefs.allow_snapping || !app.ui.view.snap_to_grid || prefs.constrain_angle != 0.0 {
        return None;
    }
    let st = app.session.active()?;
    let selection = &st.selection;
    if !selection.guides.is_empty() || !selection.segments.is_empty() || selection.objects.is_empty() {
        return None;
    }
    let step = st.doc.grid.spacing / f64::from(st.doc.grid.subdivisions.max(1));
    if !step.is_finite() || step <= 0.0 {
        return None;
    }
    let point = if !selection.anchors.is_empty() {
        selection.drawn_anchors_box(&st.doc)?.center()
    } else {
        let bounds = app.selection_page_box()?;
        crate::panels::transform::panel_reference(app, &bounds).point
    };
    // The displacement to the next gridline, or `past` gridlines farther.
    let offset = |value: f64, sign: f32, past: u32| {
        let grid = value / step;
        let line = grid.round();
        let tolerance = (f64::EPSILON * grid.abs()).clamp(1e-9, 0.25);
        let on_line = (grid - line).abs() <= tolerance;
        let target = if sign == 0.0 {
            return 0.0;
        } else if on_line {
            line + f64::from(sign.signum())
        } else if sign > 0.0 {
            grid.ceil()
        } else {
            grid.floor()
        };
        (target + f64::from(sign) * f64::from(past)) * step - value
    };
    let delta = |past: u32| craft_geom::Vec2::new(offset(point.x, direction.x, past), offset(point.y, direction.y, past));
    let next = delta(0);
    if !(next.x.is_finite() && next.y.is_finite()) {
        return None;
    }
    let held = |past: u32| app.session.pixel_grid_holds_nudge(delta(past));
    if !held(0) {
        return Some(next);
    }
    // Pixel-aligned art goes back where it was after a short move, so it takes the first gridline it can leave for.
    // That is about half a point away, or farther for art of a symbol edited at a larger size. Art that would not
    // leave for a gridline within the canvas's 16384 points takes the keyboard increment.
    let farthest = (16384.0 / step) as u32;
    let mut stays = 0;
    let mut leaves = (((0.5 - next.hypot()) / step).ceil() as u32).max(1).min(farthest);
    let mut stride = 1_u32;
    while held(leaves) {
        if leaves == farthest {
            return None;
        }
        stays = leaves;
        leaves = leaves.saturating_add(stride).min(farthest);
        stride = stride.saturating_mul(2);
    }
    // The gridline before the one found is usually too near; otherwise the first is between the two.
    let mut middle = leaves.saturating_sub(1);
    while leaves - stays > 1 {
        if held(middle) {
            stays = middle;
        } else {
            leaves = middle;
        }
        middle = stays + (leaves - stays) / 2;
    }
    Some(delta(leaves))
}

/// Whether the selection is only type, and then whether all of it is vertical.
fn selected_type_is_vertical(app: &VectorcraftApp) -> Option<bool> {
    let st = app.session.active()?;
    if !st.selection.guides.is_empty() || st.selection.objects.is_empty() {
        return None;
    }
    let mut all_vertical = true;
    for id in &st.selection.objects {
        let vectorcraft_doc::NodeKind::Text(t) = &st.doc.node(*id)?.kind else { return None };
        all_vertical &= t.vertical;
    }
    Some(all_vertical)
}

/// What a key press of `c`, fired from `source`, runs in its place when `c` has no params
/// ([`crate::shortcut_editor::key_press_target`]). `None` for a command fired from anywhere else, and for one with
/// params.
fn key_press_target(source: FireSource, c: &CommandRef) -> Option<Result<CommandRef, String>> {
    if source != FireSource::Key || !c.params.as_object().is_none_or(serde_json::Map::is_empty) {
        return None;
    }
    crate::shortcut_editor::key_press_target(&c.id)
}

/// What a shortcut without params runs when its command's menu bar item gives params
/// ([`crate::shortcut_editor::menu_target`]): what a click on that item runs.
fn menu_target(c: &CommandRef) -> Option<(String, serde_json::Value)> {
    c.params.as_object().is_none_or(serde_json::Map::is_empty).then(|| crate::shortcut_editor::menu_target(&c.id)).flatten()
}

/// What a click on the menu bar's or the canvas menu's row `c` runs ([`crate::menus::click_target`]): a "…" row with
/// params opens its dialog on them (Clean Up…). A key given to such a row runs the same
/// ([`crate::shortcut_editor::item_row_target`]). `None` for a command that neither fired.
fn clicked_row(app: &VectorcraftApp, source: FireSource, c: &CommandRef) -> Option<(String, serde_json::Value)> {
    if source == FireSource::Key {
        return crate::shortcut_editor::item_row_target(&c.id, &c.params);
    }
    if source != FireSource::Menu || c.params.as_object().is_none_or(serde_json::Map::is_empty) {
        return None;
    }
    let row = crate::menus::menu_entries(app)
        .into_iter()
        .chain(crate::menus::context_entries(app))
        .find(|e| e.command.as_deref() == Some(c.id.as_str()) && e.params == c.params)?;
    Some(crate::menus::click_target(&row.label, &c.id, &c.params))
}

/// The named panel function keys toggle the tab group even when their bindings are reassigned.
/// This function adds `toggle` and `toggleGroup` only when the command omits `toggle`.
fn shortcut_params(c: &CommandRef) -> serde_json::Value {
    let mut params = if c.params.is_null() { json!({}) } else { c.params.clone() };
    if c.id == "window.panel"
        && params.get("toggle").is_none()
        && matches!(
            params.get("panel").and_then(serde_json::Value::as_str),
            Some(
                "brushes"
                    | "color"
                    | "layers"
                    | "info"
                    | "gradient"
                    | "stroke"
                    | "attributes"
                    | "graphicStyles"
                    | "appearance"
                    | "align"
                    | "transform"
                    | "pathfinder"
                    | "transparency"
                    | "symbols"
            )
        )
    {
        params["toggle"] = json!(true);
        params["toggleGroup"] = json!(true);
    }
    params
}

#[cfg(test)]
mod dialog_tests;
#[cfg(test)]
mod tests;
