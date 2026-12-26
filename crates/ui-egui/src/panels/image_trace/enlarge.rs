//! AI Enlarge ([`crate::ai_enlarge`]) where Image Trace shows it: its checkbox with Sign In, and under them one short
//! text that says what it does, or why the picture is traced at its own size. The Image Trace panel shows it, and so do
//! the Quick Actions of a selected image and the Image Trace section in Properties. The text has the same room in every
//! state, so what stands below it does not move.

use craft::behavior::Proposal;
use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Gap, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Shade, Spinner, Text};
use craft::ui::layout::RowAlign;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::style::TypeRole;
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_engine::cmd::{ENLARGE_FAILED, ENLARGE_MAX_SIDE, ENLARGE_REFUSED, EnlargeOutcome, NotEnlarged, trace_not_enlarged};

use super::{Target, presets, same_settings, target};
use crate::VectorcraftApp;
use crate::ai_enlarge::{self, Stage};
use crate::artcraft_account;

/// How many levels the text is indented, to the checkbox's label.
const INDENT: u8 = 2;

/// What the text under the checkbox says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Line {
    /// What it does.
    About,
    /// It needs a sign-in, and the trace does not.
    SignIn,
    Working(Stage),
    /// The picture is too large for it.
    TooLarge,
    /// The settings trace a photo.
    Photo,
    /// The enlarged picture could not be traced with these settings.
    Refused,
    /// This trace was made before the person signed in.
    WasSignedOut,
    /// This trace could not enlarge its picture.
    Failed,
    /// The model's file could not be had, so the next trace will not enlarge its picture.
    NoModel,
}

impl Line {
    fn text(self) -> String {
        match self {
            Line::About => tl!("Enlarges small pictures before tracing, for cleaner edges. No credits used.").into(),
            Line::SignIn => tl!("Sign in to ArtCraft to use it. You can trace without it. No credits used.").into(),
            Line::Working(Stage::Downloading) => tl!("Downloading AI Enlarge (19 MB, only once)…").into(),
            Line::Working(Stage::Enlarging) => tl!("Enlarging the picture…").into(),
            Line::TooLarge => crate::i18n::fmt(
                tl!("This picture is over {n} pixels wide or high, so it is traced at its own size."),
                &[("n", &ENLARGE_MAX_SIDE.to_string())],
            ),
            Line::Photo => tl!("These settings trace photos, which AI Enlarge leaves at their own size.").into(),
            Line::Refused => crate::i18n::msg(ENLARGE_REFUSED),
            Line::WasSignedOut => tl!("Traced without AI Enlarge, since nobody was signed in.").into(),
            Line::Failed => crate::i18n::msg(ENLARGE_FAILED),
            Line::NoModel => tl!("AI Enlarge was not downloaded, so pictures are traced at their own size.").into(),
        }
    }

    fn is_warning(self) -> bool {
        matches!(self, Line::Failed | Line::NoModel)
    }

    /// Whether Try Again is beside the checkbox.
    fn offers_another_try(self) -> bool {
        self.is_warning() || self == Line::WasSignedOut
    }

    fn show(self, ui: &mut Ui) {
        match self {
            Line::Working(_) => {
                Row::new().show(ui, |ui, _| {
                    Spinner::new().show(ui);
                    label(self).show(ui);
                });
            }
            Line::Failed | Line::NoModel => {
                notice(self).show(ui);
            }
            _ => {
                label(self).show(ui);
            }
        }
    }

    /// The height it takes in `width`.
    fn height(self, ui: &Ui, width: f32) -> f32 {
        let room = Proposal::Width(width);
        if self.is_warning() { notice(self).measure_in(ui, room).y } else { label(self).measure_in(ui, room).y }
    }
}

fn label(line: Line) -> Text {
    let shade = if matches!(line, Line::Working(_)) { Shade::Normal } else { Shade::Muted };
    Text::new(line.text()).role(TypeRole::Label).shade(shade)
}

fn notice(line: Line) -> Notice<'static> {
    Notice::new(Tone::Warn, line.text()).layout(NoticeLayout::Inline)
}

/// AI Enlarge as it shows for one picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EnlargeRow {
    on: bool,
    /// Sign In shows.
    signed_out: bool,
    line: Line,
}

/// What the person asks for in the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Asked {
    Set(bool),
    SignIn,
    TryAgain,
}

/// Whether AI Enlarge is on for `target` with the settings `params`: an image that is not traced yet, whose settings
/// say nothing about it, takes the preference.
pub(super) fn is_on(app: &VectorcraftApp, target: &Target, params: &Value) -> bool {
    params["enlarge"].as_bool().unwrap_or(!target.is_trace && app.ui.image_trace_enlarge)
}

/// The row for `target` with the settings `params`; `None` when the window does not offer AI Enlarge.
pub(super) fn row(app: &mut VectorcraftApp, target: &Target, params: &Value) -> Option<EnlargeRow> {
    if !ai_enlarge::offered(app) {
        return None;
    }
    let on = is_on(app, target, params);
    let signed_out = artcraft_account::signed_out(app);
    let idle = if signed_out { Line::SignIn } else { Line::About };
    let working = target.object.and_then(|(doc, id)| crate::trace_runs::enlarging(app, doc, id));
    let reason = target.size.and_then(|size| trace_not_enlarged(params, size));
    // What the last trace came to counts while its settings show.
    let stored = target.stored.as_ref().filter(|stored| same_settings(&stored["params"], params));
    let outcome = stored.and_then(|stored| EnlargeOutcome::from_id(stored["info"]["enlarge"].as_str()?));
    let line = match (working, reason) {
        (Some(stage), _) => Line::Working(stage),
        _ if !on => idle,
        (None, Some(NotEnlarged::TooLarge)) => Line::TooLarge,
        (None, Some(NotEnlarged::Photo)) => Line::Photo,
        _ if signed_out => idle,
        _ => match outcome {
            Some(EnlargeOutcome::Failed) => Line::Failed,
            Some(EnlargeOutcome::Refused) => Line::Refused,
            Some(EnlargeOutcome::Used) => idle,
            _ if ai_enlarge::gave_up(app) => Line::NoModel,
            Some(EnlargeOutcome::SignedOut) => Line::WasSignedOut,
            _ => idle,
        },
    };
    Some(EnlargeRow { on, signed_out, line })
}

/// Draws `row` → what the person asked for.
pub(super) fn show(ui: &mut Ui, row: EnlargeRow) -> Option<Asked> {
    let mut asked = None;
    Stack::new().id_salt("ai-enlarge").fill_width().gap(Gap::Tight).show(ui, |ui, _| {
        Row::new().fill_width().align(RowAlign::SpaceBetween).show(ui, |ui, _| {
            let mut on = row.on;
            Checkbox::new(Bind::bound(&mut on)).label(tl!("AI Enlarge")).tooltip(tl!("Enlarge a small picture with AI before tracing it")).show(ui);
            if on != row.on {
                asked = Some(Asked::Set(on));
            }
            if row.signed_out {
                if Button::new(tl!("Sign In")).tooltip(tl!("Sign in to ArtCraft in your browser")).show(ui).clicked() {
                    asked = Some(Asked::SignIn);
                }
            } else if row.line.offers_another_try() && Button::new(tl!("Try Again")).show(ui).clicked() {
                asked = Some(Asked::TryAgain);
            }
        });
        Stack::new().fill_width().indent(INDENT).show(ui, |ui, _| {
            let width = ui.available_width();
            let lines = [Line::About, Line::SignIn, Line::TooLarge, Line::Photo, Line::Refused, Line::WasSignedOut, Line::Failed, Line::NoModel];
            ui.set_min_height(lines.iter().map(|line| line.height(ui, width)).fold(0.0, f32::max));
            row.line.show(ui);
        });
    });
    asked
}

/// The person set the checkbox: an image that is not traced yet starts with this from now on, also one whose first trace
/// is running. Checking it also tries a download that failed once more.
pub(super) fn set(app: &mut VectorcraftApp, on: bool) {
    app.ui.image_trace_enlarge = on;
    if on {
        ai_enlarge::try_again(app);
    }
    let target = target(app);
    // (An Image Trace object is traced again by the caller.)
    if let Some((doc, id)) = target.object.filter(|_| !target.is_trace) {
        // The panel shows the same box for this picture, also after a preset with a setting of its own.
        // It leaves the object it showed first, so the preset's setting does not come back over this one later.
        let list = presets(app);
        let mut shown = std::mem::take(&mut app.ui.image_trace_panel.shown);
        let changes: Vec<_> = app.session.trace_preset_changes_since(0).collect();
        super::sync_with_object(&mut shown, &target, &list.presets, &changes);
        if let Some(params) = shown.params.as_object_mut() {
            params.remove("enlarge");
        }
        app.ui.image_trace_panel.shown = shown;
        crate::trace_runs::set_enlarge(app, doc, id, on);
    }
}

/// The row of the image or the Image Trace object selected, outside the Image Trace panel, for an image with the
/// settings of the Default preset.
pub(crate) fn row_of_selection(app: &mut VectorcraftApp) -> Option<EnlargeRow> {
    if !ai_enlarge::offered(app) {
        return None;
    }
    let (target, params) = selected(app);
    if target.is_image || target.is_trace { row(app, &target, &params) } else { None }
}

fn selected(app: &mut VectorcraftApp) -> (std::sync::Arc<Target>, Value) {
    let target = target(app);
    let stored = target.stored.as_ref().filter(|_| target.is_trace).map(|stored| stored["params"].clone());
    let mut params = stored.or_else(|| presets(app).presets.first().map(|preset| preset.1.clone())).unwrap_or_default();
    // While a trace runs, the box is as that trace has it.
    if let Some(on) = running(app, &target) {
        params["enlarge"] = json!(on);
    }
    (target, params)
}

/// The setting that a person's trace of the picture or Image Trace object `target` runs with, when one runs.
fn running(app: &VectorcraftApp, target: &Target) -> Option<bool> {
    let (doc, id) = target.object?;
    crate::trace_runs::asked_enlarge(app, doc, id)
}

/// Shows [`row_of_selection`]. An image's setting is the preference that the Image Trace button follows. An Image Trace
/// object is traced again with a new one.
pub(crate) fn show_for_selection(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(row) = row_of_selection(app) else { return };
    let Some(asked) = show(ui, row) else { return };
    match asked {
        Asked::SignIn => return artcraft_account::ask_sign_in(app),
        Asked::Set(on) => set(app, on),
        Asked::TryAgain => ai_enlarge::try_again(app),
    }
    let (target, mut params) = selected(app);
    if !target.is_trace {
        return;
    }
    if let (Asked::Set(on), Some(_), Some((doc, id))) = (asked, running(app, &target), target.object) {
        // The trace that runs starts again with the rest of its settings.
        return crate::trace_runs::set_enlarge(app, doc, id, on);
    }
    params["enlarge"] = json!(if let Asked::Set(on) = asked { on } else { row.on });
    let stored = target.stored.clone().unwrap_or_default();
    // (A preset that was deleted since: the settings are complete, so they are traced over Default.)
    let name = stored["preset"].as_str().unwrap_or("Default");
    let preset = super::find_preset(&presets(app).presets, name).map_or_else(|| "Default".to_string(), |preset| preset.0.clone());
    if let Err(e) = crate::trace_runs::start(app, "imageTrace.make", json!({ "preset": preset, "params": params }), false) {
        app.status(e);
    }
}

#[cfg(test)]
mod tests;
