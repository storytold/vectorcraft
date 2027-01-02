//! The macOS menu bar on craft-menu's native menu: installed once, polled and run before the UI
//! each frame, and synced after it.

use craft::keymap::{Chord, CommandRef};
use craft::menu::{Gate, ItemKind, LayoutOptions, MenuBar, NativeMenu, Node, mac, mac_layout};
use craft::ui::runtime::commands::{FirePhase, FireSource, Fired, holder};

use crate::VectorcraftApp;
use crate::menus::model::{APP_NAME, Checks, item_title, last_press, recording_shortcut, refreshed_checks, state_key, translate_label};
use crate::menus::state::shown_state_with;
use crate::menus::{command_shortcuts, item_shortcut_in, unbound};

/// The layout options every Mac layout of VectorCraft's menus uses: the app's name and its
/// translation of the labels the layout writes itself.
pub(crate) fn options() -> LayoutOptions<'static> {
    LayoutOptions::new(APP_NAME).label(&translate_label)
}

/// Install the native menu bar from the app's menus; `None` off macOS or when AppKit refuses it.
/// The model is built first so the bar exists before the first frame.
pub fn install(ctx: &egui::Context, app: &mut VectorcraftApp) -> Option<NativeMenu> {
    mac::install(ctx, &mac_layout(&read(app, ctx), &options()).bar)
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
    let build = || mac_layout(&read(app, ctx), &options);
    for c in menu.sync_with(&state, build) {
        log::info!("menu: {} is {} on macOS and {} in VectorCraft, which keeps it", c.shortcut.portable(), c.system, c.command.id);
    }
    app.services.native_menu = Some(menu);
}

/// The model brought up to date, and [`stated`] with the answers of its last rebuild that still hold ([`refreshed_checks`]).
fn read(app: &mut VectorcraftApp, ctx: &egui::Context) -> MenuBar {
    let mut checks = refreshed_checks(app, ctx);
    stated(app, &mut checks)
}

/// The menus with each item's title, shortcut, and whether it is on and checked, as they are now: AppKit's items show
/// their own, where the in-window bar reads them from the command states. Read here and not from the model: a drag
/// released or an Escape in this frame already shows. Each item's shortcut is
/// the one the menus show for it ([`crate::menus::item_shortcut`]), else its command's chord in the keymap, the user's
/// set included, as the in-window bar's rows show it. It is also the item's key equivalent. The model's own shortcuts
/// (Window rows, Settings' first page) are read again here: the model built before the window's first keymap has none.
/// While the Type tool types, an item has no shortcut that the user gave to one of the tool's own commands: AppKit would
/// take the key for the item before the tool reads it. Whether an item is on comes from `checks` when it has the answer
/// for the item's command ([`refreshed_checks`]), and everything else is read from the app.
fn stated(app: &VectorcraftApp, checks: &mut Checks) -> MenuBar {
    fn walk(app: &VectorcraftApp, lang: crate::i18n::Lang, chord: &dyn Fn(&CommandRef) -> Option<Chord>, checks: &mut Checks, nodes: &mut [Node]) {
        for node in nodes {
            match node {
                Node::Item(it) if unbound(&it.command.id) => it.enabled = false,
                Node::Item(it) => {
                    let (id, params) = (it.command.id.as_str(), &it.command.params);
                    it.shortcut = item_shortcut_in(chord, id, params).or_else(|| chord(&it.command));
                    if let Some((enabled, checked)) = shown_state_with(app, id, params, &mut |id| checks.why_off(app, id)) {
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
                Node::Submenu { children, .. } => walk(app, lang, chord, checks, children),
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
        walk(app, lang, &chord, checks, &mut menu.children);
    }
    bar
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Runs a menu check while the shared catalogs and proof switches stay stable.
    fn with_steady_menus<T>(mut run: impl FnMut() -> T) -> T {
        let fonts = vectorcraft_text::FontDb::global();
        let _steady = (vectorcraft_text::test_fonts::steady_fonts(fonts), vectorcraft_plugins::steady::steady_plugins());
        let generations = || {
            let proof = vectorcraft_render::proof::view();
            (
                crate::i18n::current(),
                crate::menus::plugin_revision(),
                fonts.generation(),
                fonts.installed_fonts_ready(),
                crate::scripts_menu::revision(),
                crate::dialogs::proof_setup::saved_revision(),
                proof.proof_colors,
                proof.overprint,
                proof.setup.target,
            )
        };
        (0..20)
            .find_map(|_| {
                let before = generations();
                let out = run();
                (generations() == before).then_some(out)
            })
            .unwrap_or_else(|| panic!("shared menu inputs kept changing"))
    }

    /// The system menus read the answers that the model's rebuild got: a selection of many objects is not checked again
    /// for them, and the items show it.
    #[test]
    fn the_system_menus_ask_no_command_that_the_model_asked() {
        let (selected, asked, empty, asked_again) = with_steady_menus(|| {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            let ctx = crate::testing::ui_context();
            read(&mut app, &ctx);
            for x in [0, 20] {
                app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap();
            }
            app.run("select.all", json!({})).unwrap();
            crate::menus::state::WHY_OFF_ASKED.with_borrow_mut(Vec::clear);
            let selected = read(&mut app, &ctx);
            let asked = crate::menus::state::WHY_OFF_ASKED.take();
            // The frame's start rebuilds the model, then the system menus read it at the frame's end.
            app.run("select.none", json!({})).unwrap();
            crate::menus::model::refresh(&mut app, &ctx);
            crate::menus::state::WHY_OFF_ASKED.with_borrow_mut(Vec::clear);
            let empty = read(&mut app, &ctx);
            (selected, asked, empty, crate::menus::state::WHY_OFF_ASKED.take())
        });
        for id in ["ui.expandDialog", "object.group", "object.envelope.release"] {
            assert_eq!(asked.iter().filter(|a| *a == id).count(), 1, "{id}");
        }
        let can_group = |bar: &MenuBar| bar.items().into_iter().any(|it| it.command.id == "object.group" && it.enabled);
        assert!(can_group(&selected), "the selected rectangles can be grouped");
        assert!(!asked_again.iter().any(|id| id == "object.group"), "asked again");
        assert!(!can_group(&empty), "nothing is selected to group");
    }

    /// A preview keeps the model, which was built from the document before it: the menus ask about the previewed objects.
    #[test]
    fn a_menu_read_after_a_preview_asks_about_the_objects_again() {
        let (asked, rebuilds) = with_steady_menus(|| {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
            let ctx = crate::testing::ui_context();
            app.session.begin_interaction("Move").unwrap();
            crate::menus::model::refresh(&mut app, &ctx);
            let rebuilds = app.menus.rebuilds;
            app.session.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
            crate::menus::state::WHY_OFF_ASKED.with_borrow_mut(Vec::clear);
            read(&mut app, &ctx);
            (crate::menus::state::WHY_OFF_ASKED.take(), app.menus.rebuilds - rebuilds)
        });
        assert_eq!(rebuilds, 0, "the model is as it was before the preview");
        assert_eq!(asked.iter().filter(|a| *a == "object.group").count(), 1);
    }

    /// Save dims when the menus are read after a save that completed since the frame rebuilt the menu model.
    #[test]
    fn a_menu_read_after_a_save_asks_save_again() {
        let bar = with_steady_menus(|| {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
            app.run("file.new", json!({})).unwrap();
            app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
            app.session.doc_mut().unwrap().path = Some("saved.vectorcraft".into());
            let ctx = crate::testing::ui_context();
            assert!(crate::menus::state::enabled(&app, "file.save"));
            crate::menus::model::refresh(&mut app, &ctx);
            app.session.doc_mut().unwrap().mark_saved();
            read(&mut app, &ctx)
        });
        let items = bar.items();
        let save = items.iter().find(|it| it.command.id == "file.save").unwrap();
        assert!(!save.enabled, "Save dims after the document is saved");
    }
}
