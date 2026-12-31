//! The Document Bar: the artboard and zoom controls of the active document, in larger controls than the status bar's,
//! for a finger or a pen. The Touch workspace shows it unless Window › Document Bar turned it off there.

use super::status_bar::{Navigation, artboard_names_version, run_picks};
use super::{Ui, VectorcraftApp, json, menus};
use craft::behavior::IconId;
use craft::theme::Size;
use craft::ui::bars::{Bar, BarBackgroundPress, BarKind};
use craft::ui::buttons::IconButton;
use craft::ui::contract::{Gap, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::Divider;
use craft::ui::layout_components::Stack;
use craft::ui::runtime::env::ThemeScope;

/// The key of the bottom slot that holds the Document Bar.
pub const DOCUMENT_BAR_SLOT: craft::ui::runtime::env::SlotKey = "document-bar";

/// A button of the Document Bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    /// Adds an artboard with the default settings and makes it the active one (`artboard.new`).
    NewArtboard,
    /// Runs the view command of this id, which takes no params.
    View(&'static str),
}

/// Whether the window shows the Document Bar: its setting in the current workspace, and no Home screen over the
/// document it acts on.
pub(crate) fn document_bar_visible(app: &VectorcraftApp) -> bool {
    crate::workspaces::document_bar_on(&app.ui) && !menus::home_showing(app)
}

/// The values the Document Bar draws, beyond the shell's own.
pub(crate) fn document_bar_version(app: &VectorcraftApp, ctx: &egui::Context) -> Option<u64> {
    let artboards = artboard_names_version(app, ctx);
    let rules = crate::theme::panel_rules(&app.session.prefs);
    Some(crate::dock::inputs::generation(ctx, "document-bar-slot", (Navigation::of(app), artboards, rules, crate::i18n::current())))
}

/// Shows the Document Bar: the artboard navigator with New Artboard, then the fit views, the zoom steps and the Zoom
/// field.
pub fn document_bar(app: &mut VectorcraftApp, ui: &mut Ui) {
    crate::custom_toolbars::icons::register_for(["artboard.new", "view.fitAll", "view.actualSize"]);
    let nav = Navigation::of(app);
    let on = nav.has_view();
    let mut picks = Vec::new();
    let mut pressed = None;
    let mut hide = false;
    let rules = crate::theme::panel_rules(&app.session.prefs);
    // The comfortable density gives the bar's controls and menus their larger targets at either interface density.
    Stack::new().fill_width().theme(ThemeScope::new().density(Size::Comfortable)).show(ui, |ui, _| {
        let mut body_rect = None;
        // A tool bar's buttons leave the keyboard with the canvas or the type being edited.
        let bar = Bar::new(tl!("Document Bar"), BarKind::Tool).gap(Gap::Item).rules(rules).background_press(BarBackgroundPress::Absorb);
        let bar = bar.show(ui, |ui, _| {
            let mut button = |ui: &mut Ui, icon: &'static str, label: &'static str, action: Action| {
                if IconButton::new(IconId::new(icon)).label(label).enabled(on).show(ui).clicked() {
                    pressed = Some(action);
                }
            };
            nav.show_artboards("document-bar-artboards", app, &mut picks, ui);
            button(ui, "dc-artboard-add", tl!("New Artboard"), Action::NewArtboard);
            Divider::vertical().show(ui);
            button(ui, "dc-fit-all", tl!("Fit All in Window"), Action::View("view.fitAll"));
            button(ui, "dc-fit-artboard", tl!("Fit Artboard in Window"), Action::View("view.fitArtboard"));
            button(ui, "dc-actual-size", tl!("Actual Size"), Action::View("view.actualSize"));
            Divider::vertical().show(ui);
            button(ui, "zoom_out", tl!("Zoom Out"), Action::View("view.zoomOut"));
            nav.show_zoom("document-bar-zoom", true, &mut picks, ui);
            button(ui, "zoom_in", tl!("Zoom In"), Action::View("view.zoomIn"));
            body_rect = Some(ui.min_rect());
        });
        let occupied: Vec<egui::Rect> = body_rect.into_iter().collect();
        hide = super::bar_hide_menu(ui, &bar.output.response, tl!("Document Bar"), tl!("Hide Document Bar"), &occupied);
    });
    if hide {
        super::hide_bar(app, "window.documentBar", tl!("Document Bar hidden. You can show it again from the Window menu."));
    }
    run_picks(app, picks);
    match pressed {
        Some(Action::NewArtboard) => crate::panels::artboards::add_new(app),
        Some(Action::View(id)) => menus::invoke(app, id, json!({})),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::super::status_bar::status_bar;
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    /// Two artboards far apart, the first active.
    fn two_artboards() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.run("artboard.new", json!({"x": 2700, "y": 50, "width": 100, "height": 80, "name": "Back"})).unwrap();
        app.run("view.goToArtboard", json!({"index": 0})).unwrap();
        app
    }

    fn shown(app: VectorcraftApp, draw: fn(&mut VectorcraftApp, &mut Ui)) -> Panel {
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(1200.0, 600.0));
        panel.frame();
        panel
    }

    /// The bar over the canvas, which carries out the fits its buttons ask for.
    fn over_the_canvas(app: &mut VectorcraftApp, ui: &mut Ui) {
        document_bar(app, ui);
        crate::canvas::show(app, ui);
    }

    #[test]
    fn the_artboard_controls_go_to_an_artboard_and_add_one() {
        let mut panel = shown(two_artboards(), document_bar);
        panel.click("Next Artboard");
        assert_eq!(panel.app().view().unwrap().artboard, 1, "the next artboard is active");
        panel.frame();
        panel.click("First Artboard");
        assert_eq!(panel.app().view().unwrap().artboard, 0, "the first artboard is active");
        let before = panel.app().session.active().unwrap().doc.artboards.len();
        panel.click("New Artboard");
        {
            let app = panel.app();
            assert_eq!(app.session.active().unwrap().doc.artboards.len(), before + 1, "New Artboard adds one");
            assert_eq!(app.view().unwrap().artboard, before, "and makes it the active one");
        }
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(panel.app().session.active().unwrap().doc.artboards.len(), before, "in one undo step");
    }

    #[test]
    fn the_view_buttons_change_the_zoom_and_leave_the_document_alone() {
        let mut panel = shown(two_artboards(), over_the_canvas);
        let document = panel.app().session.active().unwrap().doc.clone();
        // The zoom once the canvas has drawn after the button, or the command, asked for it.
        let zoom = |panel: &mut Panel| {
            panel.frame();
            panel.app().view().unwrap().zoom
        };
        panel.click("Fit Artboard in Window");
        let one = zoom(&mut panel);
        panel.click("Fit All in Window");
        let all = zoom(&mut panel);
        assert!(all < one, "both artboards need a smaller zoom ({all}) than the first alone ({one})");
        panel.click("Zoom In");
        let nearer = zoom(&mut panel);
        assert!(nearer > all, "Zoom In: {nearer} from {all}");
        panel.click("Zoom Out");
        let farther = zoom(&mut panel);
        assert!(farther < nearer, "Zoom Out: {farther} from {nearer}");
        panel.click("Actual Size");
        let actual = zoom(&mut panel);
        panel.app().run("view.fitAll", json!({})).unwrap();
        assert_ne!(actual, zoom(&mut panel), "the artboards fit at another zoom");
        panel.app().run("view.actualSize", json!({})).unwrap();
        assert_eq!(actual, zoom(&mut panel), "Actual Size is the menu command's zoom");
        assert_eq!(panel.app().session.active().unwrap().doc, document, "the view controls edit nothing");
    }

    /// A press on a button leaves the keyboard where it was, so the canvas keeps its keys.
    #[test]
    fn the_buttons_leave_the_keyboard_with_the_canvas() {
        let mut panel = shown(two_artboards(), over_the_canvas);
        panel.click_at(egui::pos2(600.0, 400.0));
        let focused = |panel: &Panel| panel.ctx().memory(|m| m.focused());
        let before = focused(&panel);
        for name in ["Zoom In", "Next Artboard"] {
            panel.click(name);
            assert_eq!(focused(&panel), before, "{name} leaves the focus where it was");
        }
    }

    #[test]
    fn the_controls_are_taller_than_the_status_bars() {
        let small = shown(two_artboards(), status_bar);
        let large = shown(two_artboards(), document_bar);
        for name in ["Next Artboard", "Zoom Presets"] {
            let (small, large) = (small.rect(name).height(), large.rect(name).height());
            assert!(large > small, "{name}: {large} points in the Document Bar, {small} in the status bar");
        }
    }

    /// Whether the whole window shows the bar labeled `label` in its next frames.
    fn window_shows_bar(app: &mut VectorcraftApp, ctx: &egui::Context, label: &str) -> bool {
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0)));
        let mut nodes = Vec::new();
        for _ in 0..2 {
            let out = crate::testing::app_frame(app, ctx, egui::RawInput { screen_rect, ..Default::default() });
            nodes = out.platform_output.accesskit_update.map_or_else(Vec::new, |update| update.nodes);
        }
        assert!(!nodes.is_empty(), "the frame reports its controls");
        nodes.iter().any(|(_, node)| node.label() == Some(label))
    }

    /// Whether the whole window shows the Document Bar in its next frames.
    fn window_shows_it(app: &mut VectorcraftApp, ctx: &egui::Context) -> bool {
        window_shows_bar(app, ctx, "Document Bar")
    }

    #[test]
    fn the_window_shows_it_in_touch_over_a_document() {
        let mut app = two_artboards();
        let ctx = crate::testing::ui_context();
        ctx.enable_accesskit();
        assert!(!window_shows_it(&mut app, &ctx), "Essentials has no Document Bar");
        crate::workspaces::switch(&mut app, crate::workspaces::TOUCH).unwrap();
        assert!(window_shows_it(&mut app, &ctx), "Touch has one");
        app.ui.screen_mode = 3;
        assert!(!window_shows_it(&mut app, &ctx), "Presentation Mode hides it");
        app.ui.screen_mode = 0;
        app.run("app.home", json!({})).unwrap();
        assert!(menus::home_showing(&app));
        assert!(!window_shows_it(&mut app, &ctx), "the Home screen hides it");
    }

    #[test]
    fn with_no_document_the_buttons_are_off() {
        let app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let panel = shown(app, document_bar);
        for name in ["New Artboard", "Next Artboard", "Fit All in Window", "Fit Artboard in Window", "Actual Size", "Zoom In", "Zoom Out"] {
            assert!(!panel.enabled(name), "{name} has nothing to act on");
        }
        assert_eq!(panel.value_role("Artboard", Role::COMBO_BOX).as_deref(), Some("\u{2013}"), "the navigator reads as a dash");
    }

    #[test]
    fn right_click_empty_space_hides_document_status_and_help_bars_with_toast() {
        use vectorcraft_engine::cmd::toast::Level;

        let right_click = |panel: &mut Panel, at: egui::Pos2| {
            let btn =
                |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE };
            panel.frame_with(vec![egui::Event::PointerMoved(at)]);
            panel.frame_with(vec![btn(true)]);
            panel.frame_with(vec![btn(false)]);
            panel.frame();
        };

        // Document Bar: right-click on a button does not open the menu; empty space hides it + toasts.
        let mut app = two_artboards();
        crate::workspaces::switch(&mut app, crate::workspaces::TOUCH).unwrap();
        let mut panel = shown(app, document_bar);
        panel.secondary_click("Zoom In");
        assert_eq!(panel.count_named("Hide Document Bar"), 0, "button right-click must not open bar menu");
        let bar_rect = panel.rect("Document Bar");
        right_click(&mut panel, egui::pos2(bar_rect.right() - 24.0, bar_rect.center().y));
        assert_eq!(panel.count_named("Hide Document Bar"), 1, "empty space opens Hide Document Bar");
        panel.click_menu_item("Hide Document Bar");
        assert!(!crate::workspaces::document_bar_on(&panel.app().ui));
        let toasts = panel.app().session.take_toasts();
        assert_eq!(toasts.len(), 1);
        assert_eq!(toasts[0].level, Level::Info);
        assert_eq!(toasts[0].message, "Document Bar hidden. You can show it again from the Window menu.");
        let ctx = crate::testing::ui_context();
        ctx.enable_accesskit();
        assert!(!window_shows_bar(&mut panel.app(), &ctx, "Document Bar"), "full window hides Document Bar");

        // Status Bar: right-click on a button or trailing readout does not open the menu; empty space hides it + toasts;
        // `window.statusBar` toggles it back on.
        let mut panel = shown(two_artboards(), status_bar);
        panel.secondary_click("Next Artboard");
        assert_eq!(panel.count_named("Hide Status Bar"), 0, "button right-click must not open bar menu");
        panel.secondary_click("Snapping");
        assert_eq!(panel.count_named("Hide Status Bar"), 0, "trailing readout right-click must not open bar menu");
        let bar_rect = panel.rect("Status Bar");
        let show_rect = panel.rect("Show");
        let empty_x = show_rect.right() + 24.0;
        right_click(&mut panel, egui::pos2(empty_x, bar_rect.center().y));
        assert_eq!(
            panel.count_named("Hide Status Bar"),
            1,
            "empty space opens Hide Status Bar (bar={bar_rect:?}, show={show_rect:?}, empty_x={empty_x})"
        );
        panel.click_menu_item("Hide Status Bar");
        assert!(!panel.app().ui.status_bar);
        let toasts = panel.app().session.take_toasts();
        assert_eq!(toasts.len(), 1);
        assert_eq!(toasts[0].level, Level::Info);
        assert_eq!(toasts[0].message, "Status Bar hidden. You can show it again from the Window menu.");
        let ctx = crate::testing::ui_context();
        ctx.enable_accesskit();
        assert!(!window_shows_bar(&mut panel.app(), &ctx, "Status Bar"), "full window hides Status Bar");
        let toggled = crate::menus::run_ui_command(&mut panel.app(), "window.statusBar", &serde_json::Value::Null).unwrap().unwrap();
        assert_eq!(toggled, json!(true));
        assert!(panel.app().ui.status_bar);

        // Help Bar: right-click opens Hide Help Bar, hides it, and posts its toast.
        let mut panel = shown(two_artboards(), super::super::hints::hint_bar);
        let bar_rect = panel.rect("Help Bar");
        right_click(&mut panel, egui::pos2(bar_rect.right() - 24.0, bar_rect.center().y));
        assert_eq!(panel.count_named("Hide Help Bar"), 1, "empty space opens Hide Help Bar");
        panel.click_menu_item("Hide Help Bar");
        assert!(!panel.app().ui.help_bar);
        let toasts = panel.app().session.take_toasts();
        assert_eq!(toasts.len(), 1);
        assert_eq!(toasts[0].level, Level::Info);
        assert_eq!(toasts[0].message, "Help Bar hidden. You can show it again from the Window menu.");
        let ctx = crate::testing::ui_context();
        ctx.enable_accesskit();
        assert!(!window_shows_bar(&mut panel.app(), &ctx, "Help Bar"), "full window hides Help Bar");
    }
}
