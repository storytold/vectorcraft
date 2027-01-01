//! The desktop's Language packs: the Preferences page's list and the missing-pack bar, over the engine's packs
//! ([`vectorcraft_engine::packs`]), which the web build doesn't have.

use std::collections::{BTreeMap, BTreeSet};

use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::contract::{Politeness, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Progress, Text};
use craft::ui::layout_components::Row;
use craft::ui::notices::Notice;
use craft::ui::patterns::language_packs::{
    self, BarOffer, BarState, Consent, LanguagePackWords, MissingPackBar, injected, shown, shown_error, size_text,
};
use craft::ui::runtime::env::Env;
use egui::Ui;
use serde_json::json;
use vectorcraft_engine::FONT_REFLOW_SELECTION_WARNING;
use vectorcraft_engine::packs::{self, Missing, Pack};

use crate::VectorcraftApp;

/// Most characters of a language's name shown (an index may name it at any length).
const MAX_NAME: usize = 40;

/// How long the bar keeps what it worked out while the document is being edited.
const MISSING_REFRESH_SECS: f64 = 1.0;

/// What the page and the status bar say when the list of packs can't be fetched, in English.
const NO_LIST: &str = tl_later!("Couldn't get the list of Language packs: {error}");

/// The window's pack state.
#[derive(Default)]
pub struct Runtime {
    /// Failures of the window's own (turning downloading on, a command it ran), by locale or language tag (`""`:
    /// the list), shown until the next try. The engine keeps the installs' own.
    errors: BTreeMap<String, String>,
    /// The keys of `errors` that say only the person can turn downloading on: dropped once it is on.
    refused: BTreeSet<String>,
    /// (document, pack locale or language tag) pairs whose bar was closed.
    dismissed: BTreeSet<(u64, String)>,
    /// The language tag whose bar asked for the list: its pack installs once the list arrives.
    wanted: Option<String>,
    /// The installs running when last looked at, to announce each one's end.
    running: BTreeSet<String>,
    /// What the bar offers for the front document, what it was worked out from, and when.
    missing: Option<(MissingKey, f64, Vec<Missing>)>,
    /// The index fetched last, and what it was read for (the list is read from disk, so not every frame).
    index: Option<(IndexKey, Vec<Pack>)>,
}

impl Runtime {
    /// Keeps `message` as the failure for `key`, in place of a refusal it had: downloading coming on drops only
    /// refusals, so this one stays.
    fn fail(&mut self, key: impl Into<String>, message: String) {
        let key = key.into();
        self.refused.remove(&key);
        self.errors.insert(key, message);
    }

    /// Forgets the failure (or refusal) for `key`: a new try is starting.
    fn clear(&mut self, key: &str) {
        self.refused.remove(key);
        self.errors.remove(key);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct MissingKey {
    document: u64,
    revision: u64,
    /// The installed packs changed.
    generation: u64,
    /// A fetch of the list started or ended.
    refreshing: bool,
    /// A fetch of the list ended (one can start and end between two frames).
    index: u64,
}

/// Whether a fetch of the list was running, the fetches that ended, and the installed packs' generation.
type IndexKey = (bool, u64, u64);

/// A language as the window names it: the interface's name for a document language (`Hindi`), with the pack's own
/// name after it when that differs (`Hindi (हिन्दी)`); the pack's own name alone for a language the documents'
/// list doesn't have; the tag when there is neither.
pub(crate) fn language_name(tag: &str, own: Option<&str>) -> String {
    named(tag, own, |name| tl!(name))
}

/// [`language_name`] with the English name of the document language, for a status message. The status bar translates
/// the name when it draws the message.
fn english_language_name(tag: &str, own: Option<&str>) -> String {
    named(tag, own, |name| name)
}

/// [`language_name`] with the document language called what `label` gives for its English name.
fn named(tag: &str, own: Option<&str>, label: impl FnOnce(&'static str) -> &'static str) -> String {
    let own = own.map(|o| shown(o, MAX_NAME)).filter(|o| !o.is_empty());
    let subtags = |t: &str| t.split(['-', '_']).map(str::to_ascii_lowercase).collect::<Vec<_>>();
    let wanted = subtags(tag);
    let languages = vectorcraft_doc::setup::LANGUAGES;
    // The listed tag that `tag` starts with, the longest one (`sr-Latn` for `sr-latn-rs`), else the
    // first of the same language (`en-US` for `en-au`).
    let known = languages
        .iter()
        .filter(|(_, t, _)| wanted.starts_with(&subtags(t)))
        .max_by_key(|(_, t, _)| t.len())
        .or_else(|| languages.iter().find(|(_, t, _)| subtags(t).first() == wanted.first()))
        .map(|(name, _, _)| label(name).to_string());
    match (known, own) {
        (Some(k), Some(o)) if k != o => format!("{k} ({o})"),
        (Some(k), _) => k,
        (None, Some(o)) => o,
        (None, None) => shown(tag, MAX_NAME),
    }
}

/// What a pack gives the documents, as the list says it: hyphenation only where they read its patterns.
fn provides(p: &Pack) -> String {
    match (p.spelling, p.hyphenates()) {
        (true, true) => tl!("Spelling and hyphenation").to_string(),
        (true, false) => tl!("Spelling").to_string(),
        (false, true) => tl!("Hyphenation").to_string(),
        (false, false) => String::new(),
    }
}

/// Once a frame: announces the installs that ended, and installs the pack the bar asked the list for once it
/// arrives.
pub(crate) fn tick(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if !app.language_packs.refused.is_empty() && packs::backend().is_some_and(|b| b.downloads_on()) {
        // Downloading came on (Refresh List, the bar, another Craft app): the refusals no longer hold.
        let refused = std::mem::take(&mut app.language_packs.refused);
        app.language_packs.errors.retain(|key, _| !refused.contains(key));
    }
    let status = packs::status();
    let now: BTreeSet<String> = status.installing.iter().map(|(l, _, _)| l.clone()).collect();
    let ended: Vec<String> = app.language_packs.running.difference(&now).cloned().collect();
    // The installs running now, an agent's too, and the ones the window started that haven't ended.
    app.language_packs.running = now;
    if !ended.is_empty() {
        for locale in ended {
            // The status bar is a live region: the end is announced wherever focus is.
            announce_end(app, &locale, status.errors.get(&locale).map(String::as_str), None);
        }
        app.language_packs.missing = None;
    }
    if status.refreshing {
        return;
    }
    let Some(tag) = app.language_packs.wanted.take() else { return };
    app.language_packs.index = None;
    app.language_packs.missing = None;
    if let Some(e) = status.errors.get("") {
        let error = shown_error(e);
        app.language_packs.fail(tag, crate::i18n::fmt(tl!(NO_LIST), &[("error", &error)]));
        announce(app, &crate::i18n::fmt(NO_LIST, &[("error", &error)]), None);
    } else if let Some(pack) = packs::pack_for_tag(&tag, &packs::available()).cloned() {
        // The person's click asked for it, and turned downloading on.
        install(app, &pack.locale);
        // The session already checked for work this frame. Wake it even if the install ends before the next check.
        ctx.request_repaint();
    } else {
        let name = english_language_name(&tag, None);
        announce(app, &crate::i18n::fmt(tl_later!("There is no Language pack for {language} yet."), &[("language", &name)]), None);
    }
}

/// Handles the shared consent decision and remembers which messages are only temporary refusals.
fn consent(app: &mut VectorcraftApp, ui: &Ui, injected: bool, key: &str) -> bool {
    app.language_packs.clear(key);
    let Some(backend) = packs::backend() else { return false };
    let decision = language_packs::consent(backend.downloads_on(), injected, packs::enable_downloads);
    if let Some(message) = decision.message(&Env::of(ui).words::<LanguagePackWords>()) {
        app.language_packs.fail(key, message);
        if decision == Consent::Refused {
            app.language_packs.refused.insert(key.to_string());
        }
    }
    decision.is_on()
}

/// `proof.installPack` for `locale`; a refusal is kept for its row. An install that started is watched from now on,
/// so its end is announced even when it ends before the next frame looks; one that is done already is announced now.
fn install(app: &mut VectorcraftApp, locale: &str) {
    app.language_packs.clear(locale);
    match app.run("proof.installPack", json!({ "locale": locale })) {
        Ok(r) if r["installed"] == true => announce_end(app, locale, None, r["warning"].as_str()),
        Ok(_) => {
            app.language_packs.running.insert(locale.to_string());
        }
        Err(e) => {
            app.language_packs.fail(locale.to_string(), shown_error(&e));
            announce_end(app, locale, Some(&e), None);
        }
    }
    app.language_packs.missing = None;
}

/// Shows the English `message` about a pack in the status bar with the `warning` of the command's reply. An install in the
/// background has no such reply: a warning that the bar shows about type its pack laid out again stays beside `message`.
fn announce(app: &mut VectorcraftApp, message: &str, warning: Option<&str>) {
    let shown = app.ui.status.ends_with(FONT_REFLOW_SELECTION_WARNING).then_some(FONT_REFLOW_SELECTION_WARNING);
    match warning.or(shown) {
        Some(warning) => app.status_with_command_warnings(&[message, warning]),
        None => app.status(message),
    }
}

/// Says in the status bar, a live region, that the install of `locale` ended: installed, or its `error`.
fn announce_end(app: &mut VectorcraftApp, locale: &str, error: Option<&str>, warning: Option<&str>) {
    let own = packs::installed().into_iter().find(|i| i.locale == locale).map(|i| i.name);
    let name = english_language_name(locale, own.as_deref());
    let message = match error {
        Some(e) => {
            crate::i18n::fmt(tl_later!("Couldn't install the {language} Language pack: {error}"), &[("language", &name), ("error", &shown_error(e))])
        }
        None => crate::i18n::fmt(tl_later!("The {language} Language pack is installed."), &[("language", &name)]),
    };
    announce(app, &message, warning);
}

/// Removes through `proof.removePack`; a failure is kept for its row and announced.
fn remove(app: &mut VectorcraftApp, locale: &str) {
    app.language_packs.clear(locale);
    let own = packs::installed().into_iter().find(|p| p.locale == locale).map(|p| p.name);
    let name = english_language_name(locale, own.as_deref());
    let removed = app.run("proof.removePack", json!({ "locale": locale }));
    let message = match &removed {
        Ok(_) => crate::i18n::fmt(tl_later!("The {language} Language pack is removed."), &[("language", &name)]),
        Err(e) => {
            let error = shown_error(e);
            app.language_packs.fail(locale.to_string(), error.clone());
            crate::i18n::fmt(tl_later!("Couldn't remove the {language} Language pack: {error}"), &[("language", &name), ("error", &error)])
        }
    };
    announce(app, &message, removed.as_ref().ok().and_then(|r| r["warning"].as_str()));
    app.language_packs.missing = None;
}

/// `proof.packs {refresh: true}` (fetching runs on the engine's thread); a refusal is kept under `key` → whether
/// the fetch started.
fn refresh(app: &mut VectorcraftApp, key: &str) -> bool {
    app.language_packs.index = None;
    match app.run("proof.packs", json!({ "refresh": true })) {
        Ok(_) => true,
        Err(e) => {
            app.language_packs.fail(key.to_string(), shown_error(&e));
            false
        }
    }
}

/// The index fetched last, read again only when a fetch starts or ends or the installed packs change.
fn index(app: &mut VectorcraftApp) -> Vec<Pack> {
    let key = (packs::status().refreshing, packs::index_generation(), packs::generation());
    if let Some((k, list)) = &app.language_packs.index
        && *k == key
    {
        return list.clone();
    }
    let list = packs::available();
    app.language_packs.index = Some((key, list.clone()));
    list
}

/// The failure to show for `locale` (`""`: the list): the window's own, else the engine's last.
fn error_of(app: &VectorcraftApp, errors: &BTreeMap<String, String>, locale: &str) -> Option<String> {
    app.language_packs.errors.get(locale).cloned().or_else(|| errors.get(locale).map(|e| shown_error(e)))
}

/// The share of an install done, from its bytes (`total` 0: not known yet).
fn fraction(done: u64, total: u64) -> f32 {
    if total == 0 { 0.0 } else { (done.min(total) as f64 / total as f64) as f32 }
}

/// "Installing… 40%" for an install's bytes.
fn installing_text(done: u64, total: u64) -> String {
    let percent = (fraction(done, total) * 100.0).round().to_string();
    crate::i18n::fmt(tl!("Installing… {percent}%"), &[("percent", &percent)])
}

/// The desktop part of Preferences › Language Packs ([`super::page`]).
pub(super) fn page(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(backend) = packs::backend() else {
        Notice::new(Tone::Warn, tl!("Language packs aren't available: there is no font store folder for this user.")).show(ui);
        return;
    };
    let injected = injected(ui.ctx());
    let status = packs::status();
    let list = index(app);
    let installed = packs::installed();
    if !backend.downloads_on() {
        Text::new(tl!("Downloading is off. Install or Refresh List turns it on, for every Craft app.")).show(ui);
    }
    if let Some(test) = backend.index_override() {
        Notice::new(Tone::Warn, crate::i18n::fmt(tl!("Packs come from a test list: {source}"), &[("source", &shown_error(&test))])).show(ui);
    }
    let mut refresh_clicked = false;
    Row::new().wrap(true).show(ui, |ui, _| {
        refresh_clicked |= Button::new(tl!("Refresh List")).enabled(!status.refreshing).show(ui).clicked();
        if status.refreshing {
            Text::new(tl!("Getting the list of languages…")).show(ui);
        }
    });
    if let Some(e) = error_of(app, &status.errors, "") {
        let message = crate::i18n::fmt(tl!(NO_LIST), &[("error", &e)]);
        Notice::new(Tone::Bad, message).announce(Politeness::Assertive).show(ui);
    }

    // The installed packs, whether or not the list has them (another app may have installed one from a newer list).
    Text::new(tl!("Installed")).show(ui);
    if installed.is_empty() {
        Text::new(tl!("No Language packs are installed.")).show(ui);
    }
    let mut remove_clicked: Option<String> = None;
    for pack in &installed {
        let name = language_name(&pack.locale, Some(&pack.name));
        Row::new().wrap(true).show(ui, |ui, _| {
            Text::new(name.clone()).show(ui);
            Text::new(shown(&pack.licence, MAX_NAME)).show(ui);
            if Button::new(tl!("Remove")).show(ui).clicked() {
                remove_clicked = Some(pack.locale.clone());
            }
        });
        if let Some(e) = error_of(app, &status.errors, &pack.locale) {
            Notice::new(Tone::Bad, e).announce(Politeness::Assertive).show(ui);
        }
    }

    Text::new(tl!("Available")).show(ui);
    if list.is_empty() && !status.refreshing {
        Text::new(tl!("The list of Language packs hasn't been fetched yet: Refresh List gets it.")).show(ui);
    }
    let mut install_clicked: Option<String> = None;
    for pack in list.iter().filter(|p| !installed.iter().any(|i| i.locale == p.locale)) {
        let name = language_name(&pack.locale, Some(&pack.name));
        let running = status.installing.iter().find(|(l, _, _)| *l == pack.locale).map(|(_, d, t)| (*d, *t));
        let details: Vec<String> =
            [size_text(ui, pack.size), provides(pack), shown(&pack.licence, MAX_NAME)].into_iter().filter(|s| !s.is_empty()).collect();
        Row::new().wrap(true).show(ui, |ui, _| {
            Text::new(name.clone()).show(ui);
            Text::new(details.join(" · ")).show(ui);
            match running {
                Some((done, total)) => {
                    Progress::new(fraction(done, total)).show(ui);
                    Text::new(installing_text(done, total)).show(ui);
                }
                None => {
                    if Button::new(tl!("Install")).show(ui).clicked() {
                        install_clicked = Some(pack.locale.clone());
                    }
                }
            }
        });
        if let Some(e) = error_of(app, &status.errors, &pack.locale) {
            Notice::new(Tone::Bad, e).announce(Politeness::Assertive).show(ui);
        }
    }
    if refresh_clicked && consent(app, ui, injected, "") {
        refresh(app, "");
    }
    if let Some(locale) = remove_clicked {
        remove(app, &locale);
    }
    if let Some(locale) = install_clicked
        && consent(app, ui, injected, &locale)
    {
        install(app, &locale);
    }
}

/// What the bar offers for the front document, worked out again when the document, the installed packs or the
/// list change (at most once a [`MISSING_REFRESH_SECS`] while the document is being edited).
fn missing(app: &mut VectorcraftApp, ctx: &egui::Context) -> Vec<Missing> {
    let now = ctx.input(|i| i.time);
    let Some(st) = app.session.active() else { return Vec::new() };
    let key = MissingKey {
        document: st.uid,
        revision: st.revision,
        generation: packs::generation(),
        refreshing: packs::status().refreshing,
        index: packs::index_generation(),
    };
    if let Some((k, at, m)) = &app.language_packs.missing {
        let only_edited = k.document == key.document && k.generation == key.generation && k.refreshing == key.refreshing && k.index == key.index;
        if *k == key {
            return m.clone();
        }
        let age = now - *at;
        if only_edited && age < MISSING_REFRESH_SECS {
            // Stale for an edit: a frame comes once it may be worked out again, even with no input by then.
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((MISSING_REFRESH_SECS - age).max(0.0)));
            return m.clone();
        }
    }
    let m = vectorcraft_engine::cmd::packs::missing(&app.session);
    app.language_packs.missing = Some((key, now, m.clone()));
    m
}

/// The key a bar is closed under: its pack's locale, else (before the list) its language tag.
fn offer_key(m: &Missing) -> String {
    m.pack.as_ref().map_or_else(|| m.tag.clone(), |p| p.locale.clone())
}

/// The offer the bar shows for the front document: the first language missing a pack whose bar wasn't closed.
fn shown_offer(app: &mut VectorcraftApp, ctx: &egui::Context) -> Option<Missing> {
    packs::backend()?;
    let document = app.session.active()?.uid;
    missing(app, ctx).into_iter().find(|m| {
        let closed = |key: String| app.language_packs.dismissed.contains(&(document, key));
        !closed(offer_key(m)) && !closed(m.tag.clone())
    })
}

/// The missing-pack bar at the foot of the canvas `area`: "<Language> spelling needs a Language pack.", or
/// "<Language> spelling and hyphenation need a Language pack." where hyphenation needs it too, or "A Language pack
/// matches this type better: <Language>." where it would replace an installed one. It has Install (and the size) when
/// the list has the pack, else Get Language Pack, which fetches the list and then installs it. Closing it hides it for
/// that language in this document.
pub(crate) fn bar(app: &mut VectorcraftApp, ui: &mut Ui, area: egui::Rect) {
    let Some(offer) = shown_offer(app, &ui.ctx().clone()) else { return };
    let Some(document) = app.session.active().map(|st| st.uid) else { return };
    let status = packs::status();
    let name = language_name(&offer.tag, offer.pack.as_ref().map(|p| p.name.as_str()));
    let needs = if offer.replaces_pack {
        tl!("A Language pack matches this type better: {language}.")
    } else if offer.hyphenation {
        tl!("{language} spelling and hyphenation need a Language pack.")
    } else {
        tl!("{language} spelling needs a Language pack.")
    };
    let message = crate::i18n::fmt(needs, &[("language", &name)]);
    let key = offer_key(&offer);
    let running = status.installing.iter().find(|(l, _, _)| *l == key).map(|(_, d, t)| (*d, *t));
    let fetching = offer.pack.is_none() && (status.refreshing || app.language_packs.wanted.is_some());
    let error = error_of(app, &status.errors, &key);
    let bar_offer = offer.pack.as_ref().map_or(BarOffer::Get, |pack| BarOffer::install(pack.size));
    let state = match running {
        Some((done, total)) => BarState::installing(done, total),
        None if fetching => BarState::Fetching,
        None => BarState::Idle,
    };
    // A child that allocates nothing in the canvas, at its foot and clear of the isolation bar.
    let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(area.shrink(8.0)).layout(egui::Layout::bottom_up(egui::Align::Center)));
    let response = MissingPackBar::new(message, bar_offer).state(state).error(error).show(&mut bar_ui);
    if response.dismissed {
        app.language_packs.dismissed.insert((document, key.clone()));
    }
    if response.clicked && consent(app, &bar_ui, response.injected, &key) {
        match &offer.pack {
            Some(p) => install(app, &p.locale),
            None => {
                if refresh(app, &key) {
                    app.language_packs.wanted = Some(offer.tag.clone());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
