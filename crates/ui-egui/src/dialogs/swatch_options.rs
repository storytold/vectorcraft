//! Swatch Options: name, colour type (process or spot), Global, colour mode with sliders and hex,
//! and the out-of-gamut and out-of-web-color warnings under the colour, previewed live on the canvas
//! (Cancel rolls the preview back). A click on a warning's icon or colour corrects the colour
//! (https://web.archive.org/web/20210601162814/https://helpx.adobe.com/pdf/illustrator_reference.pdf,
//! Swatch options; https://helpx.adobe.com/illustrator/using/adjusting-colors.html).
//! Double-clicking a swatch opens it for a solid colour; for a gradient it shows the name and the
//! gradient editor; patterns open pattern editing ([`open`]).
//!
//! Fields: `name`, `type` (`process` or `spot`), `global`, `mode` (`gray`, `rgb`, `hsb`, `lab`,
//! `cmyk` or `web`), `color` (`"#rrggbb"` or a colour object such as
//! `{"model": "cmyk", "c": 0.1, "m": 0.2, "y": 0.3, "k": 0}`) and `hex` (a display sRGB hex colour, as the
//! Hex Color field takes it, that replaces `color` in the next pass); a gradient swatch has a local `gradient` draft. The Preview
//! box is the dialog's.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use craft::cms::convert::CmykConverter;
use craft::color_ui::gradient::stops::AltDrop;
use craft::color_ui::ui::gradient::{GradientEditor, GradientStops, StopRef, StopRows, StopRules};
use craft::color_ui::ui::{ChannelRow, ChannelRule, ChannelUnit, ColorPanelMode, ColorPopover, ColorWarning, ColorWarningChip, Gamut, PickedColor};
use craft::color_ui::{CmykModel, GrayModel, not_web_safe, web_safe};
use craft::theme::{Channel, ColorModel, DefaultOn, HsbModel, LabModel, MAX_CHANNELS, ModelValues, Rgba, Srgba, kept_or_converted};
use craft::ui::buttons::Button;
use craft::ui::choice::Swatch;
use craft::ui::contract::{Bind, Entry, Politeness, Props as _, Show as _, ShowContainer as _, announce};
use craft::ui::dialog::{DialogId, FieldRefusal};
use craft::ui::display::{Picture, PictureSize};
use craft::ui::form::Field;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::{ThumbAspect, ThumbSize};
use craft::ui::patterns::form_dialogs::{CustomContext, DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::Label;
use craft::ui::runtime::focus::{self, FocusTarget};
use craft::ui::text::{HexField, NumberField};
use serde_json::{Value, json};
use vectorcraft_color::cms::{self, Model};
use vectorcraft_color::gradient::MIDPOINT_RANGE;
use vectorcraft_color::{Color, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::inks::{SpotInks, shown_gradient_paint};

use super::color_context::ColorContext;
use super::host::{HeldOptions, PreviewsOn as _, open_held_with, preview_canvas};
use crate::VectorcraftApp;
use crate::paint_preview::gradient_mesh;
use crate::panels::color::{WorkingRgb, color_of_values, gamut, model_values, picked_color, working_rgb};
use crate::panels::gradient::{app_stops, editor_stops, ramp_sampler};

/// The dialog kind of Swatch Options.
pub const KIND: &str = "swatchOptions";

/// What a dialog says when the window has no dialog host to open it on.
pub(super) const NO_WINDOW: &str = "no window";
const PREVIEW_LABEL: &str = "Swatch Options";

/// The open Swatch Options dialog: its owner, the swatch it edits and its last preview attempt.
#[derive(Clone, Debug)]
pub(crate) struct Open {
    /// The held dialog.
    pub(crate) id: DialogId,
    opening: Arc<()>,
    document: (u64, u64),
    color_context: ColorContext,
    /// The committed palette that the local gradient draft opened on, only for a gradient swatch.
    gradient_owner: Option<Arc<vectorcraft_doc::Document>>,
    preview_reset: u64,
    /// The interaction baseline the cached parameters last previewed against, including failed previews.
    preview_base: Weak<vectorcraft_doc::Document>,
    /// Rebasing only the selection keeps the document allocation but advances this revision.
    preview_revision: u64,
    /// The name of the swatch being edited.
    swatch: String,
    /// The cached `swatch.edit` parameters for the last preview attempt.
    last: Option<Value>,
}

/// Colour modes, in menu order, with their `mode` field / `swatch.edit` ids and labels.
const MODES: [(ColorPanelMode, &str, &str); 6] = [
    (ColorPanelMode::GrayscaleSlider, "gray", "Grayscale"),
    (ColorPanelMode::RgbSliders, "rgb", "RGB"),
    (ColorPanelMode::HsbSliders, "hsb", "HSB"),
    (ColorPanelMode::LabSliders, "lab", "Lab"),
    (ColorPanelMode::CmykSliders, "cmyk", "CMYK"),
    (ColorPanelMode::WebColorSliders, "web", "Web Safe RGB"),
];

/// The web levels are 51 apart, so Web Safe RGB sliders step by that.
const WEB_STEP: f64 = 51.0;

pub(super) fn mode_id(m: ColorPanelMode) -> &'static str {
    MODES.iter().find(|x| x.0 == m).map_or("rgb", |x| x.1)
}

fn mode_of(fields: &DialogFields) -> ColorPanelMode {
    let id = fields.text("mode");
    MODES.iter().find(|x| Some(x.1) == id).map_or(ColorPanelMode::RgbSliders, |x| x.0)
}

/// The mode a colour was authored in.
pub(super) fn mode_of_color(c: &Color) -> ColorPanelMode {
    match c.model() {
        Model::Rgb => ColorPanelMode::RgbSliders,
        Model::Cmyk => ColorPanelMode::CmykSliders,
        Model::Gray => ColorPanelMode::GrayscaleSlider,
        Model::Lab => ColorPanelMode::LabSliders,
    }
}

/// The colour model the sliders of `mode` edit (HSB and Web Safe RGB are views of RGB).
fn model_kind(mode: ColorPanelMode) -> Model {
    match mode {
        ColorPanelMode::GrayscaleSlider => Model::Gray,
        ColorPanelMode::LabSliders => Model::Lab,
        ColorPanelMode::CmykSliders => Model::Cmyk,
        _ => Model::Rgb,
    }
}

/// The channels and tracks the sliders of `mode` show. RGB, HSB and Web Safe RGB edit components in the
/// dialog's RGB space, and their tracks show the colors those components give.
fn channel_model(mode: ColorPanelMode) -> Box<dyn ColorModel> {
    match mode {
        ColorPanelMode::GrayscaleSlider => Box::new(GrayModel),
        ColorPanelMode::HsbSliders => Box::new(WorkingHsb),
        ColorPanelMode::LabSliders => Box::new(LabModel),
        // PLAN: the CMYK tracks run through the built-in coated converter; color-w9 gives no model over the app's CMS.
        ColorPanelMode::CmykSliders => Box::new(CmykModel::new(CmykConverter::coated().clone())),
        _ => Box::new(WorkingRgb),
    }
}

/// HSB of the components in the dialog's RGB space: hue, saturation and brightness of its RGB numbers,
/// with tracks in the display colors those numbers give.
struct WorkingHsb;

impl ColorModel for WorkingHsb {
    fn id(&self) -> &'static str {
        HsbModel.id()
    }
    fn name(&self) -> &'static str {
        HsbModel.name()
    }
    fn channels(&self) -> &[Channel] {
        static HSB: HsbModel = HsbModel;
        HSB.channels()
    }
    fn from_srgb(&self, c: Srgba) -> ModelValues {
        HsbModel.from_srgb(working(&shown_as([c.r, c.g, c.b])))
    }
    fn to_srgb(&self, v: &[f32; MAX_CHANNELS]) -> Srgba {
        let s = HsbModel.to_srgb(v);
        srgba(&Color::rgb(s.r, s.g, s.b))
    }
    fn default_on(&self) -> DefaultOn {
        HsbModel.default_on()
    }
}

/// The gradient draft's CMYK channels in the opening drawing's active color settings. Channel
/// metadata comes from the shared CMYK model; the app's existing CMS handles profile conversion.
struct WorkingCmyk;

impl WorkingCmyk {
    fn metadata() -> &'static CmykModel {
        static MODEL: OnceLock<CmykModel> = OnceLock::new();
        MODEL.get_or_init(|| CmykModel::new(CmykConverter::coated().clone()))
    }
}

impl ColorModel for WorkingCmyk {
    fn id(&self) -> &'static str {
        Self::metadata().id()
    }
    fn name(&self) -> &'static str {
        Self::metadata().name()
    }
    fn channels(&self) -> &[Channel] {
        Self::metadata().channels()
    }
    fn from_srgb(&self, color: Srgba) -> ModelValues {
        let profiles = cms::active();
        let inks = profiles.srgb_to_cmyk([color.r, color.g, color.b], profiles.settings().intent);
        ModelValues::new(self.id(), &inks.map(|value| value * 100.0))
    }
    fn to_srgb(&self, values: &[f32; MAX_CHANNELS]) -> Srgba {
        srgba(&color_of_values(&ModelValues::new(self.id(), values)))
    }
    fn default_on(&self) -> DefaultOn {
        Self::metadata().default_on()
    }
}

/// The dialog's colour: a hex string or a serialized colour.
pub(super) fn color_of(fields: &DialogFields) -> Color {
    match fields.get("color") {
        Some(FieldValue::Text(s) | FieldValue::Json(Value::String(s))) => Color::from_hex(s),
        Some(FieldValue::Json(v)) => serde_json::from_value(v.clone()).ok(),
        _ => None,
    }
    .unwrap_or(Color::BLACK)
}

/// The dialog's colour in its Color Mode, which the sliders show and OK gives the swatch: converted through the active
/// color settings and snapped to the web colours for Web Safe RGB, as `swatch.edit` does with [`colour_params`]. The
/// field keeps the colour itself until an edit.
pub(super) fn colour_in_mode(fields: &DialogFields) -> Color {
    let (mode, color) = (mode_of(fields), color_of(fields));
    if mode == ColorPanelMode::WebColorSliders {
        return web_color(&color);
    }
    let cms = cms::active();
    cms.convert(&color, model_kind(mode), cms.settings().intent)
}

pub(super) fn set_color(fields: &mut DialogFields, c: Color) {
    fields.set("color", FieldValue::Json(json!(c)));
}

fn is_spot(fields: &DialogFields) -> bool {
    fields.text("type") == Some("spot")
}

fn srgba(c: &Color) -> Srgba {
    let [r, g, b] = c.to_rgb();
    Srgba::rgb(r, g, b)
}

fn to8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// `c`'s components in the dialog's RGB space, as the framework's color type: the numbers the RGB, HSB and Web
/// Safe RGB controls show and edit.
fn working(c: &Color) -> Srgba {
    let [r, g, b] = working_rgb(c);
    Srgba::rgb(r, g, b)
}

/// `c` on the nearest web-safe color: each component in the dialog's RGB space on the nearest multiple of
/// 0x33, as the Color panel and `swatch.edit` with `mode: "web"` snap it.
fn web_color(c: &Color) -> Color {
    let [r, g, b] = web_safe(working_rgb(c));
    Color::rgb(r, g, b)
}

/// The display color of the web color a click on the Out of Web Color warning gives `c`; `None` when `c`'s
/// components in the dialog's RGB space are web-safe already.
fn web_warning(c: &Color) -> Option<Srgba> {
    not_web_safe(working_rgb(c)).map(|[r, g, b]| srgba(&Color::rgb(r, g, b)))
}

/// The Hex Color field's value: the display sRGB `c` shows as, as the Color panel's hex field shows it.
fn hex_of(c: &Color) -> Rgba {
    let [r, g, b] = c.to_rgb();
    Rgba([to8(r), to8(g), to8(b), 255])
}

/// The RGB color that shows as the display sRGB `srgb` in the dialog's RGB space: what a hex value in the Hex
/// Color field stands for, as a hex pick in the Color panel does.
fn shown_as(srgb: [f32; 3]) -> Color {
    crate::screen_color::sampled(&cms::active(), srgb)
}

/// The color that `values`, edited in `mode`, give. HSB describes components in the dialog's RGB space.
fn colour_from(mode: ColorPanelMode, values: ModelValues) -> Color {
    let c = if values.model == HsbModel.id() {
        let s = HsbModel.to_srgb(&values.values);
        Color::rgb(s.r, s.g, s.b)
    } else {
        color_of_values(&values)
    };
    if mode == ColorPanelMode::WebColorSliders { web_color(&c) } else { c }
}

/// The HSB values kept from the last edit, which keep the hue of a grey and the hue and saturation of black.
fn kept_hsb(fields: &DialogFields) -> Option<ModelValues> {
    let v = match fields.get("hsb")? {
        FieldValue::Json(v) => serde_json::from_value::<[f32; 3]>(v.clone()).ok()?,
        FieldValue::Color(c) => *c,
        _ => return None,
    };
    Some(ModelValues::new(HsbModel.id(), &v))
}

/// The values the sliders of `mode` show for `color`: HSB shows its RGB components in the dialog's RGB space as
/// hue, saturation and brightness.
fn shown_values(mode: ColorPanelMode, color: &Color, fields: &DialogFields) -> ModelValues {
    if mode == ColorPanelMode::HsbSliders { kept_or_converted(&HsbModel, working(color), kept_hsb(fields).as_ref()) } else { model_values(color) }
}

/// The label of a row, without the colon the form adds.
pub(super) fn field_label(text: &str) -> String {
    text.trim_end_matches(':').to_owned()
}

/// The Swatch Name row.
pub(super) fn name_row() -> Param {
    Param::new("name", field_label(tl!("Swatch Name:")), ParamKind::text(""))
}

/// A hosted dialog for the command `key`, whose rows are `rows`: the one way the colour dialogs build theirs. One
/// that `previews` does so on `canvas`.
pub(super) fn hosted(
    ctx: &egui::Context,
    key: &'static str,
    title: &str,
    fields: DialogFields,
    rows: Vec<Param>,
    previews: bool,
    canvas: Option<egui::Id>,
) -> HostedParamDialog {
    let title = title.to_owned();
    HostedParamDialog::new(ctx, key, fields, move |values| {
        ParamDialog::new(key, title.clone(), rows.clone()).values(Bind::bound(values)).previews_on(previews, canvas)
    })
}

/// Runs `f` on the hosted dialog `id`; `None` when the dialog or the window is gone.
pub(super) fn with_dialog<R>(app: &VectorcraftApp, id: DialogId, f: impl FnOnce(&mut HostedParamDialog) -> R) -> Option<R> {
    app.dialogs()?.with(|host| host.get_mut_by_id::<HostedParamDialog>(id).map(f))
}

/// The rows of Swatch Options and New Swatch for a colour: name, type, Global, mode and the colour with its
/// warnings. Keep the opening document's profiles with its printable gamut test so a draw after switching
/// documents still converts the draft and draws its tracks through the owning document's RGB space.
pub(super) fn colour_rows(gamut: Gamut<'static>) -> Vec<Param> {
    let gamut = Arc::new(gamut);
    let profiles = cms::active();
    let types = vec![("process".to_owned(), tl!("Process Color").to_owned().into()), ("spot".to_owned(), tl!("Spot Color").to_owned().into())];
    let modes = MODES.iter().map(|(_, id, label)| ((*id).to_owned(), Label::from(tl!(label).to_owned()))).collect();
    vec![
        name_row(),
        Param::new("type", field_label(tl!("Color Type:")), ParamKind::choice(types, Some("process".to_owned()))),
        // Spot colours are always global.
        Param::new("global", tl!("Global").to_owned(), ParamKind::bool(false)).enabled_when("type", "process").disabled_value(true),
        Param::new("mode", field_label(tl!("Color Mode:")), ParamKind::choice(modes, Some("rgb".to_owned()))),
        Param::custom("color", tl!("Color").to_owned(), move |ui, fields, context| {
            cms::with_active(profiles.clone(), || edit_colour(ui, fields, &gamut, context))
        })
        .companions(["hex", "hsb"]),
    ]
}

/// The colour fields of a swatch: its type, Global, mode and colour.
pub(super) fn colour_fields(fields: &mut DialogFields, color: Color, spot: bool, global: bool) {
    fields.set("type", if spot { "spot" } else { "process" });
    fields.set("global", spot || global);
    fields.set("mode", mode_id(mode_of_color(&color)));
    set_color(fields, color);
}

/// `swatch.edit` and `swatch.new` parameters of the dialog's colour: the colour, its mode (the command converts the
/// colour to it), spot and global.
pub(super) fn colour_params(fields: &DialogFields) -> Value {
    let spot = is_spot(fields);
    json!({
        "color": color_of(fields),
        "mode": mode_id(mode_of(fields)),
        "global": spot || fields.bool("global").unwrap_or(false),
        "spot": spot,
    })
}

/// Open the editor of swatch `name`: Swatch Options for a colour (a tint swatch's base) or a
/// gradient (its name and gradient), pattern editing for a pattern.
pub fn open(app: &mut VectorcraftApp, name: &str) -> Result<Value, String> {
    let d = app.session.active().map(|st| &st.doc);
    let sw = d.and_then(|d| d.swatch(name)).ok_or_else(|| format!("no swatch `{name}`"))?;
    if let Some((base, _)) = sw.tint_of()
        && d.is_some_and(|d| d.swatch(base).is_some())
    {
        let base = base.to_string();
        return open(app, &base);
    }
    let sw = sw.clone();
    let mut fields = DialogFields::new();
    fields.set("name", name);
    match &sw.paint {
        Paint::Solid { color, .. } => {
            colour_fields(&mut fields, *color, sw.spot, sw.global);
            launch(app, name, fields, colour_rows(gamut(app)), None)
        }
        Paint::Gradient(_) => {
            // A previous Swatch Options draft can temporarily recolor this gradient. Capture the
            // committed drawing beneath that owned preview, which launch will cancel as usual.
            let owner = gradient_owner_document(app).cloned().ok_or("no drawing")?;
            let Some(Paint::Gradient(g)) = owner.swatch(name).map(|swatch| &swatch.paint) else {
                return Err(tl!("The swatch changed. Reopen this dialog to continue.").into());
            };
            let (gradient, profiles) = (g.clone(), vectorcraft_engine::cmd::colormgmt::doc_cms(&owner));
            fields.set("gradient", FieldValue::Json(Value::Null));
            let colors = cms::with_active(profiles.clone(), || GradientSwatchColor::choices(&owner));
            let opening = owner.clone();
            let state = Mutex::new(GradientDraftUi::default());
            let editor = Param::custom("gradient", tl!("Gradient").to_owned(), move |ui, fields, _| {
                let mut state = state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                cms::with_active(profiles.clone(), || edit_gradient(ui, fields, &gradient, &profiles, &owner, &colors, &mut state))
            })
            .on_set(set_gradient_draft)
            .full_width();
            launch(app, name, fields, vec![name_row(), editor], Some(opening))
        }
        Paint::Pattern { pattern, .. } => {
            app.run("object.pattern.edit", json!({"name": pattern}))?;
            app.ui.open_panel = Some("patternOptions".into());
            Ok(Value::Null)
        }
        Paint::None => Err(format!("`{name}` has no options")),
    }
}

/// The preview of a gradient swatch in a thin frame: the mesh of the Swatches panel's chip ([`gradient_mesh`]), which
/// follows the gradient's kind, angle and color mixing, in the colors of `profiles`. The checkerboard shows where the
/// gradient is see-through. Two spot inks of `owner` side by side print over each other.
fn gradient_picture(ui: &mut egui::Ui, gradient: &GradientPaint, profiles: &Arc<cms::Cms>, owner: &vectorcraft_doc::Document) -> egui::Response {
    Picture::painter(tl!("Gradient preview"), ThumbAspect::new(16, 9), |cx, rect| {
        let inner = cx.plot_frame(rect);
        cx.checker(inner);
        cms::with_active(profiles.clone(), || gradient_mesh(cx, inner, &shown_gradient_paint(owner, gradient)));
    })
    .extent(PictureSize::Sample(ThumbSize::Medium))
    .show(ui)
}

/// The opening gradient stays intact until the user edits a control. A draft is local to the dialog.
fn gradient_draft(fields: &DialogFields) -> Result<Option<GradientPaint>, String> {
    match fields.get("gradient") {
        None | Some(FieldValue::Json(Value::Null)) => Ok(None),
        Some(FieldValue::Json(value)) => serde_json::from_value(value.clone()).map(Some).map_err(|_| tl!("Invalid gradient draft").into()),
        _ => Err(tl!("Invalid gradient draft").into()),
    }
}

/// Refuse a malformed field without changing the existing draft. An explicit null clears it.
fn set_gradient_draft(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    if !value.is_null() && serde_json::from_value::<GradientPaint>(value.clone()).is_err() {
        return Err(FieldRefusal::Rejects(&value).message(key));
    }
    let mut value = value;
    if let Some(object) = value.as_object_mut() {
        object.remove("openingStops");
    }
    fields.set(key, FieldValue::Json(value));
    Ok(())
}

/// The opening drawing's solid swatches, as choices for a local gradient stop.
struct GradientSwatchColor {
    name: String,
    color: Color,
    link: Option<(String, f32)>,
}

/// First occurrence of each swatch name, with Registration as the same fallback as Document::swatch.
fn first_swatches(doc: &vectorcraft_doc::Document) -> Vec<&vectorcraft_color::Swatch> {
    let mut names = HashSet::new();
    let mut list: Vec<_> = doc.swatches_iter().filter(|swatch| names.insert(swatch.name.as_str())).collect();
    if !names.contains(vectorcraft_color::swatch::REGISTRATION) {
        list.insert(0, vectorcraft_color::swatch::registration());
    }
    list
}

impl GradientSwatchColor {
    fn choices(doc: &vectorcraft_doc::Document) -> Vec<Self> {
        // Resolve the same base colors as Document::tint_paint, once per global swatch. Tint choices
        // can then use their base without scanning the document's palette for each choice.
        let swatches = first_swatches(doc);
        let bases: HashMap<_, _> = swatches
            .iter()
            .copied()
            .filter_map(|swatch| match swatch.paint {
                Paint::Solid { color, swatch: None, .. } if swatch.global => Some((swatch.name.as_str(), doc.linked_color(color, swatch.spot))),
                _ => None,
            })
            .collect();
        swatches
            .iter()
            .copied()
            .filter_map(|swatch| {
                let stored = swatch.paint.color()?;
                let link = swatch.tint_of().map(|(name, tint)| (name.to_owned(), tint)).or_else(|| swatch.global.then(|| (swatch.name.clone(), 1.0)));
                let color = link.as_ref().and_then(|(name, tint)| bases.get(name.as_str()).map(|base| base.tinted(*tint))).unwrap_or(stored);
                Some(Self { name: swatch.name.clone(), color, link })
            })
            .collect()
    }
}

/// A draft may carry links from the opening palette, including an imported missing link. A link
/// that was renamed, replaced, recolored or deleted while the dialog was open must not be restored.
/// Point positions must also fit the current canvas, which may have changed since opening.
fn validate_gradient_context(opening: &vectorcraft_doc::Document, current: &vectorcraft_doc::Document, draft: &GradientPaint) -> Result<(), String> {
    if draft.freeform.as_ref().is_some_and(|freeform| freeform.points.iter().any(|point| !current.within_limit(point.at))) {
        return Err(tl!("A color point is outside the drawing's coordinate limit. Reopen this dialog to continue.").into());
    }
    let names: HashSet<_> = draft.gradient.stops.iter().filter_map(|stop| stop.swatch.as_deref()).collect();
    if names.is_empty() {
        return Ok(());
    }
    let former: HashMap<_, _> = first_swatches(opening)
        .into_iter()
        .filter(|swatch| names.contains(swatch.name.as_str()))
        .map(|swatch| (swatch.name.as_str(), swatch))
        .collect();
    let now: HashMap<_, _> = first_swatches(current)
        .into_iter()
        .filter(|swatch| names.contains(swatch.name.as_str()))
        .map(|swatch| (swatch.name.as_str(), swatch))
        .collect();
    if former != now || (opening.spot_use_lab != current.spot_use_lab && former.values().any(|swatch| swatch.spot)) {
        return Err(tl!("A linked color swatch changed. Reopen this dialog to continue.").into());
    }
    Ok(())
}

#[derive(Default)]
struct GradientDraftUi {
    point: usize,
    /// The local color popover's stop index and anchor. Discarded with this opening of the dialog.
    color: Option<(usize, egui::Rect)>,
}

fn edit_gradient(
    ui: &mut egui::Ui,
    fields: &mut DialogFields,
    opening: &GradientPaint,
    profiles: &Arc<cms::Cms>,
    owner: &vectorcraft_doc::Document,
    colors: &[GradientSwatchColor],
    state: &mut GradientDraftUi,
) -> egui::Response {
    let mut draft = gradient_draft(fields).ok().flatten().unwrap_or_else(|| opening.clone());
    let before = draft.clone();
    let mut origins =
        match fields.get("gradient") {
            Some(FieldValue::Json(value)) => value.get("openingStops").and_then(|v| serde_json::from_value::<Vec<Option<usize>>>(v.clone()).ok()),
            _ => None,
        }
        .filter(|sources| sources.len() == draft.gradient.stops.len())
        .unwrap_or_else(|| {
            if draft == *opening { (0..draft.gradient.stops.len()).map(Some).collect() } else { vec![None; draft.gradient.stops.len()] }
        });
    let old_origins = origins.clone();
    // A custom field is laid out as a single horizontal row by the dialog host. Keep all
    // editor controls in one column so the ramp cannot push the swatch/tint fields off the dialog.
    let mut response = ui
        .vertical(|ui| {
            let response = gradient_picture(ui, &draft, profiles, owner);
            if draft.gradient.kind == GradientKind::Freeform && draft.has_freeform_points() {
                edit_freeform_swatch(ui, &mut draft, owner.coord_limit(), state, response)
            } else {
                edit_ramp_swatch(ui, &mut draft, owner, colors, state, &mut origins, response)
            }
        })
        .inner;
    if draft != before || origins != old_origins {
        let value = if draft == *opening {
            Value::Null
        } else {
            let mut value = json!(draft);
            value["openingStops"] = json!(origins);
            value
        };
        fields.set("gradient", FieldValue::Json(value));
        response.mark_changed();
    }
    response
}

fn edit_freeform_swatch(
    ui: &mut egui::Ui,
    draft: &mut GradientPaint,
    coord_limit: f64,
    state: &mut GradientDraftUi,
    mut response: egui::Response,
) -> egui::Response {
    if let Some(mut freeform) = draft.freeform.clone() {
        let mut selected = state.point.min(freeform.points.len() - 1);
        let entries: Vec<_> = (0..freeform.points.len()).map(|index| Entry::new(index, format!("{} {}", tl!("Color point"), index + 1))).collect();
        let picker = Select::new(tl!("Color point"), Bind::given(selected), &entries).show(ui);
        if let Some(&index) = picker.events.committed() {
            selected = index;
        }
        let row = ui.push_id(selected, |ui| {
            let point = &mut freeform.points[selected];
            let color = srgba(&point.color);
            let picked = PickedColor::in_model(color, model_values(&point.color));
            let well = ColorPopover::new(tl!("Color"), Bind::given(picked))
                .picker(|picker| picker.models([&WorkingRgb as &dyn ColorModel, &WorkingHsb, &GrayModel, &WorkingCmyk, &LabModel]))
                .show(ui);
            if let Some(value) = well.events.committed() {
                point.color = picked_color(value);
            }
            if let Some(value) = gradient_number(ui, tl!("Opacity"), f64::from(point.opacity) * 100.0, 0.0..=100.0, "%") {
                point.opacity = (value / 100.0) as f32;
            }
            if let Some(value) = gradient_number(ui, tl!("Spread"), f64::from(point.spread) * 100.0, 0.0..=100.0, "%") {
                point.spread = (value / 100.0) as f32;
            }
            if let Some(value) = gradient_number(ui, tl!("X"), point.at.x, -coord_limit..=coord_limit, "pt") {
                point.at.x = value;
            }
            if let Some(value) = gradient_number(ui, tl!("Y"), point.at.y, -coord_limit..=coord_limit, "pt") {
                point.at.y = value;
            }
        });
        let point_selector = picker.response.id;
        response = response.union(picker.response).union(row.response);
        let actions = ui.horizontal(|ui| {
            if Button::new(tl!("Duplicate color point")).show(ui).clicked() {
                selected = freeform.add_point(freeform.points[selected]);
                let number = (selected + 1).to_string();
                announce(ui.ctx(), crate::i18n::fmt(tl!("Color point {number} added"), &[("number", &number)]), Politeness::Polite);
            }
            if Button::new(tl!("Remove color point")).enabled(freeform.points.len() > 1).show(ui).clicked() {
                freeform.remove_point(selected);
                selected = selected.min(freeform.points.len() - 1);
                focus::request(ui.ctx(), FocusTarget::Id(point_selector));
                announce(ui.ctx(), tl!("Color point removed"), Politeness::Polite);
            }
        });
        state.point = selected;
        response = response.union(actions.response);
        if draft.freeform.as_ref() != Some(&freeform) {
            draft.set_freeform(freeform);
        }
    }
    response
}

fn edit_ramp_swatch(
    ui: &mut egui::Ui,
    draft: &mut GradientPaint,
    owner: &vectorcraft_doc::Document,
    colors: &[GradientSwatchColor],
    state: &mut GradientDraftUi,
    origins: &mut Vec<Option<usize>>,
    mut response: egui::Response,
) -> egui::Response {
    let original_stops = editor_stops(&draft.gradient.stops);
    let source = draft.gradient.clone();
    let base = source.stops.clone();
    let spots = SpotInks::of(owner, &source);
    let ramp = ramp_sampler(source, &draft.gradient.stops, base, spots.clone());
    let sampler = move |stops: &GradientStops, at: f32| {
        let (color, opacity) = ramp(stops, at);
        let shown = srgba(&color);
        Srgba::new(shown.r, shown.g, shown.b, opacity)
    };
    let editor = GradientEditor::new(tl!("Gradient"), Bind::given(original_stops))
        .rules(StopRules::new(StopRows::Combined).alt_drop(AltDrop::Swap).midpoint_range(MIDPOINT_RANGE))
        .midpoints(draft.gradient.kind != GradientKind::Freeform)
        .sampler(&sampler)
        .show(ui);
    if let Some(stops) = editor.edit.events.committed() {
        // Tags follow their source through moves and swaps, and repeat when a stop is copied.
        // Carry the opening index across multiple edits of the local draft.
        *origins = stops
            .color
            .iter()
            .map(|stop| usize::try_from(stop.tag).ok().and_then(|tag| tag.checked_sub(1)).and_then(|i| origins.get(i).copied().flatten()))
            .collect();
        draft.gradient.stops = app_stops(&draft.gradient, &draft.gradient.stops, stops, spots.as_ref());
        state.color = None;
    }
    if let Some(StopRef::Color(index)) = editor.selected
        && let Some(stop) = draft.gradient.stops.get_mut(index)
    {
        response = response.union(swatch_stop(ui, stop, owner, colors));
    }
    if let Some(request) = editor.color_requested {
        state.color = Some((request.index, request.rect.unwrap_or(editor.edit.response.rect)));
    }
    if let Some((index, rect)) = state.color {
        if editor.selected != Some(StopRef::Color(index)) {
            state.color = None;
        } else if let Some(stop) = draft.gradient.stops.get_mut(index) {
            let mut anchor = editor.edit.response.clone();
            anchor.rect = rect;
            let mut open = true;
            let color = PickedColor::in_model(srgba(&stop.color), model_values(&stop.color));
            let picker = ColorPopover::new(tl!("Color"), Bind::given(color))
                .anchor(&anchor, Bind::bound(&mut open))
                .picker(|picker| picker.models([&WorkingRgb as &dyn ColorModel, &WorkingHsb, &GrayModel, &WorkingCmyk, &LabModel]))
                .show(ui);
            if let Some(value) = picker.events.committed() {
                let color = picked_color(value);
                if color != stop.color {
                    stop.set_color(color, None);
                }
            }
            if !picker.open {
                state.color = None;
            }
        } else {
            state.color = None;
        }
    }
    response = response.union(editor.edit.response);
    response
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StopSwatchChoice {
    Custom,
    Missing,
    Listed(usize),
}

/// Pick an actual process, global or spot swatch for the selected stop. A tint retains its base link.
fn swatch_stop(ui: &mut egui::Ui, stop: &mut GradientStop, owner: &vectorcraft_doc::Document, colors: &[GradientSwatchColor]) -> egui::Response {
    use StopSwatchChoice::{Custom, Listed, Missing};
    let selected = stop.swatch.as_ref().map_or(Custom, |name| {
        colors
            .iter()
            .position(|choice| choice.link.as_ref().is_some_and(|(base, tint)| base == name && *tint == stop.tint))
            .or_else(|| colors.iter().position(|choice| &choice.name == name))
            .map_or(Missing, Listed)
    });
    let mut entries = vec![Entry::new(Custom, tl!("Custom color").to_owned())];
    if selected == Missing
        && let Some(name) = &stop.swatch
    {
        entries.push(Entry::new(Missing, crate::i18n::fmt(tl!("Missing swatch: {name}"), &[("name", name)])));
    }
    entries.extend(colors.iter().enumerate().map(|(index, choice)| Entry::new(Listed(index), choice.name.clone())));
    let selection = Select::new(tl!("Color swatch"), Bind::given(selected), &entries).show(ui);
    if let Some(picked) = selection.events.committed()
        && *picked != selected
    {
        match *picked {
            Listed(index) => {
                if let Some(choice) = colors.get(index) {
                    stop.set_color(choice.color, choice.link.clone());
                }
            }
            Custom => stop.set_color(stop.color, None),
            Missing => {}
        }
    }
    if let Some(base) = stop.swatch.as_ref().and_then(|name| colors.iter().find(|choice| choice.name == *name))
        && let Some(value) = gradient_number(ui, tl!("Tint"), f64::from(stop.tint) * 100.0, 0.0..=100.0, "%")
    {
        let tint = (value / 100.0) as f32;
        if tint != stop.tint {
            let profiles = cms::active();
            stop.color = stop
                .plates
                .and_then(|plates| vectorcraft_doc::inks::mixed_stop_color(owner, &profiles, &base.name, tint, plates, profiles.settings().intent))
                .unwrap_or_else(|| base.color.tinted(tint));
            stop.tint = tint;
        }
    }
    selection.response
}

/// Commits a labeled number in the local gradient draft, using the shared field's keyboard and mouse behavior.
fn gradient_number(ui: &mut egui::Ui, label: &str, value: f64, range: std::ops::RangeInclusive<f64>, unit: &'static str) -> Option<f64> {
    let field = Field::new(label.to_owned())
        .show(ui, |ui, _| NumberField::new(label.to_owned(), Bind::given(Some(value))).range(range.clone()).unit(unit).show(ui));
    field.inner?.edit.events.committed().copied().flatten()
}

/// Opens the held dialog over swatch `swatch`: OK is one `swatch.edit` undo step, Cancel rolls the preview back.
fn launch(
    app: &mut VectorcraftApp,
    swatch: &str,
    fields: DialogFields,
    rows: Vec<Param>,
    gradient_owner: Option<Arc<vectorcraft_doc::Document>>,
) -> Result<Value, String> {
    let active = app.session.active().ok_or("no drawing")?;
    let document = (active.uid, active.reverts);
    let color_context = ColorContext::new(&active.doc);
    let ctx = app.ui_ctx.clone().ok_or(NO_WINDOW)?;
    let dialog = hosted(&ctx, KIND, tl!("Swatch Options"), fields, rows, true, preview_canvas(app));
    if owns_preview(app) {
        let _ = app.session.cancel_interaction();
    }
    let opening = Arc::new(());
    let cancelled = Arc::clone(&opening);
    let ok = |app: &mut VectorcraftApp, answer: &ParamResult| -> Result<(), String> {
        let open = app.ui.swatch_options.as_ref().ok_or("the Swatch Options dialog is gone")?;
        let Some(active) = app.session.active().filter(|st| st.uid == open.document.0) else {
            return Err(tl!("Return to the original drawing to edit this swatch").into());
        };
        if active.reverts != open.document.1 {
            return Err(tl!("The document was reverted. Reopen this dialog to continue.").into());
        }
        open.color_context.validate(&active.doc)?;
        let edited = open.swatch.clone();
        let gradient = gradient_draft(&answer.fields)?;
        if let (Some(owner), Some(draft)) = (&open.gradient_owner, &gradient) {
            validate_gradient_context(owner, gradient_owner_document(app).ok_or("no drawing")?, draft)?;
        }
        // A canvas gesture that took the preview off finishes before the swatch changes.
        if app.session.dialog_preview_suspended() {
            return Err(tl!("Finish the current edit before changing this swatch").into());
        }
        // The edit replaces the preview, so the preview is dropped first.
        if owns_preview(app) {
            let _ = app.session.cancel_interaction();
        } else if app.session.in_interaction() {
            app.keep_typing()?;
            if app.session.in_interaction() {
                return Err(tl!("Finish the current edit before changing this swatch").into());
            }
        }
        app.run("swatch.edit", edit_params(&edited, &answer.fields))?;
        app.ui.swatch_options = None;
        Ok(())
    };
    let cancel = move |app: &mut VectorcraftApp| {
        if app.ui.swatch_options.as_ref().is_some_and(|open| Arc::ptr_eq(&open.opening, &cancelled)) {
            if owns_preview(app) {
                let _ = app.session.cancel_interaction();
            }
            app.ui.swatch_options = None;
        }
    };
    let id = open_held_with(app, dialog, ok, HeldOptions { parent: None, cancel: Some(Box::new(cancel)) }).ok_or(NO_WINDOW)?;
    app.ui.swatch_options = Some(Open {
        id,
        opening,
        document,
        color_context,
        gradient_owner,
        preview_reset: app.session.tool_resets(),
        preview_base: Weak::new(),
        preview_revision: 0,
        swatch: swatch.to_owned(),
        last: None,
    });
    Ok(Value::Null)
}

/// `swatch.edit` parameters from the fields, including a changed gradient draft.
fn edit_params(swatch: &str, fields: &DialogFields) -> Value {
    let mut p = if fields.contains("color") { colour_params(fields) } else { json!({}) };
    if let Ok(Some(draft)) = gradient_draft(fields) {
        p["paint"] = crate::panels::swatch_paint_params(&Paint::Gradient(Box::new(draft)));
        if let Some(FieldValue::Json(value)) = fields.get("gradient")
            && let Some(origins) = value.get("openingStops").and_then(Value::as_array)
            && let Some(stops) = p.pointer_mut("/paint/gradient/stops").and_then(Value::as_array_mut)
            && stops.len() == origins.len()
        {
            for (stop, origin) in stops.iter_mut().zip(origins) {
                if origin.is_u64() {
                    stop["sourceStop"] = origin.clone();
                }
            }
        }
    }
    p["name"] = json!(swatch);
    p["newName"] = json!(fields.text("name").unwrap_or_default());
    p
}

/// Whether the active interaction belongs to this dialog.
fn owns_preview(app: &VectorcraftApp) -> bool {
    app.ui.swatch_options.as_ref().is_some_and(|open| {
        open.last.is_some()
            && open.preview_reset == app.session.tool_resets()
            && app.session.active().is_some_and(|st| {
                (st.uid, st.reverts) == open.document
                    && st.interaction.as_ref().is_some_and(|interaction| interaction.dialog_preview && interaction.label == PREVIEW_LABEL)
            })
    })
}

/// The gradient dialog's committed drawing beneath its own ordinary Swatch Options preview.
fn gradient_owner_document(app: &VectorcraftApp) -> Option<&Arc<vectorcraft_doc::Document>> {
    let active = app.session.active()?;
    if owns_preview(app)
        && let Some(interaction) = &active.interaction
    {
        return Some(&interaction.doc);
    }
    Some(&active.doc)
}

/// Keeps the canvas preview in sync with the draft and drops it when Preview is off.
/// Reuses the last attempt only while its parameters and interaction baseline are unchanged.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(open) = app.ui.swatch_options.as_ref().filter(|open| app.session.active().is_some_and(|st| (st.uid, st.reverts) == open.document))
    else {
        return;
    };
    if app.session.active().is_some_and(|st| open.color_context.validate(&st.doc).is_err()) {
        if owns_preview(app) {
            let _ = app.session.cancel_interaction();
        }
        return;
    }
    let same_base = app
        .session
        .active()
        .and_then(|st| st.interaction.as_ref())
        .is_some_and(|it| Weak::ptr_eq(&open.preview_base, &Arc::downgrade(&it.doc)) && open.preview_revision == it.revision);
    let (id, swatch, last) = (open.id, open.swatch.clone(), open.last.clone());
    let gradient_owner = open.gradient_owner.clone();
    let owns_preview = owns_preview(app);
    correct(app, id);
    let Some((previewing, fields)) = with_dialog(app, id, |d| (d.is_previewing(), d.fields().clone())) else { return };
    let want = previewing.then(|| edit_params(&swatch, &fields));
    if let Some(params) = &want {
        if app.session.dialog_preview_suspended() {
            return;
        }
        // A canceled interaction must restart even when the draft is unchanged.
        if want == last && owns_preview && same_base {
            return;
        }
        if let Some(owner) = &gradient_owner
            && let Err(error) = gradient_draft(&fields).and_then(|draft| match draft {
                Some(draft) => validate_gradient_context(owner, gradient_owner_document(app).ok_or("no drawing")?, &draft),
                None => Ok(()),
            })
        {
            // A stale gradient draft must not paint over the current palette. Use this dialog's
            // existing preview cancellation path, without touching another interaction.
            if owns_preview {
                let _ = app.session.cancel_interaction();
            }
            if app.ui.status != error {
                app.status(error);
            }
            return;
        }
        if !owns_preview && app.session.in_interaction() {
            if let Err(e) = app.keep_typing() {
                app.status(e);
                return;
            }
            if app.session.in_interaction() {
                return;
            }
        }
        let begun = owns_preview || app.begin_interaction(PREVIEW_LABEL).map_err(|e| app.status(e)).is_ok();
        if begun && let Err(e) = app.session.preview("swatch.edit", params) {
            app.status(e.to_string());
        }
        // Commands outside this preview keep their own undo step and survive a later cancellation.
        if begun && let Some(interaction) = app.session.active_mut().and_then(|st| st.interaction.as_mut()) {
            interaction.dialog = true;
            interaction.dialog_preview = true;
        }
    } else if owns_preview {
        // The Preview box went off: the document shows its own colour again. Nothing to report if none was open.
        let _ = app.session.cancel_interaction();
    }
    if let Some(open) = app.ui.swatch_options.as_mut() {
        open.last = want;
        open.preview_reset = app.session.tool_resets();
        open.preview_base = app.session.active().and_then(|st| st.interaction.as_ref()).map_or_else(Weak::new, |it| Arc::downgrade(&it.doc));
        open.preview_revision = app.session.active().and_then(|st| st.interaction.as_ref()).map_or(0, |it| it.revision);
    }
}

/// A warning under the colour of the swatch dialogs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Warning {
    Gamut,
    Web,
}

impl Warning {
    /// The action the colour row asks the host for when the warning is clicked.
    const fn action(self) -> &'static str {
        match self {
            Warning::Gamut => "correctGamut",
            Warning::Web => "correctWeb",
        }
    }

    fn of(action: &str) -> Option<Warning> {
        [Warning::Gamut, Warning::Web].into_iter().find(|w| w.action() == action)
    }
}

/// The warnings the swatch dialogs show in `mode`: out of gamut in RGB, HSB and Lab, and out of web
/// colors in every mode but Web Safe RGB.
pub(super) fn shown_warnings(mode: ColorPanelMode) -> (bool, bool) {
    (matches!(mode, ColorPanelMode::RgbSliders | ColorPanelMode::HsbSliders | ColorPanelMode::LabSliders), mode != ColorPanelMode::WebColorSliders)
}

/// The colour and mode a click on `warning` gives `c`, edited in `mode`: the nearest web-safe colour
/// (in RGB unless the mode is RGB or HSB), or the colour's CMYK equivalent in the active CMYK space
/// (in CMYK). `None` when the conversion returns no CMYK values.
pub(super) fn corrected(
    app: &mut VectorcraftApp,
    warning: Warning,
    mode: ColorPanelMode,
    c: &Color,
) -> Result<Option<(Color, ColorPanelMode)>, String> {
    match warning {
        Warning::Web => {
            let kept = if matches!(mode, ColorPanelMode::RgbSliders | ColorPanelMode::HsbSliders) { mode } else { ColorPanelMode::RgbSliders };
            Ok(Some((web_color(c), kept)))
        }
        Warning::Gamut => {
            let r = app.run("color.convert", json!({"color": crate::panels::color_json(c), "to": "cmyk"}))?;
            let v = |i: usize| r["values"][i].as_f64().map(|v| v as f32);
            Ok(v(0).zip(v(1)).zip(v(2)).zip(v(3)).map(|(((c, m), y), k)| (Color::cmyk(c, m, y, k), ColorPanelMode::CmykSliders)))
        }
    }
}

/// Applies the corrections the colour row asked for since the last pass: the colour and the mode it is edited in
/// change in the dialog's fields only, and OK is what makes them an edit.
pub(super) fn correct(app: &mut VectorcraftApp, id: DialogId) {
    let Some((actions, fields)) = with_dialog(app, id, |d| (d.take_actions(), d.fields().clone())) else { return };
    for warning in actions.iter().filter_map(|a| Warning::of(a)) {
        match corrected(app, warning, mode_of(&fields), &colour_in_mode(&fields)) {
            Ok(Some((c, mode))) => {
                with_dialog(app, id, |d| {
                    d.set_field("mode", FieldValue::Text(mode_id(mode).to_owned()));
                    d.set_field("color", FieldValue::Json(json!(c)));
                });
            }
            Ok(None) => {}
            Err(e) => app.status(e),
        }
    }
}

/// The colour row: one slider and value field per component of the dialog's mode, the hex field (RGB, HSB and
/// Web), a chip of the colour and under it the mode's warnings. They show the colour as [`colour_in_mode`] gives it;
/// only an edit changes the draft, so picking another mode and going back shows the first values again.
fn edit_colour(ui: &mut egui::Ui, fields: &mut DialogFields, gamut: &Gamut<'static>, context: &mut CustomContext) -> egui::Response {
    // A hex colour set from outside the row (automation) replaces the colour once, as one typed in the Hex Color field.
    if let Some(hex) = fields.text("hex").map(str::to_owned) {
        fields.remove("hex");
        if let Some(c) = Color::from_hex(&hex) {
            set_color(fields, shown_as(c.to_rgb_uncalibrated()));
        }
    }
    let mode = mode_of(fields);
    let color = colour_in_mode(fields);
    let model = channel_model(mode);
    let values = shown_values(mode, &color, fields);
    let web = mode == ColorPanelMode::WebColorSliders;
    let (shows_gamut, shows_web) = shown_warnings(mode);
    let near = srgba(&color);
    let mut warnings = Vec::new();
    if shows_gamut && let Some(nearest) = gamut.nearest(near) {
        warnings.push((Warning::Gamut, ColorWarning::new(tl!("Out of Gamut Warning").to_owned(), nearest)));
    }
    if shows_web && let Some(nearest) = web_warning(&color) {
        warnings.push((Warning::Web, ColorWarning::web_colors(tl!("Out of Web Color Warning").to_owned(), nearest)));
    }
    let mut edit: Option<(Color, Option<ModelValues>)> = None;
    let mut actions = Vec::new();
    let shown = Row::new().show(ui, |ui, _| {
        Stack::new().show(ui, |ui, _| {
            for (i, ch) in model.channels().iter().enumerate() {
                let mut rule = ChannelRule::in_scope(ui, model.as_ref(), ch);
                if web {
                    rule.step = WEB_STEP;
                }
                // The hue track is the whole spectrum, whatever the saturation and brightness.
                let mut track_at = values;
                if model.id() == HsbModel.id() && i == 0 {
                    track_at.values[1] = 100.0;
                    track_at.values[2] = 100.0;
                }
                let shown = values.values.get(i).copied().unwrap_or_default();
                let row = ChannelRow::new(Label::from(ch.name), Bind::given(f64::from(shown)), rule)
                    .short(ch.label)
                    .unit(ChannelUnit::of(ch.unit))
                    .track(model.track(i, &track_at))
                    .show(ui);
                if let Some(v) = row.as_ref().and_then(|r| r.value()).copied().filter(|v| v.is_finite()) {
                    let mut next = values;
                    if let Some(slot) = next.values.get_mut(i) {
                        *slot = v as f32;
                    }
                    edit = Some((colour_from(mode, next), Some(next)));
                }
            }
            if matches!(mode, ColorPanelMode::RgbSliders | ColorPanelMode::HsbSliders | ColorPanelMode::WebColorSliders) {
                let hex = hex_of(&color);
                let name = tl!("Hex Color").to_owned();
                let field = Field::new(name.clone()).side(HexField::hash_label());
                let typed = field.show(ui, |ui, _| HexField::hex(name.clone(), Bind::given(hex)).show(ui)).inner;
                if let Some(Rgba([r8, g8, b8, _])) = typed.and_then(|out| out.events.value().copied()) {
                    let c = shown_as([r8, g8, b8].map(|v| f32::from(v) / 255.0));
                    edit = Some((if web { web_color(&c) } else { c }, None));
                }
            }
        });
        Stack::new().show(ui, |ui, _| {
            Swatch::new(tl!("Color").to_owned(), near).show(ui);
            actions.clear();
            for (warning, chip) in &warnings {
                if ColorWarningChip::new(chip).show(ui).clicked {
                    actions.push(warning.action());
                }
            }
        });
    });
    for action in actions {
        context.request_action(action);
    }
    if let Some((c, kept)) = edit {
        set_color(fields, c);
        if let Some(k) = kept.filter(|k| k.model == HsbModel.id()) {
            fields.set("hsb", FieldValue::Json(json!([k.values[0], k.values[1], k.values[2]])));
        }
    }
    shown.output
}

#[cfg(test)]
mod tests {
    use craft::theme::RgbModel;
    use craft::ui::dialog::{HeldOk, dialog_id};
    use craft::ui::testing::Fixture;
    use vectorcraft_engine::Session;

    use super::*;

    /// An app with a window for its dialogs and one open document.
    fn setup() -> (egui::Context, VectorcraftApp) {
        let ctx = crate::testing::ui_context();
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.ui_ctx = Some(ctx.clone());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        (ctx, app)
    }

    /// Writes `fields` into the open dialog as automation does.
    fn set(app: &VectorcraftApp, ctx: &egui::Context, fields: &[(&str, Value)]) {
        let host = app.dialogs().unwrap();
        for (field, value) in fields {
            host.with(|h| h.set_json_field(ctx, dialog_id(KIND), field, value.clone())).unwrap();
        }
    }

    /// The colour, spot and global flags of swatch `name`.
    fn swatch(app: &VectorcraftApp, name: &str) -> (Option<Color>, bool, bool) {
        let sw = app.session.active().unwrap().doc.swatch(name).unwrap();
        (sw.paint.color(), sw.spot, sw.global)
    }

    /// The hex of `c`'s own components, without colour management.
    fn stored_hex(c: &Color) -> String {
        let [r, g, b] = c.to_rgb_uncalibrated().map(to8);
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    /// `c` in 8-bit channels.
    fn rgb8_of(c: Srgba) -> [u8; 3] {
        [c.r, c.g, c.b].map(to8)
    }

    /// Colour management with Display P3 as the working RGB space.
    fn display_p3() -> Arc<cms::Cms> {
        Arc::new(cms::Cms::new(&cms::ColorSettings { rgb: cms::DISPLAY_P3.into(), ..Default::default() }).unwrap())
    }

    #[test]
    fn gradient_swatch_choices_resolve_spot_colors_in_the_document_mode() {
        let (_, mut app) = setup();
        app.run("swatch.new", json!({"name": "Lab ink", "color": {"model": "lab", "l": 60.0, "a": 45.0, "b": -15.0}, "spot": true})).unwrap();
        app.run("swatch.spotOptions", json!({"useLab": false})).unwrap();
        let doc = &app.session.active().unwrap().doc;
        let spot = doc.swatch("Lab ink").unwrap();
        assert_eq!(spot.paint.color().unwrap().model(), Model::Lab);
        let choices = GradientSwatchColor::choices(doc);
        let choice = choices.iter().find(|choice| choice.name == "Lab ink").unwrap();
        let linked = doc.tint_paint("Lab ink", 1.0).unwrap().color().unwrap();
        assert_eq!(choice.color, linked);
        assert_eq!(choice.color.model(), Model::Cmyk);
        assert_eq!(choice.link.as_ref(), Some(&("Lab ink".to_string(), 1.0)));
    }

    #[test]
    fn gradient_choices_follow_the_first_duplicate_swatch_name() {
        let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
        for (name, color, global) in [
            ("Duplicate ink", Color::rgb8(10, 20, 30), true),
            ("Duplicate ink", Color::rgb8(40, 50, 60), true),
            ("Duplicate process", Color::rgb8(70, 80, 90), false),
            ("Duplicate process", Color::rgb8(100, 110, 120), true),
        ] {
            doc.swatches.push(vectorcraft_color::Swatch { name: name.into(), paint: Paint::solid(color), global, spot: false });
        }
        let choices = GradientSwatchColor::choices(&doc);
        let inks: Vec<_> = choices.iter().filter(|choice| choice.name == "Duplicate ink").collect();
        assert_eq!(inks.len(), 1);
        assert_eq!(inks[0].color, doc.tint_paint("Duplicate ink", 1.0).unwrap().color().unwrap());
        let processes: Vec<_> = choices.iter().filter(|choice| choice.name == "Duplicate process").collect();
        assert_eq!(processes.len(), 1);
        assert_eq!(processes[0].color, doc.swatch("Duplicate process").unwrap().paint.color().unwrap());
        assert_eq!(processes[0].link, None);
    }

    /// The gradient picker converts screen colors through the opening CMYK space and shows typed ink values in that space.
    #[test]
    fn the_gradient_picker_uses_the_working_cmyk_profile() {
        let shown = Srgba::rgb(0.25, 0.5, 0.75);
        let mut results = Vec::new();
        for cmyk in [cms::GENERIC_CMYK, cms::DEVICE_CMYK] {
            let profiles = Arc::new(cms::Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap());
            cms::with_active(profiles.clone(), || {
                let values = WorkingCmyk.from_srgb(shown);
                let expected = profiles.srgb_to_cmyk([shown.r, shown.g, shown.b], profiles.settings().intent).map(|v| v * 100.0);
                assert_eq!(&values.values[..4], &expected);
                let stored = Color::cmyk(0.5, 0.2, 0.1, 0.3);
                let native = model_values(&stored);
                assert_eq!(WorkingCmyk.to_srgb(&native.values), srgba(&stored));
                results.push(values.values);
            });
        }
        assert_ne!(results[0], results[1], "the two document profiles produce different ink values");
    }

    /// A web colour in Display P3 (#99cc33 there shows as about #89cc00 in sRGB), and one near it.
    fn lime_and_near() -> (Color, Color) {
        (Color::rgb8(0x99, 0xcc, 0x33), Color::rgb8(0x9e, 0xc4, 0x3a))
    }

    #[test]
    fn opening_a_gradient_draft_does_not_capture_a_previous_solid_swatch_preview() {
        let (ctx, mut app) = setup();
        app.run("swatch.new", json!({"name": "Ink", "color": "#cc3300", "spot": true})).unwrap();
        app.run("swatch.new", json!({"name": "Ramp", "gradient": {"stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 1, "color": "#ffffff"}]}}))
            .unwrap();
        let original = app.session.active().unwrap().doc.swatch("Ink").unwrap().paint.clone();
        open(&mut app, "Ink").unwrap();
        set(&app, &ctx, &[("color", json!(Color::rgb8(0, 120, 160)))]);
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_ne!(app.session.active().unwrap().doc.swatch("Ink").unwrap().paint, original);
        open(&mut app, "Ramp").unwrap();
        assert_eq!(app.session.active().unwrap().doc.swatch("Ink").unwrap().paint, original);
        let Paint::Gradient(mut draft) = app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint.clone() else { panic!("gradient swatch") };
        draft.gradient.stops[0].opacity = 0.4;
        set(&app, &ctx, &[("preview", json!(false)), ("gradient", json!(draft))]);
        let id = dialog_id(KIND);
        app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(app.dialogs().unwrap().with(|host| host.held_state(id)), Some(HeldOk::Accepted));
        crate::testing::part_frame(&mut app, &ctx, egui::RawInput::default(), |_, ui| {
            crate::dialogs::host::window_dialogs(ui.ctx()).with(|host| host.run(ui))
        });
        assert!(with_dialog(&app, id, |_| ()).is_none(), "the previous temporary color was not a committed palette change");
        assert_eq!(app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint, Paint::Gradient(draft));
    }

    #[test]
    fn a_gradient_swatch_preview_does_not_restore_a_renamed_link() {
        let (ctx, mut app) = setup();
        app.run("swatch.new", json!({"name": "Ink", "color": "#cc3300", "spot": true})).unwrap();
        app.run("swatch.new", json!({"name": "Ramp", "gradient": {"stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 1, "color": "#ffffff"}]}}))
            .unwrap();
        let Paint::Gradient(mut draft) = app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint.clone() else { panic!("gradient swatch") };
        draft.gradient.stops[0].opacity = 0.4;
        open(&mut app, "Ramp").unwrap();
        set(&app, &ctx, &[("gradient", json!(draft))]);
        crate::dialogs::host::pump(&mut app, &ctx);
        let current = |app: &VectorcraftApp| {
            let Paint::Gradient(gradient) = &app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint else { panic!("gradient swatch") };
            gradient.gradient.stops[0].clone()
        };
        assert_eq!(current(&app).opacity, 0.4, "the ordinary Preview shows the draft");
        app.run("swatch.edit", json!({"name": "Ink", "newName": "Renamed ink"})).unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        let visible = current(&app);
        assert_eq!(visible.swatch.as_deref(), Some("Renamed ink"));
        assert_eq!(visible.opacity, 1.0, "the stale draft is no longer previewed");
        let id = dialog_id(KIND);
        app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(current(&app), visible, "cancelling retains the external rename");
    }

    #[test]
    fn a_gradient_draft_refuses_positions_past_a_changed_canvas_limit() {
        let (ctx, mut app) = setup();
        app.run("document.setup", json!({"canvas": "infinite"})).unwrap();
        app.run(
            "swatch.new",
            json!({"name": "Ramp", "gradient": {
                "kind": "freeform", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}],
                "freeform": {"points": [{"at": [10, 20], "color": "#ff0000"}, {"at": [80, 70], "color": "#0000ff"}]}
            }}),
        )
        .unwrap();
        let original = app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint.clone();
        let Paint::Gradient(mut draft) = original.clone() else { panic!("gradient swatch") };
        let mut freeform = draft.freeform.clone().unwrap();
        freeform.points[0].at = craft_geom::Point::new(5_000_000.0, -5_000_000.0);
        draft.set_freeform(freeform);
        open(&mut app, "Ramp").unwrap();
        set(&app, &ctx, &[("preview", json!(false)), ("gradient", json!(draft))]);
        app.run("document.setup", json!({"canvas": "standard"})).unwrap();
        set(&app, &ctx, &[("preview", json!(true))]);
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint, original, "the out-of-range draft cannot preview");
        let id = dialog_id(KIND);
        app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(with_dialog(&app, id, |_| ()).is_some(), "the out-of-range draft cannot confirm");
        assert_eq!(app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint, original);
        assert_eq!(app.session.active().unwrap().doc.coord_limit(), vectorcraft_doc::MAX_COORD);
    }
    #[test]
    fn a_gradient_draft_refuses_a_renamed_link_but_accepts_unrelated_palette_edits() {
        let (ctx, mut app) = setup();
        app.run("swatch.new", json!({"name": "Ink", "color": "#cc3300", "spot": true})).unwrap();
        app.run("swatch.new", json!({"name": "Other", "color": "#336699"})).unwrap();
        app.run(
            "swatch.new",
            json!({"name": "Ramp", "gradient": {"stops": [
                {"offset": 0, "swatch": "Ink", "tint": 40}, {"offset": 1, "color": "#ffffff"}
            ]}}),
        )
        .unwrap();
        let id = dialog_id(KIND);
        for unrelated in [true, false] {
            let Paint::Gradient(mut draft) = app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint.clone() else {
                panic!("gradient swatch")
            };
            draft.gradient.stops[0].opacity = if unrelated { 0.4 } else { 0.7 };
            open(&mut app, "Ramp").unwrap();
            set(&app, &ctx, &[("preview", json!(false)), ("gradient", json!(draft))]);
            let name = if unrelated { "Other" } else { "Ink" };
            let renamed = if unrelated { "Other renamed" } else { "Ink renamed" };
            app.run("swatch.edit", json!({"name": name, "newName": renamed})).unwrap();
            let host = app.dialogs().unwrap();
            host.with(|host| host.confirm_by_id(&ctx, id));
            crate::dialogs::host::pump(&mut app, &ctx);
            let actual = &app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint;
            let Paint::Gradient(actual) = actual else { panic!("gradient swatch") };
            assert_eq!(actual.gradient.stops[0].opacity, 0.4);
            assert_eq!(actual.gradient.stops[0].swatch.as_deref(), Some(if unrelated { "Ink" } else { "Ink renamed" }));
            let held = host.with(|host| host.held_state(id));
            if unrelated {
                assert_eq!(held, Some(HeldOk::Accepted));
            } else {
                assert!(matches!(held, Some(HeldOk::Refused(_))));
            }
            crate::testing::part_frame(&mut app, &ctx, egui::RawInput::default(), |_, ui| {
                crate::dialogs::host::window_dialogs(ui.ctx()).with(|host| host.run(ui))
            });
            assert_eq!(with_dialog(&app, id, |_| ()).is_none(), unrelated, "only the stale linked draft is refused");
            if !unrelated {
                host.with(|host| host.cancel_by_id(&ctx, id));
                crate::dialogs::host::pump(&mut app, &ctx);
            }
        }
    }

    #[test]
    fn malformed_gradient_fields_are_rejected_without_discarding_the_draft() {
        let (ctx, mut app) = setup();
        app.run(
            "swatch.new",
            json!({"name": "Ramp", "gradient": {"stops": [
                {"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}
            ]}}),
        )
        .unwrap();
        let original = app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint.clone();
        let Paint::Gradient(gradient) = &original else { panic!("gradient swatch") };
        let mut draft = gradient.as_ref().clone();
        draft.gradient.stops[0].opacity = 0.4;
        open(&mut app, "Ramp").unwrap();
        set(&app, &ctx, &[("preview", json!(false)), ("gradient", json!(draft))]);
        let id = dialog_id(KIND);
        let host = app.dialogs().unwrap();
        assert!(host.with(|host| host.set_json_field(&ctx, id, "gradient", json!({"bad": true}))).is_err());
        assert_eq!(with_dialog(&app, id, |dialog| gradient_draft(dialog.fields())).unwrap().unwrap(), Some(draft));
        assert_eq!(app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint, original);
        // Even an internal invalid value that bypasses the field setter cannot falsely confirm a rename.
        with_dialog(&app, id, |dialog| dialog.set_field("gradient", FieldValue::Json(json!({"bad": true})))).unwrap();
        host.with(|host| host.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(with_dialog(&app, id, |_| ()).is_some(), "invalid gradient leaves the dialog open");
        assert_eq!(app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint, original);
    }

    #[test]
    fn registration_is_available_as_a_gradient_stop_and_keeps_its_tint() {
        let mut fixture = Fixture::new(|ui| crate::dialogs::host::window_dialogs(ui.ctx()).with(|host| host.run(ui)));
        fixture.room(egui::vec2(1000.0, 900.0));
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let ctx = fixture.ctx().clone();
        app.ui_ctx = Some(ctx.clone());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run(
            "swatch.new",
            json!({"name": "Ramp", "gradient": {"stops": [
                {"offset": 0, "swatch": "[Registration]", "tint": 40}, {"offset": 1, "color": "#ffffff"}
            ]}}),
        )
        .unwrap();
        open(&mut app, "Ramp").unwrap();
        set(&app, &ctx, &[("preview", json!(false))]);
        fixture.settle();
        let first = fixture.by_label("Color stop 1 of 2").unwrap();
        fixture.click(&first).idle(2);
        let selector = fixture.by_label("Color swatch").unwrap();
        fixture.click(&selector).idle(2);
        assert!(fixture.by_label("[Registration]").is_some(), "registration is a real choice");
        fixture.key(egui::Key::Escape, egui::Modifiers::NONE).idle(2);
        let tint = fixture.by_label("Tint").expect("registration has a tint");
        fixture.click(&tint).key(egui::Key::A, egui::Modifiers::CTRL).type_text("60").key(egui::Key::Tab, egui::Modifiers::NONE).idle(2);
        let id = dialog_id(KIND);
        let draft = with_dialog(&app, id, |dialog| gradient_draft(dialog.fields())).unwrap().unwrap().unwrap();
        assert_eq!((draft.gradient.stops[0].swatch.as_deref(), draft.gradient.stops[0].tint), (Some("[Registration]"), 0.6));
        assert_eq!(draft.gradient.stops[0].color, Color::cmyk(0.6, 0.6, 0.6, 0.6));
        app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint, Paint::Gradient(Box::new(draft)));
    }

    /// Both gradient draft kinds commit in place as one edit, and cancelling keeps the original ink links and points.
    #[test]
    fn gradient_swatch_options_commit_and_cancel_a_gradient_draft() {
        for gradient in [
            json!({"kind": "radial", "angle": 27, "stops": [
                {"offset": 0, "swatch": "Ink", "tint": 40}, {"offset": 1, "color": {"model": "cmyk", "c": 0.7, "m": 0.2, "y": 0.0, "k": 0.1}}
            ]}),
            json!({"kind": "freeform", "stops": [
                {"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}
            ], "freeform": {"points": [
                {"at": [10, 20], "color": "#ff0000"}, {"at": [80, 70], "color": "#0000ff"}
            ], "lines": [[0, 1]], "mode": "lines"}}),
        ] {
            let (ctx, mut app) = setup();
            app.run("swatch.new", json!({"name": "Ink", "color": {"model": "cmyk", "c": 0.0, "m": 1.0, "y": 0.0, "k": 0.0}, "spot": true})).unwrap();
            app.run("swatch.new", json!({"name": "Ramp", "gradient": gradient, "keepModel": true})).unwrap();
            let gradient = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint {
                Paint::Gradient(g) => g.as_ref().clone(),
                _ => panic!("expected a gradient swatch"),
            };
            let original = gradient(&app);
            let mut draft = original.clone();
            if let Some(mut freeform) = draft.freeform.clone() {
                freeform.points[0].opacity = 0.4;
                draft.set_freeform(freeform);
            } else {
                draft.gradient.stops[0].opacity = 0.4;
                assert_eq!(draft.gradient.stops[0].swatch.as_deref(), Some("Ink"));
            }
            let id = dialog_id(KIND);
            for commit in [false, true] {
                open(&mut app, "Ramp").unwrap();
                set(&app, &ctx, &[("preview", json!(false))]);
                with_dialog(&app, id, |dialog| {
                    assert!(dialog.fields().contains("gradient"), "the gradient is an editable draft");
                    dialog.set_field("gradient", FieldValue::Json(json!(draft)));
                })
                .unwrap();
                assert_eq!(gradient(&app), original, "drafting does not change the swatch before OK");
                let undo = app.session.active().unwrap().history.undo.len();
                let host = app.dialogs().unwrap();
                host.with(|dialogs| {
                    if commit {
                        dialogs.confirm_by_id(&ctx, id);
                    } else {
                        dialogs.cancel_by_id(&ctx, id);
                    }
                });
                crate::dialogs::host::pump(&mut app, &ctx);
                assert_eq!(gradient(&app), if commit { draft.clone() } else { original.clone() });
                assert_eq!(app.session.active().unwrap().history.undo.len(), undo + usize::from(commit));
            }
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(gradient(&app), original);
        }
    }

    #[test]
    fn a_ramp_keyboard_edit_drafts_a_new_stop_without_mutating_the_swatch() {
        let mut fixture = Fixture::new(|ui| crate::dialogs::host::window_dialogs(ui.ctx()).with(|host| host.run(ui)));
        fixture.room(egui::vec2(1000.0, 900.0));
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let ctx = fixture.ctx().clone();
        app.ui_ctx = Some(ctx.clone());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("swatch.new", json!({"name": "Ink", "color": {"model": "cmyk", "c": 0.0, "m": 1.0, "y": 0.0, "k": 0.0}, "spot": true})).unwrap();
        app.run(
            "swatch.new",
            json!({"name": "Ramp", "gradient": {"stops": [
                {"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}
            ]}}),
        )
        .unwrap();
        // Keep the palette small so the spot choice is visible without scrolling in this fixture.
        Arc::make_mut(&mut app.session.active_mut().unwrap().doc).swatches.retain(|swatch| matches!(swatch.name.as_str(), "Ink" | "Ramp"));
        let original = app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint.clone();
        open(&mut app, "Ramp").unwrap();
        set(&app, &ctx, &[("preview", json!(false))]);
        fixture.settle();
        let first = fixture.by_label("Color stop 1 of 2").expect("the ramp stop is keyboard accessible");
        fixture.click(&first).key(egui::Key::Insert, egui::Modifiers::NONE).idle(2);
        // Distinct clicks on the same stop must not become the editor's double-click gesture.
        fixture.advance(0.6).settle();
        let first = fixture.by_label("Color stop 1 of 3").expect("the ramp adds the new stop");
        fixture.click(&first).settle();
        assert!(fixture.by_label("Saturation and brightness").is_none(), "a single stop click does not open a color popover");
        let swatches = fixture.by_label("Color swatch").expect("the stop's swatch choices are accessible");
        let swatches = fixture.visible(&swatches).expect("the swatch selector is visible inside the dialog");
        fixture.click(&swatches).settle();
        let tree = fixture.tree();
        let names: Vec<_> = tree.keys().into_iter().filter_map(|key| tree.name_of(key)).collect();
        assert_eq!(tree.expanded_of(swatches.node), Some(true), "the selector opens: {names:?}");
        let ink = fixture.by_label("Ink").unwrap_or_else(|| panic!("the spot swatch is offered: {names:?}"));
        let ink = fixture.visible(&ink).expect("the spot option is visible");
        fixture.click(&ink).settle();
        let id = dialog_id(KIND);
        let draft = with_dialog(&app, id, |dialog| gradient_draft(dialog.fields())).unwrap().unwrap().expect("the keyboard edits the local draft");
        assert_eq!(draft.gradient.stops.len(), 3);
        assert_eq!(draft.gradient.stops[0].swatch.as_deref(), Some("Ink"));
        assert_eq!(draft.gradient.stops[0].color.model(), Model::Cmyk);
        assert_eq!(app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint, original);
        app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint, Paint::Gradient(Box::new(draft)));
    }

    #[test]
    fn a_mixed_ink_tint_edit_keeps_the_independent_process_plates() {
        let mut fixture = Fixture::new(|ui| crate::dialogs::host::window_dialogs(ui.ctx()).with(|host| host.run(ui)));
        fixture.room(egui::vec2(1000.0, 900.0));
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let ctx = fixture.ctx().clone();
        app.ui_ctx = Some(ctx.clone());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("swatch.new", json!({"name": "Ink", "color": {"model": "cmyk", "c": 0.0, "m": 1.0, "y": 0.0, "k": 0.0}, "spot": true})).unwrap();
        app.run(
            "swatch.new",
            json!({"name": "Ramp", "gradient": {"stops": [
                {"offset": 0, "swatch": "Ink", "tint": 40}, {"offset": 1, "color": "#ffffff"}
            ]}}),
        )
        .unwrap();
        let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
        let Paint::Gradient(gradient) = &mut doc.swatch_mut("Ramp").unwrap().paint else { panic!("gradient swatch") };
        gradient.gradient.stops[0].color = Color::cmyk(0.3, 0.4, 0.0, 0.0);
        gradient.gradient.stops[0].plates = Some([0.3, 0.0, 0.0, 0.0]);
        open(&mut app, "Ramp").unwrap();
        set(&app, &ctx, &[("preview", json!(false))]);
        fixture.settle();
        let first = fixture.by_label("Color stop 1 of 2").unwrap();
        fixture.click(&first).idle(2);
        let tint = fixture.by_label("Tint").expect("the linked ink's tint is editable");
        fixture.click(&tint).key(egui::Key::A, egui::Modifiers::CTRL).type_text("60").key(egui::Key::Tab, egui::Modifiers::NONE).idle(2);
        let id = dialog_id(KIND);
        let draft = with_dialog(&app, id, |dialog| gradient_draft(dialog.fields())).unwrap().unwrap().expect("the tint edits the local draft");
        let stop = &draft.gradient.stops[0];
        assert_eq!((stop.tint, stop.color, stop.plates), (0.6, Color::cmyk(0.3, 0.6, 0.0, 0.0), Some([0.3, 0.0, 0.0, 0.0])));
        assert_eq!(stop.swatch.as_deref(), Some("Ink"));
        app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint, Paint::Gradient(Box::new(draft)));
    }

    #[test]
    fn a_missing_swatch_link_can_be_detached_without_changing_the_stop_color() {
        let mut fixture = Fixture::new(|ui| crate::dialogs::host::window_dialogs(ui.ctx()).with(|host| host.run(ui)));
        fixture.room(egui::vec2(1000.0, 900.0));
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let ctx = fixture.ctx().clone();
        app.ui_ctx = Some(ctx.clone());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run(
            "swatch.new",
            json!({"name": "Ramp", "gradient": {"stops": [
                {"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}
            ]}}),
        )
        .unwrap();
        let color = Color::cmyk(0.3, 0.4, 0.0, 0.0);
        let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
        let Paint::Gradient(gradient) = &mut doc.swatch_mut("Ramp").unwrap().paint else { panic!("gradient swatch") };
        let first = &mut gradient.gradient.stops[0];
        first.color = color;
        first.swatch = Some("Missing ink".into());
        first.tint = 0.4;
        first.plates = Some([0.3, 0.0, 0.0, 0.0]);
        open(&mut app, "Ramp").unwrap();
        set(&app, &ctx, &[("preview", json!(false))]);
        fixture.settle();
        let first = fixture.by_label("Color stop 1 of 2").expect("the linked stop is accessible");
        fixture.click(&first).idle(2);
        let swatches = fixture.by_label("Color swatch").expect("the swatch selector is accessible");
        fixture.click(&swatches).idle(2);
        let custom = fixture.by_label("Custom color").expect("an unavailable link can be explicitly detached");
        fixture.click(&custom).idle(2);
        let id = dialog_id(KIND);
        let draft = with_dialog(&app, id, |dialog| gradient_draft(dialog.fields())).unwrap().unwrap().unwrap();
        assert_eq!(draft.gradient.stops[0].color, color);
        assert_eq!(draft.gradient.stops[0].swatch, None);
        assert_eq!(draft.gradient.stops[0].plates, None);
        app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint, Paint::Gradient(Box::new(draft)));
    }

    #[test]
    fn freeform_swatch_positions_respect_the_owning_canvas_coordinate_limit() {
        for canvas in ["standard", "infinite"] {
            let mut fixture = Fixture::new(|ui| crate::dialogs::host::window_dialogs(ui.ctx()).with(|host| host.run(ui)));
            fixture.room(egui::vec2(1000.0, 900.0));
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            let ctx = fixture.ctx().clone();
            app.ui_ctx = Some(ctx.clone());
            app.run("file.new", json!({"width": 100, "height": 100, "canvas": canvas})).unwrap();
            app.run(
                "swatch.new",
                json!({"name": "Ramp", "gradient": {
                    "kind": "freeform", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}],
                    "freeform": {"points": [{"at": [10, 20], "color": "#ff0000"}, {"at": [80, 70], "color": "#0000ff"}]}
                }}),
            )
            .unwrap();
            let original = app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint.clone();
            open(&mut app, "Ramp").unwrap();
            set(&app, &ctx, &[("preview", json!(false))]);
            fixture.settle();
            for (label, value) in [("X", "5000000"), ("Y", "-5000000")] {
                let field = fixture.by_label(label).expect("the point position is editable");
                fixture.click(&field).key(egui::Key::A, egui::Modifiers::CTRL).type_text(value).key(egui::Key::Tab, egui::Modifiers::NONE).idle(2);
            }
            let id = dialog_id(KIND);
            let draft = with_dialog(&app, id, |dialog| gradient_draft(dialog.fields())).unwrap().unwrap();
            if canvas == "infinite" {
                let point = draft.expect("the infinite canvas accepts positions beyond the standard limit").freeform.unwrap().points[0].at;
                assert_eq!(point, craft_geom::Point::new(5_000_000.0, -5_000_000.0));
            } else if let Some(draft) = draft {
                let point = draft.freeform.unwrap().points[0].at;
                assert!(point.x.abs() <= vectorcraft_doc::MAX_COORD && point.y.abs() <= vectorcraft_doc::MAX_COORD);
            }
            assert_eq!(app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint, original);
        }
    }
    #[test]
    fn duplicating_a_freeform_point_changes_only_the_local_draft_until_ok() {
        let mut fixture = Fixture::new(|ui| crate::dialogs::host::window_dialogs(ui.ctx()).with(|host| host.run(ui)));
        fixture.room(egui::vec2(1000.0, 900.0));
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let ctx = fixture.ctx().clone();
        app.ui_ctx = Some(ctx.clone());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("swatch.new", json!({"name": "Ramp", "gradient": {
            "kind": "freeform", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}],
            "freeform": {"points": [{"at": [10, 20], "color": "#ff0000"}, {"at": [80, 70], "color": "#0000ff"}], "lines": [[0, 1]], "mode": "lines"}
        }})).unwrap();
        let original = app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint.clone();
        open(&mut app, "Ramp").unwrap();
        set(&app, &ctx, &[("preview", json!(false))]);
        fixture.settle();
        let duplicate = fixture.by_label("Duplicate color point").expect("the freeform point editor is accessible");
        fixture.click(&duplicate).idle(2);
        let id = dialog_id(KIND);
        let draft = with_dialog(&app, id, |dialog| gradient_draft(dialog.fields())).unwrap().unwrap().expect("the button edits the freeform draft");
        let freeform = draft.freeform.as_ref().unwrap();
        assert_eq!(freeform.points.len(), 3);
        assert_eq!(freeform.lines, [vec![0, 1]], "existing freeform lines keep their identity");
        assert_eq!(freeform.points[0], freeform.points[2]);
        assert_eq!(app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint, original);
        let remove = fixture.by_label("Remove color point").expect("the new point can be removed");
        fixture.click(&remove).idle(2);
        let selector = fixture.by_label("Color point").expect("the point selector survives removal");
        assert_eq!(fixture.tree().focused_key(), selector.node, "removing a point returns focus to its selector");
        app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint, original);
    }

    /// Draws Swatch Options open on a swatch of `gradient` (`swatch.new`'s parameter), and returns the window and the
    /// vertices of the preview.
    fn gradient_preview(gradient: Value) -> (Fixture, Vec<egui::epaint::Vertex>) {
        let mut fixture = Fixture::new(|ui| crate::dialogs::host::window_dialogs(ui.ctx()).with(|host| host.run(ui)));
        fixture.room(egui::vec2(1000.0, 900.0));
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.ui_ctx = Some(fixture.ctx().clone());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("swatch.new", json!({"name": "Ramp", "gradient": gradient})).unwrap();
        open(&mut app, "Ramp").unwrap();
        let vertices = preview_vertices(&mut fixture);
        (fixture, vertices)
    }

    /// The vertices of the gradient picture above the editable ramp.
    fn preview_vertices(fixture: &mut Fixture) -> Vec<egui::epaint::Vertex> {
        fn walk(shape: egui::Shape, found: &mut Vec<Vec<egui::epaint::Vertex>>) {
            match shape {
                egui::Shape::Vec(inner) => inner.into_iter().for_each(|s| walk(s, found)),
                egui::Shape::Mesh(mesh) if mesh.vertices.iter().any(|v| v.color != mesh.vertices[0].color) => found.push(mesh.vertices.clone()),
                _ => {}
            }
        }
        // The first frame measures the dialog.
        fixture.frame(vec![]);
        fixture.frame(vec![]);
        let mut found = Vec::new();
        fixture.frame_shapes().into_iter().for_each(|s| walk(s, &mut found));
        let picture = fixture.by_label("Gradient preview").expect("the gradient picture is exposed");
        let mut meshes = found.into_iter().filter(|vertices| vertices.iter().all(|v| picture.rect.contains(v.pos)));
        let preview = meshes.next().expect("the gradient picture draws its mesh");
        assert!(meshes.next().is_none(), "one multicolor mesh inside the picture");
        preview
    }

    /// Two stops at one offset meet at a sharp edge in the preview: both colors stand on the same line, with no
    /// blend between them.
    #[test]
    fn a_gradient_swatch_preview_keeps_a_hard_stop() {
        let stops = json!([
            {"offset": 0.0, "color": "#ff0000"},
            {"offset": 0.5, "color": "#ff0000"},
            {"offset": 0.5, "color": "#0000ff"},
            {"offset": 1.0, "color": "#0000ff"},
        ]);
        let (_, vertices) = gradient_preview(json!({"kind": "linear", "stops": stops}));
        let (red, blue): (Vec<&egui::epaint::Vertex>, Vec<&egui::epaint::Vertex>) = vertices.iter().partition(|v| v.color.r() > v.color.b());
        let red_end = red.iter().map(|v| v.pos.x).fold(f32::MIN, f32::max);
        let blue_start = blue.iter().map(|v| v.pos.x).fold(f32::MAX, f32::min);
        assert_eq!(red_end, blue_start, "red ends where blue starts");
        let colors: std::collections::HashSet<_> = vertices.iter().map(|v| v.color).collect();
        assert_eq!(colors, [egui::Color32::RED, egui::Color32::BLUE].into(), "no blend of the two");
    }

    /// The preview of a radial gradient spreads from its middle, and a see-through stop stays see-through.
    #[test]
    fn a_gradient_swatch_preview_follows_the_kind_and_opacity() {
        let stops = json!([{"offset": 0.0, "color": "#ffffff", "opacity": 0.5}, {"offset": 1.0, "color": "#000000"}]);
        let (_, vertices) = gradient_preview(json!({"kind": "radial", "stops": stops}));
        let bounds = egui::Rect::from_points(&vertices.iter().map(|v| v.pos).collect::<Vec<_>>());
        let alpha = |at: egui::Pos2| vertices.iter().min_by(|a, b| a.pos.distance(at).total_cmp(&b.pos.distance(at))).unwrap().color.a();
        let middle = alpha(bounds.center());
        assert!(middle < alpha(bounds.left_center()) && middle < alpha(bounds.right_center()), "clearest in the middle, across");
        assert!(middle < alpha(bounds.center_top()) && middle < alpha(bounds.center_bottom()), "clearest in the middle, down");
    }

    /// The preview keeps the colors of the document the dialog opened on while other profiles are active.
    #[test]
    fn a_gradient_swatch_preview_keeps_the_opening_profiles() {
        let stops = json!([{"offset": 0.0, "color": "#99cc33"}, {"offset": 1.0, "color": "#336699"}]);
        let (mut fixture, before) = gradient_preview(json!({"kind": "linear", "stops": stops}));
        let colors = |vertices: &[egui::epaint::Vertex]| vertices.iter().map(|v| v.color).collect::<Vec<_>>();
        let after = cms::with_active(display_p3(), || preview_vertices(&mut fixture));
        assert_eq!(colors(&after), colors(&before));
    }

    /// With Display P3 as the working RGB space, Web Safe RGB snaps the colour's working RGB components, as the Color
    /// panel and `swatch.edit` with `mode: "web"` do.
    #[test]
    fn web_safe_rgb_snaps_working_rgb_components_in_a_wide_working_space() {
        cms::with_active(display_p3(), || {
            let (lime, near) = lime_and_near();
            assert_ne!(lime.to_rgba8(1.0)[..3], [0x99, 0xcc, 0x33], "Display P3 numbers show as other sRGB numbers");
            assert_eq!(stored_hex(&web_color(&lime)), "#99cc33", "a web colour stays as it is");
            assert_eq!(stored_hex(&web_color(&near)), "#99cc33");
            let slid = colour_from(ColorPanelMode::WebColorSliders, ModelValues::new(RgbModel.id(), &[160.0, 200.0, 40.0]));
            assert_eq!(stored_hex(&slid), "#99cc33", "a slider value between the web levels takes the nearest");
        });
    }

    /// With Display P3 as the working RGB space, the Out of Web Color warning reads the colour's working RGB
    /// components, and its chip shows the colour a click gives.
    #[test]
    fn the_web_warning_reads_working_rgb_components_in_a_wide_working_space() {
        cms::with_active(display_p3(), || {
            let (lime, near) = lime_and_near();
            assert_eq!(web_warning(&lime), None, "no warning for a web colour");
            let chip = web_warning(&near).unwrap();
            assert_eq!(rgb8_of(chip), lime.to_rgba8(1.0)[..3], "the warning's chip shows the colour its click gives");
        });
    }

    /// With Display P3 as the working RGB space, the Hex Color field shows the display sRGB of the colour, and a hex
    /// value gives the colour that shows as it, as the Color panel's hex field does.
    #[test]
    fn the_hex_field_shows_and_takes_display_srgb_in_a_wide_working_space() {
        cms::with_active(display_p3(), || {
            let (lime, _) = lime_and_near();
            let [r, g, b, _] = lime.to_rgba8(1.0);
            assert_eq!(hex_of(&lime), Rgba([r, g, b, 255]));
            assert_ne!(hex_of(&lime), Rgba([0x99, 0xcc, 0x33, 255]), "not the working numbers");
            let typed = shown_as([0x33, 0x66, 0x99].map(|v: u8| f32::from(v) / 255.0));
            assert_eq!(typed.to_rgba8(1.0)[..3], [0x33, 0x66, 0x99]);
            assert_ne!(stored_hex(&typed), "#336699", "Display P3 stores other numbers");
        });
    }

    /// With Display P3 as the working RGB space, HSB shows the colour's working RGB components, and an HSB edit
    /// gives them back.
    #[test]
    fn hsb_shows_working_rgb_components_in_a_wide_working_space() {
        cms::with_active(display_p3(), || {
            let (lime, _) = lime_and_near();
            let hsb = shown_values(ColorPanelMode::HsbSliders, &lime, &DialogFields::default());
            for (v, want) in hsb.values.iter().zip([80.0, 75.0, 80.0]) {
                assert!((v - want).abs() < 0.1, "HSB shows {:?}", &hsb.values[..3]);
            }
            assert_eq!(stored_hex(&colour_from(ColorPanelMode::HsbSliders, hsb)), "#99cc33", "HSB keeps the components");
            // The HSB tracks show the colours the values give, and the model reads a display colour inside sRGB back.
            assert_eq!(rgb8_of(WorkingHsb.to_srgb(&hsb.values)), lime.to_rgba8(1.0)[..3]);
            let muted = ModelValues::new(HsbModel.id(), &[210.0, 30.0, 60.0]);
            let read = WorkingHsb.from_srgb(WorkingHsb.to_srgb(&muted.values));
            for (v, want) in read.values.iter().zip([210.0, 30.0, 60.0]) {
                assert!((v - want).abs() < 0.5, "HSB reads {:?}", &read.values[..3]);
            }
        });
    }

    /// Going through the color modes and back to the swatch's own edits nothing: OK then records no undo step, with the
    /// preview on or off.
    #[test]
    fn color_modes_there_and_back_leave_the_swatch_and_the_undo_history_alone() {
        let ink = json!({"model": "cmyk", "c": 0.1, "m": 0.9, "y": 0.7, "k": 0.4});
        for (color, own, others) in [(json!("#0000ff"), "rgb", ["cmyk", "web", "gray"]), (ink, "cmyk", ["rgb", "hsb", "lab"])] {
            for previews in [true, false] {
                let (ctx, mut app) = setup();
                app.run("swatch.new", json!({"name": "Ink", "color": color, "keepModel": true, "global": true})).unwrap();
                let before = swatch(&app, "Ink");
                let undo = app.session.active().unwrap().history.undo.len();
                open(&mut app, "Ink").unwrap();
                set(&app, &ctx, &[("preview", json!(previews))]);
                for mode in others.into_iter().chain([own]) {
                    set(&app, &ctx, &[("mode", json!(mode))]);
                    crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
                    let draft = with_dialog(&app, dialog_id(KIND), |d| color_of(d.fields())).unwrap();
                    assert_eq!(Some(draft), before.0, "{own} in {mode}: the draft keeps the swatch's color");
                }
                app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, dialog_id(KIND)));
                crate::dialogs::host::pump(&mut app, &ctx);
                assert!(app.ui.swatch_options.is_none(), "OK closes the dialog");
                assert_eq!(swatch(&app, "Ink"), before, "{own}, preview {previews}");
                assert_eq!(app.session.active().unwrap().history.undo.len(), undo, "{own}, preview {previews}: no undo step");
            }
        }
    }

    /// OK in another color mode converts the swatch once, through the document's color settings, to the values the
    /// sliders show.
    #[test]
    fn ok_in_another_color_mode_gives_the_color_the_sliders_show() {
        let (ctx, mut app) = setup();
        app.run("swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true})).unwrap();
        let blue = swatch(&app, "Ink").0.unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        open(&mut app, "Ink").unwrap();
        for mode in ["cmyk", "rgb", "cmyk"] {
            set(&app, &ctx, &[("mode", json!(mode))]);
            crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
        }
        let shown = with_dialog(&app, dialog_id(KIND), |d| colour_in_mode(d.fields())).unwrap();
        let profiles = vectorcraft_engine::cmd::colormgmt::doc_cms(&app.session.active().unwrap().doc);
        assert_eq!(shown, profiles.convert(&blue, Model::Cmyk, profiles.settings().intent));
        app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, dialog_id(KIND)));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(swatch(&app, "Ink").0, Some(shown));
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1, "one undo step");
    }

    /// In Swatch Options, a hex value set by automation gives the colour that shows as it, and Web Safe RGB snaps a
    /// colour that is not a web colour in the working RGB space, as OK would. It changes Color Settings, so it runs in
    /// its own process.
    #[test]
    fn hex_and_web_safe_rgb_reach_the_dialog_colour_in_a_wide_working_space() {
        if !crate::testing::in_own_process("dialogs::swatch_options::tests::hex_and_web_safe_rgb_reach_the_dialog_colour_in_a_wide_working_space") {
            return;
        }
        cms::set_active(&cms::ColorSettings { rgb: cms::DISPLAY_P3.into(), ..Default::default() }).unwrap();
        let (ctx, mut app) = setup();
        let (_, near) = lime_and_near();
        app.run("swatch.new", json!({"name": "Near lime", "color": crate::panels::color_json(&near)})).unwrap();
        open(&mut app, "Near lime").unwrap();
        let draft = |app: &VectorcraftApp| with_dialog(app, dialog_id(KIND), |d| color_of(d.fields())).unwrap();
        set(&app, &ctx, &[("hex", json!("#336699")), ("preview", json!(false))]);
        crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
        assert_eq!(draft(&app).to_rgba8(1.0)[..3], [0x33, 0x66, 0x99], "the hex is the colour shown");
        set(&app, &ctx, &[("color", json!(near)), ("mode", json!("web"))]);
        crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
        assert_eq!(draft(&app), near, "the mode leaves the draft's color as it is");
        let shown = with_dialog(&app, dialog_id(KIND), |d| colour_in_mode(d.fields())).unwrap();
        assert_eq!(stored_hex(&shown), "#99cc33", "the sliders show the web color");
        app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, dialog_id(KIND)));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(swatch(&app, "Near lime").0.map(|c| stored_hex(&c)).as_deref(), Some("#99cc33"));
    }

    /// The colour a click on the web warning gives is the working-space web colour, whatever mode it is edited in.
    #[test]
    fn the_web_correction_uses_working_rgb_components_in_a_wide_working_space() {
        cms::with_active(display_p3(), || {
            let (_ctx, mut app) = setup();
            let (_, off) = lime_and_near();
            for (mode, kept) in [(ColorPanelMode::HsbSliders, ColorPanelMode::HsbSliders), (ColorPanelMode::LabSliders, ColorPanelMode::RgbSliders)] {
                let from = if mode == ColorPanelMode::LabSliders { off.in_model(Model::Lab) } else { off };
                let (web, now) = corrected(&mut app, Warning::Web, mode, &from).unwrap().unwrap();
                assert_eq!((stored_hex(&web), now), ("#99cc33".to_owned(), kept), "{mode:?}");
            }
        });
    }

    /// Both swatch dialogs consume hex in their opening RGB space, even when another drawing is active.
    /// Invalid input preserves the draft, and confirmation stays guarded until the owner is active again.
    /// Full dialog frames run in an isolated process because document activation installs global profiles.
    #[test]
    fn swatch_hex_keeps_the_owning_document_profiles() {
        if !crate::testing::in_own_process("dialogs::swatch_options::tests::swatch_hex_keeps_the_owning_document_profiles") {
            return;
        }
        for (owner, other) in [(cms::SRGB, cms::DISPLAY_P3), (cms::DISPLAY_P3, cms::SRGB)] {
            for new in [false, true] {
                let (ctx, mut app) = setup();
                app.run("edit.assignProfile", json!({"rgb": owner})).unwrap();
                app.run("swatch.new", json!({"name": "Source", "color": "#123456"})).unwrap();
                app.run("paint.setFill", json!({"color": "#123456"})).unwrap();
                if new {
                    super::super::new_swatch::open(&mut app, false, false, None).unwrap();
                } else {
                    open(&mut app, "Source").unwrap();
                }
                let id = dialog_id(if new { super::super::new_swatch::KIND } else { KIND });
                let host = app.dialogs().unwrap();
                host.with(|h| h.set_json_field(&ctx, id, "name", json!("Picked"))).unwrap();
                if !new {
                    host.with(|h| h.set_json_field(&ctx, id, "preview", json!(false))).unwrap();
                }
                app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
                app.run("edit.assignProfile", json!({"rgb": other})).unwrap();
                host.with(|h| h.set_json_field(&ctx, id, "hex", json!("#336699"))).unwrap();
                crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
                let draft = with_dialog(&app, id, |d| color_of(d.fields())).unwrap();
                let profiles = cms::for_document(Some(owner), None);
                cms::with_active(profiles, || {
                    assert_eq!(draft.to_rgba8(1.0)[..3], [0x33, 0x66, 0x99], "{owner}, new={new}");
                });
                assert_eq!(cms::active().settings().rgb, other, "drawing the row restores the active profiles");
                host.with(|h| h.set_json_field(&ctx, id, "hex", json!("invalid"))).unwrap();
                crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
                assert_eq!(with_dialog(&app, id, |d| color_of(d.fields())), Some(draft), "invalid hex keeps the draft");
                host.with(|h| h.confirm_by_id(&ctx, id));
                crate::dialogs::host::pump(&mut app, &ctx);
                assert!(app.session.active().unwrap().doc.swatch("Picked").is_none());
                assert!(with_dialog(&app, id, |_| ()).is_some(), "refused OK keeps the dialog");
                app.run("document.activate", json!({"index": 0})).unwrap();
                host.with(|h| h.confirm_by_id(&ctx, id));
                crate::dialogs::host::pump(&mut app, &ctx);
                let saved = swatch(&app, "Picked").0.unwrap();
                assert_eq!(saved.to_rgba8(1.0)[..3], [0x33, 0x66, 0x99], "saved in {owner}, new={new}");
            }
        }
    }

    /// Profile changes cannot commit or preview numeric colors interpreted under the opening context.
    /// Full frames and profile assignment require an isolated process and take longer than a unit test.
    #[test]
    fn changed_color_context_refuses_swatch_edits() {
        if crate::testing::in_own_process("dialogs::swatch_options::tests::changed_color_context_refuses_swatch_edits") {
            changed_context(false);
        }
    }

    /// New Swatch must also reject a stale draft and accept a reopened one. Its full dialog frames
    /// change global profiles, so this lifecycle runs in an isolated process.
    #[test]
    fn changed_color_context_refuses_new_swatches() {
        if crate::testing::in_own_process("dialogs::swatch_options::tests::changed_color_context_refuses_new_swatches") {
            changed_context(true);
        }
    }

    fn changed_context(new: bool) {
        for assignment in [json!({"rgb": cms::DISPLAY_P3}), json!({"cmyk": cms::DEVICE_CMYK})] {
            for running_preview in [false, true].into_iter().filter(|running| !new || !running) {
                let (ctx, mut app) = setup();
                app.run("swatch.new", json!({"name": "Source", "color": "#123456"})).unwrap();
                app.run("paint.setFill", json!({"color": "#123456"})).unwrap();
                if new {
                    super::super::new_swatch::open(&mut app, false, false, None).unwrap();
                } else {
                    open(&mut app, "Source").unwrap();
                }
                let id = dialog_id(if new { super::super::new_swatch::KIND } else { KIND });
                let host = app.dialogs().unwrap();
                let opening_name = with_dialog(&app, id, |d| d.fields().text("name").unwrap().to_owned()).unwrap();
                if !new {
                    host.with(|h| h.set_json_field(&ctx, id, "preview", json!(running_preview))).unwrap();
                    crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
                    assert_eq!(app.session.in_interaction(), running_preview);
                }
                app.run("edit.assignProfile", assignment.clone()).unwrap();
                let before = app.session.active().unwrap().doc.clone();
                if !new {
                    host.with(|h| h.set_json_field(&ctx, id, "name", json!("Picked"))).unwrap();
                }
                host.with(|h| h.set_json_field(&ctx, id, "hex", json!("#336699"))).unwrap();
                if !new {
                    host.with(|h| h.set_json_field(&ctx, id, "preview", json!(true))).unwrap();
                }
                crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
                assert_eq!(app.session.active().unwrap().doc, before, "a stale draft cannot preview");
                assert!(!app.session.in_interaction(), "no stale preview interaction");
                if new {
                    assert_eq!(
                        with_dialog(&app, id, |d| d.fields().text("name").unwrap().to_owned()).unwrap(),
                        opening_name,
                        "a stale draft cannot update its automatic name"
                    );
                    host.with(|h| h.set_json_field(&ctx, id, "name", json!("Picked"))).unwrap();
                }
                host.with(|h| h.confirm_by_id(&ctx, id));
                crate::dialogs::host::pump(&mut app, &ctx);
                assert_eq!(app.session.active().unwrap().doc, before, "refused OK changes nothing");
                assert!(with_dialog(&app, id, |_| ()).is_some(), "the refused dialog remains open");
                host.with(|h| h.cancel_by_id(&ctx, id));
                crate::dialogs::host::pump(&mut app, &ctx);
                if new {
                    super::super::new_swatch::open(&mut app, false, false, None).unwrap();
                } else {
                    open(&mut app, "Source").unwrap();
                    host.with(|h| h.set_json_field(&ctx, id, "preview", json!(false))).unwrap();
                }
                host.with(|h| h.set_json_field(&ctx, id, "name", json!("Picked"))).unwrap();
                host.with(|h| h.set_json_field(&ctx, id, "hex", json!("#336699"))).unwrap();
                crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
                host.with(|h| h.confirm_by_id(&ctx, id));
                crate::dialogs::host::pump(&mut app, &ctx);
                crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
                assert!(with_dialog(&app, id, |_| ()).is_none(), "reopening accepts the current context");
                assert_eq!(swatch(&app, "Picked").0.unwrap().to_rgba8(1.0)[..3], [0x33, 0x66, 0x99]);
            }
        }
    }

    /// Document and selection edits restart the same draft and survive cancellation; restoring a
    /// missing target lets the same failed draft preview again.
    #[test]
    fn swatch_preview_preserves_outside_edits_and_retries_after_failure() {
        let (ctx, mut app) = setup();
        app.run("swatch.new", json!({"name": "Source", "color": "#123456"})).unwrap();
        let original = swatch(&app, "Source").0;
        let edited = Color::rgb8(0x33, 0x66, 0x99);
        open(&mut app, "Source").unwrap();
        set(&app, &ctx, &[("color", json!(edited))]);
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(swatch(&app, "Source").0, Some(edited));
        let revision = app.session.active().unwrap().revision;
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(app.session.active().unwrap().revision, revision, "an unchanged shown preview is reused");
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let rectangle = vectorcraft_doc::NodeId(id);
        assert_eq!(swatch(&app, "Source").0, original, "outside edits run below the preview");
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(swatch(&app, "Source").0, Some(edited), "the same draft previews again after an outside edit");
        for command in ["select.none", "select.all"] {
            let baseline = app.session.active().unwrap().interaction.as_ref().unwrap().doc.clone();
            app.run(command, json!({})).unwrap();
            assert!(
                Arc::ptr_eq(&baseline, &app.session.active().unwrap().interaction.as_ref().unwrap().doc),
                "selection keeps the document baseline"
            );
            assert_eq!(swatch(&app, "Source").0, original, "selection changes remove the shown preview");
            crate::dialogs::host::pump(&mut app, &ctx);
            assert_eq!(swatch(&app, "Source").0, Some(edited), "the unchanged draft previews again after {command}");
            let revision = app.session.active().unwrap().revision;
            crate::dialogs::host::pump(&mut app, &ctx);
            assert_eq!(app.session.active().unwrap().revision, revision, "the restored preview is reused");
        }
        app.run("swatch.delete", json!({"name": "Source"})).unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        let failed = app.session.active().unwrap().doc.clone();
        assert!(failed.swatch("Source").is_none(), "the missing target makes the preview fail");
        let revision = app.session.active().unwrap().revision;
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(app.session.active().unwrap().doc, failed, "a refused preview changes nothing");
        assert_eq!(app.session.active().unwrap().revision, revision, "an unchanged failed preview is reused");
        let recreated = Color::rgb8(0xab, 0xcd, 0xef);
        app.run("swatch.new", json!({"name": "Source", "color": recreated})).unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(swatch(&app, "Source").0, Some(edited), "restoring the target allows the unchanged draft to preview");
        app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, dialog_id(KIND)));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(swatch(&app, "Source").0, Some(recreated), "the outside replacement survives cancellation");
        assert!(app.session.active().unwrap().doc.node(rectangle).is_some(), "the outside artwork survives cancellation");
    }

    #[test]
    fn swatch_options_refuses_a_matching_name_in_another_drawing() {
        let (ctx, mut app) = setup();
        app.run("swatch.new", json!({"name": "Twin", "color": "#123456"})).unwrap();
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.run("swatch.new", json!({"name": "Twin", "color": "#6789ab"})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 30})).unwrap();
        let activate = |app: &mut VectorcraftApp, index| app.run("document.activate", json!({"index": index})).unwrap();
        let other = swatch(&app, "Twin");
        activate(&mut app, 0);
        open(&mut app, "Twin").unwrap();
        set(&app, &ctx, &[("name", json!("Source paint")), ("preview", json!(false))]);
        activate(&mut app, 1);
        app.session.begin_interaction("Other drawing's edit").unwrap();
        app.session.preview("paint.setFill", &json!({"color": "#00aa00"})).unwrap();
        let dialogs = app.dialogs().unwrap();
        let id = dialog_id(KIND);
        dialogs.with(|h| h.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.in_interaction(), "the other drawing's edit stays active");
        assert_eq!(swatch(&app, "Twin"), other);

        app.session.cancel_interaction().unwrap();
        activate(&mut app, 0);
        dialogs.with(|h| h.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.active().unwrap().doc.swatch("Source paint").is_some());
    }

    #[test]
    fn swatch_options_waits_for_another_preview_in_the_original_drawing() {
        let (ctx, mut app) = setup();
        app.run("swatch.new", json!({"name": "Editable", "color": "#123456"})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 30})).unwrap();
        open(&mut app, "Editable").unwrap();
        set(&app, &ctx, &[("name", json!("Renamed")), ("preview", json!(false))]);
        app.session.begin_interaction("An independent preview").unwrap();
        app.session.preview("paint.setFill", &json!({"color": "#00aa00"})).unwrap();
        let dialogs = app.dialogs().unwrap();
        let id = dialog_id(KIND);
        dialogs.with(|host| host.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.in_interaction());
        assert!(app.session.active().unwrap().doc.swatch("Renamed").is_none());

        app.session.cancel_interaction().unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        dialogs.with(|host| host.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.active().unwrap().doc.swatch("Renamed").is_some());
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }

    /// OK waits while a Knife press that took the swatch preview off is still held, and applies after the release.
    #[test]
    fn swatch_options_ok_waits_until_a_knife_gesture_finishes() {
        let (ctx, mut app) = setup();
        app.run("swatch.new", json!({"name": "Editable", "color": "#123456"})).unwrap();
        app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 30})).unwrap();
        let confirmed = swatch(&app, "Editable").0;
        let v = vectorcraft_engine::ViewInfo { smart_guides: false, ..Default::default() };
        app.session.select_tool("knife", v).unwrap();
        open(&mut app, "Editable").unwrap();
        set(&app, &ctx, &[("color", json!(Color::rgb8(0x33, 0x66, 0x99))), ("preview", json!(true))]);
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(owns_preview(&app));

        app.session.pointer(&vectorcraft_tools::PointerEvent::new(vectorcraft_tools::PointerKind::Down, 50.0, 5.0), v).unwrap();
        assert!(app.session.dialog_preview_suspended());
        let dialogs = app.dialogs().unwrap();
        let id = dialog_id(KIND);
        dialogs.with(|host| host.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(swatch(&app, "Editable").0, confirmed, "OK waited for the gesture");

        app.session.pointer(&vectorcraft_tools::PointerEvent::new(vectorcraft_tools::PointerKind::Up, 50.0, 95.0), v).unwrap();
        app.session.finish_tool_edit().unwrap();
        assert!(!app.session.dialog_preview_suspended());
        dialogs.with(|host| host.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(swatch(&app, "Editable").0, Some(Color::rgb8(0x33, 0x66, 0x99)));
    }

    #[test]
    fn reopening_swatch_options_rolls_back_the_replaced_preview() {
        let (ctx, mut app) = setup();
        for name in ["First color", "Second color"] {
            app.run("swatch.new", json!({"name": name, "color": "#123456"})).unwrap();
        }
        open(&mut app, "First color").unwrap();
        set(&app, &ctx, &[("name", json!("Temporary name")), ("preview", json!(true))]);
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.active().unwrap().doc.swatch("Temporary name").is_some());
        open(&mut app, "Second color").unwrap();
        assert!(app.session.active().unwrap().doc.swatch("First color").is_some());
        assert!(app.session.active().unwrap().doc.swatch("Temporary name").is_none());

        set(&app, &ctx, &[("name", json!("New name")), ("preview", json!(false))]);
        let dialogs = app.dialogs().unwrap();
        dialogs.with(|host| host.confirm_by_id(&ctx, dialog_id(KIND)));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.active().unwrap().doc.swatch("New name").is_some());
        assert!(app.session.active().unwrap().doc.swatch("First color").is_some());
    }

    #[test]
    fn swatch_options_shows_and_corrects_both_warnings() {
        assert_eq!(shown_warnings(ColorPanelMode::RgbSliders), (true, true), "RGB shows both");
        assert_eq!(shown_warnings(ColorPanelMode::CmykSliders), (false, true), "CMYK is never out of gamut");
        assert_eq!(shown_warnings(ColorPanelMode::WebColorSliders), (false, false), "Web Safe RGB shows none");
        let (ctx, mut app) = setup();
        app.run("swatch.new", json!({"name": "Sky", "color": "#0000fe", "spot": true})).unwrap();
        app.run("ui.swatchOptions", json!({"name": "Sky"})).unwrap();
        let blue = Color::from_hex("#0000fe").unwrap();
        // The cube's correction shifts to the nearest web-safe colour, in the same mode.
        let (web, mode) = corrected(&mut app, Warning::Web, ColorPanelMode::RgbSliders, &blue).unwrap().unwrap();
        assert_eq!((web.to_hex(), mode), ("#0000ff".to_string(), ColorPanelMode::RgbSliders));
        // The triangle's correction shifts to the CMYK equivalent, edited in CMYK.
        let (ink, mode) = corrected(&mut app, Warning::Gamut, mode, &web).unwrap().unwrap();
        assert_eq!(mode, ColorPanelMode::CmykSliders);
        set(&app, &ctx, &[("color", json!(ink)), ("mode", json!(mode_id(mode)))]);
        let id = dialog_id(KIND);
        app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(swatch(&app, "Sky"), (Some(ink), true, true), "still a spot colour");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(swatch(&app, "Sky").0.map(|c| c.to_hex()), Some("#0000fe".into()), "one undo step");
    }

    #[test]
    fn swatch_options_cannot_preview_or_rename_a_restored_swatch() {
        let (ctx, mut app) = setup();
        app.run("swatch.new", json!({"name": "Editable", "color": "#123456"})).unwrap();
        let dir = vectorcraft_testkit::TempDir::new("swatch-options-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        app.run("swatch.edit", json!({"name": "Editable", "color": "#654321"})).unwrap();
        open(&mut app, "Editable").unwrap();
        let name = "Renamed";
        set(&app, &ctx, &[("name", json!(name)), ("preview", json!(true))]);
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.active().unwrap().doc.swatch(name).is_some());

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.active().unwrap().doc.swatch(name).is_none());
        let color = swatch(&app, "Editable").0.unwrap();
        assert_eq!(color.to_hex(), "#123456");
        let id = dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, id, &[], true);
        assert!(matches!(app.dialogs().unwrap().with(|h| h.held_state(id)), Some(craft::ui::dialog::HeldOk::Refused(_))));
        assert!(app.session.active().unwrap().doc.swatch(name).is_none());

        app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        open(&mut app, "Editable").unwrap();
        crate::tests::picks::answer_dialog(&mut app, id, &[("name", json!(name))], true);
        assert!(app.session.active().unwrap().doc.swatch(name).is_some());
    }
}
