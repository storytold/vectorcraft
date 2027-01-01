//! Missing Fonts' fonts that the page or service hosting the app supplies (storytold/craft-contrib
//! RFC-0034 section 5): each says whether its file is on its way or couldn't be loaded, with Try Again
//! for one that couldn't (`text.retryHostFont`). While the dialog lists such a font its rows follow
//! the fonts that arrive and fail, and it closes once no font is missing. One that fails brings the
//! dialog of each document set in it ([`VectorcraftApp::host_font_refused`]).
//!
//! The rows of `fonts` say where such a font is in `hostFont` (`pending` or `failed`).

use std::collections::HashSet;

use craft::ui::buttons::Button;
use craft::ui::contract::{Props as _, Show as _, clicked};
use craft::ui::display::{Shade, Text};
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_text::{FaceRequest, FontDb, HostFaceState, Refusal};

use super::{MissingFontsDialog, State, download, font_key, missing_rows, refresh_open, rows_key};
use crate::VectorcraftApp;
use crate::caches::FontsKey;

/// What the open dialog keeps for a host's fonts.
#[derive(Clone, Default)]
pub(super) struct Part {
    /// What its rows were last worked out from.
    seen: Option<FontsKey>,
}

/// What the app keeps for a host's fonts that failed.
#[derive(Default)]
pub(crate) struct Failures {
    /// The document (uid) whose dialog opened last.
    shown: u64,
    /// The documents whose dialog the person closed: a font that fails doesn't open it again.
    dismissed: HashSet<u64>,
    /// The fonts (document, family, style) the person asked for again, each until it fails again:
    /// that opens a dismissed dialog.
    retried: HashSet<(u64, String, String)>,
    /// The status line about the font that failed last: its text, and `status_sets` as it was set.
    notice: Option<(FaceRequest, String, u64)>,
}

/// The dialog of the document `uid` opened.
pub(super) fn shown(app: &mut VectorcraftApp, uid: u64) {
    app.host_font_failures.shown = uid;
}

/// The person closed the dialog that opened last.
pub(super) fn dismissed(app: &mut VectorcraftApp) {
    let failures = &mut app.host_font_failures;
    failures.dismissed.insert(failures.shown);
}

/// Once per frame: the status line about a font that failed goes once the font is asked for again,
/// arrives or is no longer supplied, when nothing else was said since.
pub(super) fn follow_notice(app: &mut VectorcraftApp) {
    let Some((face, text, sets)) = &app.host_font_failures.notice else { return };
    let showing = *sets == app.ui.status_sets && *text == app.ui.status;
    if showing && FontDb::global().host_face_failed(face) {
        return;
    }
    app.host_font_failures.notice = None;
    if showing {
        app.status("");
    }
}

/// Where the host's font of the row `f` is, and Try Again when it couldn't be loaded → whether that
/// was clicked.
pub(super) fn row(ui: &mut Ui, f: &Value) -> bool {
    let is = |state: HostFaceState| f["hostFont"] == state.as_str();
    if is(HostFaceState::Pending) {
        Text::new(tl!("Loading…")).shade(Shade::Muted).show(ui);
    }
    if !is(HostFaceState::Failed) {
        return false;
    }
    Text::new(tl!("Couldn't be loaded")).shade(Shade::Muted).show(ui);
    let name = format!("{} {}", f["family"].as_str().unwrap_or_default(), f["style"].as_str().unwrap_or_default());
    clicked(&Button::new(tl!("Try Again")).id_salt(("retry", &name)).tooltip(name.clone()).show(ui))
}

/// Try Again on the row `f` of the dialog `state`: ask for its font again if it is still failed, and
/// list the fonts as they are now → whether some are missing. A font that arrived since the click has
/// nothing to retry.
pub(super) fn retry(app: &mut VectorcraftApp, state: &mut State, f: &Value) -> Result<bool, String> {
    let fonts = missing_rows(app, state.uid).unwrap_or_default();
    if fonts.iter().any(|row| font_key(row) == font_key(f) && row["hostFont"] == HostFaceState::Failed.as_str()) {
        app.run("text.retryHostFont", json!({ "family": f["family"], "style": f["style"] }))?;
        let name = |key: &str| f[key].as_str().unwrap_or_default().to_string();
        app.host_font_failures.retried.insert((state.uid, name("family"), name("style")));
    }
    let fonts = missing_rows(app, state.uid).map(<[Value]>::to_vec).unwrap_or_default();
    download::set_fonts(state, fonts);
    Ok(!state.fonts.is_empty())
}

/// Whether the dialog listing `fonts` follows a host's fonts: it lists one.
fn follows(fonts: &[Value]) -> bool {
    let db = FontDb::global();
    fonts.iter().any(|f| f["hostFont"].is_string() || f["family"].as_str().is_some_and(|family| db.is_host_family(family)))
}

/// Once per frame: the open dialog that lists a host's font lists the fonts as they are now, worked
/// out again only when the document, the fonts or where a host's font is changed. It closes once none
/// is missing.
pub(super) fn follow(app: &mut VectorcraftApp) {
    let Some(dialogs) = app.dialogs() else { return };
    let open =
        dialogs.with(|h| h.get::<MissingFontsDialog>().filter(|d| follows(&d.state.fonts)).map(|d| (d.state.uid, d.state.host_fonts.seen.clone())));
    let Some((uid, seen)) = open else { return };
    let Some(key) = app.session.documents().iter().find(|d| d.uid == uid).map(rows_key) else { return };
    if seen.as_ref() == Some(&key) {
        return;
    }
    refresh_open(app);
    dialogs.with(|h| {
        if let Some(dialog) = h.get_mut::<MissingFontsDialog>() {
            dialog.state.host_fonts.seen = Some(key);
        }
    });
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
}

impl VectorcraftApp {
    /// The font database refused the host's font `face` ([`FontDb::settle`] answered
    /// [`vectorcraft_text::Settled::Refused`]): the status line says why, and each open document whose
    /// type is set in it gets its Missing Fonts dialog, where Try Again asks for it once more
    /// (RFC-0034 section 5.3), unless the person closed that dialog and didn't ask for this font
    /// again. For the shell that fetches the faces.
    pub fn host_font_refused(&mut self, face: &FaceRequest, why: &Refusal) {
        // In English: the status bar translates it as it draws it.
        let reason = match why {
            Refusal::Fetch(why) => why.clone(),
            Refusal::Mismatch(e) => crate::i18n::fmt(tl_later!("it isn't the file its font list names: {error}"), &[("error", &e.to_string())]),
        };
        let font = format!("{} {}", face.family, face.style);
        let text = crate::i18n::fmt(
            tl_later!("{font} couldn't be loaded ({reason}): its text shows in another font"),
            &[("font", &font), ("reason", &reason)],
        );
        self.status(text.clone());
        self.host_font_failures.notice = Some((face.clone(), text, self.ui.status_sets));
        let db = FontDb::global();
        let set_in_it =
            |f: &vectorcraft_engine::cmd::fontfiles::MissingFont| f.host == Some(HostFaceState::Failed) && db.is_host_face(face, &f.family, &f.style);
        let documents = self.session.documents().iter();
        let uids: Vec<u64> =
            documents.filter(|d| vectorcraft_engine::cmd::fontfiles::missing_fonts(&d.doc).iter().any(set_in_it)).map(|d| d.uid).collect();
        let open = self.dialogs().and_then(|d| d.with(|h| h.get::<MissingFontsDialog>().map(|d| d.state.uid)));
        // A dialog that listed no host's font doesn't follow them ([`follow`]).
        if open.is_some_and(|uid| uids.contains(&uid)) {
            refresh_open(self);
        }
        let failures = &mut self.host_font_failures;
        let retried: HashSet<u64> =
            failures.retried.extract_if(|(_, family, style)| db.is_host_face(face, family, style)).map(|(uid, ..)| uid).collect();
        let mut asked: HashSet<u64> = self.ui.pending_fonts.iter().copied().chain(open).collect();
        let asks = |uid: &u64| !failures.dismissed.contains(uid) || retried.contains(uid);
        self.ui.pending_fonts.extend(uids.into_iter().filter(|uid| asks(uid) && asked.insert(*uid)));
        if let Some(ctx) = &self.ui_ctx {
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests;
