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
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::windows::{WindowAction, WindowHost};
use craft::ui::shell::{Frame, Title, TitleBar};
use craft::ui::style::{SurfaceKind, Variant};
use egui::Ui;
use serde_json::json;

use crate::state::{ROTATE_VIEW_ANGLES, zoom_label};
use crate::{VectorcraftApp, brand, menus};

mod control_bar;
mod hints;
mod status_bar;
mod tabs;

pub use control_bar::{
    AnchorControls, CONTROL_BAR_EDGES, CONTROL_BAR_GROUPS, anchor_buttons, anchor_controls, control_bar, control_bar_placement, read_hidden_groups,
};
pub(crate) use control_bar::{control_bar_place, rank, set_control_bar_place};
#[cfg(test)]
use hints::hint_segments;
pub(crate) use hints::tool_hint;
pub use hints::{HINT_SLOT, hint_bar, hint_strings};
pub use status_bar::{StatusBarShow, deserialize_status_bar_show, set_status_bar_show, status_bar};
#[cfg(test)]
use status_bar::{color_profile_name, date_time_label};
#[cfg(test)]
use tabs::tab_title;
pub use tabs::{doc_tabs, isolation_bar, step_document};
pub(crate) use tabs::{document_window_title, show_document, window_tab};

/// The application bar's height, in points (compact).
pub const APP_BAR_HEIGHT: f32 = 32.0;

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
    /// The workspace switcher.
    Switcher,
}

impl Trailing {
    /// The controls in the order they are drawn.
    const SHOWN: [Trailing; 4] = [Trailing::Discord, Trailing::Search, Trailing::Safe, Trailing::Switcher];

    /// The rank the bar gives it up in, lowest first: Discord, then the search. Each is also in a menu, so a hidden one
    /// goes nowhere. Safe Mode and the switcher always show.
    fn rank(self) -> Option<u8> {
        match self {
            Trailing::Discord => Some(1),
            Trailing::Search => Some(2),
            Trailing::Safe | Trailing::Switcher => None,
        }
    }

    /// Shows the control.
    fn show(self, app: &mut VectorcraftApp, ui: &mut Ui) {
        match self {
            Trailing::Safe => {
                let shown = Button::new(tl!("Safe Mode")).variant(Variant::GHOST).tooltip(tl!("Safe Mode…")).show(ui);
                if shown.clicks > 0 {
                    app.run("help.safeMode", json!({})).ok();
                }
            }
            Trailing::Discord => crate::community::discord_button(app, ui),
            // Named as production's search, not after the command's menu row.
            Trailing::Search => {
                IconButton::command(IconId::new("search"), PALETTE).label(tl!("Search commands")).show(ui);
            }
            // PLAN: assumed `crate::workspaces::switcher(app: &mut VectorcraftApp, ui: &mut Ui)` (chrome-w14's `WorkspaceSwitcher`).
            Trailing::Switcher => crate::workspaces::switcher(app, ui),
        }
    }
}

/// The start of the bar: the brand mark (the OS draws its own icon in a native frame), Home and the menus.
fn leading(ui: &mut Ui, app: &mut VectorcraftApp) {
    if !matches!(WindowHost::of(ui.ctx()).frame(), Frame::Native) {
        let image = || (*brand::image()).clone();
        Picture::new(tl!("VectorCraft"), brand::BRAND_KEY, &image).show(ui);
    }
    let mut home = menus::home_showing(app);
    let before = home;
    // The title bar's Home has no rule after it, as an options bar's `BarHome` does. It is a small control: its square
    // and glyph take the small sizes (`size.control.sm`, `size.icon.glyph_sm`).
    ToggleButton::new(tl!("Home"), Bind::bound(&mut home)).icon(IconSpec::svg(IconId::new("home"))).icon_only().size(ControlSize::Sm).show(ui);
    // A second click returns to the active document; with no document open the Home screen stays.
    if home && !before {
        app.run("app.home", json!({})).ok();
    } else if !home && before && app.session.active().is_some() {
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

/// The application bar, the body of the shell's title bar: brand mark, Home and menus, then Discord,
/// the search and the workspace switcher at the end. The title bar draws
/// the caption buttons and drags the window; it shows the title only while the menus are in the macOS
/// menu bar, where the bar has the room the menus leave.
pub fn app_bar(ui: &mut Ui, _cx: &mut BodyCx<'_>, app: &mut VectorcraftApp) {
    let titled = app.services.native_menu.is_some();
    let app = RefCell::new(app);
    // Both closures need the app; the bar runs them one after the other.
    let start = |ui: &mut Ui, _: &mut BodyCx<'_>| leading(ui, &mut app.borrow_mut());
    let end = |ui: &mut Ui, _: &mut BodyCx<'_>| trailing(ui, &mut app.borrow_mut());
    // A nightly's window and Dock entry carry its own name, so they never read as the stable app's.
    let title = if crate::os_window::stable_services_allowed() { tl!("VectorCraft") } else { crate::os_window::name() };
    let out = if titled {
        TitleBar::new().surface(SurfaceKind::Background).show_titled(ui, Title::new(title), start, end)
    } else {
        TitleBar::new().surface(SurfaceKind::Background).show_fitted(ui, start, end)
    };
    // The title bar reports a caption Close click in its output and never acts on it. The window host sends the close,
    // and a close of the main window goes through the app's close guard, so the unsaved-changes prompt runs as it does
    // for an OS close.
    if out.close_requested {
        let ctx = ui.ctx().clone();
        WindowHost::of(&ctx).act(ctx.viewport_id(), WindowAction::Close);
    }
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
