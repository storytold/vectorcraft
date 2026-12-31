//! The macOS menu bar on craft-menu's native menu: installed once, polled and run before the UI
//! each frame, and synced after it.

use craft::keymap::{Chord, CommandRef, Platform};
use craft::menu::{Gate, ItemKind, Layout, LayoutOptions, MenuBar, NativeMenu, Node, Target, desktop_layout, mac, mac_layout};
use craft::ui::runtime::commands::{FirePhase, FireSource, Fired, holder};

use crate::VectorcraftApp;
use crate::menus::model::{APP_NAME, item_title, last_press, recording_shortcut, refresh, state_key, translate_label};
use crate::menus::{command_shortcuts, item_shortcut_in, unbound};

/// The layout options every Mac layout of VectorCraft's menus uses: the app's name and its
/// translation of the labels the layout writes itself.
pub(crate) fn options() -> LayoutOptions<'static> {
    LayoutOptions::new(APP_NAME).label(&translate_label)
}

/// Install the native menu bar from the app's menus; `None` off macOS or when AppKit refuses it.
/// The model is built first so the bar exists before the first frame.
pub fn install(ctx: &egui::Context, app: &mut VectorcraftApp) -> Option<NativeMenu> {
    refresh(app, ctx);
    mac::install(ctx, &mac_layout(&stated(app), &options()).bar)
}

/// The menu layout target for an installed native menu backend.
pub(crate) fn layout_target(menu: &NativeMenu) -> Target {
    match menu.platform() {
        Platform::Mac => Target::Mac,
        _ => Target::Linux,
    }
}

/// Lay out VectorCraft's stated menus for `target` (`Target::Mac` uses the macOS application menu
/// layout; `Target::Linux` and other desktop targets use [`desktop_layout`]).
pub(crate) fn layout_for(app: &VectorcraftApp, target: Target, options: &LayoutOptions<'_>) -> Layout {
    match target {
        Target::Mac => mac_layout(&stated(app), options),
        other => desktop_layout(&stated(app), other, options),
    }
}

/// Build the initial laid-out Linux desktop menu bar for `craft::menu::linux::install`.
pub fn initial_linux_bar(ctx: &egui::Context, app: &mut VectorcraftApp) -> MenuBar {
    refresh(app, ctx);
    layout_for(app, Target::Linux, &options()).bar
}

/// Once per frame, before the UI: take what the native menu reported and run the clicks.
pub(crate) fn run(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let gate = gate(app, ctx);
    let Some(menu) = app.services.native_menu.as_mut() else { return };
    menu.set_gate(gate);
    let clicks = menu.take_clicks(ctx);
    // A menu opening reads the Scripts folder again.
    if menu.take_opened() {
        crate::scripts_menu::refresh(app, ctx);
    }
    let time = ctx.input(|i| i.time);
    for command in clicks {
        crate::shortcuts::run_fired(app, ctx, &Fired::new(command, FireSource::Menu, FirePhase::Press, time));
    }
}

/// What the native menu may run this frame. File dialogs and app dialogs that take the keyboard block menu commands.
/// A text field or the Type tool can take the keyboard. A focused document tab or button leaves it to the window.
pub(crate) fn gate(app: &VectorcraftApp, ctx: &egui::Context) -> Gate {
    Gate::default()
        .modal(app.file_dialog_open() || app.dialog_has_keys())
        .recording_shortcut(recording_shortcut(app))
        .text_editing(crate::shortcuts::text_has_keys(app, ctx))
}

/// Once per UI pass, reruns included, after the UI: bring the native menu up to date. A pass with a click away
/// from the canvas or a key a field or a dialog took reads the menus again, as that input may change
/// state the key doesn't list ([`last_press`]). The model is built again first when its rows' state
/// changed since the frame began, so a row this frame added (a recent font) is in the menus.
pub(crate) fn sync(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if app.services.native_menu.is_none() {
        return;
    }
    let press = last_press(app, ctx);
    let state = state_key(app, press);
    let keys = |chord: &_| holder(ctx, chord);
    let options = options().keys(&keys);
    // Out of the app while the layout reads it.
    let Some(mut menu) = app.services.native_menu.take() else { return };
    let target = layout_target(&menu);
    let read = || {
        refresh(app, ctx);
        layout_for(app, target, &options)
    };
    for c in menu.sync_with(&state, read) {
        log::info!("menu: {} is {} on macOS and {} in VectorCraft, which keeps it", c.shortcut.portable(), c.system, c.command.id);
    }
    app.services.native_menu = Some(menu);
}

/// The menus with each item's title, shortcut, and whether it is on and checked, as they are now: AppKit's items show
/// their own, where the in-window bar reads them from the command states. Read here and not from the model: a drag
/// released or an Escape in this frame already shows. Each item's shortcut is
/// the one the menus show for it ([`crate::menus::item_shortcut`]), else its command's chord in the keymap, the user's
/// set included, as the in-window bar's rows show it. It is also the item's key equivalent. The model's own shortcuts
/// (Window rows, Settings' first page) are read again here: the model built before the window's first keymap has none.
/// While the Type tool types, an item has no shortcut that the user gave to one of the tool's own commands: AppKit would
/// take the key for the item before the tool reads it.
fn stated(app: &VectorcraftApp) -> MenuBar {
    fn walk(app: &VectorcraftApp, lang: crate::i18n::Lang, chord: &dyn Fn(&CommandRef) -> Option<Chord>, nodes: &mut [Node]) {
        for node in nodes {
            match node {
                Node::Item(it) if unbound(&it.command.id) => it.enabled = false,
                Node::Item(it) => {
                    let (id, params) = (it.command.id.as_str(), &it.command.params);
                    it.shortcut = item_shortcut_in(chord, id, params).or_else(|| chord(&it.command));
                    if let Some((enabled, checked)) = crate::menus::shown_state(app, id, params) {
                        it.enabled = enabled;
                        if let Some(on) = checked {
                            it.kind = if matches!(it.kind, ItemKind::Radio(_)) { ItemKind::Radio(on) } else { ItemKind::Check(on) };
                        }
                    }
                    let title = item_title(app, lang, id, params, &it.label);
                    if title != it.label {
                        it.english.get_or_insert_with(|| it.label.clone());
                        it.label = title;
                    }
                }
                Node::Submenu { children, .. } => walk(app, lang, chord, children),
                _ => {}
            }
        }
    }
    let mut bar = app.menus.bar.clone();
    let lang = crate::i18n::current();
    let shortcuts = command_shortcuts(app);
    let platform = crate::keymap::platform();
    let typing = if crate::type_editing::keeps_own_keys(app) { crate::type_editing::own_keys(&app.shortcut_overrides) } else { Default::default() };
    // The menu bar would take both presses of a double press, so its item gives up the chord too. The keymap then runs the
    // item's command on the first press and the tool's on the second.
    let typed: Vec<Chord> = typing.iter().filter_map(|trigger| trigger.chord()).collect();
    let chord = |command: &CommandRef| shortcuts(command).filter(|chord| !typed.contains(&chord.effective(platform)));
    for menu in &mut bar.menus {
        walk(app, lang, &chord, &mut menu.children);
    }
    bar
}
