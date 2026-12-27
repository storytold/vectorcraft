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
use crate::{VectorcraftApp, ai_enlarge, brand, font_studio, panel_docking, panels, prefs_dialog};

mod features;

use features::{Feature, RELEASE, SECTIONS, Section, Shows};

/// The command that opens the list.
pub(crate) const COMMAND: &str = "help.whatsNew";

/// The window's What's New: whether its list is open, and the entries.
#[derive(Default)]
pub(crate) struct Runtime {
    open: bool,
    /// The entries, with what they were made for.
    listed: Option<(MadeFor, WhatsNew)>,
}

/// The entries differ by the interface language and by whether the window offers AI Enlarge.
#[derive(Clone, Copy, PartialEq, Eq)]
struct MadeFor {
    lang: Lang,
    ai_enlarge: bool,
}

/// Opens the list; one that is open stays as it is.
pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    app.whats_new.open = true;
    Ok(json!({"open": true}))
}

/// The entries, for the list and for a [`craft::ui::patterns::whats_new::WhatsNewButton`].
pub(crate) fn listed(app: &mut VectorcraftApp) -> &WhatsNew {
    let now = MadeFor { lang: app.ui_language(), ai_enlarge: ai_enlarge::offered(app) };
    if app.whats_new.listed.as_ref().is_none_or(|(made, _)| *made != now) {
        app.whats_new.listed = Some((now, list(now)));
    }
    &app.whats_new.listed.get_or_insert_with(|| (now, WhatsNew::default())).1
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
        return;
    }
    let Some((_, entries)) = &app.whats_new.listed else { return };
    let prefs = app.session.prefs.to_json();
    let is_on = |id: &str| prefs.get(feature(id)?.shows.setting()?)?.as_bool();
    // Without an id scope of its own, the list would start afresh when a dialog drawn before it opens or closes.
    let open = &mut app.whats_new.open;
    let out = ui.push_id("whats new", |ui| WhatsNewDialog::new(entries).opened(Bind::bound(open)).settings(is_on).show(ui)).inner;
    let done = match (out.set, out.show_me) {
        (Some((id, on)), _) => feature(&id).and_then(|feature| feature.shows.setting()).map(|key| prefs_dialog::set_by_command(app, key, on)),
        (None, Some(id)) => feature(&id).map(|feature| show_me(app, feature.shows).map(|_| ())),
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
        Shows::PanelWithSetting { panel, setting, row } => {
            if app.session.prefs.to_json().get(setting).and_then(Value::as_bool) != Some(true) {
                return show_me(app, Shows::Setting(setting));
            }
            app.run(row, json!({"on": true}))?;
            show_me(app, Shows::Panel(panel))
        }
        Shows::Tool(id) => {
            // The tool works in the drawing, which the Home screen covers.
            app.ui.home = None;
            app.run("tool.select", json!({"tool": id}))?;
            let located = app.run("learn.locateTool", json!({"tool": id}))?;
            panels::learn::locate::show_status_reason(app, &located);
            Ok(located)
        }
        Shows::BarTool(id) => {
            app.ui.control_bar = true;
            app.run("window.control.options", json!({"group": "toolOptions", "visible": true}))?;
            show_me(app, Shows::Tool(id))
        }
        Shows::ArtboardTool { setting } => {
            if app.session.active().is_none_or(|state| state.doc.artboards.is_empty()) {
                return show_me(app, Shows::Setting(setting));
            }
            show_me(app, Shows::Panel("properties"))?;
            show_me(app, Shows::Tool("artboard"))
        }
        Shows::ToolOptions(id) => app.run("tool.options", json!({"tool": id})),
        Shows::MenuRow(id) => panels::discover::show_command(app, id),
        Shows::CreateFont(tab) => {
            font_studio::open_at(app, tab);
            Ok(Value::Null)
        }
    }
}

/// The feature with the id `id`.
fn feature(id: &str) -> Option<&'static Feature> {
    SECTIONS.iter().flat_map(|section| section.features).find(|feature| feature.id == id)
}

/// The entries for `made`, under the headings of their sections.
fn list(MadeFor { lang, ai_enlarge }: MadeFor) -> WhatsNew {
    let entry = |section: &Section, feature: &'static Feature| {
        let (name, line) = (crate::i18n::tr(lang, feature.name), crate::i18n::tr(lang, feature.line));
        let [light, dark] = feature.pictures.map(|png| WhatsNewPicture::decoded(move || pixels(png)));
        WhatsNewEntry::new(feature.id, name, line, light.dark(dark)).section(crate::i18n::tr(lang, section.title))
    };
    let avif = vectorcraft_engine::cmd::fileio::readable_format("avif").is_some();
    let shown = |feature: &&'static Feature| match feature.id {
        features::AI_ENLARGE => ai_enlarge,
        features::AVIF => avif,
        _ => true,
    };
    let entries = SECTIONS.iter().flat_map(|section| section.features.iter().filter(shown).map(move |feature| entry(section, feature)));
    let notes = format!("{}/releases", vectorcraft_engine::cmd::help::github_url());
    WhatsNew::new(entries).and_then(|list| list.release_notes(notes)).unwrap_or_else(|e| {
        log::error!("What's New for {RELEASE} has no entries: {e}");
        WhatsNew::default()
    })
}

/// The pixels of a picture's PNG file. A file that does not decode shows the app's icon in its place.
fn pixels(png: &[u8]) -> Arc<ColorImage> {
    brand::decoded(png).map_or_else(brand::image, Arc::new)
}

#[cfg(test)]
mod tests;
