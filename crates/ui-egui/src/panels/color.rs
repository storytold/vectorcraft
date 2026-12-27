//! Color panel: the framework's fill and stroke layout over the document's paints. The rows of the
//! shown mode (Grayscale, RGB, HSB, CMYK, Web Safe RGB, or Lab for a Lab colour) edit the active
//! proxy's solid colour, the Gradient panel's selected stop (on a freeform gradient, its selected
//! point) or the picked mesh points. A colour (or stop) linked to a global or spot swatch shows the
//! Tint row instead.
//!
//! Picking a mode from the menu only chooses the values the panel shows: the colour, its swatch link and the undo
//! history stay as they are, and going back shows the first values again. An edit in the rows sets the colour from the
//! values they show, which makes a tint a process colour. The colour stays in the picked mode until the selection
//! changes. Otherwise the mode follows the colour's own model: the last mode picked comes back for colours in its model
//! and the defaults for new art, and the app keeps it between sessions. Alt on the spectrum, a chip
//! or a recent colour targets the inactive proxy;
//! Cmd/Ctrl-clicking the spectrum recolours (Complement, with Shift Invert).
//!
//! `ui.colorPanel` picks a mode, shows or hides the options and checks or unchecks Show Recent
//! Colors as the panel menu does, and switches RGB to percent and back. A double click right of an
//! R, G or B field, or `ui.colorRgbPercent` from the command palette or a keyboard shortcut,
//! switches RGB between percent and 0 to 255.
//!
//! The panel also shows in pop-ups ([`Place::Popup`]), which keep their own Hide Options and Show
//! Recent Colors. The mode and the RGB units are the same in every place.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use craft::behavior::EditEvent;
use craft::color_ui::ui::{
    ColorPanel, ColorPanelAction, ColorPanelCommand, ColorPanelLayout, ColorPanelMenu, ColorPanelMode, ColorPanelOutput, ColorPanelShown,
    ColorPanelState, ColorPanelWords, Gamut, PanelTarget, PickedColor, TintRow, Well,
};
use craft::color_ui::web_safe;
use craft::keymap::CommandRef;
use craft::theme::{Channel, ColorModel, DefaultOn, MAX_CHANNELS, ModelValues, RgbModel, Srgba};
use craft::ui::contract::{Bind, CommandSet, MemoKey, MemoProps};
use craft::ui::dialog::DrawnColors;
use craft::ui::menu::PanelRow;
use craft::ui::patterns::form_dialogs::ParamRows;
use craft::ui::runtime::commands::CommandStates;
use craft::ui::runtime::env::Env;
use egui::Ui;
use serde_json::{Map, Value, json};
use vectorcraft_color::cms;
use vectorcraft_color::{Color, GradientPaint, Paint};
use vectorcraft_doc::NodeId;
use vectorcraft_doc::SymbolPart;
use vectorcraft_doc::inks::shown_gradient_paint;

use super::{Live, active_paint, color_json, proxy_events, try_live_run};
use crate::VectorcraftApp;
use crate::edits::{EditPath, apply_event};

/// The layout the app's panel and its menu use.
const LAYOUT: ColorPanelLayout = ColorPanelLayout::FillStroke;

/// The control protocol's id of each menu mode; the only place that knows them.
const MODE_IDS: [(&str, ColorPanelMode); 5] = [
    ("grayscale", ColorPanelMode::GrayscaleSlider),
    ("rgb", ColorPanelMode::RgbSliders),
    ("hsb", ColorPanelMode::HsbSliders),
    ("cmyk", ColorPanelMode::CmykSliders),
    ("websafe", ColorPanelMode::WebColorSliders),
];

/// The menu mode whose protocol id is `id`.
fn mode_of_id(id: &str) -> Option<ColorPanelMode> {
    MODE_IDS.iter().find(|(i, _)| *i == id).map(|(_, m)| *m)
}

/// The protocol id of the mode the panel shows: a menu mode's, or `lab` for a Lab colour.
fn shown_id(mode: ColorPanelMode) -> &'static str {
    match MODE_IDS.iter().find(|(_, m)| *m == mode) {
        Some((id, _)) => id,
        None if mode == ColorPanelMode::LabSliders => "lab",
        None => "rgb",
    }
}

/// `mode` when it is one the menu picks: the stored default (a cube) means none was picked yet.
fn picked_mode(mode: ColorPanelMode) -> Option<ColorPanelMode> {
    ColorPanelMode::FILL_STROKE.contains(&mode).then_some(mode)
}

/// The colour model a mode edits (HSB and Web Safe RGB edit RGB colours).
fn mode_model(mode: ColorPanelMode) -> cms::Model {
    match mode {
        ColorPanelMode::GrayscaleSlider => cms::Model::Gray,
        ColorPanelMode::CmykSliders => cms::Model::Cmyk,
        ColorPanelMode::LabSliders => cms::Model::Lab,
        _ => cms::Model::Rgb,
    }
}

/// The mode a colour was authored in.
fn own_mode(c: &Color) -> ColorPanelMode {
    match c {
        Color::Rgb { .. } => ColorPanelMode::RgbSliders,
        Color::Cmyk { .. } => ColorPanelMode::CmykSliders,
        Color::Gray { .. } => ColorPanelMode::GrayscaleSlider,
        Color::Lab { .. } => ColorPanelMode::LabSliders,
    }
}

/// Does `mode` show `c` in its own model?
fn holds(mode: ColorPanelMode, c: &Color) -> bool {
    mode_model(mode) == c.model()
}

/// The color's numeric components in the active working RGB space.
pub(crate) fn working_rgb(c: &Color) -> [f32; 3] {
    let cms = cms::active();
    cms.convert(c, cms::Model::Rgb, cms.settings().intent).to_rgb_uncalibrated()
}

/// `c` as the framework's encoded sRGB.
fn srgba(c: &Color) -> Srgba {
    let [r, g, b] = c.to_rgb();
    Srgba::rgb(r, g, b)
}

/// RGB in the active working space, 0 to 255: the panel's RGB rows show and edit the stored components, so a wide
/// working space shows its own numbers rather than sRGB's.
pub(crate) struct WorkingRgb;

impl ColorModel for WorkingRgb {
    fn id(&self) -> &'static str {
        RgbModel.id()
    }
    fn name(&self) -> &'static str {
        RgbModel.name()
    }
    fn channels(&self) -> &[Channel] {
        static RGB: RgbModel = RgbModel;
        RGB.channels()
    }
    fn from_srgb(&self, c: Srgba) -> ModelValues {
        let [r, g, b] = cms::active().srgb_to_rgb([c.r, c.g, c.b]);
        model_values(&Color::rgb(r, g, b))
    }
    fn to_srgb(&self, v: &[f32; MAX_CHANNELS]) -> Srgba {
        srgba(&Color::rgb(v[0] / 255.0, v[1] / 255.0, v[2] / 255.0))
    }
    fn default_on(&self) -> DefaultOn {
        RgbModel.default_on()
    }
}

/// The colour's values in its own model (working RGB 0 to 255, CMYK %, K %, Lab L*a*b*), which the
/// framework's rows show and edit.
pub fn model_values(c: &Color) -> ModelValues {
    match c {
        Color::Rgb { .. } => ModelValues::new("rgb", &working_rgb(c).map(|v| (v * 255.0).clamp(0.0, 255.0))),
        Color::Cmyk { .. } => ModelValues::new("cmyk", &c.to_cmyk().map(|v| v * 100.0)),
        Color::Gray { k } => ModelValues::new("gray", &[k * 100.0]),
        Color::Lab { .. } => {
            let l = c.to_lab();
            ModelValues::new("lab", &[l.l, l.a, l.b])
        }
    }
}

/// The colour `v` describes, in the model it names (inverse of [`model_values`]): components stay
/// native and out-of-range or non-finite values clamp. An id the panel does not edit reads as RGB.
pub fn color_of_values(v: &ModelValues) -> Color {
    let value = |i: usize| v.values.get(i).copied().filter(|x| x.is_finite()).unwrap_or(0.0);
    let unit = |i: usize, max: f32| (value(i) / max).clamp(0.0, 1.0);
    match v.model {
        "gray" => Color::gray(unit(0, 100.0)),
        "cmyk" => Color::cmyk(unit(0, 100.0), unit(1, 100.0), unit(2, 100.0), unit(3, 100.0)),
        "lab" => Color::lab(value(0).clamp(0.0, 100.0), value(1).clamp(-128.0, 127.0), value(2).clamp(-128.0, 127.0)),
        "hsb" => Color::from_hsb(value(0).rem_euclid(360.0), unit(1, 100.0), unit(2, 100.0)),
        _ => Color::rgb(unit(0, 255.0), unit(1, 255.0), unit(2, 255.0)),
    }
}

/// The colour a framework pick stands for in the document: its own model values when it has them (CMYK inks, Lab
/// outside sRGB), else its display sRGB (a spectrum or chip pick, a hex value) in the working RGB space.
pub(crate) fn picked_color(p: &PickedColor) -> Color {
    match &p.model {
        Some(values) => color_of_values(values),
        None => crate::screen_color::sampled(&cms::active(), [p.color.r, p.color.g, p.color.b]),
    }
}

/// The colour a pick for the shown `mode` sets: one picked without model values (the spectrum, a chip, the hex
/// field) in the CMYK sliders goes in as CMYK ([`in_mode`]), so the sliders don't switch to RGB (#11407).
/// Other modes keep the pick as picked: a colour picked in the Grayscale sliders is not made gray, and an RGB pick in
/// the HSB or Web Safe RGB sliders is not snapped to the web-safe colours. A Web Safe RGB slider gives a web-safe
/// colour: the components it does not move snap as well.
fn picked_in(app: &VectorcraftApp, mode: Option<ColorPanelMode>, p: &PickedColor) -> Color {
    let c = picked_color(p);
    match mode {
        Some(ColorPanelMode::WebColorSliders) if p.model.is_some() => {
            let [r, g, b] = web_safe(working_rgb(&c));
            Color::rgb(r, g, b)
        }
        Some(m) if p.model.is_none() && mode_model(m) == cms::Model::Cmyk => in_mode(app, m, &c),
        _ => c,
    }
}

/// `c` with its CMYK inks at the nearest whole percent; a colour in another model as it is.
fn whole_percents(c: Color) -> Color {
    let whole = |v: f32| (v * 100.0).round() / 100.0;
    match c {
        Color::Cmyk { c, m, y, k } => Color::cmyk(whole(c), whole(m), whole(y), whole(k)),
        other => other,
    }
}

/// The app's printable test: maps a colour to its reproduction in the active CMYK space (the
/// document's assigned profile or else the working one) and back, when it is out of that gamut.
/// It reads the active colour management when called, so a settings or profile change follows.
pub(crate) fn gamut(_app: &VectorcraftApp) -> Gamut<'static> {
    active_gamut()
}

/// [`gamut`] for a painter without the app.
fn active_gamut() -> Gamut<'static> {
    Gamut::new(active_printable)
}

/// `c`, or its reproduction in the active CMYK space when it is out of that gamut.
pub(crate) fn active_printable(c: Srgba) -> Srgba {
    let cms = cms::active();
    // The panel tests display sRGB: the same color in the working RGB space.
    let color = crate::screen_color::sampled(&cms, [c.r, c.g, c.b]);
    if !cms.out_of_gamut(&color) {
        return c;
    }
    let [r, g, b] = cms.convert(&color, cms::Model::Cmyk, cms.settings().intent).to_rgb();
    Srgba::new(r, g, b, c.a)
}

/// The printable test of [`gamut`] in the CMYK space of `inks` instead of the active one, for a
/// picker that edits a document other than the front one.
pub(crate) fn gamut_of(inks: std::sync::Arc<cms::Cms>) -> Gamut<'static> {
    Gamut::new(move |c: Srgba| {
        // The picker samples display sRGB: the same color in the document's RGB space.
        let color = crate::screen_color::sampled(&inks, [c.r, c.g, c.b]);
        if !inks.out_of_gamut(&color) {
            return c;
        }
        let [r, g, b] = inks.display_rgb(&inks.convert(&color, cms::Model::Cmyk, inks.settings().intent));
        Srgba::new(r, g, b, c.a)
    })
}

/// Whether the active document is in CMYK colour mode.
pub(crate) fn cmyk_document(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| st.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk)
}

/// The nearest CMYK reproduction of `c` as a display colour for a colour indicator, or `c` itself
/// when the active document is not in CMYK colour mode, or `c` is in gamut or neither an RGB nor a
/// Lab colour. This is display only: the colour stored in the document keeps its own values, so the
/// sliders still reach colours outside the CMYK gamut.
pub(crate) fn indicator_color(app: &VectorcraftApp, c: Color) -> Color {
    printable_color(cmyk_document(app), c)
}

/// The most colors [`PRINTABLE`] holds before it starts over, about 2 MB: more than a document's swatches, which the
/// Swatch Strip asks for on every frame.
const PRINTABLE_MAX: usize = 1 << 16;

/// A color [`PRINTABLE`] is asked for: whether it is Lab, and the bits of its components.
type PrintableKey = (bool, [u32; 3]);

thread_local! {
    /// The colors [`printable_color`] mapped under the color settings of the key ([`super::color_key`]): the gamut test
    /// separates a color, and the panels ask for the same swatches on every frame.
    static PRINTABLE: RefCell<(u64, HashMap<PrintableKey, Color>)> = RefCell::default();
}

#[cfg(test)]
thread_local! {
    /// How many swatch gamut mappings ran on this thread.
    pub(crate) static GAMUT_MAPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// [`indicator_color`] for a painter without the app: `cmyk` is whether the document it shows the colour for is in CMYK
/// colour mode.
pub(crate) fn printable_color(cmyk: bool, c: Color) -> Color {
    let key = match c {
        Color::Rgb { r, g, b } if cmyk => (false, [r, g, b].map(f32::to_bits)),
        Color::Lab { l, a, b } if cmyk => (true, [l, a, b].map(f32::to_bits)),
        _ => return c,
    };
    let settings = super::color_key();
    PRINTABLE.with_borrow_mut(|(of, mapped)| {
        if *of != settings || mapped.len() >= PRINTABLE_MAX {
            *of = settings;
            mapped.clear();
        }
        *mapped.entry(key).or_insert_with(|| map_to_gamut(c))
    })
}

/// [`printable_color`] for a color that is already in display sRGB. It goes through as Lab, as a [`Color::Rgb`] would be
/// read in the working RGB profile.
pub(crate) fn printable_display(cmyk: bool, shown: Srgba) -> Srgba {
    if !cmyk {
        return shown;
    }
    let lab = cms::lab::srgb_to_lab([shown.r, shown.g, shown.b]);
    let mut mapped = srgba(&printable_color(cmyk, Color::lab(lab.l, lab.a, lab.b)));
    mapped.a = shown.a;
    mapped
}

/// The drawn color of the color rows of a dialog or panel over a CMYK document: each row draws
/// [`printable_display`] of its color and keeps its value.
pub(crate) static PRINTED_ROWS: LazyLock<DrawnColors> = LazyLock::new(|| Arc::new(|shown| printable_display(true, shown)));

/// `rows` drawing their colors as a CMYK document prints them when `cmyk` ([`PRINTED_ROWS`]).
pub(crate) fn printed_rows(rows: ParamRows<'_>, cmyk: bool) -> ParamRows<'_> {
    if cmyk { rows.drawn_colors(&PRINTED_ROWS) } else { rows }
}

/// The printable preview of a stored color in the supplied profiles.
pub(crate) fn printable_native_display(profiles: &cms::Cms, color: &Color, shown: Srgba) -> Srgba {
    #[cfg(test)]
    GAMUT_MAPS.set(GAMUT_MAPS.get() + 1);
    if !matches!(color, Color::Rgb { .. } | Color::Lab { .. }) || !profiles.out_of_gamut(color) {
        return shown;
    }
    let ink = profiles.convert(color, cms::Model::Cmyk, profiles.settings().intent);
    let [r, g, b] = profiles.display_rgb(&ink);
    Srgba::new(r, g, b, shown.a)
}

/// The nearest reproduction of `c` in the active CMYK space as a display color, or `c` itself when it is in gamut.
fn map_to_gamut(c: Color) -> Color {
    let display = srgba(&c);
    let mapped = printable_native_display(&cms::active(), &c, display);
    if mapped == display {
        return c;
    }
    // Keep this as Lab so `to_rgb` shows the mapped sRGB directly: converting it into a working RGB
    // profile narrower than sRGB would clamp it before it reaches the indicator.
    let lab = cms::lab::srgb_to_lab([mapped.r, mapped.g, mapped.b]);
    Color::lab(lab.l, lab.a, lab.b)
}

/// A gradient as the active document's colour indicators show it: two spot inks side by side print
/// over each other ([`shown_gradient_paint`]), and in a CMYK document each stop and freeform point
/// shows the nearest CMYK reproduction. The stored gradient keeps its colours.
pub(crate) fn indicator_gradient(app: &VectorcraftApp, gradient: &GradientPaint) -> GradientPaint {
    let shown = app.session.active().map_or(Cow::Borrowed(gradient), |st| shown_gradient_paint(&st.doc, gradient));
    printable_gradient(cmyk_document(app), &shown)
}

/// [`indicator_gradient`]'s CMYK reproduction for a painter without the app, with `cmyk` as [`printable_color`] takes it.
fn printable_gradient(cmyk: bool, gradient: &GradientPaint) -> GradientPaint {
    let mut gradient = gradient.clone();
    for stop in &mut gradient.gradient.stops {
        stop.color = printable_color(cmyk, stop.color);
    }
    if let Some(freeform) = &mut gradient.freeform {
        for point in &mut freeform.points {
            point.color = printable_color(cmyk, point.color);
        }
    }
    gradient
}

/// The paint a Fill/Stroke colour indicator shows in `app`'s document: a solid RGB colour in a
/// CMYK document shows its nearest CMYK reproduction, a gradient shows as [`indicator_gradient`]
/// gives it, and the stored paint stays as it is.
pub(crate) fn indicator_paint(app: &VectorcraftApp, paint: &Paint) -> Paint {
    match paint {
        Paint::Gradient(gradient) => Paint::Gradient(Box::new(indicator_gradient(app, gradient))),
        _ => printable_paint(cmyk_document(app), paint),
    }
}

/// [`indicator_paint`]'s CMYK reproduction for a painter without the app, with `cmyk` as [`printable_color`] takes it.
pub(crate) fn printable_paint(cmyk: bool, paint: &Paint) -> Paint {
    match paint {
        Paint::Solid { color, .. } => Paint::solid(printable_color(cmyk, *color)),
        Paint::Gradient(gradient) => Paint::Gradient(Box::new(printable_gradient(cmyk, gradient))),
        _ => paint.clone(),
    }
}

/// Serde reader for [`crate::UiState::color_panel`]: junk gives the default, so an unknown value
/// doesn't lose the rest of the preferences.
pub fn deserialize_panel_state<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ColorPanelState, D::Error> {
    let v = <Value as serde::Deserialize>::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

/// Where the Color panel is drawn. Each place has its own Hide Options and Show Recent Colors; the mode and the RGB
/// units belong to the color being edited, so every place shows the same ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// The Color panel itself, docked or floating.
    Panel,
    /// A pop-up: the Fill and Stroke chips' Color Mixer (Control bar and Properties panel) and the gradient stop's.
    Popup,
}

/// Hide Options and Show Recent Colors of the Color panel in pop-ups ([`crate::UiState::color_popup`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PopupView {
    /// Hide Options: only a saved `true` hides them.
    #[serde(deserialize_with = "deserialize_lenient_bool")]
    pub hide_options: bool,
    /// Show Recent Colors: only a saved `false` hides the row. The gradient stop's pop-up has no such row.
    #[serde(deserialize_with = "deserialize_show_recent_colors")]
    pub recent_colors: bool,
}

impl Default for PopupView {
    fn default() -> Self {
        Self { hide_options: false, recent_colors: true }
    }
}

impl Place {
    /// The panel's settings in this place.
    pub(crate) fn settings(self, ui: &crate::UiState) -> ColorPanelState {
        let mut settings = ui.color_panel;
        if self == Place::Popup {
            settings.hide_options = ui.color_popup.hide_options;
            settings.recent_colors = ui.color_popup.recent_colors;
        }
        settings
    }

    /// Keeps `settings` as this place's, with the settings every place shares.
    fn keep(self, ui: &mut crate::UiState, mut settings: ColorPanelState) {
        if self == Place::Popup {
            ui.color_popup = PopupView { hide_options: settings.hide_options, recent_colors: settings.recent_colors };
            settings.hide_options = ui.color_panel.hide_options;
            settings.recent_colors = ui.color_panel.recent_colors;
        }
        ui.color_panel = settings;
    }

    /// The place the optional param `popup` of `ui.colorPanel` and of the panel menu's commands names.
    fn of_params(p: &Value) -> Result<Self, String> {
        Ok(if crate::menus::opt_bool(p, "popup")? == Some(true) { Place::Popup } else { Place::Panel })
    }

    /// `command` as the menu in this place fires it: the rows that set the place's own view say which place.
    fn command(self, command: ColorPanelCommand) -> CommandRef {
        let mut command_ref = CommandRef::from(command);
        if self == Place::Popup && matches!(command, ColorPanelCommand::ToggleOptions | ColorPanelCommand::ShowRecentColors) {
            command_ref.params = json!({"popup": true});
        }
        command_ref
    }
}

/// Serde reader for [`crate::UiState::color_popup`]: junk gives the default, so an unknown value
/// doesn't lose the rest of the preferences.
pub fn deserialize_popup_view<'de, D: serde::Deserializer<'de>>(d: D) -> Result<PopupView, D::Error> {
    let v = <Value as serde::Deserialize>::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

/// The panel settings of an old `ui` table, which kept them in four keys: `color_mode` (a menu
/// mode id, else none picked), `color_hide_options` (hidden only when `true`),
/// `color_show_recent_colors` (hidden only when `false`) and `color_rgb_percent` (percent only when
/// `true`).
pub fn legacy_panel_state(old: &Map<String, Value>) -> ColorPanelState {
    let mut state = ColorPanelState::default();
    if let Some(mode) = old.get("color_mode").and_then(Value::as_str).and_then(mode_of_id) {
        state.mode = mode;
    }
    let flag = |key: &str, default: bool| old.get(key).and_then(Value::as_bool).unwrap_or(default);
    state.hide_options = flag("color_hide_options", false);
    state.recent_colors = flag("color_show_recent_colors", true);
    state.rgb_percent = flag("color_rgb_percent", false);
    state
}

/// Serde reader for a saved on/off setting: `true` reads on and any other value off, so an unknown
/// value doesn't lose the rest of the preferences.
pub fn deserialize_lenient_bool<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    let v = <Value as serde::Deserialize>::deserialize(d)?;
    Ok(v.as_bool().unwrap_or_default())
}

/// Serde reader for the saved Show Recent Colors of the Swatches panel and the Color Guide's Show
/// None, Black and White: `false` hides the row or the swatches and any other value shows them, so
/// an unknown value doesn't lose the rest of the preferences.
pub fn deserialize_show_recent_colors<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    let v = <Value as serde::Deserialize>::deserialize(d)?;
    Ok(v.as_bool().unwrap_or(true))
}

/// What the panel shows for `tgt`: the mode picked for this very color ([`set_mode`]), else the Tint row of a
/// swatch-linked colour, else the mode picked last for new art (nothing selected) or when it holds the colour's own
/// model, else the colour's model.
pub(crate) fn shown(app: &VectorcraftApp, tgt: &Target) -> ColorPanelShown {
    let stored = picked_mode(app.ui.color_panel.mode);
    if let Some(mode) = stored
        && app.ui.color_mode_view.as_ref().is_some_and(|view| view.is_of(app, tgt))
    {
        return ColorPanelShown::Mode(mode);
    }
    if let Some(t) = tgt.tint() {
        let mut row = TintRow::new(t.swatch.clone(), srgba(&t.base), t.tint * 100.0);
        // `Tint::of` only exists for global swatches.
        row.global = true;
        row.spot = t.spot;
        return ColorPanelShown::Tint(row);
    }
    let defaults = app.session.active().is_none_or(|st| st.selection.subjects().is_empty());
    let mode = match (tgt.color(), stored) {
        (_, Some(m)) if defaults => m,
        (Some(c), stored) => stored.filter(|m| holds(*m, &c)).unwrap_or_else(|| own_mode(&c)),
        (None, stored) => stored.unwrap_or(ColorPanelMode::RgbSliders),
    };
    ColorPanelShown::Mode(mode)
}

/// The values the rows of `rows` show for `c`: its own in a mode of its model, else those of [`in_mode`]. Web Safe RGB
/// shows the RGB values unsnapped, with the framework's Out of Web Color warning beside them.
pub(crate) fn shown_values(app: &VectorcraftApp, rows: &ColorPanelShown, c: &Color) -> ModelValues {
    match rows {
        ColorPanelShown::Mode(mode) => model_values(&in_mode(app, *mode, c)),
        _ => model_values(c),
    }
}

/// `c` in the model `mode` edits, through the front document's color settings as File › Document Color Mode converts
/// it; a color already in that model stays as it is. With Show CMYK and Gray Percents as Whole Numbers on, inks a
/// conversion gives take whole percents, as the sliders show and take them.
fn in_mode(app: &VectorcraftApp, mode: ColorPanelMode, c: &Color) -> Color {
    if holds(mode, c) {
        return *c;
    }
    let profiles = app.session.active().map_or_else(cms::active, |st| vectorcraft_engine::cmd::colormgmt::doc_cms(&st.doc));
    let converted = profiles.convert(c, mode_model(mode), profiles.settings().intent);
    if app.session.prefs.whole_ink_percents { whole_percents(converted) } else { converted }
}

/// The global or spot swatch a colour is a tint of (Tint mode).
pub(crate) struct Tint {
    swatch: String,
    spot: bool,
    /// 0..1.
    tint: f32,
    /// The swatch's colour (100 %).
    base: Color,
}

impl Tint {
    /// The tint `link` (a swatch name) and `tint` show: `None` unless the swatch is a global colour.
    fn of(app: &VectorcraftApp, link: Option<&str>, tint: f32) -> Option<Self> {
        let name = link?;
        let d = &app.session.active()?.doc;
        let spot = d.swatch(name)?.spot;
        Some(Self { swatch: name.to_string(), spot, tint, base: d.global_color(name)? })
    }
}

/// What the panel is editing: the active proxy's solid colour or a selected gradient stop (with
/// the global swatch it is a tint of), or a selected freeform point.
pub(crate) enum Target {
    Paint(Option<Color>, Option<Tint>),
    Stop { paint: Paint, index: usize, color: Color, tint: Option<Tint> },
    Point { index: usize, color: Color },
}

impl Target {
    pub(crate) fn color(&self) -> Option<Color> {
        match self {
            Target::Paint(c, _) => *c,
            Target::Stop { color, .. } | Target::Point { color, .. } => Some(*color),
        }
    }
    pub(crate) fn tint(&self) -> Option<&Tint> {
        match self {
            Target::Paint(_, t) | Target::Stop { tint: t, .. } => t.as_ref(),
            Target::Point { .. } => None,
        }
    }
    /// The swatch the color is a tint of, and the tint.
    fn link(&self) -> Option<(String, f32)> {
        self.tint().map(|t| (t.swatch.clone(), t.tint))
    }
}

/// The active proxy's colour or gradient stop; no colour for None, patterns and a "?" proxy.
fn target(app: &VectorcraftApp, ui: &Ui) -> Target {
    target_with(app, super::active_mixed(app, ui.ctx()))
}

/// Whether the active proxy is "?", from the proxies' cache ([`super::mixed_paints_now`]).
fn mixed_now(app: &VectorcraftApp) -> bool {
    let (fill, stroke) = super::mixed_paints_now(app);
    if app.session.fill_active { fill } else { stroke }
}

/// [`target`] with `mixed` for a "?" active proxy: the panel reads it from its per-frame cache,
/// `ui.colorPanel` and the panel menus through [`mixed_now`].
fn target_with(app: &VectorcraftApp, mixed: bool) -> Target {
    if mixed {
        return Target::Paint(None, None);
    }
    let p = active_paint(app);
    match &p {
        // A freeform gradient on art: its points. The one the active tool paints with has no points
        // to edit (`paint.freeform.setPoint` refuses it), so its stops are edited below.
        Paint::Gradient(g) if super::gradient::edits_points(app, g) => {
            // Like stops: without a selected point, the first.
            let f = super::gradient::shown_proxy_points(app, g);
            let index = app.session.selected_freeform_point().filter(|i| *i < f.points.len()).unwrap_or(0);
            Target::Point { index, color: f.points.get(index).map_or(Color::BLACK, |p| p.color) }
        }
        Paint::Gradient(g) => {
            let i = app.session.shown_stop().unwrap_or(0).min(g.gradient.stops.len().saturating_sub(1));
            Target::stop(app, p.clone(), i)
        }
        Paint::Solid { color, swatch, tint } => Target::Paint(Some(*color), Tint::of(app, swatch.as_deref(), *tint)),
        _ => Target::Paint(None, None),
    }
}

/// [`target`] for the Color Wheel panel, which edits what this panel's sliders edit.
pub(crate) fn wheel_target(app: &VectorcraftApp, ui: &Ui) -> Target {
    target(app, ui)
}

/// Apply `c` to the target, or with `behind` (an Alt-click) to the inactive proxy as a solid
/// colour, keeping the active proxy in front. A pick that fails, as while a plug-in run holds the documents, shows
/// its error in the status line.
pub(crate) fn apply(app: &mut VectorcraftApp, tgt: &Target, c: Color, phase: Live, behind: bool) {
    if let Err(e) = try_apply(app, tgt, c, phase, behind) {
        app.status(e);
    }
}

fn try_apply(app: &mut VectorcraftApp, tgt: &Target, c: Color, phase: Live, behind: bool) -> Result<(), String> {
    match tgt {
        Target::Stop { paint: Paint::Gradient(_), index, .. } if !behind => {
            recolor_stop(app, *index, |app| super::gradient::edit_stop(app, *index, json!({"color": color_json(&c)}), true, None, phase))
        }
        Target::Point { index, .. } if !behind => {
            let p = json!({"index": index, "color": color_json(&c), "stroke": !app.session.fill_active, "keepModel": true});
            super::gradient::try_edit_point(app, "Color", p, phase)
        }
        _ => {
            let cmd = super::proxy_cmd(app, behind);
            // The panel's sliders work in the model picked there, even in a CMYK document.
            try_live_run(app, "Color", cmd, json!({"color": color_json(&c), "focus": !behind, "keepModel": true}), phase)
        }
    }
}

/// Recolor stop `index` with `write`. When an open interaction's preview shows that stop (`Session::shown_stop`),
/// or a Location gesture moves it, the recolor changes the stops they found it among, so both are pointed at the
/// recolored stop after the write and later updates of the same drag keep editing it. A held drag on the gradient
/// slider that marks the stop follows it too. The Color Wheel's stop writes go through it too.
pub(crate) fn recolor_stop(
    app: &mut VectorcraftApp,
    index: usize,
    write: impl FnOnce(&mut VectorcraftApp) -> Result<(), String>,
) -> Result<(), String> {
    let shown = app.session.previews_stop() && app.session.shown_stop() == Some(index);
    let moved = super::gradient::location_scrub_moves(app, index);
    let marked = super::gradient::ramp_marks(app, index);
    // The write can commit and synchronize views. Keep its Location record out of settlement
    // until it names the recolored stop with its updated color and swatch link.
    let scrub = moved.then(|| app.ui.gradient_panel.location_scrub.take()).flatten();
    let result = write(app);
    if let Some(scrub) = scrub {
        app.ui.gradient_panel.location_scrub = Some(scrub);
    }
    if shown && result.is_ok() {
        app.session.preview_stop(Some(index));
    }
    if marked && result.is_ok() {
        super::gradient::follow_recolored_ramp_stop(app, index);
    }
    if moved {
        if result.is_ok() {
            super::gradient::follow_recolored_location_stop(app, index);
        }
        super::gradient::settle_ended_location_scrub(app);
    }
    result
}

/// [`apply`] a color chosen in the panel; once the pick ends, it also becomes the Color Guide's
/// base color. A pick that fails, as with no document open or while a plug-in run holds the documents, does not
/// become the base, and its error shows in the status line.
fn choose(app: &mut VectorcraftApp, tgt: &Target, c: Color, phase: Live, behind: bool) {
    match try_apply(app, tgt, c, phase, behind) {
        Ok(()) if phase == Live::Released => super::color_guide::choose_base(app, c),
        Ok(()) => {}
        Err(e) => app.status(e),
    }
}

/// [`apply_tint`] a tint chosen with the T slider; once the drag ends, the tinted swatch also becomes the Color
/// Guide's base color. A tint that fails, as with no document open or while a plug-in run holds the documents, does
/// not become the base, and its error shows in the status line.
fn choose_tint(app: &mut VectorcraftApp, tgt: &Target, tint: &Tint, t: f32, phase: Live) {
    match apply_tint(app, tgt, tint, t, phase) {
        Ok(()) if phase == Live::Released => {
            super::color_guide::choose_linked_base(app, tint.base.tinted(t), Some((tint.swatch.clone(), t)));
        }
        Ok(()) => {}
        Err(e) => app.status(e),
    }
}

/// Set the target's tint of its swatch to `t` (0..1), keeping the link (the T slider).
fn apply_tint(app: &mut VectorcraftApp, tgt: &Target, tint: &Tint, t: f32, phase: Live) -> Result<(), String> {
    match tgt {
        Target::Stop { paint: Paint::Gradient(_), index, .. } => recolor_stop(app, *index, |app| {
            super::gradient::edit_stop(app, *index, json!({"swatch": tint.swatch, "tint": t * 100.0}), false, None, phase)
        }),
        _ => {
            let cmd = super::proxy_cmd(app, false);
            try_live_run(app, "Color", cmd, json!({"swatch": tint.swatch, "tint": t * 100.0}), phase)
        }
    }
}

/// Show `tgt` in the sliders of `mode`. The color, its swatch link and the undo history stay as they are; an edit in
/// the sliders sets the color from the values they show.
pub(crate) fn set_mode(app: &mut VectorcraftApp, tgt: &Target, mode: ColorPanelMode) {
    app.ui.color_panel.mode = mode;
    let selection = app.session.active().map(|st| ViewSelection {
        uid: st.uid,
        subjects: st.selection.subjects().to_vec(),
        symbol_part: st.selection.symbol_part.clone(),
        on_path_member: st.selection.on_path_member,
        type_paths: st.selection.is_type_paths(),
    });
    app.ui.color_mode_view = tgt.color().map(|color| ModeView { colors: vec![(color, tgt.link())], selection });
}

/// The color a mode was picked for and the selection it had: the panel shows that color in the picked mode although its
/// own model is another or it is a tint. Any other color shows as [`shown`] says, and so does this one after the
/// selection changes ([`forget_passed_view`]). Another gradient stop, freeform point or proxy of the same selection that
/// has this color shows it in the picked mode too. Invert and Complement add the color they give ([`recolor`]).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ModeView {
    /// The color, then the ones Invert and Complement gave, each with the swatch it is a tint of and the tint.
    colors: Vec<(Color, Option<(String, f32)>)>,
    /// The selection in the front document; `None` with no document open.
    selection: Option<ViewSelection>,
}

/// What a [`ModeView`] was picked with: the front document's id, what its appearance edits act on, the symbol instance
/// object or Objects on Path member chosen in it, and whether the type paths of type objects are selected.
#[derive(Clone, Debug, PartialEq, Hash)]
struct ViewSelection {
    uid: u64,
    subjects: Vec<NodeId>,
    symbol_part: Option<SymbolPart>,
    on_path_member: Option<NodeId>,
    type_paths: bool,
}

impl ModeView {
    /// Whether the selection is the one the mode was picked with.
    fn same_selection(&self, app: &VectorcraftApp) -> bool {
        match (&self.selection, app.session.active()) {
            (Some(picked), Some(st)) => {
                let now = &st.selection;
                picked.uid == st.uid
                    && picked.subjects == now.subjects()
                    && picked.symbol_part == now.symbol_part
                    && picked.on_path_member == now.on_path_member
                    && picked.type_paths == now.is_type_paths()
            }
            (None, None) => true,
            _ => false,
        }
    }

    /// Whether the mode was picked for what `tgt` shows now.
    fn is_of(&self, app: &VectorcraftApp, tgt: &Target) -> bool {
        let link = tgt.link();
        self.same_selection(app) && tgt.color().is_some_and(|now| self.colors.iter().any(|(color, of)| *color == now && *of == link))
    }
}

impl MemoProps for ModeView {
    fn key(&self, key: &mut MemoKey) {
        for (color, link) in &self.colors {
            let v = model_values(color);
            key.feed_hash(&(v.model, v.values.map(f32::to_bits), link.as_ref().map(|(swatch, tint)| (swatch, tint.to_bits()))));
        }
        key.feed_hash(&self.selection);
    }
}

/// Drop a [`ModeView`] once the selection is another one, so its color shows in its own model, or as a tint, when it is
/// selected again. A changed color keeps it: undoing the change shows the same sliders. Runs in each window pass, after
/// each command and after each tool event ([`crate::canvas::apply_requests`]), so a selection left and made again
/// between two passes counts as another one.
pub(crate) fn forget_passed_view(app: &mut VectorcraftApp) {
    if app.ui.color_mode_view.as_ref().is_some_and(|view| !view.same_selection(app)) {
        app.ui.color_mode_view = None;
    }
}

/// Invert (`invert`) or Complement, as the panel menu's items do: a gradient stop or freeform point
/// is recolored in place, and a solid color or a "?" proxy goes through `paint.invert` or
/// `paint.complement` (each selected object keeps its color model). Without a color or a "?"
/// proxy nothing changes. With `behind` (Alt held) the command recolors the inactive proxy instead. A color shown in a
/// picked mode ([`ModeView`]) stays in it with its new value. Returns the recolor's error, as with no document open.
fn recolor(app: &mut VectorcraftApp, tgt: &Target, invert: bool, behind: bool) -> Result<(), String> {
    let (cmd, f): (&str, fn(&Color) -> Color) =
        if invert { ("paint.invert", Color::invert_keep_model) } else { ("paint.complement", Color::complement_keep_model) };
    if behind {
        return app.run(cmd, json!({ "stroke": app.session.fill_active })).map(drop);
    }
    let viewed = app.ui.color_mode_view.as_ref().is_some_and(|view| view.is_of(app, tgt));
    let (color, link) = match (tgt, tgt.color()) {
        (Target::Stop { .. } | Target::Point { .. }, Some(c)) => {
            let c = f(&c);
            try_apply(app, tgt, c, Live::Released, false)?;
            (Some(c), None)
        }
        // With no document open the command gives its error, whatever the proxy shows.
        (_, color) if color.is_some() || mixed_now(app) || app.session.active().is_none() => {
            app.run(cmd, json!({}))?;
            let now = target_now(app);
            (now.color(), now.link())
        }
        _ => return Ok(()),
    };
    if viewed
        && let Some(color) = color
        && let Some(view) = &mut app.ui.color_mode_view
        && !view.colors.iter().any(|(known, of)| *known == color && *of == link)
    {
        view.colors.push((color, link));
    }
    Ok(())
}

/// Run the output of the Color panel that the gradient stop popover embeds on `tgt`, the stop or point the popover
/// edits ([`Target::stop`]). With several objects selected whose gradients differ, the active proxy shows "?", and
/// [`target_now`] then names no stop: the edit would paint every object with a solid color.
/// A Web Safe RGB slider snaps the color as in the panel; other picks go in as picked.
pub(crate) fn apply_output(app: &mut VectorcraftApp, tgt: &Target, out: &ColorPanelOutput) {
    let web = matches!(shown(app, tgt), ColorPanelShown::Mode(ColorPanelMode::WebColorSliders));
    apply_with(app, tgt, PanelTarget::Foreground, out, web.then_some(ColorPanelMode::WebColorSliders), None);
}

impl Target {
    /// Stop `index` of gradient `paint`, with the global swatch it is a tint of.
    pub(crate) fn stop(app: &VectorcraftApp, paint: Paint, index: usize) -> Self {
        let (color, tint) = match &paint {
            Paint::Gradient(g) => g.gradient.stops.get(index).map_or((Color::BLACK, None), |s| (s.color, Tint::of(app, s.swatch.as_deref(), s.tint))),
            _ => (Color::BLACK, None),
        };
        Target::Stop { paint, index, color, tint }
    }
}

/// [`target`] with the "?" state of [`mixed_now`], for callers without the panel's pass.
pub(crate) fn target_now(app: &VectorcraftApp) -> Target {
    target_with(app, mixed_now(app))
}

/// `mode` is the mode whose picks the output follows ([`picked_in`]): the one the Color panel showed for this pass, or
/// for the gradient stop popover Web Safe RGB alone ([`apply_output`]). `chips` is the label the panel's Recent Colors
/// picks carry: a slider's carry its channel's name, and a chip with model values sets its own color.
fn apply_with(
    app: &mut VectorcraftApp,
    tgt: &Target,
    active: PanelTarget,
    out: &ColorPanelOutput,
    mode: Option<ColorPanelMode>,
    chips: Option<&str>,
) {
    for (which, event) in &out.edits {
        let behind = *which != active;
        let chip = matches!(event, EditEvent::Set { label, .. } if Some(&**label) == chips);
        apply_event(app, event, &EditPath::Preview, &mut |app, picked: &PickedColor, phase| {
            let own = behind || (chip && picked.model.is_some());
            let c = if own { picked_color(picked) } else { picked_in(app, mode, picked) };
            choose(app, tgt, c, phase, behind);
        });
    }
    if let (Some(event), Some(tint)) = (&out.tint, tgt.tint()) {
        apply_event(app, event, &EditPath::Preview, &mut |app, percent: &f32, phase| {
            choose_tint(app, tgt, tint, (percent / 100.0).clamp(0.0, 1.0), phase);
        });
    }
    if let Some(which) = out.none {
        let cmd = super::proxy_cmd(app, which != active);
        super::run_or_report(app, cmd, json!({"none": true}));
    }
    if let Some(r) = out.recolor
        && let Err(e) = recolor(app, tgt, r.invert, r.other)
    {
        app.status(e);
    }
    if let Some(pair) = &out.pair {
        proxy_events(app, pair);
    }
}

/// `ui.colorPanel {mode?, options?, recentColors?, rgbPercent?, popup?}`: pick a mode as the panel menu
/// does ([`set_mode`], which edits nothing), Show Options (true) or Hide Options (false), check (true) or uncheck
/// (false) Show Recent Colors, and show RGB in percent (true) or 0 to 255 (false). With `popup`
/// true, `options` and `recentColors` are the pop-ups' ([`Place::Popup`]) instead of the panel's. →
/// {mode, options, recentColors, rgbPercent, shown}: the mode picked last (null: none yet), whether
/// the options show, whether Show Recent Colors is checked, whether RGB shows in percent, and the
/// mode the panel shows the color in (`tint` for a tint of a global or spot swatch).
pub(crate) fn command(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let place = Place::of_params(p)?;
    let mode = match p.get("mode") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_str().and_then(mode_of_id).ok_or("`mode` must be grayscale, rgb, hsb, cmyk or websafe")?),
    };
    let options = crate::menus::opt_bool(p, "options")?;
    let recent = crate::menus::opt_bool(p, "recentColors")?;
    let percent = crate::menus::opt_bool(p, "rgbPercent")?;
    forget_passed_view(app);
    if let Some(m) = mode {
        set_mode(app, &target_now(app), m);
    }
    let mut state = place.settings(&app.ui);
    if let Some(shown) = options {
        state.hide_options = !shown;
    }
    if let Some(on) = recent {
        state.recent_colors = on;
    }
    if let Some(on) = percent {
        state.rgb_percent = on;
    }
    place.keep(&mut app.ui, state);
    let shown = match shown(app, &target_now(app)) {
        ColorPanelShown::Tint(_) => "tint",
        ColorPanelShown::Mode(m) => shown_id(m),
        _ => "rgb",
    };
    Ok(json!({
        "mode": picked_mode(state.mode).map(shown_id),
        "options": !state.hide_options,
        "recentColors": state.recent_colors,
        "rgbPercent": state.rgb_percent,
        "shown": shown,
    }))
}

/// `ui.colorRgbPercent {}`: [`switch_rgb_units`]. A parameter is an error and changes nothing.
pub(crate) fn rgb_percent_command(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    match p {
        Value::Null => {}
        Value::Object(o) => {
            if let Some(key) = o.keys().next() {
                return Err(format!("unknown parameter `{key}`; the command takes no parameters"));
            }
        }
        got => return Err(format!("the params must be an object, not {got}")),
    }
    Ok(json!(switch_rgb_units(app)))
}

/// Switch the RGB mode's R, G and B between percent and 0 to 255, as a double-click right of an
/// RGB field does. → whether they now show in percent.
fn switch_rgb_units(app: &mut VectorcraftApp) -> bool {
    app.ui.color_panel.rgb_percent = !app.ui.color_panel.rgb_percent;
    app.ui.color_panel.rgb_percent
}

/// The color the panel is given for a proxy's paint: a solid paint's color, black for any other paint.
fn well_color(paint: &Paint) -> Srgba {
    srgba(&paint.color().unwrap_or(Color::BLACK))
}

/// Draw numeric paint controls and run what they report, in the Color panel.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    show_in(app, ui, Place::Panel);
}

/// [`show`] in a pop-up, with the pop-ups' own Hide Options and Show Recent Colors.
pub(crate) fn show_popup(app: &mut VectorcraftApp, ui: &mut Ui) {
    show_in(app, ui, Place::Popup);
}

fn show_in(app: &mut VectorcraftApp, ui: &mut Ui, place: Place) {
    forget_passed_view(app);
    let tgt = target(app, ui);
    let (fill, stroke) = super::current_paints(app);
    let (fill_shown, stroke_shown) = (indicator_paint(app, &fill), indicator_paint(app, &stroke));
    let (fill_color, stroke_color) = (well_color(&fill_shown), well_color(&stroke_shown));
    // The same wells as the Tools panel's proxy, so the Stroke well is a ring here too.
    let wells = super::proxy_wells(app, ui.ctx());
    // The shared panel uses fixed slots for both the displayed colors and its edit targets.
    let (active, active_target) =
        if app.session.fill_active { (Well::Primary, PanelTarget::Foreground) } else { (Well::Secondary, PanelTarget::Background) };
    let rows = shown(app, &tgt);
    let shown_mode = match &rows {
        ColorPanelShown::Mode(m) => Some(*m),
        _ => None,
    };
    let edited = tgt.color().map(|c| PickedColor::in_model(srgba(&c), shown_values(app, &rows, &c)));
    let printable = gamut(app);
    let stored: Vec<Color> = app.session.recent_colors.to_vec();
    // The panel marks the chip of the edited color by comparing the two and sets a chip's color, so a chip gives its
    // stored color and draws its printable one.
    let chips: Vec<Srgba> = stored.iter().map(srgba).collect();
    let chips_drawn: Vec<Srgba> = stored.iter().map(|color| srgba(&indicator_color(app, *color))).collect();
    // A chip names its model, so the CMYK sliders don't turn an RGB recent color into inks (#11407) and a Lab color
    // outside sRGB isn't clipped; a gray chip sets its sRGB, so it keeps the RGB sliders.
    let recent_models: Vec<_> = stored.iter().map(|color| (!matches!(color, Color::Gray { .. })).then(|| model_values(color))).collect();
    // A chip shows its color's values in the color's own model, as the Swatches panel's chips do (#11408).
    let recent_labels: Vec<_> = stored.iter().map(|color| Some(super::libraries::own_value(color).into())).collect();
    let before = place.settings(&app.ui);
    // Shift-click on the spectrum moves from the shown mode to the next one, which may be the one picked last.
    let mut settings = before;
    let shown_first = shown_mode.unwrap_or(before.mode);
    settings.mode = shown_first;
    let names = super::proxy_names(ui.ctx());
    let panel = ColorPanel::new(Bind::bound(&mut settings), [fill_color, stroke_color])
        .layout(LAYOUT)
        .wells(wells, Bind::given(active))
        .buttons(names[2].clone(), names[3].clone())
        .edited(edited)
        .shown(rows)
        .recent(&chips)
        .recent_drawn(&chips_drawn)
        .recent_models(&recent_models)
        .recent_labels(&recent_labels)
        .recent_room(vectorcraft_engine::Session::RECENT_MAX)
        // The drag keeps a recent colour's own model for the Swatches panel.
        .recent_payload(move |i| stored.get(i).copied())
        .gamut(printable)
        .working_rgb(&WorkingRgb)
        // A double click right of an R, G or B field switches percent and 0 to 255. The units buttons also
        // take Enter, Space and accessibility activation; `ui.colorRgbPercent` remains a shortcut path.
        .rgb_units_cell(true);
    // With no document open the panel has nothing to paint: its wells, sliders and chips are dimmed.
    let out = if super::paint_controls_enabled(app) {
        panel.show(ui)
    } else {
        craft::ui::runtime::env::with_env(ui, |env| env.enabled = Some(false), |ui| panel.show(ui))
    };
    let cycled = (settings.mode != shown_first).then_some(settings.mode);
    settings.mode = before.mode;
    place.keep(&mut app.ui, settings);
    let words = Env::of(ui).words::<ColorPanelWords>();
    apply_with(app, &tgt, active_target, &out, shown_mode, Some(words.title.as_str()));
    // The next mode is a pick like the menu's.
    if let Some(mode) = cycled {
        set_mode(app, &tgt, mode);
    }
}

/// Carry out what the panel menu asked of the app.
fn carry_out(app: &mut VectorcraftApp, tgt: &Target, action: ColorPanelAction) -> Result<(), String> {
    match action {
        ColorPanelAction::Mode(m) => set_mode(app, tgt, m),
        ColorPanelAction::Copy(text) => {
            if let Some(ctx) = &app.ui_ctx {
                ctx.copy_text(text);
            }
        }
        ColorPanelAction::Invert => recolor(app, tgt, true, false)?,
        ColorPanelAction::Complement => recolor(app, tgt, false, false)?,
        ColorPanelAction::NewSwatch => {
            if app.session.active().is_none() {
                return Err(tl!("No document").into());
            }
            if let Some(c) = tgt.color() {
                // A tint saves a tint swatch ("Name 40%"); a color keeps its model.
                let p = match tgt.tint() {
                    Some(t) => json!({"swatch": t.swatch, "tint": t.tint * 100.0}),
                    None => json!({"color": color_json(&c), "keepModel": true}),
                };
                app.run("swatch.new", p)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// The panel menu: Hide Options and Show Recent Colors, the five modes, Invert, Complement, Create
/// New Swatch and Copy Color Value.
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    ColorPanelMenu::rows(LAYOUT)
}

/// [`menu_rows`] for a pop-up's menu: Hide Options and Show Recent Colors set the pop-ups' view.
pub(crate) fn popup_menu_rows() -> Vec<PanelRow> {
    ColorPanelMenu::rows(LAYOUT)
        .into_iter()
        .map(|row| match row {
            PanelRow::Command(command) => PanelRow::Command(match ColorPanelCommand::from_ref(&command) {
                Some(known) => Place::Popup.command(known),
                None => command,
            }),
            row => row,
        })
        .collect()
}

/// The checks, titles and enabled states of [`menu_rows`] and [`popup_menu_rows`]: the mode the
/// panel shows is checked, and the rows that need a colour are off without one.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let mixed = mixed_now(app);
    let tgt = target_with(app, mixed);
    let has_color = tgt.color().is_some() || mixed;
    let rows = shown(app, &tgt);
    for place in [Place::Panel, Place::Popup] {
        for (command, state) in ColorPanelMenu::states(LAYOUT, &place.settings(&app.ui), &rows, has_color) {
            // With no document open Invert and Complement have nothing to paint.
            let off = match command {
                ColorPanelCommand::NewSwatch => !crate::menus::enabled(app, "swatch.new"),
                ColorPanelCommand::Invert | ColorPanelCommand::Complement => !super::paint_controls_enabled(app),
                _ => false,
            };
            let state = if off { state.enabled(false) } else { state };
            states.set(place.command(command), state);
        }
    }
}

/// Run the menu row `id` (a `colorPanel.*` command); `None` when it is not one of this panel's.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    let command = ColorPanelCommand::from_ref(&CommandRef::new(id))?;
    if !params.is_null() && !params.is_object() {
        return Some(Err(tl!("Color panel parameters must be an object or null").into()));
    }
    let place = match Place::of_params(params) {
        Ok(place) => place,
        Err(error) => return Some(Err(error)),
    };
    let tgt = match params.get("target") {
        None => target_now(app),
        Some(Value::String(target)) if target == crate::dialogs::gradient_stop::KIND => {
            if !ColorPanelMode::FILL_STROKE.iter().any(|mode| mode.command() == command) {
                return Some(Err(tl!("Only color mode commands can target the gradient stop popover").into()));
            }
            match crate::dialogs::gradient_stop::mode_target(app) {
                Ok(target) => target,
                Err(error) => return Some(Err(error)),
            }
        }
        Some(_) => return Some(Err(tl!("The target must be gradientStop").into())),
    };
    let edited = srgba(&tgt.color().unwrap_or(Color::BLACK));
    let mut settings = place.settings(&app.ui);
    let action = ColorPanelMenu::run_command(&mut settings, command, edited);
    place.keep(&mut app.ui, settings);
    let outcome = action.map_or(Ok(()), |action| carry_out(app, &tgt, action));
    Some(outcome.map(|()| Value::Null))
}

#[cfg(test)]
mod tests;
