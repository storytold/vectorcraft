//! Tool Options of the freehand tools (double-click Pencil, Paintbrush, Smooth, Blob Brush or
//! Eraser): the options each tool keeps, which last across tool switches and are saved with the
//! preferences. OK sets them with `tool.setOption {tool, values}`. The Pencil also has `liveFit`
//! (Live curve fitting, on: its preview fits the stroke while it is drawn).
//!
//! Fields: `tool`; `fidelity` (screen pixels for the Pencil, Paintbrush and Smooth, points for the
//! Blob Brush), `smoothness` (percent, 0 to 100; Smooth), `fill` (Pencil and
//! Paintbrush), `keepSelected` (Pencil, Paintbrush and Blob Brush), `mergeOnlySelection` (Blob
//! Brush), `closeWithin` and `editWithin` (screen pixels, 0 turns it off; Pencil and Paintbrush),
//! `angle` (degrees) and `roundness` (percent; Blob Brush and Eraser), `livePreview` (Pencil: the stroke shows
//! with its fill and stroke while it is drawn, or as a thin line until the release), `size`
//! (points; Blob Brush and Eraser), and `sizeMode` and `sizeVariation` (points; Blob Brush and
//! Eraser: with Pressure the tip is Size − Variation wide at the lightest pen pressure and Size +
//! Variation at the heaviest). The Blob Brush's and the Eraser's
//! Angle, Roundness and Size each have a menu (`angleMode`, `roundnessMode`, `sizeMode`: `fixed`,
//! `random`, `pressure`, `stylusWheel`, `tilt`, `bearing` or `rotation`) before the field and a Variation field
//! under it (`angleVariation` in degrees, `roundnessVariation` in percent, `sizeVariation`),
//! greyed while the menu is Fixed. With another mode and a Variation of 0, a line under the Variation field says the
//! value does not change. The Paintbrush's `clickDrawsDot` (Paintbrush Click Draws a Dot) shows the
//! `paintbrushClickDrawsDot` preference, which OK stores when the dialog changed it.

// PLAN: the imports below assume `craft_ui` paths as the framework's own code uses them; `ui::brush_settings`
// of the draw crate is where `TipEllipse` and `TipAngle` live.
use craft::behavior::{EditEvent, EditEvents};
use craft::draw::ui::brush_settings::{TipAngle, TipEllipse};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft::ui::dialog::dialog_id;
use craft::ui::display::{Picture, PictureSize, Shade, Text};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::{ThumbAspect, ThumbSize};
use craft::ui::patterns::form_dialogs::{CustomContext, DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::primitives::{ContentPainterCx, PaintShape};
use craft::ui::runtime::env::UnitKind;
use craft::ui::sections::{DialogRole, FooterButton};
use craft::ui::text::{NumberField, NumberOutput};
use craft::ui::value_drag::{Slider, SliderScale};
use egui::{Response, Ui};
use serde_json::{Map, Value, json};
use vectorcraft_brush::Variation;

use super::form;
use super::host::{HeldOk, open_held};
use super::set_rules::{number_in, set_choice, set_number_in};
use super::tool_options::{self, KeptSwitch, ToolRows};
use super::variation::variation_param;
use crate::VectorcraftApp;

/// The dialog kind of the freehand tools' Tool Options.
pub const KIND: &str = tool_options::FREEHAND;

/// Footer button action id for resetting the dialog back to the tool's default options.
const RESET_ACTION: &str = "reset";

/// Top of the "Within:" slider for Edit selected paths / Close paths, in screen pixels; the
/// number field still takes up to 100 px (and 0 turns the option off).
const WITHIN_SLIDER_MAX: f64 = 20.0;

/// The tools the dialog serves.
pub const TOOLS: [&str; 5] = ["pencil", "paintbrush", "smooth", "blobBrush", "eraser"];

/// The options the dialog edits, in the order it shows them (a tool has those it reports).
const KEYS: [&str; 20] = [
    "fidelity",
    "smoothness",
    "angle",
    "angleMode",
    "angleVariation",
    "roundness",
    "roundnessMode",
    "roundnessVariation",
    "size",
    "sizeMode",
    "sizeVariation",
    "fill",
    "altSmooth",
    "keepSelected",
    "mergeOnlySelection",
    "closeWithin",
    "editWithin",
    "join",
    "livePreview",
    "liveFit",
];

/// The Paintbrush's switch that shows and sets the `paintbrushClickDrawsDot` preference.
const CLICK_DOT: &str = "clickDrawsDot";

/// What Paintbrush Click Draws a Dot does: its tool tip, and words a search in Preferences finds it by.
pub(crate) fn click_dot_help() -> &'static str {
    tl!(
        "Clicking with the Paintbrush tool without dragging draws a dot with the current stroke, when no named brush is applied. When off, a click draws nothing."
    )
}

/// The top of the Fidelity slider, in the tool's unit (screen pixels for the Pencil, Paintbrush
/// and Smooth, points for the Blob Brush); it starts at the lowest Fidelity the tool takes,
/// and the field takes up to 100.
const FIDELITY_MAX: f64 = 20.0;

/// Fidelity `v` stepped `n` steps by the slider's and the field's keys: an arrow steps hundredths up to 0.1,
/// tenths up to 1 and whole units above, in the tool's unit (a step down from 0.1 or 1 takes the finer step below
/// it); ten steps at once (Shift with an arrow, Page Up/Down) multiply or divide by ten, so they go
/// 0.01 → 0.1 → 1 → 10.
fn fidelity_step(v: f64, n: f64) -> f64 {
    if n.abs() >= 10.0 {
        let times = 10f64.powf((n / 10.0).round());
        return ((v * times) * 100.0).round() / 100.0;
    }
    // The step at `v` going up, or going down from it.
    let unit = |v: f64, up: bool| {
        let at = |edge: f64| if up { v < edge - 1e-9 } else { v <= edge + 1e-9 };
        if at(0.1) {
            0.01
        } else if at(1.0) {
            0.1
        } else {
            1.0
        }
    };
    let up = n > 0.0;
    let mut v = v;
    for _ in 0..(n.abs().min(1000.0) as usize) {
        let u = unit(v, up);
        let q = v / u;
        let k = if up { (q + 1e-6).floor() + 1.0 } else { (q - 1e-6).ceil() - 1.0 };
        v = ((k * u) * 100.0).round() / 100.0;
    }
    v
}

/// The unit of tool `tool`'s Fidelity. The Pencil's, the Paintbrush's and the Smooth tool's
/// Fidelity is on screen, the same at any zoom (#5729); the Blob Brush's is in points.
fn fidelity_unit(tool: &str) -> UnitKind {
    if matches!(tool, "pencil" | "paintbrush" | "smooth") { UnitKind::Pixels } else { UnitKind::Points }
}

/// Fidelity `v` as the slider and the field hold it: hundredths below 1, tenths from 1.
fn fidelity_round(v: f64) -> f64 {
    let step = if v < 1.0 { 100.0 } else { 10.0 };
    (v * step).round() / step
}

/// The Fidelity field of tool `tool`, showing `v` to two decimals from the tool's lowest Fidelity to
/// 100 and stepping by [`fidelity_step`], named by the label drawn just before it. Returns the field's
/// output, including the value typed or stepped to as a proposal, then its commit, or the cancel that
/// restores `v`. The Contextual Task Bar shows the Smooth tool's.
pub(crate) fn fidelity_field(ui: &mut Ui, id: &str, v: f64, tool: &str) -> NumberOutput {
    fidelity_number(Some(v), tool).id_salt(id.to_owned()).show(ui)
}

/// The Fidelity field of tool `tool` over `v`, for a caller that adds its own id, label or edit target. The Control bar
/// shows it.
pub(crate) fn fidelity_number(v: Option<f64>, tool: &str) -> NumberField<'static> {
    let min = vectorcraft_tools::draw2::min_fidelity(tool);
    NumberField::new(tl!("Fidelity"), Bind::given(v))
        .range(min..=100.0)
        .unit_kind(fidelity_unit(tool))
        .fixed_decimals(2)
        .stepper(|v, dir, scale| fidelity_step(v, f64::from(dir) * scale))
}

/// The Fidelity row: a logarithmic slider from the tool's lowest Fidelity to [`FIDELITY_MAX`] with the field at its
/// end, and Accurate and Smooth under the slider's ends. The slider's keys and wheel step by [`fidelity_step`], as the
/// field's do.
fn fidelity_row(ui: &mut Ui, fields: &mut DialogFields, cx: &mut CustomContext, tool: &str) -> Response {
    let min = vectorcraft_tools::draw2::min_fidelity(tool);
    let v = fields.number("fidelity").unwrap_or(1.5);
    let mut set = None;
    let mut slid_events = EditEvents::new();
    let mut typed_events = EditEvents::new();
    let shown = Row::new().show(ui, |ui, _| {
        let slid = Slider::new(Bind::given(v), min..=FIDELITY_MAX)
            .scale(SliderScale::Log)
            .stepper(|v, dir, steps| fidelity_step(v, f64::from(dir) * steps))
            .ticks(4)
            .marks_labelled([(min, tl!("Accurate")), (FIDELITY_MAX, tl!("Smooth"))])
            .label(tl!("Fidelity"))
            .id_salt("fidelity-slider")
            .show(ui);
        // The draft follows a drag unrounded, as a rounded value would end the slider's gesture, and takes the rounded
        // value once the drag ends. Escape puts back the value from before the drag or the typing, which the field
        // allows above the slider's end.
        if let Some(x) = slid.events.committed() {
            set = Some(fidelity_round(*x).clamp(min, FIDELITY_MAX));
        } else if let Some(x) = slid.events.value() {
            set = Some(x.clamp(min, FIDELITY_MAX));
        } else if let Some(x) = slid.events.landed() {
            set = Some(*x);
        }
        slid_events.extend(slid.events);
        let typed = fidelity_field(ui, "fidelity-field", v, tool);
        cx.unparsed(typed.edit.unparsed);
        let typed = typed.edit.events;
        if let Some(x) = typed.landed().and_then(|typed| typed.to_owned()) {
            set = Some(x);
        }
        typed_events.extend(typed);
    });
    cx.gesture(&slid_events);
    cx.gesture(&typed_events);
    if let Some(x) = set.filter(|x| *x != v) {
        fields.set("fidelity", FieldValue::Number(x));
    }
    shown.output
}

/// The tip row: the Angle and Roundness widget beside three dabs of the tip, the middle one darker. It edits the
/// `angle` and `roundness` the rows above it hold; `least` is the lowest roundness the tool's tip takes.
fn tip_row(ui: &mut Ui, fields: &mut DialogFields, cx: &mut CustomContext, least: f64) -> Response {
    let (angle, roundness) = (fields.number("angle").unwrap_or(0.0), fields.number("roundness").unwrap_or(100.0));
    let start = TipAngle::new(angle, roundness / 100.0);
    let mut tip = start;
    let mut events = EditEvents::new();
    let shown = Row::new().wrap(true).show(ui, |ui, _| {
        events.extend(TipEllipse::new(tl!("Tip"), Bind::bound(&mut tip)).least_roundness(least).show(ui).events);
        dabs(ui, tip);
    });
    cx.gesture(&events);
    // Keep the proposal exact during a drag. On release it can equal the last proposal, so compare
    // with the value before the gesture to round only the component the widget edited.
    let committed_from = match events.ended() {
        Some(EditEvent::Commit { before, .. } | EditEvent::Set { before, .. }) => before.same(),
        _ => None,
    };
    let round_angle = committed_from.is_some_and(|before| tip.degrees != before.degrees);
    let round_roundness = committed_from.is_some_and(|before| tip.roundness != before.roundness);
    if tip.degrees != start.degrees || round_angle {
        fields.set("angle", FieldValue::Number(if round_angle { tip.degrees.round() } else { tip.degrees }));
    }
    if tip.roundness != start.roundness || round_roundness {
        let percent = tip.roundness * 100.0;
        fields.set("roundness", FieldValue::Number(if round_roundness { percent.round() } else { percent }));
    }
    shown.output
}

/// Three dabs of `tip`, as a stroke of it lays them down: a picture seven tip halves wide and two high, at the
/// small sample size, each dab as long as the picture is high.
fn dabs(ui: &mut Ui, tip: TipAngle) {
    // Decorative: the Tip control beside it is the row's accessible control.
    Picture::painter("", ThumbAspect::new(7, 2), move |cx, rect| paint_dabs(cx, rect, tip)).extent(PictureSize::Sample(ThumbSize::Small)).show(ui);
}

/// Paints three dabs of `tip` across `rect`, the middle one in the text color and the outer two in the muted one.
fn paint_dabs(cx: &ContentPainterCx<'_>, rect: egui::Rect, tip: TipAngle) {
    let style = cx.style_cx();
    let (dim, ink) = (style.color(style.tokens.color.text.muted), style.color(style.tokens.color.text.normal));
    let long = rect.height() / 2.0;
    let a = tip.degrees.clamp(-180.0, 180.0).to_radians();
    let u = egui::vec2(a.cos() as f32, -a.sin() as f32);
    let v = egui::vec2(-u.y, u.x);
    let short = long * (tip.roundness.clamp(0.0, 1.0) as f32).max(0.001);
    cx.with_draw(|draw| {
        for (i, color) in [dim, ink, dim].into_iter().enumerate() {
            let center = egui::pos2(rect.min.x + long + i as f32 * 2.5 * long, rect.center().y);
            let points = (0..32)
                .map(|k| {
                    let s = std::f32::consts::TAU * k as f32 / 32.0;
                    center + u * (long * s.cos()) + v * (short * s.sin())
                })
                .collect();
            draw.fill(&PaintShape::Polygon(points), color);
        }
    });
}

/// A toggleable pixel distance row (Edit selected paths / Close paths when ends are within):
/// checking enables the "Within:" slider and pixel field, unchecking sets the option to 0 while
/// remembering the last positive distance in a private companion field.
fn within_row(key: &'static str, check_label: &'static str, field_label: &'static str, default_px: f64) -> Param {
    let last_key = format!("__{key}Last");
    Param::custom(key, check_label, move |ui, fields, cx| {
        let current = fields.number(key).unwrap_or(default_px).clamp(0.0, 100.0);
        let checked_now = current > 0.0;
        // A 0 being typed in the pixel field leaves the row enabled until the typing ends.
        let typing_id = ui.scope_id().with((key, "typing"));
        let was_typing = ui.data(|data| data.get_temp::<bool>(typing_id)).unwrap_or(false);
        let enabled = checked_now || was_typing;
        let remembered = fields.number(&last_key).filter(|x| *x > 0.0 && *x <= 100.0).unwrap_or(default_px);
        let shown_px = if enabled { current } else { remembered };
        let mut set_value: Option<f64> = None;
        let mut set_last: Option<f64> = None;
        let mut typing = false;
        let mut slid_events = EditEvents::new();
        let mut typed_events = EditEvents::new();
        let shown = Stack::new().id_salt(key).fill_width().show(ui, |ui, _| {
            if let Some(checked) = Checkbox::new(Bind::given(checked_now)).label(check_label).id_salt("toggle").show(ui).value().copied()
                && checked != checked_now
            {
                if checked {
                    set_value = Some(remembered);
                } else {
                    set_last = Some(current);
                    set_value = Some(0.0);
                }
            }
            Row::new().enabled(enabled).show(ui, |ui, _| {
                Text::new(tl!("Within:")).shade(if enabled { Shade::Normal } else { Shade::Muted }).show(ui);
                let slid = Slider::new(Bind::given(shown_px), 1.0..=WITHIN_SLIDER_MAX).step(1.0).label(field_label).id_salt("slider").show(ui);
                if enabled {
                    if let Some(x) = slid.events.committed() {
                        let x = x.clamp(1.0, WITHIN_SLIDER_MAX);
                        set_value = Some(x);
                        set_last = Some(x);
                    } else if let Some(x) = slid.events.value() {
                        set_value = Some(x.clamp(1.0, WITHIN_SLIDER_MAX));
                    } else if let Some(x) = slid.events.landed() {
                        let x = x.clamp(0.0, 100.0);
                        set_value = Some(x);
                        if x > 0.0 {
                            set_last = Some(x);
                        }
                    }
                }
                slid_events.extend(slid.events);
                let typed = NumberField::new(field_label, Bind::given(Some(shown_px)))
                    .range(0.0..=100.0)
                    .step(1.0)
                    .unit_kind(UnitKind::Pixels)
                    .fixed_decimals(0)
                    .commit_decimals(0)
                    .id_salt("pixels")
                    .show(ui);
                cx.unparsed(typed.edit.unparsed);
                if enabled && let Some(Some(x)) = typed.edit.events.landed() {
                    let x = x.clamp(0.0, 100.0);
                    if x == 0.0 && checked_now {
                        set_last = Some(current);
                    }
                    set_value = Some(x);
                    if x > 0.0 {
                        set_last = Some(x);
                    }
                }
                typing = match typed.edit.events.last() {
                    Some(event) => matches!(event, EditEvent::Begin { .. } | EditEvent::Update { .. }),
                    None => was_typing && typed.caret.is_some(),
                };
                typed_events.extend(typed.edit.events);
            });
        });
        ui.data_mut(|data| data.insert_temp(typing_id, typing));
        cx.gesture(&slid_events);
        cx.gesture(&typed_events);
        if let Some(last) = set_last {
            fields.set(last_key.as_str(), FieldValue::Number(last));
        }
        if let Some(next) = set_value {
            fields.set(key, FieldValue::Number(next));
        }
        shown.output
    })
    .on_set(|fields: &mut DialogFields, field: &str, value: Value| {
        let v = number_in(field, &value, (0.0, 100.0))?;
        if v == 0.0
            && let Some(prev) = fields.number(field).filter(|x| *x > 0.0)
        {
            fields.set(format!("__{field}Last"), FieldValue::Number(prev));
        }
        fields.set(field, FieldValue::Number(v));
        if v > 0.0 {
            fields.set(format!("__{field}Last"), FieldValue::Number(v));
        }
        Ok(())
    })
    .full_width()
}

/// The values that `tool`'s tip row `key` (`angle`, `roundness` or `size`) takes, and those that its Variation takes.
fn tip_ranges(tool: &str, key: &str) -> ((f64, f64), (f64, f64)) {
    match key {
        "angle" => ((-180.0, 180.0), (0.0, 180.0)),
        // The flattest tip, in percent: the Blob Brush takes 0, the Eraser 1.
        "roundness" => ((if tool == "blobBrush" { 0.0 } else { 1.0 }, 100.0), (0.0, 100.0)),
        _ => ((0.1, 1000.0), (0.0, 1000.0)),
    }
}

/// Sets a tip value, its menu (`<key>Mode`) or its Variation (`<key>Variation`) from outside the row.
fn set_tip_value(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    if key.ends_with("Mode") {
        return set_choice(fields, key, &value, Variation::ALL.iter().map(|mode| mode.id()));
    }
    let of = key.strip_suffix("Variation");
    let (range, spread) = tip_ranges(fields.text("tool").unwrap_or_default(), of.unwrap_or(key));
    set_number_in(fields, key, &value, if of.is_some() { spread } else { range })
}

/// The rows of tool `tool`'s dialog: those of `present` (the option keys the tool reports), in the order the
/// dialog shows them.
fn params(tool: &str, present: &[&str]) -> Vec<Param> {
    let has = |key: &str| present.contains(&key);
    let check = |key: &'static str, label: &'static str| Param::new(key, label, ParamKind::bool(false));
    let mut rows = vec![];
    if has("fidelity") {
        let tool = tool.to_owned();
        rows.push(Param::section(tl!("Fidelity")));
        rows.push(Param::custom("fidelity", tl!("Fidelity:"), move |ui, fields, cx| fidelity_row(ui, fields, cx, &tool)));
        rows.push(
            Param::read_only_text(
                "fidelityNote",
                "",
                tl!("A lower value follows the stroke closely; a higher one gives fewer points and smoother curves."),
            )
            .full_width(),
        );
    }
    if has("smoothness") {
        // The Smooth tool's Smoothness: a slider from 0% to 100% with the field at its end, in whole percent.
        rows.push(
            Param::new("smoothness", tl!("Smoothness:"), ParamKind::range(0.0, 100.0, 50.0, SliderScale::Linear)).decimals(0).unit(UnitKind::Percent),
        );
    }
    if has("angleMode") {
        let varied = |key: &'static str, label: &'static str, unit, decimals| {
            variation_param(key, label, unit, decimals, tip_ranges(tool, key), &Variation::ALL, set_tip_value)
        };
        let ((least, _), _) = tip_ranges(tool, "roundness");
        rows.push(varied("angle", tl!("Angle:"), UnitKind::Degrees, 0));
        rows.push(varied("roundness", tl!("Roundness:"), UnitKind::Percent, 0));
        rows.push(Param::custom("tip", "", move |ui, fields, cx| tip_row(ui, fields, cx, least / 100.0)).full_width());
        rows.push(varied("size", tl!("Size:"), UnitKind::Points, 1));
    }
    let has_options = ["fill", "altSmooth", "keepSelected", "mergeOnlySelection", "editWithin", "closeWithin", "join", "livePreview", "liveFit"]
        .into_iter()
        .any(has);
    if has_options {
        rows.push(Param::section(tl!("Options")));
    }
    let fill_label = if tool == "paintbrush" { tl!("Fill new brush strokes") } else { tl!("Fill new strokes") };
    for (key, label) in [
        ("fill", fill_label),
        ("altSmooth", tl!("Alt key toggles to Smooth Tool")),
        ("keepSelected", tl!("Keep selected")),
        ("mergeOnlySelection", tl!("Merge only with selection")),
    ] {
        if has(key) {
            rows.push(check(key, label));
        }
    }
    if tool == "paintbrush" {
        rows.push(check(CLICK_DOT, tl!("Paintbrush Click Draws a Dot")).tooltip(click_dot_help()));
    }
    if has("editWithin") {
        rows.push(within_row("editWithin", tl!("Edit selected paths"), tl!("Edit selected paths within"), 12.0));
    }
    if has("closeWithin") {
        rows.push(within_row("closeWithin", tl!("Close paths when ends are within"), tl!("Close paths when ends are within"), 15.0));
    }
    for (key, label) in [("join", tl!("Join to Open Path Ends")), ("livePreview", tl!("Live preview")), ("liveFit", tl!("Live curve fitting"))] {
        if has(key) {
            rows.push(check(key, label));
        }
    }
    rows
}

/// Default fields for freehand tool `tool`, for the Reset footer button and Alt-Reset.
fn default_fields(tool: &str, present: &[&str], rows: &[Param]) -> DialogFields {
    let default_opts = vectorcraft_tools::create(tool).options();
    let mut values: Map<String, Value> = present.iter().filter_map(|key| Some((key.to_string(), default_opts.get(*key)?.clone()))).collect();
    values.insert("tool".into(), json!(tool));
    form::fields_of(rows, &values)
}

/// The options freehand tool `tool` reports, and their values with the preference its rows show.
fn saved(app: &VectorcraftApp, tool: &str) -> (Vec<&'static str>, Map<String, Value>) {
    let o = app.session.tool_options_of(tool);
    let present: Vec<&'static str> = KEYS.iter().copied().filter(|key| o.get(*key).is_some()).collect();
    let mut values: Map<String, Value> = present.iter().filter_map(|key| Some((key.to_string(), o.get(*key)?.clone()))).collect();
    values.insert("tool".into(), json!(tool));
    if let Some((field, on)) = tool_options::kept_value(app, tool) {
        values.insert(field.into(), json!(on));
    }
    (present, values)
}

/// The option rows of freehand tool `tool`, one of [`TOOLS`], with their current values.
pub(crate) fn rows(app: &VectorcraftApp, tool: &str) -> ToolRows {
    let (present, values) = saved(app, tool);
    let params = params(tool, &present);
    let fields = form::fields_of(&params, &values);
    ToolRows::new(params, fields, tool_options::set_options_and_kept)
}

/// Once a frame: runs the Reset button of an open freehand Tool Options dialog.
pub(super) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(dialogs) = app.dialogs() else { return };
    let id = dialog_id(KIND);
    dialogs.with(|host| {
        if host.get_mut_by_id::<HostedParamDialog>(id).and_then(HostedParamDialog::take_action).as_deref() == Some(RESET_ACTION) {
            let _ = host.reset_by_id(ctx, id);
        }
    });
}

/// Open the options of freehand tool `tool` with their current values.
pub fn open(app: &mut VectorcraftApp, tool: &str) -> Result<Value, String> {
    if !TOOLS.contains(&tool) {
        return Err(format!("`{tool}` isn't a freehand tool"));
    }
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let (dialog, ok) = dialog(app, &ctx, tool);
    open_held(app, dialog, ok).ok_or_else(|| "no window".to_string())?;
    Ok(json!({ "dialog": KIND }))
}

/// The options of freehand tool `tool`, one of [`TOOLS`], with their current values, and what OK runs.
pub(crate) fn dialog(app: &VectorcraftApp, ctx: &egui::Context, tool: &str) -> (HostedParamDialog, HeldOk<ParamResult>) {
    let (present, mut values) = saved(app, tool);
    let switch = KeptSwitch::of(app, tool);
    if let Some(switch) = &switch {
        switch.start(&mut values);
    }
    let rows = params(tool, &present);
    let fields = form::fields_of(&rows, &values);
    let defaults = default_fields(tool, &present, &rows);
    let dialog = {
        let (tool, present, switch) = (tool.to_owned(), present.clone(), switch.clone());
        HostedParamDialog::new(ctx, KIND, fields.clone(), move |fields| {
            // Reset gives the tool's options their defaults, and the preference's switch its current value.
            let mut back = defaults.clone();
            let current = switch.as_ref().map(|switch| switch.follow(fields)).unwrap_or_default();
            for (key, value) in current.iter() {
                back.set(key, value.clone());
            }
            let reset = FooterButton::new(tl!("Reset"), DialogRole::Other).stays_open(true);
            ParamDialog::new(KIND, tool_options::title(&tool), params(&tool, &present))
                .values(Bind::bound(fields))
                .reset_to(back)
                .extra_buttons(vec![(RESET_ACTION.to_owned(), reset)])
        })
    };
    let tool = tool.to_owned();
    let options = move |tool: &str, fields: &DialogFields| -> Map<String, Value> {
        form::json_of(&params(tool, &present), fields).into_iter().filter(|(key, _)| present.contains(&key.as_str())).collect()
    };
    let opened = options(&tool, &fields);
    let ok = move |app: &mut VectorcraftApp, result: &ParamResult| {
        tool_options::set_changed_options(app, &tool, &opened, options(&tool, &result.fields))?;
        switch.as_ref().map_or(Ok(()), |switch| switch.store(app, &result.fields))
    };
    (dialog, Box::new(ok))
}

#[cfg(test)]
mod tests;
