//! Missing Fonts' fonts that the page or service hosting the app supplies (storytold/craft-contrib
//! RFC-0034 section 5): each says whether its file is on its way or couldn't be loaded, with Try Again
//! for one that couldn't (`text.retryHostFont`). While the dialog lists such a font its rows follow
//! the fonts that arrive and fail, and it closes once no font is missing. One that fails brings the
//! dialog of each document set in it ([`VectorcraftApp::host_fonts_refused`]).
//!
//! The rows of `fonts` say where such a font is in `hostFont` (`pending` or `failed`).

use std::collections::HashSet;
use std::sync::{Arc, Weak};

use craft::ui::buttons::Button;
use craft::ui::contract::{Props as _, Show as _, clicked};
use craft::ui::display::{Shade, Text};
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::Document;
use vectorcraft_engine::DocState;
use vectorcraft_engine::cmd::fontfiles::{MissingFont, missing_fonts};
use vectorcraft_text::{FaceRequest, FontDb, FontMatch, HostFaceState, Refusal};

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
    /// The status line about the fonts that failed last.
    notice: Option<Notice>,
}

/// A status line about fonts that failed together.
struct Notice {
    /// Each font with what the line says of it.
    fonts: Vec<(FaceRequest, String)>,
    /// The line, and `status_sets` as it was set: some messages replace it without counting there.
    line: (String, u64),
    /// What it was last worked out from ([`notice_key`]).
    seen: NoticeKey,
}

/// The open documents, without the edit under way, and where the fonts are.
type NoticeKey = (Vec<(u64, Weak<Document>)>, u64);

fn notice_key(app: &VectorcraftApp) -> NoticeKey {
    let documents = app.session.documents().iter().map(|d| (d.uid, Arc::downgrade(d.history_document()))).collect();
    let db = FontDb::global();
    (documents, db.generation().wrapping_add(db.host_face_changes()))
}

impl Notice {
    /// Shows it, or an empty line when it has no font left. The status bar translates each font's text.
    fn show(mut self, app: &mut VectorcraftApp) {
        let texts: Vec<&str> = self.fonts.iter().map(|(_, text)| text.as_str()).collect();
        app.status_with_command_warnings(&texts);
        self.line = (app.ui.status.clone(), app.ui.status_sets);
        app.host_font_failures.notice = (!self.fonts.is_empty()).then_some(self);
    }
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

/// Once per frame: a font goes from the status line once it is asked for again or arrives, or another
/// source gives it. Once a document changed or closed, so does each that no open document lists. Type in
/// placed art isn't listed, so the line about its font goes with the next edit. Only while the line is
/// the last thing said.
pub(super) fn follow_notice(app: &mut VectorcraftApp) {
    let Some(notice) = &app.host_font_failures.notice else { return };
    if notice.line.1 != app.ui.status_sets || notice.line.0 != app.ui.status {
        app.host_font_failures.notice = None;
        return;
    }
    // Read first: fonts that arrive while the line is worked out are looked at again by the next frame.
    let seen = notice_key(app);
    let same = |a: &NoticeKey, b: &NoticeKey| a.0.len() == b.0.len() && a.0.iter().zip(&b.0).all(|(a, b)| a.0 == b.0 && a.1.ptr_eq(&b.1));
    let same_documents = same(&notice.seen, &seen);
    if same_documents && notice.seen.1 == seen.1 {
        return;
    }
    let missing = failed_fonts(app, DocState::history_document);
    let Some(mut notice) = app.host_font_failures.notice.take() else { return };
    let shown = notice.fonts.len();
    notice.fonts.retain(|(face, _)| still_failed(face, &missing, same_documents));
    notice.seen = seen;
    if notice.fonts.len() == shown {
        app.host_font_failures.notice = Some(notice);
    } else {
        notice.show(app);
    }
}

/// The host's fonts that failed and that each open document (uid) misses, in the version `of` gives.
fn failed_fonts(app: &VectorcraftApp, of: impl Fn(&DocState) -> &Arc<Document>) -> Vec<(u64, Vec<MissingFont>)> {
    let failed = |d: &DocState| missing_fonts(of(d)).into_iter().filter(|f| f.host == Some(HostFaceState::Failed)).collect();
    app.session.documents().iter().map(|d| (d.uid, failed(d))).collect()
}

/// Whether the host's font `face` failed and type shows in another font for it: a document lists it
/// among those it misses, `missing`, or, with `unlisted`, no other source gives it.
fn still_failed(face: &FaceRequest, missing: &[(u64, Vec<MissingFont>)], unlisted: bool) -> bool {
    let db = FontDb::global();
    let given = || {
        // A document's own composite font of the name is not the face.
        let _fonts = db.lend_document_composite_fonts(&[]);
        db.resolve(&face.family, &face.style).is_some_and(|(_, found)| found == FontMatch::Exact)
    };
    db.host_face_failed(face) && (missing.iter().any(|(_, fonts)| set_in(fonts, face)) || unlisted && !given())
}

/// Whether one of `fonts` is the font `face`, by any spelling of its names.
fn set_in(fonts: &[MissingFont], face: &FaceRequest) -> bool {
    fonts.iter().any(|f| FontDb::global().is_host_face(face, &f.family, &f.style))
}

/// What tells the row's Try Again from the others': the two names apart, as Roboto Condensed Bold is
/// a style of two families.
fn retry_id(f: &Value) -> (&'static str, &str, &str) {
    ("retry", f["family"].as_str().unwrap_or_default(), f["style"].as_str().unwrap_or_default())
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
    let (_, family, style) = retry_id(f);
    clicked(&Button::new(tl!("Try Again")).id_salt(retry_id(f)).tooltip(format!("{family} {style}")).show(ui))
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

/// What the status line says of a font that couldn't be loaded, in English: the status bar translates
/// it as it draws it.
fn refused_text(face: &FaceRequest, why: &Refusal) -> String {
    let reason = match why {
        Refusal::Fetch(why) => why.clone(),
        Refusal::Mismatch(e) => crate::i18n::fmt(tl_later!("it isn't the file its font list names: {error}"), &[("error", &e.to_string())]),
    };
    let font = format!("{} {}", face.family, face.style);
    crate::i18n::fmt(tl_later!("{font} couldn't be loaded ({reason}): its text shows in another font"), &[("font", &font), ("reason", &reason)])
}

impl VectorcraftApp {
    /// The font database refused the host's fonts `refused` ([`FontDb::settle`] answered
    /// [`vectorcraft_text::Settled::Refused`]), all that failed since the last frame: one status line
    /// says why, and each open document that misses one of them gets its Missing Fonts dialog, where
    /// Try Again asks for it once more (RFC-0034 section 5.3), unless the person closed that dialog and
    /// didn't ask for that font again. A font that another source gave meanwhile says nothing. For the shell that fetches the faces.
    pub fn host_fonts_refused(&mut self, refused: &[(FaceRequest, Refusal)]) {
        // Each asked for again until it fails, also when nothing is said of that.
        let again = |family: &str, style: &str| refused.iter().any(|(face, _)| FontDb::global().is_host_face(face, family, style));
        let retried: Vec<_> = self.host_font_failures.retried.extract_if(|(_, family, style)| again(family, style)).collect();
        if self.session.documents().is_empty() {
            return;
        }
        // Read first, as [`follow_notice`] does.
        let seen = notice_key(self);
        // As the documents are, and as they are again when the edit under way is canceled.
        let mut missing = failed_fonts(self, |d| &d.doc);
        missing.extend(failed_fonts(self, DocState::history_document));
        let refused: Vec<_> = refused.iter().filter(|(face, _)| still_failed(face, &missing, true)).collect();
        if refused.is_empty() {
            return;
        }
        let fonts = refused.iter().map(|(face, why)| (face.clone(), refused_text(face, why))).collect();
        Notice { fonts, line: Default::default(), seen }.show(self);
        // The documents that miss one of them, each with whether the person asked there for one it misses.
        let uids: Vec<(u64, bool)> = missing
            .iter()
            .filter(|(_, fonts)| refused.iter().any(|(face, _)| set_in(fonts, face)))
            .map(|(uid, fonts)| {
                let here =
                    |face: &FaceRequest| retried.iter().any(|(doc, family, style)| doc == uid && FontDb::global().is_host_face(face, family, style));
                (*uid, refused.iter().any(|(face, _)| set_in(fonts, face) && here(face)))
            })
            .collect();
        let open = self.dialogs().and_then(|d| d.with(|h| h.get::<MissingFontsDialog>().map(|d| d.state.uid)));
        // A dialog that listed no host's font doesn't follow them ([`follow`]).
        if open.is_some_and(|open| uids.iter().any(|(uid, _)| *uid == open)) {
            refresh_open(self);
        }
        let failures = &self.host_font_failures;
        let mut asked: HashSet<u64> = self.ui.pending_fonts.iter().copied().chain(open).collect();
        let asks = |&(uid, retried): &(u64, bool)| retried || !failures.dismissed.contains(&uid);
        self.ui.pending_fonts.extend(uids.into_iter().filter(asks).map(|(uid, _)| uid).filter(|uid| asked.insert(*uid)));
        if let Some(ctx) = &self.ui_ctx {
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests;
