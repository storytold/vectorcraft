//! Edit → Edit Colors → Adjust Color Balance: the colour mode (Gray, RGB, CMYK or Global), a slider
//! per channel (−100..100 %; Global has one, Tint, for the tints of global and spot colors),
//! Convert, Fill and Stroke, previewed live on the canvas; OK keeps the preview as one undo step
//! (`edit.colors.adjustBalance`).
//!
//! The dialog lives on the dialog host as a `HostedParamDialog`; [`Adjust`] is the one mechanism it
//! shares with Saturate: it opens the dialog, runs the live preview from the dialog's values each
//! frame (`pump`) and commits the preview at OK.
//!
//! Fields: `mode` (`gray`, `rgb`, `cmyk` or `global`), the channels `r`, `g`, `b`, `c`, `m`, `y`,
//! `k`, `gray`, `tint`, then `convert`, `fill` and `stroke`. The preview check box is the host's.

use craft::color_ui::ui::{ChannelRow, ChannelUnit};
use craft::theme::Srgba;
use craft::ui::contract::{Bind, ShowContainer as _};
use craft::ui::dialog::{DialogId, FieldRefusal};
use craft::ui::form::FieldGroup;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::Label;
use serde_json::{Value, json};
use vectorcraft_color::Color;

use super::color_context::OwnerProfiles;
use super::host;
use super::preview::LivePreview;
use super::set_rules::set_number_in;
use crate::VectorcraftApp;
use crate::panels::c32;

/// The percentages a channel and Saturate's Intensity take.
pub(crate) const PERCENT_RANGE: (f64, f64) = (-100.0, 100.0);

/// The dialog kind of Adjust Color Balance.
pub const KIND: &str = "colorBalance";

const CMD: &str = "edit.colors.adjustBalance";

/// A colour mode: its `mode` id, label and channels as (field, label).
struct Mode {
    id: &'static str,
    label: &'static str,
    channels: &'static [(&'static str, &'static str)],
}

const MODES: [Mode; 4] = [
    Mode { id: "gray", label: "Grayscale", channels: &[("gray", "Black")] },
    Mode { id: "rgb", label: "RGB", channels: &[("r", "Red"), ("g", "Green"), ("b", "Blue")] },
    Mode {
        id: "cmyk",
        label: "CMYK",
        channels: &[("c", tl_later!("Cyan")), ("m", tl_later!("Magenta")), ("y", tl_later!("Yellow")), ("k", "Black")],
    },
    Mode { id: "global", label: "Global", channels: &[("tint", "Tint")] },
];

/// Global mode: it shifts the tints of linked colours, which keep their model (no Convert).
const GLOBAL: &str = "global";

/// The record of an open Edit Colors dialog: its id on the host and the live preview it shows on the canvas.
pub struct Open {
    /// The dialog's id on the host.
    pub id: DialogId,
    /// The drawing and loaded generation whose art the dialog can adjust.
    document: Option<(u64, u64)>,
    /// The preview the dialog's values run as one interaction.
    pub preview: LivePreview,
}

/// What an Edit Colors dialog is: how it opens, previews and commits. Balance and Saturate differ only in these values.
#[derive(Clone, Copy)]
pub(crate) struct Adjust {
    /// The dialog's key on the host.
    pub(crate) kind: &'static str,
    /// The command the dialog previews and commits.
    pub(crate) cmd: &'static str,
    /// The title and the name of the preview's undo step.
    pub(crate) label: &'static str,
    /// Where the open dialog's record is kept.
    pub(crate) slot: fn(&mut VectorcraftApp) -> &mut Option<Open>,
    /// The values the dialog opens with.
    pub(crate) initial: fn() -> DialogFields,
    /// The dialog's rows, which show colors through the profiles of the drawing it opened on.
    pub(crate) rows: fn(&OwnerProfiles) -> Vec<Param>,
    /// The command's parameters for the dialog's values.
    pub(crate) params: fn(&DialogFields) -> Value,
}

impl Adjust {
    /// Opens the dialog with its initial values; one still open is replaced and its preview rolled back.
    pub(crate) fn open(self, app: &mut VectorcraftApp) {
        if let Err(reason) = self.try_open(app) {
            app.status(reason);
        }
    }

    fn try_open(self, app: &mut VectorcraftApp) -> Result<(), String> {
        const NO_WINDOW: &str = "no window to open the dialog in";
        let ctx = app.ui_ctx().ok_or(NO_WINDOW)?;
        let document = app.session().active().map(|st| (st.uid, st.reverts));
        if let Some(old) = (self.slot)(app).take()
            && old.document == document
        {
            old.preview.cancel(app);
        }
        let canvas = crate::doc_windows::current(app).map(crate::canvas::canvas_id);
        let profiles = OwnerProfiles::of_active(app);
        let shown_through = profiles.clone();
        let dialog = HostedParamDialog::new(&ctx, self.kind, (self.initial)(), move |fields| {
            let dialog = ParamDialog::new(self.kind, self.label, (self.rows)(&shown_through)).values(Bind::bound(fields)).previews(true);
            match canvas {
                Some(canvas) => dialog.canvas(canvas),
                None => dialog,
            }
        });
        let id = host::open_held(app, dialog, move |app, answer| self.commit(app, answer)).ok_or(NO_WINDOW)?;
        *(self.slot)(app) = Some(Open { id, document, preview: LivePreview::default() });
        if let Some((uid, _)) = document {
            app.bind_color_dialog(id, uid, profiles);
        }
        Ok(())
    }

    /// OK: keeps the preview as one undo step; an `Err` keeps the dialog open with the reason.
    fn commit(self, app: &mut VectorcraftApp, answer: &ParamResult) -> Result<(), String> {
        let document = app.session().active().map(|st| (st.uid, st.reverts));
        let open = (self.slot)(app).as_ref().ok_or(tl_later!("This adjustment can only apply to the document where it was opened."))?;
        if open.document != document {
            if open.document.zip(document).is_some_and(|((uid, _), (active, _))| uid == active) {
                return Err(tl_later!("Reopen the color adjustment after reverting the drawing").into());
            }
            return Err(tl_later!("This adjustment can only apply to the document where it was opened.").into());
        }
        open.preview.clone().commit(app, self.cmd, (self.params)(&answer.fields))?;
        *(self.slot)(app) = None;
        Ok(())
    }

    /// Once per frame: previews the dialog's values while its Preview box is on, and rolls the preview back once the
    /// dialog is gone without OK.
    pub(crate) fn pump(self, app: &mut VectorcraftApp) {
        let Some(mut open) = (self.slot)(app).take() else { return };
        let on_its_document = app.session().active().map(|st| (st.uid, st.reverts)) == open.document;
        let shown = app.dialogs().and_then(|dialogs| {
            dialogs.with(|host| host.get_by_id::<HostedParamDialog>(open.id).map(|dialog| (dialog.is_previewing(), (self.params)(dialog.fields()))))
        });
        if let Some((on, params)) = shown {
            if on_its_document {
                // `run` reports a failed preview to the status line itself.
                let _ = open.preview.run(app, on, self.label, self.cmd, &params);
            } else {
                // Switching or reverting the drawing rolled back the original interaction.
                open.preview = LivePreview::default();
            }
            *(self.slot)(app) = Some(open);
        } else if on_its_document {
            open.preview.cancel(app);
        }
    }
}

/// A channel row over the percent value `key` of `fields` (−100..100 %), its rail the colours `track` gives from the
/// rail's start to its end.
pub(crate) fn percent_row(ui: &mut egui::Ui, fields: &mut DialogFields, key: &str, label: &'static str, track: impl Fn(f32) -> Srgba) {
    const RAIL_STOPS: usize = 5;
    let rail = (0..RAIL_STOPS).map(|i| track(i as f32 / (RAIL_STOPS - 1) as f32)).collect();
    let rule = crate::panels::whole_steps(PERCENT_RANGE.0..=PERCENT_RANGE.1);
    let value = fields.number(key).unwrap_or(0.0);
    let edit = ChannelRow::new(label, Bind::given(value), rule).unit(ChannelUnit::Percent).track(rail).show(ui);
    if let Some(value) = edit.as_ref().and_then(|edit| edit.value()) {
        fields.set(key, *value);
    }
}

const ADJUST: Adjust = Adjust { kind: KIND, cmd: CMD, label: "Adjust Colors", slot, initial, rows, params };

fn slot(app: &mut VectorcraftApp) -> &mut Option<Open> {
    app.color_dialogs_balance_mut()
}

/// Open the dialog with every channel at 0, adjusting fills and strokes.
pub fn open(app: &mut VectorcraftApp) {
    Adjust { label: tl!(ADJUST.label), ..ADJUST }.open(app);
}

/// Previews the open dialog; one line of `dialogs::host::pump`.
pub fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    ADJUST.pump(app);
}

/// Every channel field of every mode.
fn channel_keys() -> impl Iterator<Item = &'static str> {
    MODES.iter().flat_map(|m| m.channels.iter()).map(|(key, _)| *key)
}

fn initial() -> DialogFields {
    let mut fields = DialogFields::new();
    for key in channel_keys() {
        fields.set(key, 0.0);
    }
    fields
}

fn mode(fields: &DialogFields) -> &'static Mode {
    let id = fields.text("mode").unwrap_or_default();
    MODES.iter().find(|m| m.id == id).unwrap_or(&MODES[1])
}

/// `edit.colors.adjustBalance` parameters: the mode, its channels and the options.
fn params(fields: &DialogFields) -> Value {
    let m = mode(fields);
    let flag = |key: &str| fields.bool(key).unwrap_or_default();
    let mut p = json!({"mode": m.id, "convert": flag("convert"), "fill": flag("fill"), "stroke": flag("stroke")});
    for (k, _) in m.channels {
        p[*k] = json!(fields.number(k).unwrap_or(0.0));
    }
    p
}

/// The rail of channel `key`: the channel from −100 % to +100 % over a mid colour.
fn track(key: &str, x: f32) -> Srgba {
    let v = x.clamp(0.0, 1.0);
    let c = match key {
        "r" => Color::rgb(v, 0.5, 0.5),
        "g" => Color::rgb(0.5, v, 0.5),
        "b" => Color::rgb(0.5, 0.5, v),
        "c" => Color::cmyk(v, 0.0, 0.0, 0.0),
        "m" => Color::cmyk(0.0, v, 0.0, 0.0),
        "y" => Color::cmyk(0.0, 0.0, v, 0.0),
        "k" => Color::cmyk(0.0, 0.0, 0.0, v),
        _ => Color::gray(v),
    };
    Srgba::from(c32(&c))
}

/// The channel rows of the current mode, as wide as the dialog. Their labels share one column, so the sliders start at
/// one x.
fn channels(ui: &mut egui::Ui, fields: &mut DialogFields) -> egui::Response {
    super::form::stacked(ui, fields, |ui, fields| {
        FieldGroup::new(tl!("Channels")).show(ui, |ui, _| {
            for (key, label) in mode(fields).channels {
                percent_row(ui, fields, key, tl!(label), |x| track(key, x));
            }
        });
    })
}

/// Sets a channel from outside its row: a number in [`PERCENT_RANGE`]. The row's own key holds no value.
fn set_channel(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    if !channel_keys().any(|channel| channel == key) {
        return Err(FieldRefusal::Unknown.message(key));
    }
    set_number_in(fields, key, &value, PERCENT_RANGE)
}

fn rows(profiles: &OwnerProfiles) -> Vec<Param> {
    let profiles = profiles.clone();
    let modes = MODES.iter().map(|m| (m.id.to_owned(), Label::from(tl!(m.label)))).collect();
    let with_model = MODES.iter().map(|m| m.id).filter(|id| *id != GLOBAL);
    vec![
        Param::new("mode", tl!("Color Mode"), ParamKind::choice(modes, Some("rgb".to_owned()))),
        Param::new("convert", tl!("Convert"), ParamKind::bool(false)).enabled_when_in("mode", with_model),
        Param::read_only_text("note", "", tl!("Shifts the tints of global and spot colors; other colors stay.")).visible_when("mode", GLOBAL),
        Param::section(tl!("Channels")),
        Param::custom("channels", tl!("Channels"), move |ui, fields, _| profiles.scoped(|| channels(ui, fields)))
            .companions(channel_keys())
            .on_set(set_channel)
            .full_width(),
        Param::section(tl!("Adjust Options:").trim_end_matches([':', '：', ' ', '\u{a0}'])),
        Param::new("fill", tl!("Fill"), ParamKind::bool(true)),
        Param::new("stroke", tl!("Stroke"), ParamKind::bool(true)).beside_previous(),
    ]
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{DialogFields, OwnerProfiles, Param, Value};

    /// `params` of this module.
    pub fn params(fields: &DialogFields) -> Value {
        super::params(fields)
    }

    /// `rows` of this module.
    pub fn rows(profiles: &OwnerProfiles) -> Vec<Param> {
        super::rows(profiles)
    }
}
