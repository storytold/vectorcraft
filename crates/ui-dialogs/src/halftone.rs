//! Object → Vector Halftone: the dot shape, the screen frequency and angle, mono (in one colour)
//! or CMYK screens, Invert, Clip to Art and Keep Original, previewed live on the canvas; OK keeps
//! the preview as one undo step (`object.vectorHalftone`). The dialog opens with the values of the
//! last OK that applied, Keep Original and the values of hidden rows included, until the app
//! quits; Cancel keeps nothing.
//!
//! Fields: `style`, `shape`, `frequency`, `angle`, `mode`, the CMYK inks' `<ink>Visible` and
//! `<ink>Angle`, `color`, `invert`, `clip`, `screening`, `minDot`, `spread`, `seed`, `keepOriginal`
//! (the command's parameters). The live effect's dialog shows the same rows but Keep Original,
//! and adds Dot Color from Art ([`screen_params`]).

use craft::ui::contract::Bind;
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::{Label, UnitKind};
use craft::ui::runtime::memory::{Lifetime, SaveKey};
use craft::ui::value_drag::SliderScale;
use serde_json::{Value, json};
use vectorcraft_effects::addons::halftone::{INKS, MAX_SEED, MIN_DOT_DEFAULT, MIN_DOT_RANGE, SPREAD_DEFAULT, SPREAD_RANGE, ink_keys};

use super::form::{RecordedColors, fields_in, json_of};
use super::halftone_pictures;
use super::host::{HeldOptions, open_held_with};
use super::preview::LivePreview;
use super::row_color::ColorForm;
use crate::VectorcraftApp;

/// The command Vector Halftone runs, and the key of its dialog.
pub const CMD: &str = "object.vectorHalftone";

/// Where the dialog keeps the values its last applied OK confirmed, until the app quits.
const REMEMBER: SaveKey = SaveKey::new("object.vectorHalftone");

/// The open Object › Vector Halftone dialog and its live preview.
pub struct Open {
    /// The dialog's id on the host.
    pub id: DialogId,
    /// The drawing whose art the dialog previews and changes: its uid and revert count.
    document: (u64, u64),
    /// The temporary dots the dialog shows while it previews.
    pub preview: LivePreview,
    /// When opened from Action Studio's Effect Settings…, the entry id updated on OK.
    action_studio_entry: Option<u64>,
    /// The entry's params when the dialog opened; none without an entry.
    entry_params: Option<serde_json::Map<String, Value>>,
    /// The entry's color, which the preview and OK keep until its row is edited.
    recorded: RecordedColors,
}

impl Open {
    /// The dialog on the host and its document's uid.
    pub fn owner(&self) -> (DialogId, u64) {
        (self.id, self.document.0)
    }
}

/// Keeps `fields`, the values a Vector Halftone dialog (`live`: the live effect's) applied, for
/// its next open under `key` until the app quits. Every row's value is kept, those of rows the
/// choices hid included (Shape and Angle under a named style, Color under CMYK or Dot Color from
/// Art), so going back to Custom or Mono shows them again.
pub fn remember(ctx: &egui::Context, key: &SaveKey, live: bool, fields: &DialogFields) {
    // With no stored values every row shows.
    let every = screen_params(live, &DialogFields::new());
    let kept = ParamDialog::remembered(&every, fields);
    craft::ui::runtime::memory::set_run_value::<Option<DialogFields>>(ctx, key, Some(kept));
}

/// The command's defaults: the dialog's fields the first time it opens. After an OK that applied,
/// it opens with that OK's values until the app quits.
pub fn fields() -> Value {
    let mut fields = json!({"style": "custom", "shape": "circle", "frequency": 20, "angle": 45, "mode": "mono", "color": "#000000", "invert": false, "clip": true, "screening": "am", "minDot": MIN_DOT_DEFAULT, "spread": SPREAD_DEFAULT, "seed": 0, "keepOriginal": false});
    for &(id, _, angle) in &INKS {
        let (angle_key, visible_key) = ink_keys(id);
        fields[angle_key] = json!(angle);
        fields[visible_key] = json!(true);
    }
    fields
}

/// The Style picker's choices, their ids and labels: Custom, then the effect's named styles
/// ([`vectorcraft_effects::addons::halftone::STYLES`]) in their order.
fn styles() -> Vec<(&'static str, &'static str)> {
    std::iter::once(("custom", "Custom")).chain(vectorcraft_effects::addons::halftone::STYLES.iter().map(|&(id, label, ..)| (id, label))).collect()
}

/// The Screening picker's choices, their ids and labels.
const SCREENINGS: [(&str, &str); 3] = [("am", "AM"), ("hybrid", "Hybrid"), ("scattered", "Scattered")];

/// Spells a stored `style`, `screening` and `mode` as their pickers' ids, matched in any letter case as
/// the effect reads them, so the pickers show them selected, the rows that depend on them show,
/// and the choice ids stay the ones the dialog accepts. A stored CMYK effect with every ink hidden
/// draws all four inks, so its Show rows are all turned on.
pub fn canonical_choices(values: &mut serde_json::Map<String, Value>) {
    let choices = [
        ("style", styles().into_iter().map(|(id, _)| id).collect::<Vec<_>>()),
        ("screening", SCREENINGS.map(|(id, _)| id).to_vec()),
        ("mode", vec!["mono", "cmyk"]),
    ];
    for (key, ids) in choices {
        let Some(stored) = values.get(key).and_then(Value::as_str) else { continue };
        if let Some(id) = ids.into_iter().find(|id| id.eq_ignore_ascii_case(stored)) {
            values.insert(key.into(), json!(id));
        }
    }
    let shows: Vec<String> = INKS.iter().map(|(ink, ..)| ink_keys(ink).1).collect();
    let cmyk = values.get("mode").and_then(Value::as_str) == Some("cmyk");
    if cmyk && shows.iter().all(|key| values.get(key).and_then(Value::as_bool) == Some(false)) {
        for key in shows {
            values.insert(key, json!(true));
        }
    }
}

/// A choice's options from `(id, label)` pairs, the labels translated.
pub(crate) fn options<I: AsRef<str>>(list: &[(I, &str)]) -> Vec<(String, Label)> {
    list.iter().map(|(id, label)| (id.as_ref().to_string(), Label::from(tl!(label).to_owned()))).collect()
}

/// The rows Object › Vector Halftone and the live effect (Effect › Color Effects › Vector
/// Halftone…, `live`) share: the dot shape, the screen frequency and angle, mono or CMYK screens,
/// the dot colour (or, with the effect's `fromArt`, the art's), Invert, Clip to Art, and Screening
/// with its own settings. Scattered screening uses no style, shape or angle, so those rows are left
/// out with it. Object › Vector Halftone adds Keep Original. The Color row depends on two values, so
/// the rows are built from `fields`.
pub(crate) fn screen_params(live: bool, fields: &DialogFields) -> Vec<Param> {
    let shapes = [
        ("circle", "Circle"),
        ("ellipse", "Ellipse"),
        ("square", "Square"),
        ("diamond", "Diamond"),
        ("line", "Line"),
        ("euclidean", "Euclidean"),
        ("elliptical", "Elliptical"),
        ("merging", "Merging"),
    ];
    let styles = styles();
    let scattered = scattered(fields);
    let custom = !scattered && !named_style(fields);
    let mut rows = vec![];
    if !scattered {
        let style = Param::new("style", tl!("Style"), ParamKind::choice(options(&styles), Some("custom".into())));
        rows.push(halftone_pictures::with_styles(style, fields));
    }
    if custom {
        let shape = Param::new("shape", tl!("Shape"), ParamKind::choice(options(&shapes), Some("circle".into())));
        rows.push(halftone_pictures::with_shapes(shape, fields));
    }
    rows.push(Param::new("frequency", tl!("Frequency"), ParamKind::range(1.0, 150.0, 20.0, SliderScale::Linear)).unit(UnitKind::LinesPerInch));
    if custom {
        rows.push(Param::new("angle", tl!("Angle"), ParamKind::range(-90.0, 90.0, 45.0, SliderScale::Linear)).unit(UnitKind::Degrees));
    }
    rows.push(Param::new("mode", tl!("Screens"), ParamKind::choice(options(&[("mono", "Mono"), ("cmyk", "CMYK")]), Some("mono".into()))));
    rows.extend(ink_params(scattered));
    if live {
        rows.push(Param::new("fromArt", tl!("Dot Color from Art"), ParamKind::bool(false)).visible_when("mode", "mono"));
    }
    let from_art = live && fields.bool("fromArt").unwrap_or(false);
    if fields.text("mode") != Some("cmyk") && !from_art {
        rows.push(Param::new("color", tl!("Color"), ParamKind::color(Some([0.0; 3]))));
    }
    rows.push(Param::new("invert", tl!("Invert"), ParamKind::bool(false)));
    rows.push(Param::new("clip", tl!("Clip to Art"), ParamKind::bool(true)));
    rows.push(Param::new("screening", tl!("Screening"), ParamKind::choice(options(&SCREENINGS), Some("am".into()))));
    rows.push(
        Param::new(
            "minDot",
            tl!("Minimum Dot"),
            ParamKind::range(*MIN_DOT_RANGE.start(), *MIN_DOT_RANGE.end(), MIN_DOT_DEFAULT, SliderScale::Linear),
        )
        .decimals(0)
        .unit(UnitKind::Percent)
        .visible_when("screening", "hybrid"),
    );
    rows.push(
        Param::new("spread", tl!("Spread"), ParamKind::range(*SPREAD_RANGE.start(), *SPREAD_RANGE.end(), SPREAD_DEFAULT, SliderScale::Linear))
            .decimals(0)
            .unit(UnitKind::Percent)
            .visible_when("screening", "scattered"),
    );
    let last_seed = i64::try_from(MAX_SEED).unwrap_or(i64::MAX);
    rows.push(Param::new("seed", tl!("Seed"), ParamKind::int(Some(0), Some(last_seed), 0)).visible_when("screening", "scattered"));
    if !live {
        rows.push(Param::new("keepOriginal", tl!("Keep Original"), ParamKind::bool(false)));
    }
    rows
}

/// The CMYK inks' rows, shown with CMYK screens: whether each ink shows, and its angle from the
/// screen angle, which Scattered screening leaves out as it leaves out Angle.
fn ink_params(scattered: bool) -> Vec<Param> {
    let mut rows = vec![];
    for &(id, _, angle) in &INKS {
        let (angle_key, visible_key) = ink_keys(id);
        let (show, turn) = match id {
            "cyan" => (tl!("Show Cyan"), tl!("Cyan Angle")),
            "magenta" => (tl!("Show Magenta"), tl!("Magenta Angle")),
            "yellow" => (tl!("Show Yellow"), tl!("Yellow Angle")),
            _ => (tl!("Show Black"), tl!("Black Angle")),
        };
        rows.push(Param::new(visible_key, show, ParamKind::bool(true)).visible_when("mode", "cmyk"));
        if !scattered {
            rows.push(
                Param::new(angle_key, turn, ParamKind::range(-180.0, 180.0, angle, SliderScale::Linear))
                    .unit(UnitKind::Degrees)
                    .visible_when("mode", "cmyk"),
            );
        }
    }
    rows
}

/// Opens Object › Vector Halftone, previewing from its first frame.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    open_with(app, None, None)
}

/// Opens Vector Halftone seeded from an Action Studio entry's recorded params: OK updates that
/// entry in place via `actionStudio.setParams` instead of applying or recording a new step.
pub fn open_for_action_studio(app: &mut VectorcraftApp, entry_id: u64, params: Value) -> Result<Value, String> {
    let seed = params.as_object().cloned().unwrap_or_default();
    open_with(app, Some(entry_id), Some(seed))
}

fn open_with(app: &mut VectorcraftApp, action_studio_entry: Option<u64>, seed: Option<serde_json::Map<String, Value>>) -> Result<Value, String> {
    let ctx = app.ui_ctx().ok_or("no window")?;
    let document = app.session().active().map(|doc| (doc.uid, doc.reverts)).ok_or("no document")?;
    let mut defaults = fields().as_object().cloned().unwrap_or_default();
    if let Some(seed) = &seed {
        defaults.extend(seed.clone());
        canonical_choices(&mut defaults);
    }
    let rows = screen_params(false, &DialogFields::new());
    let initial = fields_in(ColorForm::Command, &rows, &defaults);
    let recorded = seed.clone().map(|seed| RecordedColors::new(&rows, seed, &initial)).unwrap_or_default();
    let canvas = crate::doc_windows::current(app).map(crate::canvas::canvas_id);
    let keep_last = action_studio_entry.is_none();
    let dialog = HostedParamDialog::command(&ctx, CMD, initial, move |fields| {
        let rows = screen_params(false, fields);
        let dialog = ParamDialog::command(CMD, tl!("Vector Halftone"), rows).previews(true).values(Bind::bound(fields));
        let dialog = if keep_last { dialog.remember(REMEMBER).remember_for(Lifetime::Run) } else { dialog };
        match canvas {
            Some(canvas) => dialog.canvas(canvas),
            None => dialog,
        }
    });
    let opening = ctx.clone();
    let ok = move |app: &mut VectorcraftApp, result: &ParamResult| {
        let open = app.effect_dialogs_halftone().as_ref().ok_or("the dialog is closed")?;
        if !open.in_source(app) {
            let why = if open.reverted(app) {
                tl_later!("The document was reverted. Reopen this dialog to continue.")
            } else {
                tl_later!("Return to the original drawing to apply Vector Halftone")
            };
            return Err(why.into());
        }
        if let Some(entry_id) = open.action_studio_entry {
            let entry = app
                .session()
                .active()
                .and_then(|st| st.action_studio.find_entry(entry_id))
                .and_then(|e| e.params.as_object().cloned())
                .ok_or_else(|| tl_later!("The Action Studio entry is no longer available").to_string())?;
            let params = open.merged(entry, &result.fields);
            app.run("actionStudio.setParams", json!({ "id": entry_id, "params": Value::Object(params) }))?;
            if let Some(open) = app.effect_dialogs_halftone_mut().take()
                && open.in_source(app)
            {
                open.preview.cancel(app);
            }
            return Ok(());
        }
        let params = command_params(&result.fields);
        let mut open = app.effect_dialogs_halftone_mut().take().ok_or("the dialog is closed")?;
        let done = std::mem::take(&mut open.preview).commit(app, CMD, Value::Object(params));
        match done {
            Ok(_) => {
                // The next open starts from these values; a failed OK leaves the earlier ones.
                remember(&opening, &REMEMBER, false, &result.fields);
                Ok(())
            }
            Err(e) => {
                *app.effect_dialogs_halftone_mut() = Some(open);
                Err(e)
            }
        }
    };
    // A failed preview leaves no previewed command on the interaction, but the interaction is still
    // the dialog's: `LivePreview::cancel` ends it, unless another edit previews in it now.
    let cancel: Box<dyn FnOnce(&mut VectorcraftApp)> = Box::new(|app| {
        if let Some(open) = app.effect_dialogs_halftone_mut().take()
            && open.in_source(app)
        {
            open.preview.cancel(app);
        }
    });
    let id = open_held_with(app, dialog, ok, HeldOptions { cancel: Some(cancel), ..Default::default() }).ok_or("no window")?;
    let preview = LivePreview::default();
    *app.effect_dialogs_halftone_mut() = Some(Open { id, document, preview, action_studio_entry, entry_params: seed, recorded });
    Ok(Value::Null)
}

/// The command's parameters from the dialog's fields. With a named style, the stored Shape and
/// Angle are left out so that the style's own shape and angle apply.
pub(crate) fn command_params(fields: &DialogFields) -> serde_json::Map<String, Value> {
    let mut params = json_of(&screen_params(false, fields), fields);
    if named_style(fields) {
        params.remove("shape");
        params.remove("angle");
    }
    params
}

/// Whether the stored screening is Scattered, in any letter case as the effect reads it.
fn scattered(fields: &DialogFields) -> bool {
    fields.text("screening").is_some_and(|s| s.eq_ignore_ascii_case("scattered"))
}

/// Whether the stored style is a named one, which sets the shape and the angle; Custom, no style
/// and a style this build does not know keep the stored Shape and Angle, so their rows show.
fn named_style(fields: &DialogFields) -> bool {
    matches!(fields.text("style").and_then(vectorcraft_effects::addons::halftone::style), Some(Some(_)))
}

/// Runs or ends the open dialog's preview for this frame.
pub fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(mut open) = app.effect_dialogs_halftone_mut().take() else { return };
    if !open.in_source(app) {
        open.preview = LivePreview::default();
        *app.effect_dialogs_halftone_mut() = Some(open);
        return;
    }
    let shown = app.dialogs().and_then(|host| {
        host.with(|h| {
            h.get_by_id::<HostedParamDialog>(open.id).map(|d| {
                let params = open.shown_params(d.fields());
                (d.is_previewing(), Value::Object(params))
            })
        })
    });
    if let Some((on, params)) = shown {
        // `run` reports a failed preview on the status line itself.
        let _ = open.preview.run(app, on, "Vector Halftone", CMD, &params);
    }
    *app.effect_dialogs_halftone_mut() = Some(open);
}

/// Whether the open Object → Vector Halftone dialog is showing its temporary dot group: a halftone preview that the
/// dialog ran, not one another edit put in its interaction.
pub fn previewing(app: &VectorcraftApp) -> bool {
    let Some(open) = app.effect_dialogs_halftone().as_ref() else { return false };
    open.in_source(app)
        && owns_preview(app)
        && open.preview.owns(app)
        && app.dialogs().is_some_and(|host| host.with(|h| h.get_by_id::<HostedParamDialog>(open.id).is_some_and(HostedParamDialog::is_previewing)))
}

impl Open {
    /// The parameters the preview draws: an entry's as OK would leave them, else the command's from the dialog's fields.
    fn shown_params(&self, fields: &DialogFields) -> serde_json::Map<String, Value> {
        match &self.entry_params {
            Some(entry) => self.merged(entry.clone(), fields),
            None => command_params(fields),
        }
    }

    /// Merge the dialog fields into the current Action Studio entry. Keep its Shape and Angle overrides unless
    /// the dialog selects a named style different from the one it opened with, ignoring case.
    fn merged(&self, mut entry: serde_json::Map<String, Value>, fields: &DialogFields) -> serde_json::Map<String, Value> {
        let mut params = command_params(fields);
        self.recorded.restore(&mut params, fields);
        let style = |params: &serde_json::Map<String, Value>| params.get("style").and_then(Value::as_str).map(str::to_ascii_lowercase);
        if named_style(fields) && self.entry_params.as_ref().and_then(style) != style(&params) {
            entry.remove("shape");
            entry.remove("angle");
        }
        entry.extend(params);
        entry
    }

    fn in_source(&self, app: &VectorcraftApp) -> bool {
        app.session().active().is_some_and(|doc| (doc.uid, doc.reverts) == self.document)
    }

    /// Whether the active drawing is the opening one, reverted since the dialog opened.
    fn reverted(&self, app: &VectorcraftApp) -> bool {
        let (uid, reverts) = self.document;
        app.session().active().is_some_and(|doc| doc.uid == uid && doc.reverts != reverts)
    }
}

fn owns_preview(app: &VectorcraftApp) -> bool {
    app.session().active().and_then(|st| st.interaction.as_ref()?.preview.as_ref()).is_some_and(|(cmd, _)| cmd == CMD)
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{DialogFields, Param, Value};

    /// `command_params` of this module.
    pub fn command_params(fields: &DialogFields) -> serde_json::Map<String, Value> {
        super::command_params(fields)
    }

    /// `screen_params` of this module.
    pub fn screen_params(live: bool, fields: &DialogFields) -> Vec<Param> {
        super::screen_params(live, fields)
    }

    /// `styles` of this module.
    pub fn styles() -> Vec<(&'static str, &'static str)> {
        super::styles()
    }
}
