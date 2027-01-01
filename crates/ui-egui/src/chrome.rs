//! Window chrome: application bar (menus), Control bar, document tabs, status bar.

use std::borrow::Cow;
use std::cell::RefCell;

use craft::behavior::IconId;
use craft::menu::MenuBarUi;
use craft::theme::ControlSize;
use craft::ui::buttons::{Button, IconButton, ToggleButton};
use craft::ui::contract::{Bind, BodyCx, Gap, Props, Show, ShowContainer};
use craft::ui::display::Picture;
use craft::ui::layout_components::Row;
use craft::ui::patterns::whats_new::WhatsNewButton;
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::windows::{WindowAction, WindowHost};
use craft::ui::shell::{Frame, MacInset, Title, TitleBar};
use craft::ui::style::{GlyphRole, SurfaceKind, Variant};
use egui::Ui;
use serde_json::json;

use crate::state::{ROTATE_VIEW_ANGLES, zoom_label};
use crate::{VectorcraftApp, brand, menus};

mod control_bar;
mod document_bar;
mod hints;
pub(crate) mod status_bar;
mod tabs;

pub use control_bar::{
    AnchorControls, CONTROL_BAR_EDGES, CONTROL_BAR_GROUPS, anchor_buttons, anchor_controls, control_bar, control_bar_placement, read_hidden_groups,
};
pub(crate) use control_bar::{
    BarOpener, BarPopovers, close_hidden_bar_popovers, control_bar_place, control_version, group_on, keep_control_bar_place, note_popover_opener,
    preference_switch, rank, with_shortcut,
};
pub use document_bar::{DOCUMENT_BAR_SLOT, document_bar};
pub(crate) use document_bar::{document_bar_version, document_bar_visible};
#[cfg(test)]
pub(crate) use hints::bar_segments;
#[cfg(test)]
use hints::hint_segments;
pub use hints::{HINT_SLOT, hint_bar, hint_strings};
pub(crate) use hints::{hint_version, tool_hint};
pub use status_bar::{StatusBarShow, deserialize_status_bar_show, set_status_bar_show, status_bar, status_readouts};
pub(crate) use status_bar::{agent_files_bar, note_status_before_work, status_message, status_version};
#[cfg(test)]
use status_bar::{color_profile_name, date_time_label};
#[cfg(test)]
use tabs::tab_title;
pub(crate) use tabs::{TabClose, TabCommand, canvas_bars, document_window_title, drop_unshown_dim, show_document, window_tab};
pub use tabs::{doc_tabs, isolation_bar, step_document};

/// The application bar's height, in points (compact).
pub const APP_BAR_HEIGHT: f32 = 32.0;

/// Context menu on empty space of a bottom bar (Document Bar, Help Bar) with a single
/// hide item. Secondary releases over any rect in `occupied` leave the menu closed; keyboard
/// context requests on the bar still open it. Returns `true` when the hide item was chosen.
pub(crate) fn bar_hide_menu(
    ui: &mut Ui,
    bar_response: &egui::Response,
    menu_label: &'static str,
    item_label: &'static str,
    occupied: &[egui::Rect],
) -> bool {
    use craft::ui::menu::MenuItem;

    bar_menu(ui, bar_response, menu_label, occupied, |ui| MenuItem::new(item_label).show(ui).ran) == Some(true)
}

/// The context menu of [`bar_hide_menu`] with the items `rows` shows. Returns what `rows` returned while the menu is
/// open.
fn bar_menu<R>(
    ui: &mut Ui,
    bar_response: &egui::Response,
    menu_label: &'static str,
    occupied: &[egui::Rect],
    mut rows: impl FnMut(&mut Ui) -> R,
) -> Option<R> {
    use craft::ui::contract::overlay::Opener;
    use craft::ui::menu::Menu;

    let on_member = Opener::context_release_at(bar_response).is_some_and(|pos| occupied.iter().any(|r| r.contains(pos)));
    if on_member {
        return None;
    }
    Menu::context(menu_label, bar_response).show(ui, |ui, _| rows(ui)).inner
}

/// Runs `command` to hide a bottom bar and posts an info toast telling the user where to show it again.
pub(crate) fn hide_bar(app: &mut VectorcraftApp, command: &'static str, toast_message: &'static str) {
    use vectorcraft_engine::cmd::toast::{Level, Toast};

    menus::invoke(app, command, json!({}));
    app.session.toast(Toast::new(toast_message, Level::Info));
}

/// The command the search button runs and shows the chord of.
const PALETTE: &str = "help.commandPalette";

/// A control of the bar's trailing group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Trailing {
    /// The Safe Mode label, shown only in Safe Mode.
    Safe,
    /// The community button.
    Discord,
    /// The search icon that opens the command palette.
    Search,
    /// The bell that opens What's New, with a dot while it has unread entries.
    WhatsNew,
    /// The workspace switcher.
    Switcher,
}

impl Trailing {
    /// The controls in the order they are drawn.
    const SHOWN: [Trailing; 5] = [Trailing::Discord, Trailing::Search, Trailing::WhatsNew, Trailing::Safe, Trailing::Switcher];

    /// The rank the bar gives it up in, lowest first: Discord, then What's New, then the search. Each is also in a menu,
    /// so a hidden one goes nowhere. Safe Mode and the switcher always show.
    fn rank(self) -> Option<u8> {
        match self {
            Trailing::Discord => Some(1),
            Trailing::WhatsNew => Some(2),
            Trailing::Search => Some(3),
            Trailing::Safe | Trailing::Switcher => None,
        }
    }

    /// Shows the control.
    fn show(self, app: &mut VectorcraftApp, ui: &mut Ui) {
        match self {
            Trailing::Safe => {
                let tip = menus::name_with_keys(app, tl!("Safe Mode…"), "help.safeMode");
                let shown = Button::new(tl!("Safe Mode")).variant(Variant::GHOST).tooltip(tip).show(ui);
                if shown.clicks > 0 {
                    app.run("help.safeMode", json!({})).ok();
                }
            }
            Trailing::Discord => crate::community::discord_button(app, ui),
            // Named as production's search, not after the command's menu row.
            Trailing::Search => {
                IconButton::command(IconId::new("search"), PALETTE).label(tl!("Search commands")).show(ui);
            }
            Trailing::WhatsNew => WhatsNewButton::new(crate::whats_new::listed(app)).show(ui),
            // PLAN: assumed `crate::workspaces::switcher(app: &mut VectorcraftApp, ui: &mut Ui)` (chrome-w14's `WorkspaceSwitcher`).
            Trailing::Switcher => crate::workspaces::switcher(app, ui),
        }
    }
}

/// The start of the bar in every window frame: the brand mark, the ArtCraft mark, Home and the menus.
fn leading(ui: &mut Ui, app: &mut VectorcraftApp) {
    Picture::sized(tl!("VectorCraft"), brand::BRAND_KEY, brand::image_at).show(ui);
    // A `Picture` takes no click, so the mark is the icon of a button.
    let about = tl!("About VectorCraft");
    let mark = IconButton::new(IconSpec::glyph(&brand::ARTCRAFT_MARK)).label(about).tooltip(about).glyphs(GlyphRole::ToolRail).show(ui);
    if mark.clicks > 0 {
        app.run("help.about", json!({})).ok();
    }
    let mut home = menus::home_showing(app);
    let before = home;
    // The title bar's Home has no rule after it, as an options bar's `BarHome` does. It is a small control: its square
    // and glyph take the small sizes (`size.control.sm`, `size.icon.glyph_sm`).
    ToggleButton::new(tl!("Home"), Bind::bound(&mut home)).icon(IconSpec::svg(IconId::new("home"))).icon_only().size(ControlSize::Sm).show(ui);
    // A second click returns to the active document, or to the desktop while the Application Frame is off; in a window
    // with no document open the Home screen stays.
    if home && !before {
        app.run("app.home", json!({})).ok();
    } else if !home && before && (app.session.active().is_some() || crate::application_frame::see_through(app)) {
        app.ui.home = None;
    }
    // With the macOS menu bar the menus are at the top of the screen instead. General › Alt Key Selects the Menu Bar
    // decides whether a lone Alt and Alt with a letter reach this bar; F10 and clicks reach it either way.
    let alt_keys = app.session.prefs.alt_selects_menu_bar;
    if app.services.native_menu.is_none() && MenuBarUi::new(&app.menus.laid).alt_keys(alt_keys).show(ui).opened {
        // A menu opened: File › Scripts lists the Scripts folder as it is now.
        crate::scripts_menu::refresh(app, ui.ctx());
    }
}

/// The end of the bar: each ranked control in a row of its own, which the fitted title bar gives up whole, lowest rank
/// first, before the menus narrow. The controls are `space.gap.item` apart, the gap between neighboring controls in a
/// bar.
fn trailing(ui: &mut Ui, app: &mut VectorcraftApp) {
    let safe = vectorcraft_plugins::safe_mode::active();
    Row::new().gap(Gap::Item).show(ui, |ui, _| {
        for t in Trailing::SHOWN.into_iter().filter(|t| safe || *t != Trailing::Safe) {
            match t.rank() {
                Some(rank) => {
                    Row::new().fit_rank(rank).show(ui, |ui, _| t.show(app, ui));
                }
                None => t.show(app, ui),
            }
        }
    });
}

fn caption_title() -> &'static str {
    if crate::os_window::stable_services_allowed() { tl!("VectorCraft") } else { crate::os_window::name() }
}

/// The raw title-bar values beyond the shell's layout and routed command state.
pub(crate) fn title_version(app: &VectorcraftApp, ctx: &egui::Context) -> Option<u64> {
    let native_menu = app.services.native_menu.is_some();
    let (alt, menu_key) = ctx.input(|input| (input.modifiers.alt, input.key_pressed(egui::Key::F10)));
    let alt_id = egui::Id::unique(("title-bar-alt", ctx.viewport_id()));
    let was_alt = ctx.data_mut(|data| {
        let was_alt = data.get_temp::<bool>(alt_id).unwrap_or(false);
        data.insert_temp(alt_id, alt);
        was_alt
    });
    // Alt and F10 can reach the menu from outside the title bar. Keep the same widget IDs
    // when the key is pressed and released.
    let menu_pass = (!native_menu && (alt || was_alt || menu_key)).then(|| ctx.cumulative_pass_nr());
    let host = WindowHost::of(ctx);
    let shell = host.shell();
    let set = &app.ui.workspaces.set;
    let listed = set.listed().into_iter().map(|w| (w.id.clone(), w.title().to_owned(), set.edited.contains_key(&w.id))).collect::<Vec<_>>();
    Some(crate::dock::inputs::generation(
        ctx,
        "title-slot",
        (
            (host.frame(), app.titlebar_inset, shell.window.state, shell.double_click),
            native_menu,
            menus::home_showing(app),
            app.session.prefs.alt_selects_menu_bar,
            vectorcraft_plugins::safe_mode::active(),
            app.menus.laid.revision(),
            craft::ui::runtime::commands::keymap_generation(ctx),
            caption_title(),
            set.current.clone(),
            listed,
            menu_pass,
        ),
    ))
}

/// macOS: the main window's frame with the room its window buttons take once they are centered on the app bar
/// ([`VectorcraftApp::titlebar_inset`]). `None` for a frame without them and while they stand where the OS puts them.
fn centered_buttons_frame(app: &VectorcraftApp, ctx: &egui::Context) -> Option<Frame> {
    match WindowHost::of(ctx).frame() {
        Frame::Inset(inset) if app.titlebar_inset > 0.0 => Some(Frame::Inset(MacInset { leading: app.titlebar_inset, ..inset })),
        _ => None,
    }
}

/// The application bar, the body of the shell's title bar: brand mark, ArtCraft mark, Home and menus, then Discord,
/// the search, What's New and the workspace switcher at the end. The title bar draws
/// the caption buttons and drags the window; it shows the title only while the menus are in the macOS
/// menu bar, where the bar has the room the menus leave.
pub fn app_bar(ui: &mut Ui, _cx: &mut BodyCx<'_>, app: &mut VectorcraftApp) {
    let titled = app.services.native_menu.is_some();
    let mut bar = TitleBar::new().surface(SurfaceKind::Background);
    if let Some(frame) = centered_buttons_frame(app, ui.ctx()) {
        bar = bar.frame(frame);
    }
    let app = RefCell::new(app);
    // Both closures need the app; the bar runs them one after the other.
    let start = |ui: &mut Ui, _: &mut BodyCx<'_>| leading(ui, &mut app.borrow_mut());
    let end = |ui: &mut Ui, _: &mut BodyCx<'_>| trailing(ui, &mut app.borrow_mut());
    // A nightly's window and Dock entry carry its own name, so they never read as the stable app's.
    let title = caption_title();
    let out = if titled { bar.show_titled(ui, Title::new(title), start, end) } else { bar.show_fitted(ui, start, end) };
    // The title bar reports a caption Close click in its output and never acts on it. The window host sends the close,
    // and a close of the main window goes through the app's close guard, so the unsaved-changes prompt runs as it does
    // for an OS close.
    if out.close_requested {
        close_window(ui);
    }
}

/// The title bar with the title and the caption buttons alone, for a window whose content does not draw
/// ([`crate::caught`]).
pub(crate) fn plain_bar(ui: &mut Ui) {
    let bar = TitleBar::new().surface(SurfaceKind::Background).show_titled(ui, Title::new(caption_title()), |_, _| {}, |_, _| {});
    if bar.close_requested {
        close_window(ui);
    }
}

/// Asks the window host to close the window `ui` is in.
fn close_window(ui: &Ui) {
    let ctx = ui.ctx().clone();
    WindowHost::of(&ctx).act(ctx.viewport_id(), WindowAction::Close);
}

/// The OS window title: the active document's name suffixed with the app name (a `*` prefix
/// marks unsaved changes, like the `*` in the document tabs), or just the app name with no
/// document open; in Safe Mode, followed by "(Safe Mode)". The app name is the build's own
/// ([`crate::os_window::name`]): a nightly's window is not the stable app's.
pub fn window_title(app: &VectorcraftApp) -> String {
    window_title_named(app, crate::os_window::name())
}

/// [`window_title`] with the app name given, so both channels' titles can be read in one build.
fn window_title_named(app: &VectorcraftApp, app_name: &str) -> String {
    let title = app
        .session
        .active()
        .map(|d| format!("{}{} \u{2014} {app_name}", if d.is_dirty() { "*" } else { "" }, d.title()))
        .unwrap_or_else(|| app_name.to_string());
    if vectorcraft_plugins::safe_mode::active() { format!("{title} ({})", tl!("Safe Mode")) } else { title }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod slot_tests {
    use craft::ui::runtime::env::WindowKey;
    use craft::ui::shell::{AppShell, Slot};

    use serde_json::json;

    use super::{
        HINT_SLOT, StatusBarShow, app_bar, control_bar, control_version, hint_bar, hint_version, status_bar, status_readouts, status_version,
        title_version,
    };
    use crate::tests::panel_harness::Panel;
    use crate::{VectorcraftApp, menus};

    fn draw(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        AppShell::new(WindowKey::main())
            .title_bar_if(true, |app| title_version(app, &ctx), app_bar)
            .options_bar(true, |app| control_version(app, &ctx), |ui, _, app| control_bar(app, ui))
            .status(true, |app| status_version(app, &ctx), |ui, _, app| status_bar(app, ui))
            .bottom(Slot::new(HINT_SLOT), |app| hint_version(app, &ctx), |ui, _, app| hint_bar(app, ui))
            .body(|_, _, _| {})
            .show(ui, app);
        status_readouts(app, ui);
    }

    /// With Underline Labels That Open a Panel off, the labels of the Control bar that open a panel are underlined only
    /// under the pointer and with the keyboard focus, and with high contrast always. The next frame after a change of the
    /// setting shows it, also in a replayed bar, and the labels stay where they are.
    #[test]
    fn control_bar_labels_are_underlined_only_under_the_pointer_with_the_setting_off() {
        use craft::ui::testing::{MemoRun, last_pass_memo_runs};

        let _steady = crate::testing::steady_inputs();
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(2400.0, 500.0));
        // The bar of an empty selection is replayed. That of a selected shape runs in every frame.
        let labels = ["Stroke:", "Opacity:", "Style:", "Transform"];
        for (labels, replayed) in [(&labels[..2], true), (&labels[..], false)] {
            if !replayed {
                panel.app().run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
            }
            let set = |panel: &Panel, key: &str, value: serde_json::Value| {
                panel.app().run("prefs.set", json!({"key": key, "value": value})).unwrap();
            };
            // Each call draws one frame.
            let lines = |panel: &mut Panel| -> Vec<Vec<bool>> {
                let shapes = panel.clipped_shapes();
                labels.iter().map(|label| crate::testing::labels::underlined(&shapes, label)).collect()
            };
            let places = |panel: &Panel| -> Vec<Vec<egui::Rect>> { labels.iter().map(|label| panel.painted(label)).collect() };
            let all = |lined: bool| vec![vec![lined]; labels.len()];

            (0..12).for_each(|_| panel.frame());
            let settled = (0..256).any(|_| {
                panel.frame();
                !panel.next_frame_asked()
            });
            assert!(settled, "{labels:?}: the shell settles");
            panel.frame();
            assert_eq!(control_version(&panel.app(), panel.ctx()).is_some(), replayed, "{labels:?}");
            if replayed {
                let runs = last_pass_memo_runs(panel.ctx()).into_iter().filter(|(name, _, _)| name.contains("::app_shell::SlotView<"));
                let replays: Vec<bool> = runs.map(|(_, _, run)| matches!(run, MemoRun::Replayed)).collect();
                assert_eq!(replays, [true; 4], "an idle frame replays the bar and the other slots");
            }
            assert_eq!(lines(&mut panel), all(true), "the labels are underlined by default");
            let before = places(&panel);
            set(&panel, "underlinePanelLabels", json!(false));
            assert_eq!(lines(&mut panel), all(false), "off, no label has a line at rest");
            for (at, label) in labels.iter().enumerate() {
                let over = panel.painted(label)[0].center();
                panel.frame_with(vec![egui::Event::PointerMoved(over)]);
                let mut one = all(false);
                one[at] = vec![true];
                assert_eq!(lines(&mut panel), one, "{label} has its line under the pointer");
                assert_eq!(places(&panel), before, "the labels stay where they are while hovering over {label}");
            }
            panel.frame_with(vec![egui::Event::PointerGone]);
            assert_eq!(lines(&mut panel), all(false), "the line goes with the pointer");
            assert_eq!(places(&panel), before, "the labels stay where they are");
            if !replayed {
                let link = craft::ui::contract::Role::LINK;
                panel.focus_role("Style:", link);
                assert!(panel.focused_role("Style:", link), "Style: has the keyboard focus");
                for _ in 0..64 {
                    panel.key(egui::Key::ArrowRight, egui::Modifiers::NONE);
                    if panel.focused_role("Transform", link) {
                        break;
                    }
                }
                assert!(panel.focused_role("Transform", link), "the arrow keys reach Transform from Style:");
                let focused = [vec![false], vec![false], vec![false], vec![true]];
                assert_eq!(lines(&mut panel), focused, "the label with the keyboard focus has its line");
            }
            set(&panel, "uiContrast", json!("high"));
            assert_eq!(lines(&mut panel), all(true), "with high contrast the labels keep their line");
            set(&panel, "uiContrast", json!("standard"));
            set(&panel, "underlinePanelLabels", json!(true));
            assert_eq!(lines(&mut panel), all(true), "on, the lines are back");
        }
    }

    #[test]
    fn versioned_shell_slots_route_home_options_and_status_controls() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.select_tool("circle");
        app.session.set_tool_option("roundSizes", &json!(false));
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(1600.0, 500.0));
        for _ in 0..8 {
            panel.frame();
        }
        assert!(!menus::home_showing(&panel.app()));
        panel.click("Home");
        assert!(menus::home_showing(&panel.app()));
        // Home opens the screen; the registered document-navigation command returns to the drawing.
        panel.app().run("window.nextDocument", json!({})).unwrap();
        panel.frame();
        assert!(!menus::home_showing(&panel.app()));

        panel.click("Round Sizes");
        assert_eq!(panel.app().session.tool_options()["roundSizes"], json!(true));
        panel.click("Show");
        panel.click("Number of Undos");
        assert_eq!(panel.app().ui.status_bar_show, StatusBarShow::Undos);
        panel.frame();
        assert!(panel.texts().iter().any(|(text, _)| text.starts_with("Undos:")));
    }

    /// The ArtCraft mark is drawn square, unrotated and untinted inside its button, from a texture with one texel for
    /// each pixel it covers. A new density and a new theme each give it a new texture: the blue mark on the dark bar,
    /// the black one on the light gray bar.
    #[test]
    fn the_artcraft_mark_follows_the_density_and_the_theme() {
        let mut panel = Panel::new(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()), draw);
        panel.room(egui::vec2(1600.0, 500.0));
        panel.app().session.prefs.ui_brightness = "dark".into();
        panel.frame();
        for (brightness, per_point, blue) in [("dark", 2.0_f32, true), ("mediumLight", 2.0, false), ("mediumLight", 1.0, false)] {
            panel.app().session.prefs.ui_brightness = brightness.into();
            let (shapes, uploads) = panel.paint_at(per_point);
            let button = panel.rect("About VectorCraft");
            let mesh = shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() && button.contains_rect(mesh.calc_bounds()) => {
                        Some(mesh)
                    }
                    _ => None,
                })
                .expect("the button shows a picture");
            assert!(!mesh.vertices.is_empty(), "the picture has corners");
            assert!(mesh.vertices.iter().all(|v| v.color == egui::Color32::WHITE), "the mark is tinted");
            let place = mesh.calc_bounds();
            assert!((place.width() - place.height()).abs() < 0.01, "the mark is stretched: {place:?}");
            let upright = |v: &egui::epaint::Vertex| (v.pos - place.min - v.uv.to_vec2() * place.size()).length() < 0.01;
            assert!(mesh.vertices.iter().all(upright), "the mark is turned or cropped: {:?}", mesh.vertices);
            let (_, delta) = uploads.iter().find(|(id, _)| *id == mesh.texture_id).expect("the change uploads a new texture");
            let egui::ImageData::Color(image) = &delta.image;
            assert_eq!(image.width(), (place.width() * per_point).round() as usize, "one texel for each pixel");
            let solid = image.pixels.iter().find(|p| p.a() == 255).expect("the mark has solid pixels");
            assert_eq!(solid.b() > 128, blue, "the {brightness} bar shows the mark in {solid:?}");
        }
    }

    enum SlotChange {
        Initial,
        Home,
        RoundSizes,
        Undos,
        Selection,
    }

    fn change_slot(app: &mut VectorcraftApp, change: SlotChange) {
        match change {
            SlotChange::Initial => {}
            SlotChange::Home => {
                app.run("app.home", json!({})).unwrap();
            }
            SlotChange::RoundSizes => {
                app.session.set_tool_option("roundSizes", &json!(true));
                assert_eq!(app.session.tool_options()["roundSizes"], json!(true));
            }
            SlotChange::Undos => {
                app.run("view.statusBarShow", json!({"show": "undos"})).unwrap();
            }
            SlotChange::Selection => {
                app.select_tool("selection");
            }
        }
    }

    /// Each preference of the Selection Options menu, and the Tool Icons style of its button, changes the Control slot's
    /// version, so the bar is drawn again.
    #[test]
    fn the_control_slot_reads_the_selection_options() {
        let _steady = crate::testing::steady_inputs();
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.select_tool("selection");
        let mut panel = Panel::new(app, draw);
        panel.frame();
        let version = |panel: &Panel| control_version(&panel.app(), panel.ctx()).expect("the Selection tool's bar has a version");
        for (key, value) in [
            ("marqueeSelection", json!("enclosed")),
            ("objectSelectionByPathOnly", json!(true)),
            ("typeSelectionByPathOnly", json!(true)),
            ("selectInsideUnfilledShapes", json!(true)),
            ("selectBlendsAndEnvelopesByArt", json!(true)),
            ("doubleClickToIsolate", json!(false)),
            ("uiToolIcons", json!("current")),
        ] {
            let before = version(&panel);
            assert_eq!(version(&panel), before, "nothing changed before {key}");
            panel.app().run("prefs.set", json!({"key": key, "value": value})).unwrap();
            assert_ne!(version(&panel), before, "{key}");
        }
    }

    /// The interface language changes the Control slot's version, with a document open and with none, so the bar's
    /// labels are drawn again.
    #[test]
    fn the_control_slot_reads_the_interface_language() {
        use crate::i18n::{Lang, LangExt as _, in_language};

        let _steady = crate::testing::steady_inputs();
        let german = Lang::from_code("de").expect("German is bundled");
        for document in [false, true] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            if document {
                app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            }
            app.select_tool("selection");
            let mut panel = Panel::new(app, draw);
            panel.frame();
            let version = |lang| in_language(lang, || control_version(&panel.app(), panel.ctx()).expect("the bar has a version"));
            let english = version(Lang::EN);
            assert_eq!(version(Lang::EN), english, "document open: {document}, nothing changed");
            assert_ne!(version(german), english, "document open: {document}");
        }
    }

    /// The lines along the edges of the title bar, the Control bar, the Help bar and the status bar meet no button of the
    /// bars, and the status bar's snapping buttons stand on the line of its other buttons.
    #[test]
    fn the_lines_along_the_bars_meet_no_button() {
        const WIDTH: f32 = 1600.0;
        for contrast in ["standard", "high"] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            app.session.prefs.ui_contrast = contrast.into();
            let mut panel = Panel::new(app, draw);
            panel.room(egui::vec2(WIDTH, 500.0));
            for per_point in [1.0, 1.5, 2.0] {
                for _ in 0..8 {
                    panel.paint_at(per_point);
                }
                let mut lines: Vec<egui::Rect> = panel
                    .clipped_shapes()
                    .iter()
                    .filter(|(_, shape)| matches!(shape, egui::Shape::LineSegment { .. }))
                    .map(|(clip, shape)| shape.visual_bounding_rect().intersect(*clip))
                    .filter(|line| line.width() >= WIDTH && line.height() > 0.0 && line.height() < 2.0)
                    .collect();
                lines.sort_by(|a, b| a.top().total_cmp(&b.top()));
                let [title, control, help, status] = lines[..] else {
                    panic!("{contrast} contrast at {per_point}: each bar shows one line along it: {lines:?}")
                };
                let (home, menu, show) = (panel.rect("Home"), panel.rect("Panel menu"), panel.rect("Show"));
                let in_order = [home.center().y, title.top(), menu.center().y, control.top(), help.top(), status.top(), show.center().y];
                assert!(
                    in_order.is_sorted_by(|a, b| a < b),
                    "{contrast} contrast at {per_point}: each line stands at the edge of its bar: {in_order:?}"
                );
                let snapping = ["Smart Guides", "Smart Guides Options", "Snap to Point", "Snap to Grid", "Snapping"];
                for name in ["Home", "Panel menu", "Show"].into_iter().chain(snapping) {
                    for button in panel.rects(name) {
                        for line in &lines {
                            assert!(
                                button.bottom() <= line.top() || button.top() >= line.bottom(),
                                "{contrast} contrast at {per_point}: the line {line:?} covers a part of {name} at {button:?}"
                            );
                        }
                    }
                }
                for name in snapping {
                    // The Control bar has a control of the same name; the status bar is the lowest one.
                    let line = panel.rects(name).iter().map(|button| button.center().y).fold(f32::MIN, f32::max);
                    assert!((show.center().y - line).abs() < 0.5, "{contrast} contrast at {per_point}: {show:?} and {name} at {line}");
                }
            }
        }
    }

    /// Unchanged shell slots replay, and their actual pixels match fresh callbacks in the same scope.
    #[test]
    fn versioned_shell_slots_preserve_pixels_and_refresh_visible_settings() {
        use std::collections::HashSet;

        use craft::ui::testing::{MemoRun, audit_replays, last_pass_memo_runs};
        use egui_kittest::TestRenderer as _;

        struct Audit(egui::Context);
        impl Drop for Audit {
            fn drop(&mut self) {
                audit_replays(&self.0, false);
            }
        }

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let _steady = crate::testing::steady_inputs();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.select_tool("circle");
        app.session.set_tool_option("roundSizes", &json!(false));
        let mut panel = Panel::recording(app, draw);
        panel.room(egui::vec2(1600.0, 500.0));
        let mut renderer = egui_kittest::wgpu::WgpuTestRenderer::new();
        let mut previous = None;
        for (step, change) in
            [SlotChange::Initial, SlotChange::Home, SlotChange::RoundSizes, SlotChange::Undos, SlotChange::Selection].into_iter().enumerate()
        {
            let versions = |panel: &Panel| {
                let app = panel.app();
                [
                    title_version(&app, panel.ctx()),
                    control_version(&app, panel.ctx()),
                    status_version(&app, panel.ctx()),
                    hint_version(&app, panel.ctx()),
                ]
            };
            let before = versions(&panel);
            change_slot(&mut panel.app(), change);
            let after = versions(&panel);
            assert_eq!(after.into_iter().flatten().count(), 4, "the ordinary fixture versions all four slots");
            if step != 0 {
                assert_ne!(before[step - 1], after[step - 1], "the visible setting changes its slot version");
                panel.frame();
                let updated: Vec<_> =
                    last_pass_memo_runs(panel.ctx()).into_iter().filter(|(name, _, _)| name.contains("::app_shell::SlotView<")).collect();
                assert!(!updated.is_empty(), "the update reaches real shell slots");
                assert!(updated.iter().any(|(_, _, run)| matches!(run, MemoRun::Ran)), "the update reruns a shell callback");
            }
            for _ in 0..12 {
                panel.frame();
            }
            let mut quiet = 0;
            for _ in 0..256 {
                panel.frame();
                quiet = if panel.next_frame_asked() { 0 } else { quiet + 1 };
                if quiet == 2 {
                    break;
                }
            }
            assert_eq!(quiet, 2, "the shell settles before measuring replay");
            panel.frame();
            let slots: Vec<_> = last_pass_memo_runs(panel.ctx()).into_iter().filter(|(name, _, _)| name.contains("::app_shell::SlotView<")).collect();
            assert_eq!(slots.len(), 4, "all four configured shell slots are visible");
            let ids: HashSet<_> = slots.iter().map(|(_, id, _)| *id).collect();
            assert_eq!(ids.len(), 4, "the four slot records name distinct callbacks");
            for (_, _, run) in slots {
                assert!(matches!(run, MemoRun::Replayed), "an unchanged slot replays its real body");
            }
            let mut paint = panel.take_paint();
            renderer.handle_delta(&mut paint.textures_delta);
            let replay = renderer.render(panel.ctx(), &paint).expect("the shell replay renders");
            assert!(replay.width() > 0 && replay.height() > 0);
            assert!(replay.pixels().any(|pixel| pixel.0[3] != 0), "the shell paints visible pixels");
            if let Some(previous) = &previous {
                assert!(replay.as_raw() != previous, "each setting changes visible shell pixels");
            }
            let fresh = {
                let _reset = Audit(panel.ctx().clone());
                audit_replays(panel.ctx(), true);
                panel.frame();
                let mut paint = panel.take_paint();
                renderer.handle_delta(&mut paint.textures_delta);
                renderer.render(panel.ctx(), &paint).expect("the fresh shell callbacks render")
            };
            assert_eq!(replay.dimensions(), fresh.dimensions());
            assert!(replay.as_raw() == fresh.as_raw(), "shell replay and fresh pixels differ at step {step}");
            previous = Some(replay.into_raw());
            eprintln!("perf19562 shell_step={step} replayed_slots=4 differing_channels=0");
        }
        assert!(menus::home_showing(&panel.app()));
        assert_eq!(panel.app().ui.status_bar_show, StatusBarShow::Undos);
        assert_eq!(panel.app().session.tool_id(), "selection");
        assert!(panel.texts().iter().any(|(text, _)| text.starts_with("Undos:")));
        panel.app().run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        assert!(control_version(&panel.app(), panel.ctx()).is_none(), "the default Graphic Style controls keep their live fallback");
        panel.frame();
        assert!(panel.shows("Graphic Styles"), "the live fallback still draws its controls");
    }
    fn draw_plain(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        AppShell::new(WindowKey::main())
            .title_bar_if(true, |_| None, app_bar)
            .options_bar(true, |_| None, |ui, _, app| control_bar(app, ui))
            .status(true, |_| None, |ui, _, app| status_bar(app, ui))
            .bottom(Slot::new(HINT_SLOT), |_| None, |ui, _, app| hint_bar(app, ui))
            .body(|_, _, _| {})
            .show(ui, app);
        status_readouts(app, ui);
    }

    /// Both histories use their own app and layout caches from their first frame. The original
    /// unversioned shell must paint exactly like the newly versioned shell after visible changes.
    #[test]
    fn versioned_shell_pixels_match_the_plain_shell_through_visible_changes() {
        use craft::ui::testing::{MemoRun, last_pass_memo_runs};
        use egui_kittest::TestRenderer as _;

        struct Picture {
            size: (u32, u32),
            bytes: Vec<u8>,
        }

        fn pictures(versioned: bool) -> Vec<Picture> {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            let _steady = crate::testing::steady_inputs();
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            app.select_tool("circle");
            app.session.set_tool_option("roundSizes", &json!(false));
            let draw = if versioned { draw as fn(&mut VectorcraftApp, &mut egui::Ui) } else { draw_plain };
            let mut panel = Panel::recording(app, draw);
            panel.room(egui::vec2(1600.0, 500.0));
            let mut renderer = egui_kittest::wgpu::WgpuTestRenderer::new();
            let mut pictures = Vec::new();
            for change in [SlotChange::Initial, SlotChange::Home, SlotChange::RoundSizes, SlotChange::Undos, SlotChange::Selection] {
                change_slot(&mut panel.app(), change);
                for _ in 0..12 {
                    panel.frame();
                }
                let mut quiet = 0;
                for _ in 0..256 {
                    panel.frame();
                    quiet = if panel.next_frame_asked() { 0 } else { quiet + 1 };
                    if quiet == 2 {
                        break;
                    }
                }
                assert_eq!(quiet, 2, "the shell history settles before capture");
                panel.frame();
                let slots: Vec<_> =
                    last_pass_memo_runs(panel.ctx()).into_iter().filter(|(name, _, _)| name.contains("::app_shell::SlotView<")).collect();
                if versioned {
                    assert_eq!(slots.len(), 4, "all versioned slots remain present");
                    for (_, _, run) in slots {
                        assert!(matches!(run, MemoRun::Replayed), "the versioned shell captures a replay");
                    }
                } else {
                    assert!(slots.is_empty(), "the plain shell has no outer SlotView");
                }
                let mut paint = panel.take_paint();
                renderer.handle_delta(&mut paint.textures_delta);
                let image = renderer.render(panel.ctx(), &paint).expect("the independent shell fixture renders");
                assert!(image.width() > 0 && image.height() > 0);
                assert!(image.pixels().any(|pixel| pixel.0[3] != 0), "the shell paints visible pixels");
                pictures.push(Picture { size: image.dimensions(), bytes: image.into_raw() });
            }
            pictures
        }

        let plain = pictures(false);
        let memo = pictures(true);
        assert_eq!(plain.len(), 5, "the plain history includes each visible setting");
        assert_eq!(memo.len(), plain.len(), "the versioned shell runs the same full history");
        for pair in plain.windows(2) {
            assert!(pair[0].bytes != pair[1].bytes, "each real setting changes the plain shell's visible pixels");
        }
        for (step, (plain, memo)) in plain.iter().zip(&memo).enumerate() {
            assert_eq!(memo.size, plain.size, "the shell keeps its plain image dimensions at step {step}");
            assert!(
                memo.bytes == plain.bytes,
                "the shell changes its plain pixels at step {step}; first differing channel {:?}",
                memo.bytes.iter().zip(&plain.bytes).position(|(left, right)| left != right),
            );
            eprintln!("perf19562 plain_shell_step={step} pixels={} differing_channels=0", memo.size.0 * memo.size.1);
        }
    }
}
