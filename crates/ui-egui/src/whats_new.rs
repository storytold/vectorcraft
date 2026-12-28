//! What's New (Help › What's New…, the bell in the application bar and the button on the Home screen): the main new
//! features of this version, in the framework's list ([`WhatsNewDialog`]). [`features`] holds them. Everything the list
//! shows is built into the app; only its Release Notes link opens a web page.

use std::sync::Arc;

use craft::ui::contract::Bind;
use craft::ui::patterns::whats_new::{WhatsNew, WhatsNewDialog, WhatsNewEntry, WhatsNewPicture};
use craft::ui::runtime::commands::CommandState;
use egui::{ColorImage, Ui};
use serde_json::{Value, json};

use crate::i18n::Lang;
use crate::panels::option_rows;
use crate::{VectorcraftApp, ai_enlarge, artcraft_generate, brand, font_studio, panel_docking, panels, prefs_dialog, screen_color};

mod features;

use features::{Feature, SECTIONS, Section, Shows, When};

/// The command that opens the list.
pub(crate) const COMMAND: &str = "help.whatsNew";

/// The window's What's New: whether its list is open, and the entries.
#[derive(Default)]
pub(crate) struct Runtime {
    open: bool,
    /// The entries, with what they were made for.
    listed: Option<(MadeFor, WhatsNew)>,
    /// The entries without a New mark.
    known: Option<WhatsNew>,
}

/// The entries differ by the interface language and by what the window offers.
#[derive(Clone, Copy, PartialEq, Eq)]
struct MadeFor {
    lang: Lang,
    /// Image Trace offers AI Enlarge.
    ai_enlarge: bool,
    /// The Window menu lists Generate Image.
    artcraft: bool,
    /// The Eyedropper can pick a color outside the window.
    screen_colors: bool,
    /// The build reads AVIF images.
    avif: bool,
}

/// Opens the list; one that is open stays as it is.
pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    app.whats_new.open = true;
    Ok(json!({"open": true}))
}

/// The entries, for the list and for a [`craft::ui::patterns::whats_new::WhatsNewButton`].
pub(crate) fn listed(app: &mut VectorcraftApp) -> &WhatsNew {
    let now = MadeFor {
        lang: app.ui_language(),
        ai_enlarge: ai_enlarge::offered(app),
        artcraft: artcraft_generate::listed(app),
        // In a browser, the Eyedropper does not read the screen outside the page.
        screen_colors: cfg!(not(target_arch = "wasm32")) && screen_color::available(app),
        avif: vectorcraft_engine::cmd::fileio::readable_format("avif").is_some(),
    };
    if app.whats_new.listed.as_ref().is_none_or(|(made, _)| *made != now) {
        app.whats_new.listed = Some((now, list(now)));
    }
    &app.whats_new.listed.get_or_insert_with(|| (now, WhatsNew::default())).1
}

/// The state of [`COMMAND`], with the dot and the number of unread entries. `None` until the list has been built in a window.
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
/// feature is new to the user and none is news, so the entries are marked seen. The entries without a New mark always are.
pub(crate) fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let first_start = std::mem::take(&mut app.ui.first_start);
    app.whats_new.known.get_or_insert_with(known).mark_seen(ui.ctx());
    let entries = listed(app);
    if first_start {
        entries.mark_seen(ui.ctx());
    }
    if !app.whats_new.open {
        return;
    }
    let Some((made, entries)) = &app.whats_new.listed else { return };
    let made = *made;
    let prefs = app.session.prefs.to_json();
    let is_on = |id: &str| prefs.get(feature(made, id)?.turn_on?)?.as_bool();
    // Without an id scope of its own, the list would start afresh when a dialog drawn before it opens or closes.
    let open = &mut app.whats_new.open;
    let out = ui.push_id("whats new", |ui| WhatsNewDialog::new(entries).opened(Bind::bound(open)).settings(is_on).show(ui)).inner;
    let done = match (out.set, out.show_me) {
        (Some((id, on)), _) => feature(made, &id).and_then(|feature| feature.turn_on).map(|key| option_rows::set_setting(app, key, on)),
        (None, Some(id)) => feature(made, &id).map(|feature| show_me(app, feature.shows).map(|_| ())),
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
        Shows::Tool(id) => {
            app.run("tool.select", json!({"tool": id}))?;
            // The tool works in the drawing, which the Home screen covers.
            app.ui.home = None;
            let located = app.run("learn.locateTool", json!({"tool": id}))?;
            panels::learn::locate::show_status_reason(app, &located);
            Ok(located)
        }
        Shows::ToolOptions(id) => app.run("tool.options", json!({"tool": id})),
        Shows::MenuRow(id) => panels::discover::show_command(app, id, &Value::Null),
        Shows::EffectRow(id) => panels::discover::show_command(app, "effect.dialog", &json!({"effect": id})),
        Shows::CreateFont(tab) => {
            font_studio::open_at(app, tab);
            Ok(Value::Null)
        }
    }
}

/// The features the list made for `made` has, each with its section.
fn shown(made: MadeFor) -> impl Iterator<Item = (&'static Section, &'static Feature)> {
    let has = move |when: When| match when {
        When::Always => true,
        #[cfg(not(target_arch = "wasm32"))]
        When::ArtCraft => made.artcraft,
        #[cfg(not(target_arch = "wasm32"))]
        When::AiEnlarge => made.ai_enlarge,
        When::NoAiEnlarge => !made.ai_enlarge,
        #[cfg(not(target_arch = "wasm32"))]
        When::ScreenColors => made.screen_colors,
        When::NoScreenColors => !made.screen_colors,
        When::Avif => made.avif,
        When::NoAvif => !made.avif,
    };
    SECTIONS.iter().flat_map(|section| section.features.iter().map(move |feature| (section, feature))).filter(move |(_, feature)| has(feature.when))
}

/// The feature with the id `id` in the list made for `made`.
fn feature(made: MadeFor, id: &str) -> Option<&'static Feature> {
    shown(made).map(|(_, feature)| feature).find(|feature| feature.id == id)
}

/// The entries for `made`, under the headings of their sections.
fn list(made: MadeFor) -> WhatsNew {
    let lang = made.lang;
    let entries = shown(made).map(|(section, feature)| {
        let (name, line) = (crate::i18n::tr(lang, feature.name), crate::i18n::tr(lang, feature.line));
        let [light, dark] = feature.pictures.map(|png| WhatsNewPicture::decoded(move || pixels(png)));
        WhatsNewEntry::new(feature.id, name, line, light.dark(dark)).section(crate::i18n::tr(lang, section.title))
    });
    let notes = format!("{}/releases", vectorcraft_engine::cmd::help::github_url());
    WhatsNew::new(entries).and_then(|list| list.release_notes(notes)).unwrap_or_else(|e| {
        log::error!("What's New has no entries: {e}");
        WhatsNew::default()
    })
}

/// The entries without a New mark, only for their ids: this list is never shown.
fn known() -> WhatsNew {
    let known = SECTIONS.iter().flat_map(|section| section.features).filter(|feature| !feature.marked_new);
    WhatsNew::new(known.map(|feature| WhatsNewEntry::new(feature.id, feature.name, feature.line, WhatsNewPicture::decoded(brand::image))))
        .unwrap_or_else(|e| {
            log::error!("What's New marks every entry as new: {e}");
            WhatsNew::default()
        })
}

/// The pixels of a picture's PNG file. A file that does not decode shows the app's icon in its place.
fn pixels(png: &[u8]) -> Arc<ColorImage> {
    brand::decoded(png).map_or_else(brand::image, Arc::new)
}

#[cfg(test)]
mod tests;
