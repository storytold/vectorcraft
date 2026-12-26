//! What's New (Help › What's New…, the bell in the application bar and the button on the Home screen): the main new
//! features of this version, in the framework's list ([`WhatsNewDialog`]). [`FEATURES`] holds them, a handful for each
//! version. Everything the list shows is built into the app; only its Release Notes link opens a web page.
//!
//! To announce a feature, add a [`Feature`] with an id no earlier version used and two pictures of the app, 432 × 288
//! pixels, in `assets/whats-new/`. The features of an earlier version go when the next one's come.

use std::sync::Arc;

use craft::ui::contract::Bind;
use craft::ui::patterns::whats_new::{WhatsNew, WhatsNewDialog, WhatsNewEntry, WhatsNewPicture};
use craft::ui::runtime::commands::CommandState;
use egui::{ColorImage, Ui};
use serde_json::{Value, json};

use crate::i18n::Lang;
use crate::{VectorcraftApp, brand, panel_docking, panels, prefs_dialog};

/// The command that opens the list.
pub(crate) const COMMAND: &str = "help.whatsNew";

/// What an entry's Show Me opens.
#[derive(Clone, Copy, Debug)]
enum Shows {
    /// Runs this command without params.
    Command(&'static str),
    /// Brings this panel into view.
    Panel(&'static str),
    /// Opens Preferences at this setting, which is off by default. The entry has a Turn On switch for it.
    Setting(&'static str),
}

/// A new feature: its texts are the English ones, translated where the list is built.
struct Feature {
    /// Kept in the settings to know the entry was seen, so it never changes.
    id: &'static str,
    name: &'static str,
    line: &'static str,
    /// The app with the feature in use, in a light and in a dark theme, as PNG files.
    light: &'static [u8],
    dark: &'static [u8],
    shows: Shows,
}

/// The entries of this version, in the order the list shows them.
const FEATURES: &[Feature] = &[
    Feature {
        id: "0.28.infiniteCanvas",
        name: tl_later!("Infinite Canvas"),
        line: tl_later!("Draw as far out as you like. In New Document, set Canvas to Infinite under Advanced Options."),
        light: include_bytes!("../../../assets/whats-new/infinite-canvas-light.png"),
        dark: include_bytes!("../../../assets/whats-new/infinite-canvas-dark.png"),
        shows: Shows::Command("file.newDialog"),
    },
    Feature {
        id: "0.28.materialLibrary",
        name: tl_later!("3D Material Library"),
        line: tl_later!("Cover 3D objects in wood, marble, stone and more from the 3D and Materials panel."),
        light: include_bytes!("../../../assets/whats-new/material-library-light.png"),
        dark: include_bytes!("../../../assets/whats-new/material-library-dark.png"),
        shows: Shows::Command("ui.threeDMaterials"),
    },
    // The web build has no Fonts panel.
    #[cfg(not(target_arch = "wasm32"))]
    Feature {
        id: "0.28.fontsPanel",
        name: tl_later!("Fonts Panel"),
        line: tl_later!("Browse free fonts with your own text as the sample, and install them without leaving the app."),
        light: include_bytes!("../../../assets/whats-new/fonts-panel-light.png"),
        dark: include_bytes!("../../../assets/whats-new/fonts-panel-dark.png"),
        shows: Shows::Panel(panels::FONTS_ID),
    },
    Feature {
        id: "0.28.pathLength",
        name: tl_later!("Path Length Panel"),
        line: tl_later!("See how long the selected paths are. Type another length to scale them to it."),
        light: include_bytes!("../../../assets/whats-new/path-length-light.png"),
        dark: include_bytes!("../../../assets/whats-new/path-length-dark.png"),
        shows: Shows::Panel(panels::path_length::ID),
    },
    Feature {
        id: "0.28.quickActions",
        name: tl_later!("Quick Actions Panel"),
        line: tl_later!("Keep the buttons for what you have selected in a panel of their own."),
        light: include_bytes!("../../../assets/whats-new/quick-actions-light.png"),
        dark: include_bytes!("../../../assets/whats-new/quick-actions-dark.png"),
        shows: Shows::Panel(panels::properties::QUICK_ACTIONS_ID),
    },
    Feature {
        id: "0.28.levelGuides",
        name: tl_later!("Level Guides While Rotating"),
        line: tl_later!("With Smart Guides on, a guide appears when an edge of the object is level or upright as you rotate it."),
        light: include_bytes!("../../../assets/whats-new/level-guides-light.png"),
        dark: include_bytes!("../../../assets/whats-new/level-guides-dark.png"),
        shows: Shows::Setting("rotationLevelGuides"),
    },
];

/// The window's What's New: whether its list is open, and the entries.
#[derive(Default)]
pub(crate) struct Runtime {
    open: bool,
    /// The entries for the buttons and the command's state, in the language they were made in. They have no pictures.
    listed: Option<(Lang, WhatsNew)>,
    /// The entries with their pictures decoded, while the list is open.
    shown: Option<(Lang, WhatsNew)>,
}

/// Opens the list; one that is open stays as it is.
pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    app.whats_new.open = true;
    Ok(json!({"open": true}))
}

/// The entries for a [`craft::ui::patterns::whats_new::WhatsNewButton`], which shows none of their pictures.
pub(crate) fn listed(app: &mut VectorcraftApp) -> &WhatsNew {
    let lang = app.ui_language();
    if app.whats_new.listed.as_ref().is_none_or(|(made, _)| *made != lang) {
        app.whats_new.listed = Some((lang, list(lang, |_| WhatsNewPicture::svg(b""))));
    }
    &app.whats_new.listed.get_or_insert_with(|| (lang, WhatsNew::default())).1
}

/// The state of [`COMMAND`], with the dot and the number of unread entries. `None` before the window's first frame.
pub(crate) fn command_state(app: &VectorcraftApp) -> Option<CommandState> {
    let (_, list) = app.whats_new.listed.as_ref()?;
    Some(list.command_state(app.ui_ctx.as_ref()?))
}

/// What the command's state depends on, for the menus: the number of unread entries and whether they put a dot on the
/// bell. `None` until the window's first pass has ended: [`command_state`] has no dot before then, so the state is read
/// again after it.
pub(crate) fn state_key(app: &VectorcraftApp) -> Option<(usize, bool)> {
    let ((_, list), ctx) = (app.whats_new.listed.as_ref()?, app.ui_ctx.as_ref()?);
    if ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT) == 0 {
        return None;
    }
    Some((list.unread(ctx), craft::ui::patterns::whats_new::dot_enabled(ctx)))
}

/// One pass of the window: shows the list while it is open and does what its buttons ask for. In a first start every
/// feature is new to the user and none is news, so the entries are marked seen.
pub(crate) fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let first_start = std::mem::take(&mut app.ui.first_start);
    let entries = listed(app);
    if first_start {
        entries.mark_seen(ui.ctx());
    }
    if !app.whats_new.open {
        app.whats_new.shown = None;
        return;
    }
    let lang = app.ui_language();
    let kept = app.whats_new.shown.take().filter(|(made, _)| *made == lang);
    let (_, entries) = &*app.whats_new.shown.insert(kept.unwrap_or_else(|| (lang, list(lang, picture))));
    let prefs = app.session.prefs.to_json();
    let is_on = |id: &str| prefs.get(setting(id)?)?.as_bool();
    let out = WhatsNewDialog::new(entries).opened(Bind::bound(&mut app.whats_new.open)).settings(is_on).show(ui);
    let done = match (out.set, out.show_me) {
        (Some((id, on)), _) => setting(&id).map(|key| app.run("prefs.set", json!({"key": key, "value": on}))),
        (None, Some(id)) => FEATURES.iter().find(|feature| *feature.id == *id).map(|feature| show_me(app, feature.shows)),
        (None, None) => None,
    };
    if let Some(Err(e)) = done {
        app.status(e);
    }
}

/// Opens what `shows` names. Presentation Mode, which shows no panels and no status bar, ends first.
fn show_me(app: &mut VectorcraftApp, shows: Shows) -> Result<Value, String> {
    if app.ui.screen_mode >= 3 {
        app.run("view.screenMode", json!({"mode": 0}))?;
    }
    match shows {
        Shows::Command(id) => app.run(id, json!({})),
        Shows::Panel(id) => panel_docking::reveal_tool_panel(app, id),
        Shows::Setting(key) => prefs_dialog::open_at(app, key).map(|()| Value::Null),
    }
}

/// The setting the entry `id` turns on, `None` for an entry without one.
fn setting(id: &str) -> Option<&'static str> {
    match FEATURES.iter().find(|feature| feature.id == id)?.shows {
        Shows::Setting(key) => Some(key),
        Shows::Command(_) | Shows::Panel(_) => None,
    }
}

/// The entries in `lang`, each with the picture `picture` gives for it.
fn list(lang: Lang, picture: impl Fn(&Feature) -> WhatsNewPicture) -> WhatsNew {
    let entry = |feature: &Feature| {
        let (name, line) = (crate::i18n::tr(lang, feature.name), crate::i18n::tr(lang, feature.line));
        WhatsNewEntry::new(feature.id, name, line, picture(feature))
    };
    let notes = format!("{}/releases", vectorcraft_engine::cmd::help::github_url());
    WhatsNew::new(FEATURES.iter().map(entry)).and_then(|list| list.release_notes(notes)).unwrap_or_else(|e| {
        log::error!("What's New has no entries: {e}");
        WhatsNew::default()
    })
}

/// The feature's pictures.
fn picture(feature: &Feature) -> WhatsNewPicture {
    WhatsNewPicture::image(pixels(feature.light)).dark(WhatsNewPicture::image(pixels(feature.dark)))
}

/// The pixels of a picture's PNG file. A file that does not decode shows the app's icon in its place.
fn pixels(png: &[u8]) -> Arc<ColorImage> {
    brand::decoded(png).map_or_else(brand::image, Arc::new)
}

#[cfg(test)]
mod tests;
