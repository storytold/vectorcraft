//! Under the Retype panel's matching fonts: fonts that look like the selection and can be downloaded, when no font
//! here matches every shape. A table of letter shapes in the app finds them
//! ([`vectorcraft_engine::cmd::SimilarSearch`]) on a thread of its own, without a request, and the font list
//! names their source, license and size. Download gets one into the font store the Craft apps share
//! ([`crate::font_downloads`]), as the Missing Fonts dialog does and with the same consent; Apply Font then sets it on
//! the live text selected. They are similar fonts, not identified ones. `retype.list` has them under `similar`, and
//! `retype.downloadFont` and `retype.stopDownload` do what the buttons do.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use craft::behavior::{EditEvent, Mixed};
use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::contract::{Politeness, Props as _, Show as _, ShowContainer as _, clicked};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::layout_components::Row as Line;
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::runtime::focus::FocusRequest;
use craft::ui::style::TypeRole;
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::cancel::{self, CancelToken};
use vectorcraft_engine::cmd::{SimilarFont, SimilarResult, SimilarSearch};
use vectorcraft_text::{FontDb, FontMatch};

use crate::VectorcraftApp;
use crate::dialogs::missing_fonts::download::{self, STYLE_NOT_FOUND};
use crate::font_downloads::{self, Access, Caller, Font, Offer};

/// The most fonts listed.
const COUNT: usize = 10;
/// A search running on its thread.
struct Search {
    token: CancelToken,
    done: Receiver<Result<SimilarResult, String>>,
}

impl Drop for Search {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

/// What became of a listed font.
#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Offered,
    /// It is here now.
    Installed,
    /// Why its last download failed, in English.
    Failed(String),
}

/// A font listed.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    font: Font,
    offer: Offer,
    likeness: f64,
    state: State,
}

/// A download asked for: it starts once the font list is read.
struct Wanted {
    font: Font,
    /// What the list said about the font as it was asked for.
    offer: Offer,
    caller: Caller,
    /// Whether downloads were allowed, as the person saw it.
    shown: Option<Access>,
}

/// The download running.
struct Started {
    id: u64,
    /// What the list said about its font. A row can have another offer once the list changed.
    offer: Offer,
}

/// The similar fonts of the Retype panel's last search, and the download running.
#[derive(Default)]
pub(crate) struct Similar {
    search: Option<Search>,
    /// The fonts found, until the font list says where they come from.
    found: Vec<SimilarFont>,
    /// The fonts from the last lookup attempt, including those the font list did not contain.
    listed: Vec<SimilarFont>,
    /// The font list couldn't be read for `listed`, so the next one that is read lists them again.
    refresh_failed: bool,
    /// The font list they were looked up in ([`font_downloads::Runtime::list_version`]).
    list_version: u64,
    truncated: bool,
    /// Whether a search returned results successfully since the last reset.
    searched: bool,
    rows: Vec<Row>,
    font_generation: Option<u64>,
    /// Whether this search can offer font downloads.
    has_store: bool,
    /// The window's focus on the last poll.
    focused: bool,
    wanted: Option<Wanted>,
    /// The download running. It outlives the list it was asked from.
    job: Option<Started>,
    /// The row and focused Download button that asked for the download.
    download_focus: Option<(Font, egui::Id)>,
    /// Why the search failed or the last download did not start.
    refusal: Option<String>,
    /// Why the font list could not be read.
    list_error: Option<String>,
    /// The `area` and `members` of the last search.
    #[cfg(test)]
    asked: Option<(Option<craft_geom::Rect>, Vec<usize>)>,
}

impl Similar {
    fn access(&self, downloads: &font_downloads::Runtime) -> Option<Access> {
        if self.has_store { downloads.last_access() } else { None }
    }

    /// Does it need the font list, which nothing may release meanwhile?
    pub(crate) fn reads_list(&self) -> bool {
        !self.found.is_empty() || self.wanted.is_some()
    }

    /// Looks the listed fonts up again once the font list is another one than `version`'s.
    fn follow_list(&mut self, version: u64) {
        if std::mem::replace(&mut self.list_version, version) != version && self.found.is_empty() {
            self.found = self.listed.clone();
        }
    }

    /// Takes the fonts to look up in a font list that was read: those found, or those listed when the last read failed.
    fn take_found(&mut self) -> Vec<SimilarFont> {
        let again = std::mem::take(&mut self.refresh_failed) && self.found.is_empty();
        std::mem::take(if again { &mut self.listed } else { &mut self.found })
    }

    /// Lists `found` with what the font list says about each, without those that no built-in source has: the fonts
    /// compared are the built-in sources' ones. A row keeps its state when the file offered is the same.
    fn list(&mut self, found: Vec<SimilarFont>, index: &font_downloads::FontList) {
        let before = std::mem::take(&mut self.rows);
        self.rows = found
            .iter()
            .filter_map(|f| {
                let font = Font { family: f.family.clone(), style: f.style.clone() };
                let offer = font_downloads::offer(index, &font).filter(|offer| !offer.added)?;
                let same = before.iter().find(|row| row.font == font && row.offer.file == offer.file);
                let state = same.map_or(State::Offered, |row| row.state.clone());
                Some(Row { font, offer, likeness: f.likeness, state })
            })
            .collect();
        self.listed = found;
        self.font_generation = None;
    }

    fn searching(&self) -> bool {
        self.search.is_some() || !self.found.is_empty()
    }

    fn error(&self) -> Option<&str> {
        self.list_error.as_deref().or(self.refusal.as_deref())
    }

    /// The id of the download started here.
    pub(crate) fn job(&self) -> Option<u64> {
        self.job.as_ref().map(|job| job.id)
    }

    fn row(&mut self, font: &Font) -> Option<&mut Row> {
        self.rows.iter_mut().find(|row| row.font == *font)
    }
}

/// Is something running that a later frame picks up?
pub(crate) fn busy(app: &VectorcraftApp) -> bool {
    let similar = &app.similar_fonts;
    similar.searching() || similar.wanted.is_some() || similar.job.is_some()
}

/// Clears the list, and stops its search. A download asked for goes on.
pub(super) fn reset(app: &mut VectorcraftApp) {
    let Similar { job, wanted, focused, .. } = std::mem::take(&mut app.similar_fonts);
    app.similar_fonts = Similar { job, wanted, focused, ..Default::default() };
}

/// Is `font` here, in its own style?
fn here(font: &Font) -> bool {
    FontDb::global().resolve(&font.family, &font.style).is_some_and(|(_, m)| m == FontMatch::Exact)
}

/// Looks for fonts like the selection, for the list the panel was just filled with: only when no font matches every
/// shape, and where fonts can be downloaded. With `area`, for the shapes of the selection in that marquee, in
/// document points, and with `members`, for those of a group the scan found, by the numbers it gave them. A
/// marquee has both: its scan numbers the shapes in the marquee.
pub(super) fn look(app: &mut VectorcraftApp, area: Option<craft_geom::Rect>, members: &[usize]) {
    reset(app);
    let view = &app.ui.retype;
    // A marquee can hold no shape.
    if view.shapes == 0 || view.fonts.first().is_some_and(|f| f.matched >= view.shapes) {
        return;
    }
    app.similar_fonts.has_store = app.font_downloads.access().is_some();
    if !app.similar_fonts.has_store {
        return;
    }
    let Ok(search) = SimilarSearch::prepare_in(&app.session, area, members) else { return };
    #[cfg(test)]
    {
        app.similar_fonts.asked = Some((area, members.to_vec()));
    }
    let token = CancelToken::new();
    let (tx, done) = channel();
    let run = {
        let token = token.clone();
        move || {
            let r = vectorcraft_engine::guard::catch_panic(|| cancel::scope(&token, None, || search.run(COUNT)))
                .map_err(|msg| format!("internal error: {msg} (please report this bug)"))
                .and_then(|r| r.map_err(|e| e.to_string()));
            // The search may have been replaced meanwhile.
            let _ = tx.send(r);
        }
    };
    if crate::retype_runs::available(app) {
        if let Err(e) = std::thread::Builder::new().name("vectorcraft-similar".into()).spawn(run) {
            app.similar_fonts.refusal = Some(e.to_string());
            return;
        }
    } else {
        run();
    }
    app.similar_fonts.search = Some(Search { token, done });
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
}

/// Picks up search results and download requests and keeps row availability current.
pub(crate) fn poll(app: &mut VectorcraftApp) {
    poll_pending(app);
    let similar = &mut app.similar_fonts;
    if similar.rows.is_empty() {
        return;
    }
    let generation = FontDb::global().generation();
    if similar.font_generation != Some(generation) {
        similar.font_generation = Some(generation);
        for row in &mut similar.rows {
            if here(&row.font) {
                row.state = State::Installed;
            } else if row.state == State::Installed {
                row.state = State::Offered;
            }
        }
    }
}

fn poll_pending(app: &mut VectorcraftApp) {
    if let Some(ctx) = &app.ui_ctx {
        let focused = ctx.input(|i| i.focused);
        // Another app may have changed the shared setting.
        if focused && !app.similar_fonts.focused && !app.similar_fonts.rows.is_empty() {
            app.font_downloads.access();
        }
        app.similar_fonts.focused = focused;
    }
    if let (Some(ctx), Some((_, id))) = (&app.ui_ctx, &app.similar_fonts.download_focus)
        && ctx.memory(|mem| mem.focused().is_some_and(|focused| focused != *id))
    {
        app.similar_fonts.download_focus = None;
    }
    if let Some(search) = &app.similar_fonts.search {
        let found = match search.done.try_recv() {
            Ok(found) => found,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("the search for similar fonts ended unexpectedly".into()),
        };
        app.similar_fonts.search = None;
        match found {
            Ok(SimilarResult { fonts, truncated }) => {
                app.similar_fonts.found = fonts;
                app.similar_fonts.truncated = truncated;
                app.similar_fonts.searched = true;
            }
            Err(e) => app.similar_fonts.refusal = Some(e),
        }
    }
    app.similar_fonts.follow_list(app.font_downloads.list_version());
    if !app.similar_fonts.reads_list() {
        return;
    }
    let index = match app.font_downloads.index() {
        Ok(Some(index)) => index,
        Ok(None) => return,
        Err(e) => {
            let similar = &mut app.similar_fonts;
            if !similar.found.is_empty() {
                similar.listed = std::mem::take(&mut similar.found);
                similar.refresh_failed = true;
                similar.searched = false;
            }
            similar.wanted = None;
            similar.list_error = Some(e);
            similar.download_focus = None;
            return;
        }
    };
    let similar = &mut app.similar_fonts;
    similar.list_error = None;
    let found = similar.take_found();
    if !found.is_empty() {
        similar.list(found, &index);
        similar.searched = true;
    }
    if let Some(Wanted { font, offer, caller, shown }) = app.similar_fonts.wanted.take() {
        let started = app.font_downloads.start(caller, shown, vec![(font, offer.clone())]);
        app.font_downloads.access();
        match started {
            Ok(id) => app.similar_fonts.job = Some(Started { id, offer }),
            Err(e) => {
                app.similar_fonts.refusal = Some(e);
                app.similar_fonts.download_focus = None;
            }
        }
    }
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
}

/// Asks to download `font`, a listed one. `caller` is who asks, and `shown` whether downloads were allowed as they saw
/// it. Every refusal comes before a request.
fn download(app: &mut VectorcraftApp, caller: Caller, shown: Option<Access>, font: &Font) -> Result<(), String> {
    app.similar_fonts.refusal = None;
    download::check_roots(app, caller)?;
    if app.font_downloads.progress().is_some() || app.similar_fonts.wanted.is_some() {
        return Err(font_downloads::BUSY.into());
    }
    let access = app.font_downloads.access();
    let Some(row) = app.similar_fonts.row(font) else {
        return Err(crate::i18n::fmt("{family} {style} isn't one of the similar fonts listed", &[("family", &font.family), ("style", &font.style)]));
    };
    // Installed since it was listed.
    if here(font) {
        row.state = State::Installed;
        return Ok(());
    }
    match access {
        Some(Access::Off) => return Err(font_downloads::TURNED_OFF.into()),
        Some(Access::NotChosen) if caller == Caller::Agent => return Err(font_downloads::ONLY_THE_PERSON.into()),
        _ => {}
    }
    row.state = State::Offered;
    let offer = row.offer.clone();
    app.similar_fonts.wanted = Some(Wanted { font: font.clone(), offer, caller, shown });
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
    Ok(())
}

/// Stops the download started here.
fn stop(app: &mut VectorcraftApp) {
    app.similar_fonts.wanted = None;
    app.similar_fonts.download_focus = None;
    if app.font_downloads.progress().is_some_and(|p| app.similar_fonts.job() == Some(p.id)) {
        app.font_downloads.stop();
    }
}

/// Picks up this panel's completed download and reports whether a downloaded style is still missing. A failure is
/// shown only in a row that still offers the file that was tried.
pub(crate) fn ended(app: &mut VectorcraftApp, id: u64, fonts: &[(Font, Result<(), String>)]) -> bool {
    let Some(Started { offer, .. }) = app.similar_fonts.job.take_if(|job| job.id == id) else { return false };
    let mut style_missing = false;
    let mut installed = false;
    for (font, result) in fonts {
        let state = match result {
            Ok(()) if here(font) => {
                installed = true;
                State::Installed
            }
            Ok(()) => {
                style_missing = true;
                State::Failed(STYLE_NOT_FOUND.into())
            }
            Err(e) => State::Failed(e.clone()),
        };
        if let Some(row) = app.similar_fonts.row(font)
            && (state == State::Installed || row.offer.file == offer.file)
        {
            row.state = state;
        }
    }
    if !installed {
        app.similar_fonts.download_focus = None;
    }
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
    style_missing
}

/// `retype.downloadFont` and `retype.stopDownload`, which agents and scripts run.
pub(super) fn command(app: &mut VectorcraftApp, id: &str, p: &Value) -> Result<(), String> {
    if id == "retype.stopDownload" {
        stop(app);
        return Ok(());
    }
    let text = |key: &str| p.get(key).and_then(Value::as_str).map(str::to_string).ok_or_else(|| format!("`{key}` must be a string"));
    let font = Font { family: text("family")?, style: text("style")? };
    let shown = app.similar_fonts.access(&app.font_downloads);
    download(app, Caller::Agent, shown, &font)
}

/// `retype.list`'s `similar`.
pub(super) fn list(app: &VectorcraftApp) -> Value {
    let similar = &app.similar_fonts;
    let progress = app.font_downloads.progress().filter(|p| similar.job() == Some(p.id));
    let row = |row: &Row| {
        let (state, error) = match &row.state {
            State::Offered => ("offered", None),
            State::Installed => ("installed", None),
            State::Failed(e) => ("failed", Some(e)),
        };
        json!({
            "family": row.font.family, "style": row.font.style, "likeness": (row.likeness * 100.0).round() / 100.0,
            "source": row.offer.source, "license": row.offer.license, "size": row.offer.size, "state": state, "error": error,
        })
    };
    json!({
        "searching": similar.searching(),
        "truncated": similar.truncated,
        "fonts": similar.rows.iter().map(row).collect::<Vec<_>>(),
        "downloadAccess": download::access_name(similar.access(&app.font_downloads)),
        "downloading": similar.wanted.is_some() || progress.is_some(),
        "downloadProgress": progress.map(|p| json!({ "done": p.done, "total": p.total })),
        "error": similar.error(),
    })
}

/// What a click asks.
enum Ask {
    Download(Font, Option<egui::Id>),
    Apply(Font),
    Stop,
    TurnOn,
}

pub(super) fn shown(app: &VectorcraftApp) -> bool {
    let similar = &app.similar_fonts;
    !similar.rows.is_empty()
        || similar.error().is_some()
        || (similar.access(&app.font_downloads).is_some() && (similar.searching() || similar.searched))
        || app.font_downloads.progress().is_some_and(|p| similar.job() == Some(p.id))
}

pub(super) fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    if !shown(app) {
        return;
    }
    let progress = app.font_downloads.progress();
    let similar = &app.similar_fonts;
    let access = similar.access(&app.font_downloads);
    let own = progress.filter(|p| similar.job() == Some(p.id));
    let status = if access.is_none() {
        None
    } else if similar.searching() {
        Some(tl!("Looking for similar fonts to download…").to_string())
    } else if similar.searched {
        Some(if similar.rows.is_empty() {
            tl!("No similar fonts to download were found").to_string()
        } else {
            let message = crate::i18n::msg_n(
                similar.rows.len() as u64,
                "{n} similar font to download was found",
                "{n} similar fonts to download were found",
                &[],
            );
            crate::i18n::msg(&message)
        })
    } else {
        None
    };
    let mut ask = None;
    let mut focus_used = false;
    Divider::horizontal().show(ui);
    if !similar.rows.is_empty() {
        Text::new(tl!("Similar fonts you can download")).role(TypeRole::Heading).show(ui);
        Text::new(tl!("These fonts look like the selected letters. The letters may be in another font.")).shade(Shade::Muted).show(ui);
    }
    if let Some(status) = status {
        Notice::new(Tone::Neutral, status).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
    }
    if similar.rows.iter().any(|row| row.state != State::Installed) && download::explain(ui, access) {
        ask = Some(Ask::TurnOn);
    }
    let live = super::live_text_selected(app);
    let may_start = progress.is_none() && similar.wanted.is_none() && access != Some(Access::Off);
    for row in &similar.rows {
        let name = download::name(&row.font);
        let id = format!("{} {}", row.font.family, row.font.style);
        Text::new(name.clone()).show(ui);
        if let State::Failed(error) = &row.state {
            let text = crate::i18n::fmt(tl!("Couldn't download this font: {error}"), &[("error", &download::translated(error))]);
            Notice::new(Tone::Bad, text).announce(Politeness::Assertive).show(ui);
        }
        Line::new().wrap(true).show(ui, |ui, _| {
            if row.state == State::Installed {
                let message = crate::i18n::fmt(tl!("{font} installed"), &[("font", &name)]);
                Notice::new(Tone::Good, message).announce(Politeness::Polite).show(ui);
                let label = crate::i18n::fmt(tl!("Apply {font}"), &[("font", &name)]);
                let mut apply = Button::new(label).id_salt(("apply", &id)).enabled(live);
                if let Some((font, download)) = &similar.download_focus
                    && *font == row.font
                {
                    focus_used = true;
                    if live && ui.memory(|mem| mem.focused().is_none_or(|id| id == *download)) {
                        apply = apply.request_focus(FocusRequest::Take);
                    }
                }
                if clicked(&apply.show(ui)) {
                    ask = Some(Ask::Apply(row.font.clone()));
                }
            } else {
                Text::new(download::details(ui, &row.offer)).shade(Shade::Muted).show(ui);
                let label = crate::i18n::fmt(tl!("Download {font}"), &[("font", &name)]);
                let button = Button::new(label).id_salt(("download", &id)).enabled(may_start).show(ui);
                if clicked(&button) {
                    let focus = button.response.has_focus().then_some(button.response.id);
                    ask = Some(Ask::Download(row.font.clone(), focus));
                }
            }
        });
    }
    if similar.truncated {
        Notice::new(Tone::Neutral, tl!("Shapes past the similar font search limits were not compared."))
            .layout(NoticeLayout::Inline)
            .announce(Politeness::Polite)
            .show(ui);
    }
    if let Some(progress) = own
        && download::running(ui, progress)
    {
        ask = Some(Ask::Stop);
    }
    if let Some(error) = similar.error() {
        Notice::new(Tone::Bad, download::translated(error)).announce(Politeness::Assertive).show(ui);
    }
    let caller = download::caller(ui);
    if focus_used && !ui.is_sizing_pass() {
        app.similar_fonts.download_focus = None;
    }
    let Some(ask) = ask else { return };
    let done = match ask {
        Ask::Download(font, focus) => download(app, caller, access, &font).map(|()| {
            app.similar_fonts.download_focus = focus.map(|id| (font, id));
        }),
        Ask::Apply(font) => {
            if !here(&font) {
                if let Some(row) = app.similar_fonts.row(&font) {
                    row.state = State::Offered;
                }
                ui.ctx().request_repaint();
                return;
            }
            let event = EditEvent::set(Mixed::Mixed, font.family.clone(), font.family.as_str().into(), None);
            crate::font_menu::apply_family(app, event, Some(font.style));
            Ok(())
        }
        Ask::Stop => {
            stop(app);
            Ok(())
        }
        Ask::TurnOn => app.font_downloads.turn_on(caller),
    };
    if let Err(e) = done {
        app.similar_fonts.refusal = Some(e);
    }
}

#[cfg(test)]
pub(crate) mod tests;
