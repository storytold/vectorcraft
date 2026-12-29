//! The Missing Fonts dialog's downloads: which of the document's fonts the font list has, with their source and
//! license, and Download for one or all of them ([`crate::font_downloads`]). The list is on this computer, so the
//! dialog requests nothing before a download starts: with Download or, once the person has turned downloads on, with
//! automation's `download`. Closing the dialog stops its download. When the Fonts panel updates the list, or a source
//! is added or removed, the dialog looks its fonts up again.
//!
//! Fields: `downloadable` (`{family, style, source, addedSource, license, size}` of each font that can be downloaded;
//! `addedSource` is true for a source the person added, which nobody reviewed),
//! `downloadAccess` (`on`, `notChosen`, `off`, or empty where there is no font store), `downloadState` (empty,
//! `reading`, `downloading` or `stopping`), `downloadProgress` (`{done, total}` in bytes, while it runs),
//! `downloadErrors` (`{family, style, error}` of each font the last download failed for), `downloadError` (why the
//! dialog's last Download or Turn On Font and Language Pack Downloads was refused, or else why the font list can't be
//! read), `download` (set it and confirm to download: `true` for every font that can be, or an array of `{family, style}`) and
//! `stopDownload` (set it and confirm to stop the download). Both action fields read `false` when unset.

use std::collections::{HashMap, HashSet};

use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::contract::{Politeness, Props as _, Show as _, ShowContainer as _, clicked};
use craft::ui::dialog::{DialogId, FieldRefusal, dialog_id};
use craft::ui::display::{Progress as ProgressBar, Shade, Text};
use craft::ui::layout_components::Row;
use craft::ui::notices::Notice;
use craft::ui::patterns::language_packs::{injected, shown, shown_error, size_text};
use egui::Ui;
use serde_json::{Value, json};

use super::{FoundFiles, KIND, MissingFontsDialog, POLL, State, missing_rows};
use crate::VectorcraftApp;
use crate::font_downloads::{self, Access, Caller, End, Font, Offer, Progress};

/// Most characters of a font's or a source's name shown.
const MAX_NAME: usize = 80;

const NO_DOWNLOAD_RUNNING: &str = "No download is running";
pub(crate) const STYLE_NOT_FOUND: &str = "the file was downloaded, but this style still isn't available";

/// What the dialog shows and edits about downloads.
#[derive(Clone, Default)]
pub(super) struct Part {
    /// Whether downloads are allowed. `None` where there is no font store.
    access: Option<Access>,
    /// The window's focus on the last pass through `follow`.
    last_focused: Option<bool>,
    /// `offers` were looked up for the dialog's fonts.
    looked_up: bool,
    /// The font list they were looked up in, or that could not be read ([`font_downloads::Runtime::list_version`]).
    list_version: u64,
    /// The dialog's fonts that can be downloaded.
    offers: Vec<(Font, Offer)>,
    /// Why the font list can't be read.
    list_error: Option<String>,
    /// The font list is being read.
    reading: bool,
    /// The download the dialog started.
    job: Option<u64>,
    progress: Option<Progress>,
    /// A download runs, this dialog's or one of a closed dialog that is stopping.
    busy: bool,
    /// The fonts the last download failed for, and why.
    errors: Vec<(Font, String)>,
    /// The fonts of the last download, each with the offer it was started for.
    tried: Vec<(Font, Offer)>,
    /// Why the last download did not start.
    refusal: Option<String>,
    /// The fonts to download next, each as it was offered when it was chosen.
    wanted: Vec<(Font, Offer)>,
    /// Automation asked to stop the download.
    stop: bool,
}

/// What the dialog asks about downloads, which needs the app.
#[derive(Clone, Copy)]
pub(super) enum Ask {
    /// Download [`Part::wanted`].
    Download(Caller),
    Stop,
    TurnOn(Caller),
}

fn font_of(row: &Value) -> Font {
    let text = |key: &str| row[key].as_str().unwrap_or_default().to_string();
    Font { family: text("family"), style: text("style") }
}

/// Who clicks in this pass: the person, or an agent whose input is injected.
pub(crate) fn caller(ui: &Ui) -> Caller {
    if injected(ui.ctx()) { Caller::Agent } else { Caller::User }
}

/// Why a download failed or did not start, `error` in English, as shown.
pub(crate) fn translated(error: &str) -> String {
    shown_error(&crate::i18n::message(crate::i18n::current(), error))
}

/// The name of `access` for automation; empty where there is no font store.
pub(crate) fn access_name(access: Option<Access>) -> &'static str {
    match access {
        Some(Access::On) => "on",
        Some(Access::NotChosen) => "notChosen",
        Some(Access::Off) => "off",
        None => "",
    }
}

/// The name of `font`, as shown.
pub(crate) fn name(font: &Font) -> String {
    shown(&format!("{} {}", font.family, font.style), MAX_NAME)
}

/// Where `offer` comes from, its license and its size.
pub(crate) fn details(ui: &Ui, offer: &Offer) -> String {
    let text = if offer.added {
        tl!("Can be downloaded from {source}, a source you added (license {license}, {size})")
    } else {
        tl!("Can be downloaded from {source} (license {license}, {size})")
    };
    crate::i18n::fmt(
        text,
        &[("source", &shown(&offer.source, MAX_NAME)), ("license", &shown(&offer.license, MAX_NAME)), ("size", &size_text(ui, offer.size))],
    )
}

/// What Download does while downloads are `access`, with Turn On Font and Language Pack Downloads once they are off →
/// whether that was pressed.
pub(crate) fn explain(ui: &mut Ui, access: Option<Access>) -> bool {
    match access {
        Some(Access::On) => {
            Text::new(tl!("Download gets the font files from the internet and installs them for every Craft app.")).shade(Shade::Muted).show(ui);
        }
        Some(Access::NotChosen) => {
            Text::new(tl!(
                "Download gets the font files from the internet and installs them for every Craft app. It also turns on font and language pack downloads in every Craft app."
            ))
            .shade(Shade::Muted)
            .show(ui);
        }
        Some(Access::Off) => {
            Notice::new(Tone::Warn, tl!("Font and language pack downloads are turned off in every Craft app.")).show(ui);
            return clicked(&Button::new(tl!("Turn On Font and Language Pack Downloads")).id_salt("downloads-on").show(ui));
        }
        None => {}
    }
    false
}

/// The running download with Stop Download → whether that was pressed.
pub(crate) fn running(ui: &mut Ui, progress: Progress) -> bool {
    let fraction = if progress.total == 0 { 0.0 } else { (progress.done as f64 / progress.total as f64) as f32 };
    let mut stop = false;
    Row::new().wrap(true).show(ui, |ui, _| {
        ProgressBar::new(fraction).label(tl!("Font download")).show(ui);
        let status = if progress.stopping { tl!("Stopping…") } else { tl!("Downloading…") };
        Notice::new(Tone::Neutral, status).announce(Politeness::Polite).show(ui);
        if !progress.stopping {
            let percent = (fraction * 100.0).floor().to_string();
            Text::new(crate::i18n::fmt(tl!("{percent}%"), &[("percent", &percent)])).show(ui);
        }
        stop = clicked(&Button::new(tl!("Stop Download")).id_salt("stop-download").enabled(!progress.stopping).show(ui));
    });
    stop
}

/// `list` by font: the first entry of each.
fn by_font<T>(list: &[(Font, T)]) -> HashMap<&Font, &T> {
    let mut first = HashMap::with_capacity(list.len());
    for (font, value) in list {
        first.entry(font).or_insert(value);
    }
    first
}

/// What the rows of the missing fonts show about downloads ([`row`]).
pub(super) struct Rows<'a> {
    part: &'a Part,
    offers: HashMap<&'a Font, &'a Offer>,
    errors: HashMap<&'a Font, &'a String>,
}

/// The font whose Download was pressed, as it was offered.
pub(super) struct Wanted(Font, Offer);

impl Part {
    /// Looks the fonts up again when the list version changes. The last offers stay until the lookup finishes.
    fn follow_list(&mut self, version: u64) {
        if self.list_version != version {
            self.list_version = version;
            self.looked_up = false;
            self.list_error = None;
        }
    }

    pub(super) fn running(&self) -> bool {
        self.progress.is_some()
    }

    /// The offers and errors by font, for [`row`].
    pub(super) fn rows(&self) -> Rows<'_> {
        Rows { part: self, offers: by_font(&self.offers), errors: by_font(&self.errors) }
    }

    /// Asks for the font whose Download was pressed, when one was.
    pub(super) fn want(&mut self, ui: &Ui, wanted: Option<Wanted>) -> Option<Ask> {
        let Wanted(font, offer) = wanted?;
        self.wanted = vec![(font, offer)];
        Some(Ask::Download(caller(ui)))
    }

    /// Drops the errors of fonts that are now offered from another file than the one that failed.
    fn drop_old_errors(&mut self) {
        let (offers, tried) = (by_font(&self.offers), by_font(&self.tried));
        self.errors.retain(|(font, _)| offers.get(font).is_none_or(|now| tried.get(font).is_some_and(|tried| tried.file == now.file)));
    }

    fn may_start(&self) -> bool {
        !self.busy && self.looked_up && self.access != Some(Access::Off)
    }

    /// What automation's fields ask for once the dialog is confirmed.
    pub(super) fn asked(&self) -> Option<Ask> {
        if self.stop {
            Some(Ask::Stop)
        } else if self.wanted.is_empty() {
            None
        } else {
            Some(Ask::Download(Caller::Agent))
        }
    }

    pub(super) fn check_confirm(&mut self, app: &VectorcraftApp) -> Result<(), String> {
        let result = match self.asked() {
            Some(Ask::Download(caller)) => check_roots(app, caller).and_then(|()| app.font_downloads.check_start(caller, self.access)),
            Some(Ask::Stop) if !self.running() => Err(NO_DOWNLOAD_RUNNING.to_string()),
            _ => Ok(()),
        };
        if result.is_err() {
            self.wanted.clear();
            self.stop = false;
        }
        result
    }

    /// Adds the fields automation sees to `fields`.
    pub(super) fn json(&self, fields: &mut Value) {
        let named = |font: &Font| json!({ "family": font.family, "style": font.style });
        fields["downloadable"] = self
            .offers
            .iter()
            .map(|(font, offer)| {
                json!({
                    "family": font.family, "style": font.style,
                    "source": offer.source, "addedSource": offer.added, "license": offer.license, "size": offer.size,
                })
            })
            .collect();
        fields["downloadAccess"] = json!(access_name(self.access));
        fields["downloadState"] = json!(match self.progress {
            Some(progress) if progress.stopping => "stopping",
            Some(_) => "downloading",
            None if self.reading => "reading",
            None => "",
        });
        if let Some(progress) = self.progress {
            fields["downloadProgress"] = json!({ "done": progress.done, "total": progress.total });
        }
        fields["downloadErrors"] =
            self.errors.iter().map(|(font, error)| json!({ "family": font.family, "style": font.style, "error": error })).collect();
        if let Some(error) = self.refusal.as_ref().or(self.list_error.as_ref()) {
            fields["downloadError"] = json!(error);
        }
        fields["download"] = if self.wanted.is_empty() { json!(false) } else { self.wanted.iter().map(|(font, _)| named(font)).collect() };
        fields["stopDownload"] = json!(self.stop);
    }

    /// Sets `download` or `stopDownload`; `None` for a field that isn't one of them.
    pub(super) fn set(&mut self, field: &str, value: &Value) -> Option<Result<(), String>> {
        let rejected = || Err(FieldRefusal::Rejects(value).message(field));
        Some(match (field, value) {
            ("stopDownload", Value::Bool(on)) => {
                self.stop = *on;
                if *on {
                    self.wanted.clear();
                }
                Ok(())
            }
            ("download", Value::Bool(false)) => {
                self.wanted.clear();
                Ok(())
            }
            ("download", Value::Bool(true)) if !self.offers.is_empty() => {
                self.wanted = self.offers.clone();
                self.stop = false;
                Ok(())
            }
            ("download", Value::Array(fonts)) if !fonts.is_empty() => {
                let offers = by_font(&self.offers);
                let named = |font: &Value| {
                    let keys = font.as_object().is_some_and(|o| o.len() == 2) && font["family"].is_string() && font["style"].is_string();
                    let font = font_of(font);
                    let offer = offers.get(&font).copied().filter(|_| keys)?.clone();
                    Some((font, offer))
                };
                match fonts.iter().map(named).collect::<Option<Vec<_>>>() {
                    Some(fonts) => {
                        self.wanted = fonts;
                        self.stop = false;
                        Ok(())
                    }
                    None => rejected(),
                }
            }
            ("download" | "stopDownload", _) => rejected(),
            _ => return None,
        })
    }
}

/// Under the missing font `f`: where it can be downloaded from, with its button, and why its last download failed.
/// Returns the font when its button was pressed.
pub(super) fn row(ui: &mut Ui, rows: &Rows, f: &Value) -> Option<Wanted> {
    let (part, font) = (rows.part, font_of(f));
    if let Some(error) = rows.errors.get(&font) {
        let text = crate::i18n::fmt(tl!("Couldn't download this font: {error}"), &[("error", &translated(error))]);
        Notice::new(Tone::Bad, text).announce(Politeness::Assertive).show(ui);
    }
    let Some(&offer) = rows.offers.get(&font) else {
        if part.looked_up {
            Text::new(tl!("Not available to download")).shade(Shade::Muted).show(ui);
        }
        return None;
    };
    let label = crate::i18n::fmt(tl!("Download {font}"), &[("font", &name(&font))]);
    let mut pressed = false;
    Row::new().wrap(true).show(ui, |ui, _| {
        Text::new(details(ui, offer)).shade(Shade::Muted).show(ui);
        let id = format!("download {} {}", font.family, font.style);
        pressed = clicked(&Button::new(label.clone()).id_salt(id).enabled(part.may_start()).show(ui));
    });
    pressed.then(|| Wanted(font, offer.clone()))
}

/// Explain what downloading does before the first per-font button.
pub(super) fn consent(ui: &mut Ui, part: &Part) -> Option<Ask> {
    (!part.offers.is_empty() && explain(ui, part.access)).then(|| Ask::TurnOn(caller(ui)))
}

/// Under the fonts: Download All, lookup errors and any running download.
pub(super) fn foot(ui: &mut Ui, part: &mut Part) -> Option<Ask> {
    if let Some(error) = &part.list_error {
        let text = crate::i18n::fmt(tl!("The list of fonts to download couldn't be read: {error}"), &[("error", &translated(error))]);
        Notice::new(Tone::Warn, text).show(ui);
    }
    let mut ask = None;
    if part.offers.len() > 1 && clicked(&Button::new(tl!("Download All")).id_salt("download-all").enabled(part.may_start()).show(ui)) {
        part.wanted = part.offers.clone();
        ask = Some(Ask::Download(caller(ui)));
    }
    if part.progress.is_some_and(|progress| running(ui, progress)) {
        ask = Some(Ask::Stop);
    }
    if let Some(refusal) = &part.refusal {
        Notice::new(Tone::Bad, translated(refusal)).announce(Politeness::Assertive).show(ui);
    }
    ask
}

/// Runs what the dialog asked; whether the dialog opens again. A refusal is kept for the dialog to show.
pub(super) fn settle(app: &mut VectorcraftApp, state: &mut State, ask: Ask) -> Result<bool, String> {
    let wanted = std::mem::take(&mut state.download.wanted);
    state.download.stop = false;
    state.download.refusal = None;
    let done = match ask {
        Ask::Stop => {
            if state.download.job.is_some() {
                app.font_downloads.stop();
            }
            Ok(true)
        }
        Ask::TurnOn(caller) => app.font_downloads.turn_on(caller).map(|()| true),
        Ask::Download(caller) => start(app, state, caller, wanted),
    };
    state.download.access = app.font_downloads.access();
    state.download.refusal = done.as_ref().err().cloned();
    done
}

/// Refuses an agent limited to its automation roots, which the font store is outside of.
pub(crate) fn check_roots(app: &VectorcraftApp, caller: Caller) -> Result<(), String> {
    if caller == Caller::Agent && app.automation_roots.is_some() {
        return Err("Font downloads are written into the font store the Craft apps share, outside the automation roots".to_string());
    }
    Ok(())
}

fn start(app: &mut VectorcraftApp, state: &mut State, caller: Caller, mut wanted: Vec<(Font, Offer)>) -> Result<bool, String> {
    check_roots(app, caller)?;
    // A font installed since the dialog opened is not downloaded.
    let fonts = missing_rows(app, state.uid).map(<[Value]>::to_vec).unwrap_or_default();
    let missing: HashSet<Font> = fonts.iter().map(font_of).collect();
    wanted.retain(|(font, _)| missing.contains(font));
    set_fonts(state, fonts);
    if wanted.is_empty() {
        app.status("The fonts are available now, so nothing was downloaded");
        return Ok(!state.fonts.is_empty());
    }
    state.download.job = Some(app.font_downloads.start(caller, state.download.access, wanted.clone())?);
    state.download.tried = wanted;
    state.download.errors.clear();
    Ok(true)
}

/// Lists `fonts` in the dialog; the files found for fonts that are gone go with them.
fn set_fonts(state: &mut State, fonts: Vec<Value>) {
    let listed: HashSet<Font> = fonts.iter().map(font_of).collect();
    let gone: Vec<&Value> = state.fonts.iter().filter(|old| !listed.contains(&font_of(old))).collect();
    let found = FoundFiles::new(&state.found);
    let files_gone: HashSet<&Value> = gone.iter().flat_map(|font| found.of(font)).collect();
    let files_left: HashSet<&Value> = fonts.iter().flat_map(|font| found.of(font)).collect();
    let chosen: Vec<Value> = state.chosen.iter().filter(|file| !files_gone.contains(file) || files_left.contains(file)).cloned().collect();
    state.chosen = chosen;
    let gone: HashSet<Font> = gone.into_iter().map(font_of).collect();
    state.found.retain(|row| !gone.contains(&font_of(row)));
    state.download.looked_up = false;
    state.download.offers.retain(|(font, _)| listed.contains(font));
    state.fonts = fonts;
}

/// After a download ended: the open documents are laid out in the fonts it installed, as after Add Fonts, and the
/// dialog lists the fonts still missing, or closes when none is. While a script or a plug-in holds the documents, the
/// ended download waits.
pub(super) fn finish(app: &mut VectorcraftApp) {
    if app.session.script_running() || app.session.plugin_calls_open() {
        return;
    }
    let Some(End { id, fonts, stopped }) = app.font_downloads.take_end() else { return };
    let mut warning = None;
    if fonts.iter().any(|(_, result)| result.is_ok()) {
        match app.run("text.rescanFonts", json!({})) {
            Ok(r) => warning = r["warning"].as_str().filter(|w| !w.is_empty()).map(str::to_string),
            Err(e) => {
                app.status(e.clone());
                warning = Some(e);
            }
        }
    }
    let retype_style_missing = crate::panels::retype::similar::ended(app, id, &fonts);
    let dialogs = app.dialogs();
    let open = dialogs.as_ref().and_then(|d| d.with(|h| h.get::<MissingFontsDialog>().map(|d| (d.state.uid, d.state.download.job))));
    let left = open.map(|(uid, _)| missing_rows(app, uid).map(<[Value]>::to_vec).unwrap_or_default());
    let still_missing: HashSet<Font> = left.iter().flatten().map(font_of).collect();
    let owns_job = open.is_some_and(|(_, job)| job == Some(id));
    let mut installed = 0;
    let mut errors: Vec<(Font, String)> = Vec::new();
    for (font, result) in fonts {
        match result {
            Ok(()) if owns_job && still_missing.contains(&font) => errors.push((font, STYLE_NOT_FOUND.to_string())),
            Ok(()) => installed += 1,
            Err(error) => errors.push((font, error)),
        }
    }
    if let Some(status) = status(installed, &errors, stopped, warning.as_deref(), retype_style_missing) {
        app.status(status);
    }
    let (Some(dialogs), Some(left)) = (dialogs, left) else { return };
    let empty = left.is_empty();
    dialogs.with(|h| {
        if let Some(dialog) = h.get_mut::<MissingFontsDialog>() {
            set_fonts(&mut dialog.state, left);
            if owns_job {
                let part = &mut dialog.state.download;
                (part.job, part.progress, part.errors) = (None, None, errors);
                part.drop_old_errors();
            }
        }
    });
    let ctx = app.ui_ctx.clone();
    if let (true, Some(ctx)) = (empty, &ctx) {
        // The answer is taken here: the next document's dialog may open in this frame.
        dialogs.with(|h| {
            h.cancel_by_id(ctx, own_id());
            let _ = h.take::<MissingFontsDialog>();
        });
        app.ui.pending_font_answer = None;
    }
    if let Some(ctx) = ctx {
        ctx.request_repaint();
    }
}

fn own_id() -> DialogId {
    dialog_id(KIND)
}

/// Reports the download outcome. Returns `None` when every font was downloaded and the rescan left a warning,
/// which the status bar already shows.
fn status(installed: u64, errors: &[(Font, String)], stopped: bool, warning: Option<&str>, retype_style_missing: bool) -> Option<String> {
    let status = match (errors.first(), stopped) {
        _ if retype_style_missing => translated(STYLE_NOT_FOUND),
        (None, false) if warning.is_some() => return None,
        (None, false) => crate::i18n::msg_n(installed, "{n} font was downloaded", "{n} fonts were downloaded", &[]),
        (None, true) => crate::i18n::msg_n(
            installed,
            "The download was stopped after {n} font was downloaded",
            "The download was stopped after {n} fonts were downloaded",
            &[],
        ),
        (Some((font, error)), _) => {
            let reason = format!("{} {}: {error}", font.family, font.style);
            let args = [("failed", errors.len().to_string()), ("reason", reason)];
            let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
            if stopped {
                crate::i18n::msg_n(
                    installed,
                    "The download was stopped after {n} font was downloaded; {failed} couldn't be downloaded: {reason}",
                    "The download was stopped after {n} fonts were downloaded; {failed} couldn't be downloaded: {reason}",
                    &args,
                )
            } else {
                crate::i18n::msg_n(
                    installed,
                    "{n} font was downloaded; {failed} couldn't be downloaded: {reason}",
                    "{n} fonts were downloaded; {failed} couldn't be downloaded: {reason}",
                    &args,
                )
            }
        }
    };
    Some(match warning {
        Some(warning) => format!("{} {status}", crate::i18n::message(crate::i18n::current(), warning)),
        None => status,
    })
}

/// Looks up the open dialog's fonts, refreshes access on focus changes into the window, and tracks download progress.
/// A download stops when the dialog that started it closes; the Retype panel's goes on.
pub(super) fn follow(app: &mut VectorcraftApp) {
    let Some(dialogs) = app.dialogs() else { return };
    let open = dialogs.with(|h| h.get::<MissingFontsDialog>().map(|d| d.state.download.clone()));
    let mut progress = app.font_downloads.progress();
    let panel_job = app.similar_fonts.job();
    if progress.is_some_and(|p| panel_job != Some(p.id) && open.as_ref().is_none_or(|part| part.job != Some(p.id))) {
        app.font_downloads.stop();
        progress = app.font_downloads.progress();
    }
    // Until the download ends, also without the dialog: [`finish`] applies the fonts it installed.
    if let Some(ctx) = app.ui_ctx.as_ref().filter(|_| progress.is_some()) {
        ctx.request_repaint_after(POLL);
    }
    let Some(mut part) = open else {
        if !app.similar_fonts.reads_list() {
            app.font_downloads.release_list();
        }
        return;
    };
    let focused = app.ui_ctx.as_ref().is_some_and(|ctx| ctx.input(|input| input.focused));
    // Read the shared setting when the dialog opens or the window regains focus.
    if part.last_focused.is_none() || (focused && part.last_focused == Some(false)) {
        part.access = app.font_downloads.access();
    }
    part.last_focused = Some(focused);
    part.follow_list(app.font_downloads.list_version());
    let awaiting_list = !part.looked_up && part.list_error.is_none();
    if part.access.is_some() && !part.looked_up && part.list_error.is_none() {
        match app.font_downloads.index() {
            Ok(Some(list)) => {
                let fonts: Vec<Font> =
                    dialogs.with(|h| h.get::<MissingFontsDialog>().map(|d| d.state.fonts.iter().map(font_of).collect()).unwrap_or_default());
                part.offers = fonts.into_iter().filter_map(|font| font_downloads::offer(&list, &font).map(|offer| (font, offer))).collect();
                part.looked_up = true;
                part.drop_old_errors();
            }
            Ok(None) => {}
            Err(e) => {
                part.offers.clear();
                part.wanted.clear();
                part.list_error = Some(e);
            }
        }
        part.reading = app.font_downloads.reading();
    }
    part.busy = progress.is_some();
    part.progress = progress.filter(|p| part.job == Some(p.id));
    let reading = part.reading;
    let list_completed = awaiting_list && (part.looked_up || part.list_error.is_some());
    dialogs.with(|h| {
        if let Some(dialog) = h.get_mut::<MissingFontsDialog>() {
            dialog.state.download = part;
        }
    });
    if let Some(ctx) = app.ui_ctx.as_ref() {
        if reading {
            ctx.request_repaint_after(POLL);
        } else if list_completed {
            // The dialog was drawn before this lookup completed.
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests;
