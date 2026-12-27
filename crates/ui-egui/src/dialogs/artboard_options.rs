//! Artboard Options (double-click with the Artboard tool, double-click the tool, or the Artboards
//! panel's options icon or menu): the artboard's fields, sizes parsed with units, its position
//! from a reference point, its background color (`color`: a color as the paint commands take
//! it, or null for none), its guide label (`guideLabel`: the color its own guides are drawn in, a
//! layer color's name or `#rrggbb`, or null for none), Show Center Mark and Show Cross Hairs (`showCenterMark`,
//! `showCrossHairs`), the display marks the canvas draws on the artboard
//! (https://helpx.adobe.com/illustrator/desktop/create-manage-artboards/organize-manage-artboards/modify-display-settings-of-artboards.html),
//! and its video display options, Show Video Safe Areas and Video Ruler Pixel Aspect Ratio
//! (`showVideoSafeAreas`, `videoRulerPixelAspectRatio`)
//! (https://helpx.adobe.com/illustrator/desktop/create-manage-artboards/organize-manage-artboards/set-video-display-options-for-artboards.html).
//! Under Global, Fade Region Outside Artboard and Update While Dragging set the application
//! preferences `fadeRegionOutsideArtboard` and `artboardUpdateWhileDragging` for every document
//! (https://web.archive.org/web/20210601162814/https://helpx.adobe.com/pdf/illustrator_reference.pdf, Artboard options).
//! Convert to Artboards Offset below them, VectorCraft's own setting, is the preference `convertToArtboardsOffset`: how
//! much Convert to Artboards grows or shrinks the artboards it makes.
//! Sizing choices also go to the other selected artboards; fitting changes only the active
//! artboard around stationary artwork.
//!
//! The marks and the Global settings are also in the Properties panel while the Artboard tool is in use
//! ([`properties_marks`], [`properties_globals`]), drawn by the same rows.
//!
//! The dialog lives on the window's dialog host. OK files the value as a held answer; [`pump`] runs
//! the artboard command and answers it, so a refused command keeps the dialog open with the reason.

use std::cell::Cell;
use std::collections::BTreeSet;

use craft::behavior::Mixed;
use craft::color_ui::ui::{ChosenColor, ColorChoice, NamedColor};
use craft::theme::Srgba;
use craft::theme::variant::Tone;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Gap, Politeness, Props as _, Show as _, ShowContainer as _, Sizing, announce};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, DrawnColors, FieldRefusal, HeldAnswer, HeldOk, StackDialog, dialog_id};
use craft::ui::display::Text;
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout_components::Stack;
use craft::ui::patterns::form_dialogs::HostRequests; // PLAN: assumed re-export of the host requests the form output carries
use craft::ui::patterns::form_dialogs::{FormCx, FormDialog, ResetFooter, ResetPick};
use craft::ui::pickers::{Anchor9, ReferencePoint, ReferencePointLook};
use craft::ui::runtime::env::{Label, LengthUnits};
use craft::ui::runtime::overlay::CloseReason;
use craft::ui::runtime::requests::ColorRequest;
use craft::ui::text::{NumberField, TextField};
use craft_geom::{Point, Rect};
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_color::Color;
use vectorcraft_doc::{Artboard, ColorMode, LAYER_COLORS, LayerColor, VIDEO_PIXEL_ASPECT_RANGE};
use vectorcraft_engine::cmd::color_value;
use vectorcraft_engine::cmd::newdoc::DocSettings;
use vectorcraft_engine::{CONVERT_TO_ARTBOARDS_OFFSET_RANGE, Prefs};

use crate::VectorcraftApp;
use crate::panels::artboards::{self, FILLS, fill_colors_for_mode};
use crate::panels::color::gamut_of;
// PLAN: op.A10 must derive `Debug, PartialEq` on `ArtboardSizeChoice` (the value is compared by the form).
use crate::panels::properties::{ArtboardSizeChoice, artboard_presets, artboard_size_controls};
use crate::panels::transform::artboard_rect;

/// The field of the guide label, as `artboard.setProps` and `artboard.new` take it: a layer
/// color's name, `#rrggbb`, or null for none.
pub(super) const GUIDE_LABEL: &str = "guideLabel";
/// The key of the Background Color row's custom-color request.
pub(super) const BACKGROUND: &str = "background";
/// The preference and field of Fade Region Outside Artboard: while the Artboard tool is active,
/// the canvas draws everything outside the artboards darker.
const FADE: &str = "fadeRegionOutsideArtboard";
/// The preference and field of Update While Dragging: the area outside the artboards stays darker
/// while the Artboard tool moves or resizes an artboard.
const UPDATE_WHILE_DRAGGING: &str = "artboardUpdateWhileDragging";
/// The preference and field of Convert to Artboards Offset, in points: how much Convert to Artboards moves each edge of
/// an artboard out from the object's bounds, or in when it is negative.
const CONVERT_OFFSET: &str = "convertToArtboardsOffset";
/// The field of the Video Ruler Pixel Aspect Ratio, as `artboard.setProps` takes it.
const PIXEL_ASPECT: &str = "videoRulerPixelAspectRatio";

/// The dialog kind of Artboard Options, the value of the `dialog` key of the reply to opening it.
pub const KIND: &str = "artboardOptions";

/// What the dialog edits: the artboard's fields, the draft of the size choice and the reference point
/// the last Width or Height change used. It is also the dialog's answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArtboardOptionsValue {
    /// Whether this is the dialog of a new artboard (`ui.newArtboard`).
    new: bool,
    /// The artboard being edited.
    index: usize,
    name: String,
    /// The artboard's top-left corner and size, in document points.
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    /// The background color as the paint commands take it; null for none.
    color: Value,
    /// The last custom background color the dialog knows, for the list's Custom row.
    custom_background: Option<Srgba>,
    /// The guide label's text (a layer color's name or `#rrggbb`); `None` for none.
    guide_label: Option<String>,
    /// The last custom guide color the dialog knows, for the list's Custom row.
    custom_guide: Option<Srgba>,
    show_center_mark: bool,
    show_cross_hairs: bool,
    show_video_safe_areas: bool,
    pixel_aspect: f64,
    fade: bool,
    update_while_dragging: bool,
    /// The Convert to Artboards Offset, in points.
    convert_offset: f64,
    /// The preferences of the settings under Global that were set in the form, to another value or to the same one.
    edited_globals: BTreeSet<&'static str>,
    /// The reference point, an index into the nine points row by row.
    reference: usize,
    /// The column and row of the reference point of the last Width or Height change, which the other
    /// selected artboards resize about.
    ref_x: usize,
    ref_y: usize,
    /// A Fit was chosen: OK then moves and scales no art.
    fit: bool,
    /// The preset or orientation chosen, which applies to each selected artboard in its own orientation.
    size_choice: Option<ArtboardSizeChoice>,
}

impl ArtboardOptionsValue {
    /// Where the fields put the artboard.
    fn placed(&self) -> Rect {
        Rect::new(self.x, self.y, self.x + self.width, self.y + self.height)
    }

    /// Stores document-coordinate draft bounds, retaining an editable minimum for zero-area art.
    fn set_rect(&mut self, r: Rect) {
        (self.x, self.y, self.width, self.height) = (r.x0, r.y0, r.width().max(1.0), r.height().max(1.0));
    }

    /// Remembers the artboard's own custom colors for the lists' Custom rows: a background that is no
    /// entry of `fills` and a guide label that is a `#rrggbb` color.
    fn seed_customs(&mut self, fills: &[Option<Color>; 3], profiles: &vectorcraft_color::cms::Cms) {
        self.custom_background = color_value(&self.color).filter(|_| fill_index(fills, &self.color).is_none()).map(|c| swatch(&c, profiles));
        self.custom_guide = match self.guide_label.as_deref().and_then(LayerColor::from_label_text) {
            Some(LayerColor::Custom(rgb)) => Some(srgba(rgb)),
            _ => None,
        };
    }

    /// The parameters of `artboard.setProps` (and the fields of `artboard.new`) for the fields.
    fn params(&self) -> Value {
        json!({
            "index": self.index, "name": self.name, "x": self.x, "y": self.y, "width": self.width, "height": self.height,
            "color": self.color, GUIDE_LABEL: self.guide_label,
            "showCenterMark": self.show_center_mark, "showCrossHairs": self.show_cross_hairs,
            "showVideoSafeAreas": self.show_video_safe_areas, PIXEL_ASPECT: self.pixel_aspect,
        })
    }

    /// Takes the settings under Global that were not set in the form from the preferences.
    fn seed_globals(&mut self, prefs: &Prefs) {
        if !self.edited_globals.contains(FADE) {
            self.fade = prefs.fade_region_outside_artboard;
        }
        if !self.edited_globals.contains(UPDATE_WHILE_DRAGGING) {
            self.update_while_dragging = prefs.artboard_update_while_dragging;
        }
        if !self.edited_globals.contains(CONVERT_OFFSET) {
            self.convert_offset = prefs.convert_to_artboards_offset;
        }
    }

    /// The settings under Global: each one's preference and value.
    fn globals(&self) -> [(&'static str, Value); 3] {
        [(FADE, json!(self.fade)), (UPDATE_WHILE_DRAGGING, json!(self.update_while_dragging)), (CONVERT_OFFSET, json!(self.convert_offset))]
    }

    /// What the marks' rows show in the dialog.
    fn marks(&self) -> Marks {
        Marks::of(self.show_center_mark, self.show_cross_hairs, self.show_video_safe_areas, self.pixel_aspect)
    }

    /// Takes what was changed in the marks' rows.
    fn set_marks(&mut self, edit: MarkEdit) {
        match edit {
            MarkEdit::CenterMark(on) => self.show_center_mark = on,
            MarkEdit::CrossHairs(on) => self.show_cross_hairs = on,
            MarkEdit::VideoSafeAreas(on) => self.show_video_safe_areas = on,
            MarkEdit::PixelAspect(ratio) => self.pixel_aspect = ratio,
        }
    }
}

/// What the marks' rows show: a value of its own for each setting that is the same on every artboard shown.
#[derive(Clone, Copy, PartialEq)]
struct Marks {
    center_mark: Mixed<bool>,
    cross_hairs: Mixed<bool>,
    video_safe_areas: Mixed<bool>,
    pixel_aspect: Mixed<Option<f64>>,
}

impl Marks {
    fn of(center_mark: bool, cross_hairs: bool, video_safe_areas: bool, pixel_aspect: f64) -> Self {
        Marks {
            center_mark: Mixed::Same(center_mark),
            cross_hairs: Mixed::Same(cross_hairs),
            video_safe_areas: Mixed::Same(video_safe_areas),
            pixel_aspect: Mixed::Same(Some(pixel_aspect)),
        }
    }

    /// Both together: a setting that differs is mixed.
    fn with(self, other: Self) -> Self {
        fn both<T: PartialEq>(a: Mixed<T>, b: Mixed<T>) -> Mixed<T> {
            if a == b { a } else { Mixed::Mixed }
        }
        Marks {
            center_mark: both(self.center_mark, other.center_mark),
            cross_hairs: both(self.cross_hairs, other.cross_hairs),
            video_safe_areas: both(self.video_safe_areas, other.video_safe_areas),
            pixel_aspect: both(self.pixel_aspect, other.pixel_aspect),
        }
    }
}

/// A change made in the marks' rows.
#[derive(Clone, Copy)]
enum MarkEdit {
    CenterMark(bool),
    CrossHairs(bool),
    VideoSafeAreas(bool),
    PixelAspect(f64),
}

impl MarkEdit {
    /// The field of `artboard.setProps` that makes the change.
    fn field(self) -> (String, Value) {
        match self {
            MarkEdit::CenterMark(on) => ("showCenterMark".to_owned(), json!(on)),
            MarkEdit::CrossHairs(on) => ("showCrossHairs".to_owned(), json!(on)),
            MarkEdit::VideoSafeAreas(on) => ("showVideoSafeAreas".to_owned(), json!(on)),
            MarkEdit::PixelAspect(ratio) => (PIXEL_ASPECT.to_owned(), json!(ratio)),
        }
    }
}

/// What the dialog shows but does not edit.
struct Setup {
    display_context: super::color_context::ColorContext,
    /// The owning document's profiles, retained for delayed picker answers and Custom selections.
    color_context: super::color_context::ColorContext,
    /// The lengths the fields keep and show.
    lengths: LengthUnits,
    /// The ruler origin X and Y count from.
    origin: Point,
    /// The size presets of the Preset menu.
    presets: Vec<(&'static str, Vec<DocSettings>)>,
    /// The background colors [`FILLS`] stand for, in the document's color mode.
    fills: [Option<Color>; 3],
    /// The nearest printable color for Background Color swatches while the owning document is in CMYK.
    drawn: Option<DrawnColors>,
    /// The bounds Fit to Artwork Bounds and Fit to Selected Art fit to; `None` without art or selection.
    fit_bounds: [Option<Rect>; 2],
}

#[derive(Clone, Copy)]
struct Target {
    document: u64,
    reverts: u64,
    /// The current artboard's ID, or no ID while creating a new artboard.
    artboard: Option<u32>,
}

/// Artboard Options on the dialog host: the artboard's value, the held OK and the color requests.
pub struct ArtboardOptionsDialog {
    id: DialogId,
    target: Target,
    value: ArtboardOptionsValue,
    setup: Setup,
    held: HeldAnswer<ArtboardOptionsValue>,
    pub(super) requests: HostRequests,
}

impl ArtboardOptionsDialog {
    fn new(target: Target, value: ArtboardOptionsValue, setup: Setup) -> Self {
        ArtboardOptionsDialog { id: dialog_id(KIND), target, value, setup, held: HeldAnswer::new(), requests: HostRequests::new() }
    }

    pub(super) fn owner(&self) -> (DialogId, u64) {
        (self.id, self.target.document)
    }
}

impl StackDialog for ArtboardOptionsDialog {
    type Result = ArtboardOptionsValue;

    fn id(&self) -> DialogId {
        self.id
    }

    fn key(&self) -> Option<&str> {
        Some(KIND)
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<ArtboardOptionsValue>> {
        let finish = self.held.is_accepted();
        let footer = ResetFooter::new(ui, None, true);
        let refusal = self.held.refusal().map(|(reason, at)| (reason.as_str().to_string(), at.clone()));
        let setup = &self.setup;
        let latest = Cell::new(None);
        let shown = FormDialog::new(tl!("Artboard Options"), Bind::bound(&mut self.value))
            .accept_stays_open(true)
            .ok_enabled(!self.held.is_waiting())
            .show(ui, |ui, cx, v| {
                // A measuring run closes nothing: the real run of the pass makes the close.
                if finish && !craft::ui::runtime::measure::active(ui.ctx()) {
                    cx.request_close_as(CloseReason::Activated);
                }
                body(ui, cx, v, setup);
                if !std::sync::Arc::ptr_eq(&setup.display_context.profiles, &setup.color_context.profiles) {
                    Text::new(tl!("The color settings changed. Reopen this dialog to continue.")).tone(Tone::Bad).show(ui);
                }
                if let Some((reason, at)) = refusal.as_ref().filter(|(_, at)| at == v) {
                    let _ = at;
                    Text::new(reason.clone()).tone(Tone::Bad).show(ui);
                }
                latest.set(Some(v.clone()));
                true
            });
        self.requests.extend(shown.requests);
        if matches!(footer.pick(shown.picked), Some(ResetPick::Accept))
            && let Some(value) = latest.take()
        {
            self.held.file(value);
        }
        if self.held.refusal().is_some_and(|(_, at)| *at != self.value) {
            self.held.clear_refusal();
        }
        match shown.closed {
            Some(CloseReason::Activated) if finish => Some(self.held.finish().map_or(DialogResult::Cancel, DialogResult::Ok)),
            Some(_) => Some(DialogResult::Cancel),
            None => None,
        }
    }

    /// Files the value as OK does; once [`pump`] has run the command and the app accepted it, answers it.
    fn confirm(&mut self, _: &egui::Context) -> Option<ArtboardOptionsValue> {
        if self.held.is_accepted() {
            return self.held.finish();
        }
        if !self.held.is_waiting() {
            self.held.file(self.value.clone());
        }
        None
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.held.state()
    }

    fn take_color_request(&mut self) -> Option<ColorRequest> {
        let mut request = self.requests.take_color()?;
        if request.key == BACKGROUND {
            if !std::sync::Arc::ptr_eq(&self.setup.display_context.profiles, &self.setup.color_context.profiles) {
                return None;
            }
            let profiles = &self.setup.color_context.profiles;
            let value = &self.value;
            request.color = value
                .custom_background
                .filter(|&pick| fill_index(&self.setup.fills, &value.color).is_some() || custom_background_json(pick, profiles) == value.color)
                .or_else(|| color_value(&value.color).map(|color| swatch(&color, profiles)))
                .or(request.color);
        }
        Some(request)
    }

    /// A custom color is RGB, and becomes the row's choice.
    fn answer_color(&mut self, key: &str, color: Srgba) {
        let v = &mut self.value;
        match key {
            BACKGROUND => {
                v.custom_background = Some(color);
                v.color = custom_background_json(color, &self.setup.color_context.profiles);
            }
            GUIDE_LABEL => {
                v.custom_guide = Some(color);
                v.guide_label = Some(LayerColor::Custom(rgb8(color)).label_text());
            }
            _ => {}
        }
    }

    fn json_fields(&self) -> Option<Value> {
        let v = &self.value;
        let mut fields = v.params();
        for (key, value) in v.globals().into_iter().chain([("new", json!(v.new))]) {
            fields[key] = value;
        }
        Some(fields)
    }

    /// Puts the whole value back when a field is refused, so no setting under Global counts as set in the form.
    fn set_json_fields(&mut self, ctx: &egui::Context, fields: &[(String, Value)]) -> Result<(), String> {
        let before = self.value.clone();
        for (field, value) in fields {
            if let Err(reason) = self.set_json_field(ctx, field, value.clone()) {
                self.value = before;
                return Err(reason);
            }
        }
        Ok(())
    }

    fn set_json_field(&mut self, _: &egui::Context, field: &str, value: Value) -> Result<(), String> {
        let rejects = || FieldRefusal::Rejects(&value).message(field);
        let number = || value.as_f64().filter(|n| n.is_finite()).ok_or_else(rejects);
        let on = || value.as_bool().ok_or_else(rejects);
        let v = &mut self.value;
        match field {
            "name" => v.name = value.as_str().ok_or_else(rejects)?.to_string(),
            "x" => v.x = number()?,
            "y" => v.y = number()?,
            "width" => v.width = number()?,
            "height" => v.height = number()?,
            "color" => {
                if !value.is_null() && color_value(&value).is_none() {
                    return Err(rejects());
                }
                v.color = value.clone();
            }
            GUIDE_LABEL => v.guide_label = if value.is_null() { None } else { Some(value.as_str().ok_or_else(rejects)?.to_string()) },
            "showCenterMark" => v.show_center_mark = on()?,
            "showCrossHairs" => v.show_cross_hairs = on()?,
            "showVideoSafeAreas" => v.show_video_safe_areas = on()?,
            PIXEL_ASPECT => {
                let n = number()?;
                if !VIDEO_PIXEL_ASPECT_RANGE.contains(&n) {
                    return Err(rejects());
                }
                v.pixel_aspect = n;
            }
            FADE => {
                v.fade = on()?;
                v.edited_globals.insert(FADE);
            }
            UPDATE_WHILE_DRAGGING => {
                v.update_while_dragging = on()?;
                v.edited_globals.insert(UPDATE_WHILE_DRAGGING);
            }
            CONVERT_OFFSET => {
                let (n, (least, most)) = (number()?, CONVERT_TO_ARTBOARDS_OFFSET_RANGE);
                if !(least..=most).contains(&n) {
                    return Err(rejects());
                }
                v.convert_offset = n;
                v.edited_globals.insert(CONVERT_OFFSET);
            }
            _ => return Err(FieldRefusal::Unknown.message(field)),
        }
        Ok(())
    }
}

/// The index into `fills` of the entry that is the background `color` (null for none).
fn fill_index(fills: &[Option<Color>; 3], color: &Value) -> Option<usize> {
    fills.iter().position(|fill| fill_json(fill) == *color)
}

/// A background color as the fields keep it.
fn fill_json(fill: &Option<Color>) -> Value {
    fill.as_ref().map_or(Value::Null, crate::panels::color_json)
}

/// The Srgba of an 8-bit color.
fn srgba([r, g, b]: [u8; 3]) -> Srgba {
    Srgba::rgb(f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0)
}

/// The 8-bit color nearest `c`.
fn rgb8(c: Srgba) -> [u8; 3] {
    [c.r, c.g, c.b].map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// The swatch a color shows through the owning document's profiles.
fn swatch(c: &Color, profiles: &vectorcraft_color::cms::Cms) -> Srgba {
    let [r, g, b] = profiles.display_rgb(c);
    srgba(rgb8(Srgba::rgb(r, g, b)))
}

/// The Background Color swatches' printable mapping, bound to the dialog's document.
fn background_drawn(cmyk: bool, context: &super::color_context::ColorContext) -> Option<DrawnColors> {
    if !cmyk {
        return None;
    }
    let gamut = gamut_of(context.profiles.clone());
    Some(std::sync::Arc::new(move |shown| gamut.nearest(shown).unwrap_or(shown)))
}

/// A picked custom color as the background field keeps it: the RGB color that shows as the picked display sRGB in the
/// owning document's RGB space.
fn custom_background_json(c: Srgba, profiles: &vectorcraft_color::cms::Cms) -> Value {
    crate::panels::color_json(&crate::screen_color::sampled(profiles, [c.r, c.g, c.b]))
}

/// The nine points are row-major from the top left, as `Anchor9::ALL` and the reference index are.
fn anchor(index: usize) -> Anchor9 {
    Anchor9::ALL.get(index).copied().unwrap_or(Anchor9::Centre)
}

/// The reference index of `anchor`.
fn reference_of(anchor: Anchor9) -> usize {
    let (column, row) = anchor.cell();
    row * 3 + column
}

/// A length row: the value in the unit shown; `Some` with the typed length when it was edited.
fn length_row(ui: &mut Ui, label: impl Into<Label>, salt: &str, value: f64, lengths: LengthUnits) -> Option<f64> {
    length_row_in(ui, label, salt, value, lengths, None)
}

/// A [`length_row`] whose value stays in `range`, in points, when it has one. A length typed and not yet entered is
/// dropped when `lengths` changes, so it is never read in another unit.
fn length_row_in(
    ui: &mut Ui,
    label: impl Into<Label>,
    salt: &str,
    value: f64,
    lengths: LengthUnits,
    range: Option<std::ops::RangeInclusive<f64>>,
) -> Option<f64> {
    let label = label.into();
    let mut typed = None;
    Field::new(label.clone()).id_salt(salt).show(ui, |ui, _| {
        let units = (lengths.shown, lengths.bare, lengths.pixels_per_inch.to_bits());
        let mut field =
            NumberField::length(label.clone(), Bind::given(Some(value)), lengths).id_salt(salt).sizing(Sizing::Content).edit_target(units);
        if let Some(range) = range.clone() {
            field = field.range(range);
        }
        typed = field.show(ui).edit.events.committed().copied().flatten();
    });
    typed
}

/// A check box row → whether it was clicked.
fn check(ui: &mut Ui, label: impl Into<Label>, salt: &str, on: &mut bool) -> bool {
    let now = Checkbox::new(Bind::given(*on)).label(label).id_salt(salt).show(ui).value().copied();
    *on = now.unwrap_or(*on);
    now.is_some()
}

/// The colors a [`color_row`] lists: the named entries, the custom color, and the color each swatch
/// draws in place of its own while the row keeps its own colors.
struct ColorList<'n> {
    named: &'n [NamedColor],
    custom: Option<Srgba>,
    drawn: Option<&'n DrawnColors>,
    enabled: bool,
}

/// A color list row: the entries of `list`; returns the row chosen this pass. "Select Custom
/// Color…" files a request under `key` for the app's color picker.
fn color_row(
    ui: &mut Ui,
    cx: &mut FormCx<'_, '_>,
    label: impl Into<Label>,
    key: &'static str,
    chosen: &ChosenColor,
    list: ColorList<'_>,
) -> Option<ChosenColor> {
    let label = label.into();
    let mut picked = None;
    Field::new(label.clone()).id_salt(key).show(ui, |ui, _| {
        let mut choice = ColorChoice::new(label.clone(), chosen).named(list.named.iter().cloned()).custom(list.custom).enabled(list.enabled);
        if let Some(drawn) = list.drawn {
            choice = choice.drawn(|shown| drawn(shown));
        }
        let out = choice.show(ui);
        picked = out.chosen;
        if let Some(mut request) = out.pick_color {
            request.key = key.into();
            cx.requests().request_color(request);
        }
    });
    picked
}

/// The form: Name, Width and Height, the reference point with X and Y, Background Color, Guide Label,
/// the marks, the Video Ruler Pixel Aspect Ratio and, under Global, the three preferences. The reference
/// point is the one the Transform panel shares (#1876); X and Y are where it lies on the rulers, counted
/// from the ruler origin (#1212), and a new Width or Height keeps it where it was.
///
/// The groups are a section gap apart: the preset, the size and position, the colors, the marks and Global.
fn body(ui: &mut Ui, cx: &mut FormCx<'_, '_>, v: &mut ArtboardOptionsValue, s: &Setup) {
    Stack::new().gap(Gap::Section).fill_width().show(ui, |ui, _| {
        let (was, w0, h0) = (v.placed(), v.width, v.height);
        let (choice, fit) = artboard_size_controls(ui, &s.presets, w0, h0, s.fit_bounds.map(|b| b.is_some()));
        let picked = choice.is_some();
        if let Some(choice) = choice {
            if let Some((w, h)) = choice.size_for(w0, h0) {
                v.set_rect(artboard_rect(was, v.reference, None, None, Some(w), Some(h), false));
            }
            v.size_choice = Some(choice);
            (v.ref_x, v.ref_y, v.fit) = (v.reference % 3, v.reference / 3, false);
        }
        Stack::new().fill_width().show(ui, |ui, _| place_rows(ui, v, s, (was, w0, h0), picked, fit));
        Stack::new().fill_width().show(ui, |ui, _| {
            background_row(ui, cx, v, s);
            guide_label_row(ui, cx, v);
        });
        Stack::new().fill_width().show(ui, |ui, _| {
            for edit in mark_rows(ui, v.marks(), None) {
                v.set_marks(edit);
            }
        });
        Stack::new().fill_width().show(ui, |ui, _| {
            Text::new(tl!("Global")).show(ui);
            global_rows(ui, v, s.lengths);
        });
    });
}

/// Name, Width and Height, the reference point with X and Y, and a Fit chosen from the Preset menu. `was`, `w0` and
/// `h0` are the artboard's rectangle, width and height before this pass's edits; `picked` is whether a size was chosen
/// this pass.
fn place_rows(ui: &mut Ui, v: &mut ArtboardOptionsValue, s: &Setup, (was, w0, h0): (Rect, f64, f64), picked: bool, fit: Option<bool>) {
    let lengths = s.lengths;
    let mut refi = v.reference;
    let name = Label::from(tl!("Name:"));
    Field::new(name.clone()).id_salt("name").show(ui, |ui, _| {
        TextField::new(name.clone(), Bind::bound(&mut v.name)).show(ui);
    });
    if let Some(w) = length_row(ui, tl!("Width:"), "width", v.width, lengths) {
        v.width = w;
    }
    if let Some(h) = length_row(ui, tl!("Height:"), "height", v.height, lengths) {
        v.height = h;
    }
    let (w, h) = (v.width, v.height);
    if !picked && (w != w0 || h != h0) {
        v.size_choice = None;
    }
    // Only the side that changed moves, so an untouched coordinate stays exactly as it was.
    let n = artboard_rect(was, refi, None, None, Some(w), Some(h), false);
    if w != w0 {
        (v.x, v.ref_x) = (n.x0, refi % 3);
    }
    if h != h0 {
        (v.y, v.ref_y) = (n.y0, refi / 3);
    }
    let reference = Label::from(tl!("Reference Point:"));
    Field::new(reference.clone()).id_salt("reference").show(ui, |ui, _| {
        let pick = ReferencePoint::new(reference.clone(), Bind::given(Some(anchor(refi)))).look(ReferencePointLook::Squares).show(ui);
        if let Some(a) = pick.value().copied().flatten() {
            refi = reference_of(a);
        }
    });
    v.reference = refi;
    let (r, at) = (v.placed(), craft_geom::reference_point(v.placed(), refi));
    if let Some(typed) = length_row(ui, tl!("X:"), "x", at.x - s.origin.x, lengths) {
        v.x = artboard_rect(r, refi, Some(typed + s.origin.x), None, None, None, false).x0;
    }
    if let Some(typed) = length_row(ui, tl!("Y:"), "y", at.y - s.origin.y, lengths) {
        v.y = artboard_rect(r, refi, None, Some(typed + s.origin.y), None, None, false).y0;
    }
    // Apply a Fit after the ordinary size and reference-point rows: they must not replace the chosen
    // artwork's position with one derived from the previous artboard rectangle.
    if let Some(selection) = fit
        && let Some(bounds) = s.fit_bounds[usize::from(selection)]
    {
        v.set_rect(bounds);
        (v.fit, v.size_choice) = (true, None);
    }
}

/// The Global checkboxes and the Convert to Artboards Offset, shown in `lengths`.
fn global_rows(ui: &mut Ui, v: &mut ArtboardOptionsValue, lengths: LengthUnits) {
    if check(ui, tl!("Fade Region Outside Artboard"), FADE, &mut v.fade) {
        v.edited_globals.insert(FADE);
    }
    if check(ui, tl!("Update While Dragging"), UPDATE_WHILE_DRAGGING, &mut v.update_while_dragging) {
        v.edited_globals.insert(UPDATE_WHILE_DRAGGING);
    }
    let (least, most) = CONVERT_TO_ARTBOARDS_OFFSET_RANGE;
    if let Some(offset) = length_row_in(ui, tl!("Convert to Artboards Offset:"), CONVERT_OFFSET, v.convert_offset, lengths, Some(least..=most)) {
        v.convert_offset = offset;
        v.edited_globals.insert(CONVERT_OFFSET);
    }
}

/// The marks and the Video Ruler Pixel Aspect Ratio showing `shown` → the changes made in them (a ratio can be entered
/// by the click that changes a mark). A ratio typed and not yet entered is dropped when `target`, what the rows edit,
/// changes.
fn mark_rows(ui: &mut Ui, shown: Marks, target: Option<egui::IdSalt>) -> Vec<MarkEdit> {
    let mut edits = Vec::new();
    // A click on a mixed or unchecked box turns it on; on a checked box, off.
    let mut mark = |ui: &mut Ui, label: &'static str, key: &str, on: Mixed<bool>, edit: fn(bool) -> MarkEdit| {
        edits.extend(Checkbox::new(Bind::given(on)).label(label).id_salt(key).show(ui).value().copied().map(edit));
    };
    mark(ui, tl!("Show Center Mark"), "showCenterMark", shown.center_mark, MarkEdit::CenterMark);
    mark(ui, tl!("Show Cross Hairs"), "showCrossHairs", shown.cross_hairs, MarkEdit::CrossHairs);
    mark(ui, tl!("Show Video Safe Areas"), "showVideoSafeAreas", shown.video_safe_areas, MarkEdit::VideoSafeAreas);
    let ratio = Label::from(tl!("Video Ruler Pixel Aspect Ratio:"));
    Field::new(ratio.clone()).id_salt(PIXEL_ASPECT).show(ui, |ui, _| {
        let mut field =
            NumberField::new(ratio.clone(), Bind::given(shown.pixel_aspect)).range(VIDEO_PIXEL_ASPECT_RANGE).fixed_decimals(4).id_salt(PIXEL_ASPECT);
        if let Some(target) = target {
            field = field.edit_target(target);
        }
        edits.extend(field.show(ui).edit.events.committed().copied().flatten().map(MarkEdit::PixelAspect));
    });
    edits
}

/// Background Color: None, White and Black (in the document's color mode), Custom and Select Custom Color….
/// Over a CMYK document the swatches draw the nearest color it prints.
fn background_row(ui: &mut Ui, cx: &mut FormCx<'_, '_>, v: &mut ArtboardOptionsValue, s: &Setup) {
    let profiles = &s.display_context.profiles;
    let opening_profiles = &s.color_context.profiles;
    let show_pick = |c: Srgba| {
        if std::sync::Arc::ptr_eq(profiles, opening_profiles) {
            c
        } else {
            swatch(&crate::screen_color::sampled(opening_profiles, [c.r, c.g, c.b]), profiles)
        }
    };
    let named: Vec<NamedColor> = FILLS
        .iter()
        .zip(&s.fills)
        .enumerate()
        .map(|(k, (name, fill))| NamedColor::new(k.to_string(), tl!(*name), fill.as_ref().map(|c| swatch(c, profiles))))
        .collect();
    // When the draft is Custom, show its own color. A named draft offers the remembered pick.
    let (chosen, custom) = match fill_index(&s.fills, &v.color) {
        Some(k) => (ChosenColor::Named(k.to_string()), v.custom_background.map(show_pick)),
        None => {
            let custom = v
                .custom_background
                .filter(|&c| custom_background_json(c, opening_profiles) == v.color)
                .map(show_pick)
                .or_else(|| color_value(&v.color).map(|c| swatch(&c, profiles)));
            (ChosenColor::Custom, custom)
        }
    };
    let list = ColorList { named: &named, custom, drawn: s.drawn.as_ref(), enabled: std::sync::Arc::ptr_eq(profiles, opening_profiles) };
    match color_row(ui, cx, tl!("Background Color:"), BACKGROUND, &chosen, list) {
        Some(ChosenColor::Named(id)) => {
            if let Some(fill) = id.parse::<usize>().ok().and_then(|k| s.fills.get(k)) {
                v.color = fill_json(fill);
            }
        }
        Some(ChosenColor::Custom) if matches!(chosen, ChosenColor::Named(_)) => {
            if let Some(c) = v.custom_background {
                v.color = custom_background_json(c, opening_profiles);
            }
        }
        _ => {}
    }
}

/// Guide Label: None, the layer colors, Custom and Select Custom Color….
fn guide_label_row(ui: &mut Ui, cx: &mut FormCx<'_, '_>, v: &mut ArtboardOptionsValue) {
    let named: Vec<NamedColor> = std::iter::once(NamedColor::new("none", tl!("None"), None))
        .chain(LAYER_COLORS.iter().enumerate().map(|(i, (name, rgb))| NamedColor::new(i.to_string(), tl!(*name), Some(srgba(*rgb)))))
        .collect();
    // When the draft is Custom, show its own color. A named draft offers the remembered pick.
    let (chosen, custom) = match v.guide_label.as_deref().and_then(LayerColor::from_label_text) {
        None => (ChosenColor::Named("none".into()), v.custom_guide),
        Some(LayerColor::Preset(i)) => (ChosenColor::Named(i.to_string()), v.custom_guide),
        Some(LayerColor::Custom(rgb)) => (ChosenColor::Custom, Some(srgba(rgb))),
    };
    // Guide labels are screen colors: their swatches draw raw in every color mode.
    let list = ColorList { named: &named, custom, drawn: None, enabled: true };
    match color_row(ui, cx, tl!("Guide Label:"), GUIDE_LABEL, &chosen, list) {
        Some(ChosenColor::Named(id)) => v.guide_label = id.parse::<u8>().ok().map(|i| LayerColor::Preset(i).label_text()),
        Some(ChosenColor::Custom) if matches!(chosen, ChosenColor::Named(_)) => {
            if let Some(c) = v.custom_guide {
                v.guide_label = Some(LayerColor::Custom(rgb8(c)).label_text());
            }
        }
        _ => {}
    }
}

/// The preferences under Global that were set in the form and are not at the form's value, with that value. One left
/// alone in the form keeps the value it got elsewhere since the form opened.
fn global_changes(app: &VectorcraftApp, v: &ArtboardOptionsValue) -> serde_json::Map<String, Value> {
    let mut now = ArtboardOptionsValue::default();
    now.seed_globals(&app.session.prefs);
    let changed = v.globals().into_iter().zip(now.globals()).filter(|(set, now)| v.edited_globals.contains(set.0) && set != now);
    changed.map(|((key, value), _)| (key.to_string(), value)).collect()
}

/// OK sets the preferences under Global that the form changed ([`global_changes`]), in one
/// `prefs.set`, and leaves the preferences alone when none changed.
fn set_globals(app: &mut VectorcraftApp, values: serde_json::Map<String, Value>) -> Result<(), String> {
    if values.is_empty() {
        return Ok(());
    }
    app.run("prefs.set", json!({ "values": values })).map(drop)
}

/// The active artboard's index: the Artboard tool's while it is in use, else the window's.
pub(crate) fn active_index(app: &VectorcraftApp) -> usize {
    if app.session.tool_id() == "artboard" {
        app.session.tool_options()["active"].as_u64().and_then(|i| usize::try_from(i).ok()).unwrap_or(0)
    } else {
        app.view().map_or(0, |v| v.artboard)
    }
}

/// Opens the dialog over `value`, with the preferences, the shared reference point and what the dialog
/// shows read from the app.
fn present(app: &mut VectorcraftApp, mut value: ArtboardOptionsValue, artboard: Option<u32>) -> Result<Value, String> {
    let host = app.dialogs().ok_or("no window")?;
    let st = app.session.active().ok_or("no document")?;
    let target = Target { document: st.uid, reverts: st.reverts, artboard };
    let fit_bounds = [vectorcraft_render::encode::output_bounds(&st.doc), st.selected_art_bounds()];
    value.seed_globals(&app.session.prefs);
    value.reference = app.ui.transform_panel.reference_point;
    let fills = fill_colors_for_mode(st.doc.color_mode);
    let color_context = super::color_context::ColorContext::new(&st.doc);
    value.seed_customs(&fills, &color_context.profiles);
    let setup = Setup {
        drawn: background_drawn(st.doc.color_mode == ColorMode::Cmyk, &color_context),
        display_context: color_context.clone(),
        color_context,
        lengths: crate::canvas::rulers::general_lengths(app),
        origin: app.ruler_origin(),
        presets: artboard_presets(app),
        fills,
        fit_bounds,
    };
    host.with(|h| h.open(ArtboardOptionsDialog::new(target, value, setup)));
    Ok(json!({ "dialog": KIND }))
}

/// Open Artboard Options for the active artboard ([`active_index`]).
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let index = active_index(app);
    let st = app.session.active().ok_or("no document")?;
    let a = st.doc.artboards.get(index).ok_or("no artboard")?;
    let artboard = a.id;
    let r = a.rect;
    let value = ArtboardOptionsValue {
        index,
        name: a.name.clone(),
        x: r.x0,
        y: r.y0,
        width: r.width(),
        height: r.height(),
        color: a.color.as_ref().map_or(Value::Null, crate::panels::color_json),
        guide_label: a.guide_label.map(LayerColor::label_text),
        show_center_mark: a.show_center_mark,
        show_cross_hairs: a.show_cross_hairs,
        show_video_safe_areas: a.show_video_safe_areas,
        pixel_aspect: a.video_ruler_pixel_aspect_ratio,
        ..Default::default()
    };
    present(app, value, Some(artboard))
}

/// The dialog's marks and Video Ruler Pixel Aspect Ratio in the Properties panel, for the active artboard at `index`
/// and the other selected ones: a setting that differs between them shows as mixed. A change goes to all of them, in
/// one undo step; an error goes to the status bar.
pub(crate) fn properties_marks(app: &mut VectorcraftApp, ui: &mut Ui, index: usize) {
    let indices = artboards::renamed_with(app, index);
    let Some(st) = app.session.active() else { return };
    let boards: Vec<_> = indices.iter().filter_map(|&i| st.doc.artboards.get(i)).collect();
    let marks = |a: &&Artboard| Marks::of(a.show_center_mark, a.show_cross_hairs, a.show_video_safe_areas, a.video_ruler_pixel_aspect_ratio);
    let Some(shown) = boards.iter().map(marks).reduce(Marks::with) else { return };
    // A ratio typed for these artboards reaches no others: the draft is dropped when the active document, its reverts,
    // the active artboard or the selected artboards change.
    let active = st.doc.artboards.get(index).map(|a| a.id);
    let mut recipients: Vec<u32> = boards.iter().map(|a| a.id).collect();
    recipients.sort_unstable();
    let target = egui::IdSalt::new((st.uid, st.reverts, active, recipients));
    // A group of its own keeps the long ratio label out of the label column that Name, Fill and Guide Label share.
    let mut edits = Vec::new();
    FieldGroup::new(tl!("Marks")).show(ui, |ui, _| edits = mark_rows(ui, shown, Some(target)));
    if edits.is_empty() {
        return;
    }
    let entry = |j: usize, _: Rect| {
        let index = ("index".to_owned(), json!(j));
        Some(Value::Object(edits.iter().map(|edit| edit.field()).chain([index]).collect()))
    };
    if let Err(e) = artboards::set_props(app, &indices, json!({}), entry) {
        app.status(e);
    }
}

/// The dialog's Global settings in the Properties panel. Each sets its application preference at once; an error goes
/// to the status bar.
pub(crate) fn properties_globals(app: &mut VectorcraftApp, ui: &mut Ui) {
    let mut v = ArtboardOptionsValue::default();
    v.seed_globals(&app.session.prefs);
    let lengths = crate::canvas::rulers::general_lengths(app);
    // A group of its own keeps the long offset label out of the label column of the panel's other sections.
    FieldGroup::new(tl!("Global")).show(ui, |ui, _| global_rows(ui, &mut v, lengths));
    let changes = global_changes(app, &v);
    if let Err(e) = set_globals(app, changes) {
        app.status(e);
    }
}

/// `ui.newArtboard` (Alt-click on the Artboards panel's New Artboard): Artboard Options for a new
/// artboard, filled in as `artboard.new {}` would make it: named Artboard N (N one more than the
/// number of artboards), as large as the last artboard and 20 pt to the right of it.
pub fn open_new(app: &mut VectorcraftApp) -> Result<Value, String> {
    let st = app.session.active().ok_or("no document")?;
    let abs = &st.doc.artboards;
    let last = abs.last().map_or(Rect::new(0.0, 0.0, 612.0, 792.0), |a| a.rect);
    let value = ArtboardOptionsValue {
        new: true,
        name: format!("Artboard {}", abs.len() + 1),
        x: last.x1 + 20.0,
        y: last.y0,
        width: last.width(),
        height: last.height(),
        pixel_aspect: 1.0,
        ..Default::default()
    };
    present(app, value, None)
}

/// Runs once per frame after the shell pass: runs the artboard command of a filed OK and answers it
/// (a refusal keeps the dialog open with its reason), and gives the Transform panel the reference
/// point picked in the dialog. Refreshes the background choices when the owning document changes color mode, and the
/// settings under Global that were not set in the form when their preferences change.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(host) = app.dialogs() else { return };
    let Some((target, color_context, held, reference)) = host.with(|h| {
        let d = h.get_mut::<ArtboardOptionsDialog>()?;
        // A filed OK, or a refusal whose reason shows until the form changes, keeps the values it was filed with.
        if d.held.state().is_none() {
            let shown = d.value.globals();
            d.value.seed_globals(&app.session.prefs);
            if d.value.globals() != shown {
                ctx.request_repaint();
            }
        }
        if let Some(st) = app.session.documents().iter().find(|st| st.uid == d.target.document) {
            let mode = st.doc.color_mode;
            let cmyk = mode == ColorMode::Cmyk;
            if d.setup.drawn.is_some() != cmyk || d.setup.display_context.validate(&st.doc).is_err() {
                let was_current = std::sync::Arc::ptr_eq(&d.setup.display_context.profiles, &d.setup.color_context.profiles);
                d.setup.fills = fill_colors_for_mode(mode);
                d.setup.display_context = if d.setup.color_context.validate(&st.doc).is_ok() {
                    d.setup.color_context.clone()
                } else {
                    super::color_context::ColorContext::new(&st.doc)
                };
                d.setup.drawn = background_drawn(cmyk, &d.setup.display_context);
                if was_current && !std::sync::Arc::ptr_eq(&d.setup.display_context.profiles, &d.setup.color_context.profiles) {
                    announce(ctx, tl!("The color settings changed. Reopen this dialog to continue."), Politeness::Polite);
                }
                ctx.request_repaint();
            }
        }
        Some((d.target, d.setup.color_context.clone(), d.held.take(), d.value.reference))
    }) else {
        return;
    };
    if app.ui.transform_panel.reference_point != reference {
        app.ui.transform_panel.reference_point = reference;
    }
    if let Some(value) = held {
        let answer = confirm(app, target, &color_context, &value).map(drop).map_err(Label::from);
        host.with(|h| {
            if let Some(d) = h.get_mut::<ArtboardOptionsDialog>() {
                d.held.answer(answer);
            }
        });
    }
}

/// OK sets the artboard's fields. A preset or orientation choice applies separately to each
/// selected artboard; a typed Width or Height that differs also goes to the others (when this
/// one is among them), each resized about the reference point the form's last Width or Height change
/// used (its column and row), all in one undo step. Fitting applies only to this artboard and never
/// moves its artwork. The preferences under Global are set only after the artboard command
/// succeeds, so an error leaves them as they were.
fn confirm(
    app: &mut VectorcraftApp,
    target: Target,
    color_context: &super::color_context::ColorContext,
    v: &ArtboardOptionsValue,
) -> Result<Value, String> {
    let st = app
        .session
        .active()
        .filter(|st| st.uid == target.document)
        .ok_or(tl!("Artboard Options can only change the document where it was opened."))?;
    if st.reverts != target.reverts {
        return Err(tl!("The document was reverted. Reopen this dialog to continue.").to_owned());
    }
    color_context.validate(&st.doc)?;
    let globals = global_changes(app, v);
    if v.new {
        let r = confirm_new(app, v)?;
        set_globals(app, globals)?;
        return Ok(r);
    }
    let (index, board) =
        st.doc.artboards.iter().enumerate().find(|(_, board)| Some(board.id) == target.artboard).ok_or(tl!("This artboard was removed."))?;
    let mut p = v.params();
    p["index"] = json!(index);
    let changed = |k: &str, old: f64| p[k].as_f64().filter(|n| (n - old).abs() > 1e-6);
    let (w, h) = (changed("width", board.rect.width()), changed("height", board.rect.height()));
    let refi = v.ref_y.min(2) * 3 + v.ref_x.min(2);
    let mut entries = vec![];
    if !v.fit && (v.size_choice.is_some() || w.is_some() || h.is_some()) {
        for i in crate::panels::artboards::resized_with(app, index).into_iter().filter(|i| *i != index) {
            if let Some(r) = app.session.active().and_then(|st| st.doc.artboards.get(i)).map(|a| a.rect) {
                let (w, h) = if let Some(choice) = v.size_choice {
                    let Some((w, h)) = choice.size_for(r.width(), r.height()) else { continue };
                    (Some(w), Some(h))
                } else {
                    (w, h)
                };
                let n = artboard_rect(r, refi, None, None, w, h, false);
                entries.push(json!({"index": i, "x": n.x0, "y": n.y0, "width": n.width(), "height": n.height()}));
            }
        }
    }
    entries.insert(0, p);
    // Fitting changes the artboard around existing art; it must neither move nor scale that art.
    let common = json!({
        "scaleArt": !v.fit && crate::panels::artboards::scale_art(app),
        "moveArt": !v.fit && crate::panels::artboards::move_art(app),
    });
    let p = crate::panels::artboards::set_props_params(common, entries).ok_or("no artboard")?;
    let r = app.run("artboard.setProps", p)?;
    set_globals(app, globals)?;
    Ok(r)
}

/// OK for a new artboard: `artboard.new` with the fields (an empty name gives the default one),
/// the background color and guide label picked, the display marks ticked and the Video Ruler Pixel Aspect Ratio
/// typed, and the new artboard becomes the active one.
fn confirm_new(app: &mut VectorcraftApp, v: &ArtboardOptionsValue) -> Result<Value, String> {
    let mut p = json!({"x": v.x, "y": v.y, "width": v.width, "height": v.height, PIXEL_ASPECT: v.pixel_aspect});
    if !v.name.trim().is_empty() {
        p["name"] = json!(v.name);
    }
    if !v.color.is_null() {
        p["color"] = v.color.clone();
    }
    if let Some(label) = &v.guide_label {
        p[GUIDE_LABEL] = json!(label);
    }
    for (key, on) in [("showCenterMark", v.show_center_mark), ("showCrossHairs", v.show_cross_hairs), ("showVideoSafeAreas", v.show_video_safe_areas)]
    {
        if on {
            p[key] = json!(true);
        }
    }
    let r = app.run("artboard.new", p)?;
    if let Some(i) = r["index"].as_u64().and_then(|i| usize::try_from(i).ok()) {
        crate::panels::artboards::select(app, i);
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_engine::Session;

    /// An app with one 200 × 150 artboard on a window with a dialog host.
    fn app() -> VectorcraftApp {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 200, "height": 150})).unwrap();
        app
    }

    fn id() -> DialogId {
        dialog_id(KIND)
    }

    fn is_open(app: &VectorcraftApp) -> bool {
        app.dialogs().unwrap().with(|h| h.get::<ArtboardOptionsDialog>().is_some())
    }

    /// Sets fields as `ui.dialog.set` does, all or none.
    fn set(app: &VectorcraftApp, fields: &[(&str, Value)]) -> Result<(), String> {
        let fields: Vec<(String, Value)> = fields.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect();
        app.dialogs().unwrap().with(|h| h.set_json_fields(&crate::testing::ui_context(), id(), &fields))
    }

    /// Changes the value as the form's controls do (the parts no field names).
    fn edit(app: &VectorcraftApp, change: impl FnOnce(&mut ArtboardOptionsValue)) {
        app.dialogs().unwrap().with(|h| change(&mut h.get_mut::<ArtboardOptionsDialog>().unwrap().value));
    }

    /// Presses OK: the host files the value, `pump` runs the command, and the host closes the dialog
    /// when the command succeeded.
    fn ok(app: &mut VectorcraftApp) -> Result<(), String> {
        let (ctx, host) = (crate::testing::ui_context(), app.dialogs().unwrap());
        host.with(|h| h.confirm_by_id(&ctx, id()));
        pump(app, &ctx);
        match host.with(|h| h.held_state(id())) {
            Some(HeldOk::Refused(reason)) => Err(reason.as_str().to_string()),
            _ => {
                host.with(|h| h.confirm_by_id(&ctx, id()));
                Ok(())
            }
        }
    }

    fn boards(app: &VectorcraftApp) -> Vec<Rect> {
        app.session.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect()
    }

    fn undo_len(app: &VectorcraftApp) -> usize {
        app.session.doc().unwrap().history.undo.len()
    }

    fn actual_value(panel: &crate::tests::panel_harness::Panel) -> ArtboardOptionsValue {
        panel.app().dialogs().unwrap().with(|host| host.get::<ArtboardOptionsDialog>().unwrap().value.clone())
    }

    #[test]
    fn fractional_artboard_lengths_show_their_full_unit_suffix() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;

        let mut app = app();
        app.run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1100.0, 1100.0));
        open(&mut panel.app()).unwrap();
        set(&panel.app(), &[("x", json!(1234.5678)), ("y", json!(567.8901))]).unwrap();
        panel.frame();
        panel.frame();
        let shapes = panel.clipped_shapes();
        for label in ["Width:", "Height:", "X:", "Y:"] {
            let value = panel.value_role(label, Role::SPIN_BUTTON).unwrap();
            assert!(value.ends_with("mm"), "{label}: {value}");
            let whole = shapes.iter().any(|(clip, shape)| match shape {
                egui::Shape::Text(text) if text.galley.text() == value.as_str() => clip.expand(0.5).contains_rect(text.visual_bounding_rect()),
                _ => false,
            });
            assert!(whole, "the full {label} value {value} fits its visible field");
        }
    }

    #[test]
    fn canceled_numbers_preserve_the_pending_orientation_and_reference_metadata() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers};

        for (label, typed) in [("Width:", "300"), ("Height:", "250"), ("X:", "25"), ("Y:", "35"), ("Video Ruler Pixel Aspect Ratio:", "1.75")] {
            let mut app = app();
            app.run("artboard.new", json!({"x": 400, "y": 0, "width": 50, "height": 100})).unwrap();
            app.select_tool("artboard");
            crate::panels::artboards::select(&mut app, 0);
            app.session.set_tool_option("selected", &json!([0, 1]));
            let document = app.session.active().unwrap().doc.clone();
            let revision = app.session.active().unwrap().revision;
            let undo = undo_len(&app);
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(1100.0, 1100.0));
            open(&mut panel.app()).unwrap();
            panel.frame();
            panel.click("Landscape");
            let pending = actual_value(&panel);
            assert_eq!(pending.size_choice, Some(ArtboardSizeChoice::Orientation(true)));
            panel.click_role(label, Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text(&crate::tests::regional_text(typed));
            assert_eq!(actual_value(&panel), pending, "typing must not discard the pending orientation or reference-point policy");
            panel.key(Key::Escape, Modifiers::NONE);
            assert!(!is_open(&panel.app()), "Escape discards the modal for {label}");
            assert_eq!(panel.app().session.active().unwrap().doc, document);
            assert_eq!(panel.app().session.active().unwrap().revision, revision);
            assert_eq!(undo_len(&panel.app()), undo);
            open(&mut panel.app()).unwrap();
            panel.frame();
            panel.click("Landscape");
            panel.click("OK");
            panel.frame();
            assert!(!is_open(&panel.app()));
            {
                let app = panel.app();
                let rects = boards(&app);
                assert_eq!((rects[0].width(), rects[0].height()), (200.0, 150.0));
                assert_eq!(
                    (rects[1].width(), rects[1].height()),
                    (100.0, 50.0),
                    "OK still applies the accepted orientation to the other selected artboard"
                );
                assert_eq!(undo_len(&app), undo + 1);
            }
            panel.app().run("edit.undo", json!({})).unwrap();
            assert_eq!(panel.app().session.active().unwrap().doc, document);
        }
    }

    #[test]
    fn accepted_width_and_pixel_aspect_commit_before_ok_and_cancel_remains_safe() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers};

        for (label, typed, blur, cancel) in [
            ("Width:", "300", true, false),
            ("Width:", "300", false, false),
            ("Width:", "300", true, true),
            ("Video Ruler Pixel Aspect Ratio:", "1.75", true, false),
        ] {
            let app = app();
            let document = app.session.active().unwrap().doc.clone();
            let undo = undo_len(&app);
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(1100.0, 1100.0));
            open(&mut panel.app()).unwrap();
            panel.frame();
            panel.click_role(label, Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text(&crate::tests::regional_text(typed));
            if blur {
                panel.key(Key::Tab, Modifiers::NONE);
            }
            panel.click(if cancel { "Cancel" } else { "OK" });
            panel.frame();
            assert!(!is_open(&panel.app()));
            if cancel {
                assert_eq!(panel.app().session.active().unwrap().doc, document);
                assert_eq!(undo_len(&panel.app()), undo);
            } else {
                {
                    let app = panel.app();
                    let artboard = &app.session.active().unwrap().doc.artboards[0];
                    if label == "Width:" {
                        assert_eq!(artboard.rect.width(), 300.0, "OK receives a focused field's accepted value in the same pass");
                        assert_eq!(artboard.rect.height(), 150.0);
                    } else {
                        assert_eq!(artboard.video_ruler_pixel_aspect_ratio, 1.75);
                    }
                    assert_eq!(undo_len(&app), undo + 1);
                }
                panel.app().run("edit.undo", json!({})).unwrap();
                assert_eq!(panel.app().session.active().unwrap().doc, document);
            }
        }
    }

    #[test]
    fn confirmation_follows_the_original_artboard_after_reorder() {
        let mut app = app();
        app.run("artboard.new", json!({"x": 400, "y": 0, "width": 100, "height": 50})).unwrap();
        crate::panels::artboards::select(&mut app, 0);
        let original = app.session.active().unwrap().doc.artboards[0].id;
        open(&mut app).unwrap();
        set(&app, &[("name", json!("Renamed"))]).unwrap();

        app.run("artboard.reorder", json!({"index": 0, "to": 1})).unwrap();
        assert_eq!(app.session.active().unwrap().doc.artboards[1].id, original);
        let undo = undo_len(&app);
        ok(&mut app).unwrap();
        let artboards = &app.session.active().unwrap().doc.artboards;
        assert_eq!((artboards[0].name.as_str(), artboards[1].name.as_str()), ("Artboard 2", "Renamed"));
        assert_eq!(undo_len(&app), undo + 1);
    }

    #[test]
    fn confirmation_refuses_to_edit_or_add_artboards_in_another_document() {
        for create in [false, true] {
            let mut app = app();
            app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
            app.run("document.activate", json!({"index": 0})).unwrap();
            if create {
                open_new(&mut app).unwrap();
            } else {
                open(&mut app).unwrap();
            }
            set(&app, &[("name", json!("Source"))]).unwrap();

            app.run("document.activate", json!({"index": 1})).unwrap();
            let undo = undo_len(&app);
            let answer = ok(&mut app);
            let artboards = &app.session.active().unwrap().doc.artboards;
            assert_eq!((artboards.len(), artboards[0].name.as_str()), (1, "Artboard 1"));
            assert_eq!(undo_len(&app), undo);
            assert!(answer.is_err() && is_open(&app));

            app.run("document.activate", json!({"index": 0})).unwrap();
            ok(&mut app).unwrap();
            let artboards = &app.session.active().unwrap().doc.artboards;
            assert_eq!(artboards.len(), if create { 2 } else { 1 });
            assert_eq!(artboards.last().unwrap().name, "Source");
        }
    }

    #[test]
    fn confirmation_refuses_to_edit_a_deleted_artboards_replacement() {
        let mut app = app();
        app.run("artboard.new", json!({"x": 400, "y": 0, "width": 100, "height": 50})).unwrap();
        crate::panels::artboards::select(&mut app, 0);
        open(&mut app).unwrap();
        set(&app, &[("name", json!("Renamed"))]).unwrap();

        app.run("artboard.delete", json!({"index": 0})).unwrap();
        let undo = undo_len(&app);
        let answer = ok(&mut app);
        assert_eq!(app.session.active().unwrap().doc.artboards[0].name, "Artboard 2");
        assert_eq!(undo_len(&app), undo);
        assert!(answer.is_err() && is_open(&app));
    }

    /// A new X moves the art only with Move Artwork with Artboard on, and Undo restores the document.
    #[test]
    fn position_moves_art_only_with_the_tool_option_on() {
        for (tool_in_use, move_art) in [(true, false), (true, true), (false, false), (false, true)] {
            let mut app = app();
            let id = app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 30, "height": 40})).unwrap()["id"].as_u64().unwrap();
            app.run("tool.setOption", json!({"tool": "artboard", "key": "moveArt", "value": move_art})).unwrap();
            if tool_in_use {
                app.select_tool("artboard");
            }
            open(&mut app).unwrap();
            set(&app, &[("x", json!(50))]).unwrap();
            let before = app.session.doc().unwrap().doc.clone();
            ok(&mut app).unwrap();
            assert_eq!(boards(&app)[0].x0, 50.0);
            let art = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().x0;
            assert_eq!(art, if move_art { 60.0 } else { 10.0 }, "tool in use {tool_in_use}");
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(*app.session.doc().unwrap().doc, *before);
        }
    }

    /// Each field family reaches `artboard.setProps` in one undo step; a bad guide label name is
    /// refused with the dialog kept open.
    #[test]
    fn fields_reach_their_params() {
        let mut app = app();
        let board = |app: &VectorcraftApp| app.session.doc().unwrap().doc.artboards[0].clone();
        app.run("artboard.setProps", json!({"index": 0, "color": "#336699"})).unwrap();
        open(&mut app).unwrap();
        set(&app, &[("name", json!("Card"))]).unwrap();
        ok(&mut app).unwrap();
        let ab = board(&app);
        assert_eq!((ab.name.as_str(), ab.color.map(|c| c.to_hex()).as_deref()), ("Card", Some("#336699")), "the color is kept");
        open(&mut app).unwrap();
        set(&app, &[("color", Value::Null)]).unwrap();
        ok(&mut app).unwrap();
        assert!(board(&app).color.is_none());
        for (text, want) in [("Orange", "Orange"), ("#123456", "#123456")] {
            let undo = undo_len(&app);
            open(&mut app).unwrap();
            set(&app, &[(GUIDE_LABEL, json!(text))]).unwrap();
            ok(&mut app).unwrap();
            assert_eq!((board(&app).guide_label.map(LayerColor::label_text).as_deref(), undo_len(&app)), (Some(want), undo + 1));
        }
        open(&mut app).unwrap();
        set(&app, &[(GUIDE_LABEL, json!("purple"))]).unwrap();
        assert!(ok(&mut app).is_err() && is_open(&app), "another letter case is refused and the dialog stays");
        assert_eq!(board(&app).guide_label.map(LayerColor::label_text).as_deref(), Some("#123456"));
        set(&app, &[(GUIDE_LABEL, Value::Null)]).unwrap();
        ok(&mut app).unwrap();
        assert!(board(&app).guide_label.is_none());
        open(&mut app).unwrap();
        set(&app, &[("showCenterMark", json!(true)), ("showCrossHairs", json!(true))]).unwrap();
        ok(&mut app).unwrap();
        let ab = board(&app);
        assert_eq!((ab.show_center_mark, ab.show_cross_hairs), (true, true));
    }

    /// Over a CMYK document the Background Color list draws an out-of-gamut custom color as its nearest CMYK color and
    /// keeps the picked color, while the Guide Label list, a screen color, draws its custom color as picked. Over an
    /// RGB document the background draws as picked.
    #[test]
    fn a_cmyk_documents_custom_background_draws_as_it_prints() {
        use crate::tests::panel_harness::{Panel, assert_shown_printable, previews_of};
        use vectorcraft_color::Color;

        let (vivid, guide) = (Color::rgb8(3, 7, 250), Color::rgb8(250, 7, 3));
        let picked = srgba([3, 7, 250]);
        for mode in ["cmyk", "rgb"] {
            let mut app = app();
            app.run("file.new", json!({"width": 200, "height": 150, "colorMode": mode})).unwrap();
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(1100.0, 1100.0));
            open(&mut panel.app()).unwrap();
            let dialogs = panel.app().dialogs().unwrap();
            dialogs.with(|h| h.answer_color(id(), BACKGROUND, picked));
            dialogs.with(|h| h.answer_color(id(), GUIDE_LABEL, srgba([250, 7, 3])));
            panel.frame();
            panel.frame();
            if mode == "cmyk" {
                assert_shown_printable(&mut panel, vivid, 1);
            } else {
                assert_eq!(previews_of(&mut panel, vivid), 1, "an RGB document's background draws as picked");
            }
            assert_eq!(previews_of(&mut panel, guide), 1, "the guide label draws as picked in {mode}");
            let custom = dialogs.with(|h| h.get::<ArtboardOptionsDialog>().unwrap().value.custom_background);
            assert_eq!(custom, Some(picked), "the dialog keeps the picked color in {mode}");
        }
    }

    #[test]
    fn reopening_the_custom_background_picker_preserves_precision() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;

        let mut panel = Panel::new(app(), |app, ui| app.dialogs().unwrap().with(|h| h.run(ui)));
        panel.room(egui::vec2(1100.0, 1100.0));
        open(&mut panel.app()).unwrap();
        let dialogs = panel.app().dialogs().unwrap();
        let picked = Srgba::rgb(0.5012, 0.2, 0.3);
        dialogs.with(|h| h.answer_color(id(), BACKGROUND, picked));
        panel.frame();
        panel.click_role("Background Color:", Role::COMBO_BOX);
        panel.click("Select Custom Color…");

        let (parent, request) = dialogs.with(|h| h.take_color_request()).unwrap();
        assert_eq!(parent, id());
        assert_eq!(request.key, BACKGROUND);
        assert_eq!(request.color, Some(picked));
        assert_eq!(actual_value(&panel).custom_background, Some(picked));
    }

    /// When its document turns CMYK, an open dialog draws the custom background as it prints and offers the Black a
    /// dialog opened in CMYK offers.
    #[test]
    fn an_open_dialog_refreshes_its_background_when_the_document_turns_cmyk() {
        use crate::tests::panel_harness::{Panel, assert_shown_printable};

        let black_fill = |app: &VectorcraftApp| app.dialogs().unwrap().with(|h| fill_json(&h.get::<ArtboardOptionsDialog>().unwrap().setup.fills[2]));
        let vivid = Color::rgb8(3, 7, 250);
        let mut panel = Panel::new(app(), crate::tests::picks::dialogs);
        panel.room(egui::vec2(1100.0, 1100.0));
        open(&mut panel.app()).unwrap();
        let rgb_black = black_fill(&panel.app());
        let dialogs = panel.app().dialogs().unwrap();
        dialogs.with(|h| h.answer_color(id(), BACKGROUND, srgba([3, 7, 250])));

        panel.app().run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        panel.frame();
        panel.frame();
        assert_shown_printable(&mut panel, vivid, 1);

        let mut cmyk = app();
        cmyk.run("file.new", json!({"width": 200, "height": 150, "colorMode": "cmyk"})).unwrap();
        open(&mut cmyk).unwrap();
        let cmyk_black = black_fill(&cmyk);
        assert_ne!(rgb_black, cmyk_black);
        assert_eq!(black_fill(&panel.app()), cmyk_black);
    }

    #[test]
    fn a_mode_change_keeps_the_custom_pick_after_choosing_black() {
        let mut app = app();
        open(&mut app).unwrap();
        let picked = srgba([3, 7, 250]);
        let dialogs = app.dialogs().unwrap();
        dialogs.with(|h| h.answer_color(id(), BACKGROUND, picked));
        let black = fill_json(&fill_colors_for_mode(ColorMode::Rgb)[2]);
        edit(&app, |v| v.color = black.clone());

        app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        pump(&mut app, &crate::testing::ui_context());

        dialogs.with(|h| {
            let d = h.get::<ArtboardOptionsDialog>().unwrap();
            assert_eq!(fill_index(&d.setup.fills, &d.value.color), None, "the RGB Black draft is now Custom");
            assert_eq!(d.value.color, black, "changing the list keeps the draft color");
            assert_eq!(d.value.custom_background, Some(picked), "Custom still remembers the earlier pick");
        });
    }

    /// A custom color set as `ui.dialog.set` sets it shows in its list: the Background Color and Guide Label lists draw
    /// the set color, not a color picked earlier.
    #[test]
    fn set_custom_colors_show_in_their_lists() {
        use crate::tests::panel_harness::{Panel, previews_of};

        let mut panel = Panel::new(app(), crate::tests::picks::dialogs);
        panel.room(egui::vec2(1100.0, 1100.0));
        open(&mut panel.app()).unwrap();
        let dialogs = panel.app().dialogs().unwrap();
        dialogs.with(|h| h.answer_color(id(), BACKGROUND, srgba([20, 120, 60])));
        dialogs.with(|h| h.answer_color(id(), GUIDE_LABEL, srgba([200, 30, 90])));
        set(&panel.app(), &[("color", json!("#3366cc")), (GUIDE_LABEL, json!("#fa7a03"))]).unwrap();
        panel.frame();
        for (shown, earlier) in [(Color::rgb8(0x33, 0x66, 0xcc), Color::rgb8(20, 120, 60)), (Color::rgb8(0xfa, 0x7a, 0x03), Color::rgb8(200, 30, 90))]
        {
            assert_eq!(previews_of(&mut panel, shown), 1, "{shown:?} shows");
            assert_eq!(previews_of(&mut panel, earlier), 0, "the earlier pick {earlier:?} does not");
        }
    }

    /// A picked custom background shows as the picked colour when the working RGB space is wide, and the list's Custom
    /// row shows it again when the dialog reopens. It changes Color Settings, so it runs in its own process.
    #[test]
    fn a_picked_background_shows_as_picked_in_a_wide_working_space() {
        use vectorcraft_color::cms;
        if !crate::testing::in_own_process("dialogs::artboard_options::tests::a_picked_background_shows_as_picked_in_a_wide_working_space") {
            return;
        }
        cms::set_active(&cms::ColorSettings { rgb: cms::DISPLAY_P3.into(), ..Default::default() }).unwrap();
        let mut app = app();
        open(&mut app).unwrap();
        let picked = Srgba::from_hex("#336699").unwrap();
        app.dialogs().unwrap().with(|h| h.answer_color(id(), BACKGROUND, picked));
        ok(&mut app).unwrap();
        let color = app.session.doc().unwrap().doc.artboards[0].color.unwrap();
        assert_eq!(rgb8(swatch(&color, &cms::active())), rgb8(picked), "the stored color displays as the picked color");
        let [r, g, b] = color.to_rgb_uncalibrated();
        assert_ne!(rgb8(Srgba::rgb(r, g, b)), rgb8(picked), "Display P3 stores other numbers than sRGB");
        open(&mut app).unwrap();
        let custom = app.dialogs().unwrap().with(|h| h.get::<ArtboardOptionsDialog>().unwrap().value.custom_background);
        assert_eq!(custom.map(rgb8), Some(rgb8(picked)));
    }

    /// A delayed picker answer belongs to the opening document, for existing and new artboards alike.
    /// Refused confirmation in another document leaves that document unchanged and can be retried in the owner.
    /// It runs in an isolated process because document activation installs global profiles.
    #[test]
    fn picked_background_keeps_the_owning_document_profiles() {
        use vectorcraft_color::cms;
        if !crate::testing::in_own_process("dialogs::artboard_options::tests::picked_background_keeps_the_owning_document_profiles") {
            return;
        }
        for (owner, other) in [(cms::SRGB, cms::DISPLAY_P3), (cms::DISPLAY_P3, cms::SRGB)] {
            for create in [false, true] {
                let mut app = app();
                app.run("edit.assignProfile", json!({"rgb": owner})).unwrap();
                if create {
                    open_new(&mut app).unwrap();
                } else {
                    open(&mut app).unwrap();
                }
                app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
                app.run("edit.assignProfile", json!({"rgb": other})).unwrap();
                let before = app.session.active().unwrap().doc.clone();
                let picked = Srgba::from_hex("#336699").unwrap();
                app.dialogs().unwrap().with(|h| h.answer_color(id(), BACKGROUND, picked));
                assert!(ok(&mut app).is_err());
                assert_eq!(app.session.active().unwrap().doc, before, "refused OK leaves the other drawing alone");
                app.run("document.activate", json!({"index": 0})).unwrap();
                ok(&mut app).unwrap();
                let color = app.session.active().unwrap().doc.artboards.last().unwrap().color.unwrap();
                assert_eq!(rgb8(swatch(&color, &cms::active())), rgb8(picked), "{owner}, create={create}");
            }
        }
    }

    /// Delayed background answers and existing custom selections must not escape a changed owner context.
    /// Document profile assignment changes global profiles, so these dialog lifecycles run in isolation.
    #[test]
    fn changed_color_context_refuses_artboard_drafts() {
        use crate::tests::panel_harness::Panel;
        use vectorcraft_color::cms;
        if !crate::testing::in_own_process("dialogs::artboard_options::tests::changed_color_context_refuses_artboard_drafts") {
            return;
        }
        for create in [false, true] {
            let mut app = app();
            app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
            if create {
                open_new(&mut app).unwrap();
            } else {
                open(&mut app).unwrap();
            }
            app.run("edit.assignProfile", json!({"rgb": cms::SRGB})).unwrap();
            pump(&mut app, &crate::testing::ui_context());
            let current = &app.session.active().unwrap().doc;
            app.dialogs().unwrap().with(|h| {
                let dialog = h.get::<ArtboardOptionsDialog>().unwrap();
                assert!(dialog.setup.display_context.validate(current).is_ok());
                assert!(dialog.setup.color_context.validate(current).is_err());
            });
            let picked = Srgba::from_hex("#336699").unwrap();
            app.dialogs().unwrap().with(|h| h.answer_color(id(), BACKGROUND, picked));
            let before = app.session.active().unwrap().doc.clone();
            assert!(ok(&mut app).is_err());
            assert_eq!(app.session.active().unwrap().doc, before, "refused OK preserves the document");
            assert!(is_open(&app));
            app.dialogs().unwrap().with(|h| h.cancel_by_id(&crate::testing::ui_context(), id()));
            if create {
                open_new(&mut app).unwrap();
            } else {
                open(&mut app).unwrap();
            }
            app.dialogs().unwrap().with(|h| h.answer_color(id(), BACKGROUND, picked));
            ok(&mut app).unwrap();
            let color = app.session.active().unwrap().doc.artboards.last().unwrap().color.unwrap();
            assert_eq!(rgb8(swatch(&color, &cms::active())), rgb8(picked), "reopening uses the new profile");
        }

        let mut panel = Panel::new(app(), crate::tests::picks::dialogs);
        panel.room(egui::vec2(1100.0, 1100.0));
        let color = Color::rgb8(180, 81, 110);
        let expected = |app: &VectorcraftApp| {
            let profiles = vectorcraft_engine::cmd::colormgmt::doc_cms(&app.session.active().unwrap().doc);
            let [r, g, b] = rgb8(swatch(&color, &profiles));
            egui::Color32::from_rgb(r, g, b)
        };
        panel.app().run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
        open(&mut panel.app()).unwrap();
        set(&panel.app(), &[("color", crate::panels::color_json(&color))]).unwrap();
        let old = expected(&panel.app());
        let painted =
            |panel: &mut Panel, fill| panel.paint_at(1.0).0.iter().any(|shape| matches!(shape, egui::Shape::Rect(rect) if rect.fill == fill));
        assert!(painted(&mut panel, old));
        panel.app().run("edit.assignProfile", json!({"rgb": cms::SRGB})).unwrap();
        pump(&mut panel.app(), &crate::testing::ui_context());
        let current = expected(&panel.app());
        assert_ne!(old, current);
        let disabled_alpha = panel.ctx().global_style().visuals.disabled_alpha();
        assert!(painted(&mut panel, current.gamma_multiply(disabled_alpha)));
        assert!(ok(&mut panel.app()).is_err());
    }

    /// A name that is no field, and a value of the wrong type, are refused and change nothing.
    #[test]
    fn unknown_fields_and_wrong_types_are_refused() {
        let mut app = app();
        open(&mut app).unwrap();
        assert!(set(&app, &[("__fit", json!(true))]).is_err());
        assert!(set(&app, &[("name", json!("A")), ("width", json!("wide"))]).is_err());
        assert_eq!(app.dialogs().unwrap().with(|h| h.get::<ArtboardOptionsDialog>().unwrap().value.name.clone()), "Artboard 1");
    }

    /// A new artboard takes the color, guide label and marks set, or the defaults.
    #[test]
    fn new_artboard_takes_the_values_set() {
        let mut app = app();
        for (fields, color, label, marks) in [
            (vec![("color", json!("#336699")), (GUIDE_LABEL, json!("Teal")), ("showCenterMark", json!(true))], Some("#336699"), Some("Teal"), true),
            (vec![], None, None, false),
        ] {
            open_new(&mut app).unwrap();
            set(&app, &fields).unwrap();
            ok(&mut app).unwrap();
            let ab = app.session.doc().unwrap().doc.artboards.last().cloned().unwrap();
            assert_eq!(ab.color.map(|c| c.to_hex()).as_deref(), color);
            assert_eq!(ab.guide_label.map(LayerColor::label_text).as_deref(), label);
            assert_eq!(ab.show_center_mark, marks);
            assert_eq!(app.view().unwrap().artboard, app.session.doc().unwrap().doc.artboards.len() - 1, "the new artboard is active");
        }
    }

    /// OK writes the preferences that changed, and an error leaves them as they were.
    #[test]
    fn globals_set_the_preferences_and_an_error_leaves_them() {
        let mut app = app();
        let prefs = |app: &VectorcraftApp| {
            let prefs = &app.session.prefs;
            (prefs.fade_region_outside_artboard, prefs.artboard_update_while_dragging, prefs.convert_to_artboards_offset)
        };
        assert_eq!(prefs(&app), (true, true, 0.0));
        open(&mut app).unwrap();
        set(&app, &[(FADE, json!(false)), (CONVERT_OFFSET, json!(-4.5)), (GUIDE_LABEL, json!("purple"))]).unwrap();
        assert!(ok(&mut app).is_err() && is_open(&app));
        assert_eq!(prefs(&app), (true, true, 0.0), "a refused artboard command leaves the preferences");
        set(&app, &[(GUIDE_LABEL, Value::Null)]).unwrap();
        ok(&mut app).unwrap();
        assert_eq!(prefs(&app), (false, true, -4.5));
        open_new(&mut app).unwrap();
        set(&app, &[(UPDATE_WHILE_DRAGGING, json!(false))]).unwrap();
        ok(&mut app).unwrap();
        assert_eq!(prefs(&app), (false, false, -4.5));
    }

    /// The dialog shows, and OK keeps, a preference under Global that was changed elsewhere while the dialog was open.
    /// One set in the form wins, also when it is set to the value it opened with, but not one from a refused set of
    /// fields.
    #[test]
    fn globals_left_alone_keep_a_change_made_while_the_dialog_is_open() {
        let mut app = app();
        open(&mut app).unwrap();
        assert!(set(&app, &[(CONVERT_OFFSET, json!(5)), ("width", json!("wide"))]).is_err());
        app.run("prefs.set", json!({"values": {FADE: false, UPDATE_WHILE_DRAGGING: false, CONVERT_OFFSET: 9}})).unwrap();
        set(&app, &[(FADE, json!(true))]).unwrap();
        pump(&mut app, &crate::testing::ui_context());
        let shown = app.dialogs().unwrap().with(|h| h.get_mut::<ArtboardOptionsDialog>().unwrap().json_fields().unwrap());
        assert_eq!((&shown[FADE], &shown[UPDATE_WHILE_DRAGGING], &shown[CONVERT_OFFSET]), (&json!(true), &json!(false), &json!(9.0)));
        ok(&mut app).unwrap();
        let prefs = &app.session.prefs;
        assert_eq!((prefs.fade_region_outside_artboard, prefs.artboard_update_while_dragging, prefs.convert_to_artboards_offset), (true, false, 9.0));
    }

    /// While a refused OK shows its reason, the form keeps the values it was refused for, and the next OK still keeps a
    /// preference changed elsewhere meanwhile.
    #[test]
    fn a_refused_ok_keeps_the_globals_shown() {
        let mut app = app();
        open(&mut app).unwrap();
        set(&app, &[(GUIDE_LABEL, json!("purple"))]).unwrap();
        assert!(ok(&mut app).is_err());
        app.run("prefs.set", json!({"key": CONVERT_OFFSET, "value": 9})).unwrap();
        pump(&mut app, &crate::testing::ui_context());
        let shown = app.dialogs().unwrap().with(|h| h.get_mut::<ArtboardOptionsDialog>().unwrap().json_fields().unwrap());
        assert_eq!(shown[CONVERT_OFFSET], json!(0.0));
        set(&app, &[(GUIDE_LABEL, Value::Null)]).unwrap();
        ok(&mut app).unwrap();
        assert_eq!(app.session.prefs.convert_to_artboards_offset, 9.0);
    }

    /// The Convert to Artboards Offset is the last row under Global and opens with the preference in the General unit. A
    /// length typed there sets the preference on OK and is dropped on Cancel; a field value out of range is refused.
    #[test]
    fn the_convert_to_artboards_offset_is_typed_in_the_general_unit() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers};

        const OFFSET: &str = "Convert to Artboards Offset:";
        for (button, points) in [("Cancel", 36.0), ("OK", -72.0)] {
            let mut app = app();
            app.run("document.setUnits", json!({"units": "Inches"})).unwrap();
            app.run("prefs.set", json!({"key": CONVERT_OFFSET, "value": 36})).unwrap();
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(1100.0, 1100.0));
            open(&mut panel.app()).unwrap();
            panel.frame();
            assert!(set(&panel.app(), &[(CONVERT_OFFSET, json!(CONVERT_TO_ARTBOARDS_OFFSET_RANGE.1 + 1.0))]).is_err(), "out of range");
            assert!(panel.value_role(OFFSET, Role::SPIN_BUTTON).unwrap().starts_with(&crate::tests::regional_text("0.5")));
            assert!(panel.rect_role(OFFSET, Role::SPIN_BUTTON).top() >= panel.rect("Update While Dragging").bottom());
            panel.click_role(OFFSET, Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("-1");
            panel.click(button);
            panel.frame();
            assert!(!is_open(&panel.app()));
            assert!((panel.app().session.prefs.convert_to_artboards_offset - points).abs() < 1e-6, "{button}");
        }
    }

    /// The video options reach the artboard in one undo step; a ratio out of range is refused; the
    /// Artboard tool's double click opens with the stored values; a new artboard takes the values set.
    #[test]
    fn video_options_apply_refuse_a_ratio_out_of_range_and_reach_a_new_artboard() {
        let mut app = app();
        let board = |app: &VectorcraftApp, i: usize| app.session.doc().unwrap().doc.artboards[i].clone();
        open(&mut app).unwrap();
        assert!(set(&app, &[(PIXEL_ASPECT, json!(1e9))]).is_err(), "out of range");
        let undo = undo_len(&app);
        set(&app, &[("showVideoSafeAreas", json!(true)), (PIXEL_ASPECT, json!(1.5))]).unwrap();
        ok(&mut app).unwrap();
        let ab = board(&app, 0);
        assert_eq!((ab.show_video_safe_areas, ab.video_ruler_pixel_aspect_ratio, undo_len(&app)), (true, 1.5, undo + 1));
        app.select_tool("artboard");
        crate::dialogs::open_tool_dialog(
            &mut app,
            "artboardOptions",
            json!({"index": 0, "name": "Artboard 1", "x": 0, "y": 0, "width": 200, "height": 150,
            "showVideoSafeAreas": true, "videoRulerPixelAspectRatio": 1.5}),
        );
        let v = app.dialogs().unwrap().with(|h| h.get::<ArtboardOptionsDialog>().unwrap().value.clone());
        assert_eq!((v.show_video_safe_areas, v.pixel_aspect), (true, 1.5));
        open_new(&mut app).unwrap();
        set(&app, &[(PIXEL_ASPECT, json!(2.0))]).unwrap();
        ok(&mut app).unwrap();
        assert_eq!(board(&app, 1).video_ruler_pixel_aspect_ratio, 2.0);
    }

    /// Two selected artboards: a new Width goes to both, each keeping its top-left corner and
    /// height, in one undo step; the name goes only to the active one. About another reference point
    /// the others resize about it.
    #[test]
    fn width_resizes_every_selected_artboard() {
        for (column, want) in [(0, Rect::new(400.0, 0.0, 700.0, 50.0)), (2, Rect::new(200.0, 0.0, 500.0, 50.0))] {
            let mut app = app();
            app.run("artboard.new", json!({"x": 400, "y": 0, "width": 100, "height": 50})).unwrap();
            app.select_tool("artboard");
            app.session.set_tool_option("selected", &json!([0, 1]));
            open(&mut app).unwrap();
            let before = app.session.doc().unwrap().doc.clone();
            set(&app, &[("width", json!(300)), ("name", json!("Wide"))]).unwrap();
            edit(&app, |v| v.ref_x = column);
            ok(&mut app).unwrap();
            let names: Vec<_> = app.session.doc().unwrap().doc.artboards.iter().map(|a| a.name.clone()).collect();
            assert_eq!(boards(&app)[1], want, "column {column}");
            assert_eq!(
                (boards(&app)[0].width(), boards(&app)[0].height(), names[0].as_str(), names[1].as_str()),
                (300.0, 150.0, "Wide", "Artboard 2")
            );
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(*app.session.doc().unwrap().doc, *before, "one undo step");
        }
        // A name alone resizes nothing.
        let mut app = app();
        app.run("artboard.new", json!({"x": 400, "y": 0, "width": 100, "height": 50})).unwrap();
        app.select_tool("artboard");
        app.session.set_tool_option("selected", &json!([0, 1]));
        open(&mut app).unwrap();
        set(&app, &[("name", json!("Only"))]).unwrap();
        ok(&mut app).unwrap();
        assert_eq!(boards(&app)[1], Rect::new(400.0, 0.0, 500.0, 50.0));
    }

    /// A preset applies to each selected artboard in its own orientation; an orientation swaps only
    /// the artboards that are not already in it.
    #[test]
    fn a_size_choice_applies_to_the_other_selected_artboards() {
        let mut app = app();
        app.run("artboard.new", json!({"x": 400, "y": 0, "width": 50, "height": 100})).unwrap();
        app.select_tool("artboard");
        app.session.set_tool_option("selected", &json!([0, 1]));
        open(&mut app).unwrap();
        edit(&app, |v| v.size_choice = Some(ArtboardSizeChoice::Preset(300.0, 100.0)));
        ok(&mut app).unwrap();
        assert_eq!(boards(&app)[1], Rect::new(400.0, 0.0, 500.0, 300.0), "the portrait artboard gets the preset turned");
        open(&mut app).unwrap();
        edit(&app, |v| v.size_choice = Some(ArtboardSizeChoice::Orientation(false)));
        ok(&mut app).unwrap();
        assert_eq!((boards(&app)[1].width(), boards(&app)[1].height()), (100.0, 300.0), "already portrait: unchanged");
    }

    /// A Fit sets the artboard to the bounds and leaves the art even with Move Artwork on; the bounds
    /// measure all art and the selection; Undo restores the document.
    #[test]
    fn fit_sets_the_artboard_and_leaves_the_art() {
        let mut app = app();
        let id = app.run("shape.rectangle", json!({"x": 300, "y": 20, "width": 30, "height": 40})).unwrap()["id"].as_u64().unwrap();
        app.select_tool("artboard");
        app.session.set_tool_option("moveArt", &json!(true));
        open(&mut app).unwrap();
        let bounds = app.dialogs().unwrap().with(|h| h.get::<ArtboardOptionsDialog>().unwrap().setup.fit_bounds);
        let art = bounds[0].expect("art off every board counts");
        assert_eq!(bounds[1], app.selection_bounds());
        let before = app.session.doc().unwrap().doc.clone();
        edit(&app, |v| {
            v.set_rect(art);
            v.fit = true;
        });
        ok(&mut app).unwrap();
        assert_eq!(boards(&app)[0], art);
        let moved = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().x0;
        assert_eq!(moved, 300.0, "the art stays");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(*app.session.doc().unwrap().doc, *before);
    }

    /// Fit to Artwork Bounds and Fit to Selected Art in the dialog hold the brush art of a brushed stroke.
    #[test]
    fn the_artwork_bounds_hold_brush_art() {
        let mut app = app();
        app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap();
        app.run("brush.apply", json!({"name": "3 pt. Round"})).unwrap();
        app.select_tool("artboard");
        open(&mut app).unwrap();
        let bounds = app.dialogs().unwrap().with(|h| h.get::<ArtboardOptionsDialog>().unwrap().setup.fit_bounds);
        let art = bounds[0].expect("the rectangle counts");
        // The 3 pt nib paints 1.5 pt past the rectangle on each side.
        let off = [art.x0 - 98.5, art.y0 - 98.5, art.x1 - 121.5, art.y1 - 121.5];
        assert!(off.iter().fold(0.0, |most: f64, o| most.max(o.abs())) < 0.2, "{art:?}");
        assert_eq!(bounds[1], Some(art), "the selected rectangle is all the art");
    }

    /// Without art or selection both Fit entries are off, and Cancel leaves the document.
    #[test]
    fn fit_is_off_without_art_and_cancel_changes_nothing() {
        let mut app = app();
        open(&mut app).unwrap();
        let bounds = app.dialogs().unwrap().with(|h| h.get::<ArtboardOptionsDialog>().unwrap().setup.fit_bounds);
        assert_eq!(bounds, [None, None]);
        let before = app.session.doc().unwrap().doc.clone();
        set(&app, &[("width", json!(10))]).unwrap();
        let ctx = crate::testing::ui_context();
        app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, id()));
        assert!(!is_open(&app));
        assert_eq!(*app.session.doc().unwrap().doc, *before);
    }

    #[test]
    fn artboard_options_refuses_a_stale_draft_after_confirmed_revert() {
        let file = std::env::temp_dir().join(format!("vectorcraft-artboard-options-revert-{}.vectorcraft", std::process::id()));
        let path = file.to_string_lossy();
        let mut app = app();
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|err| err.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|err| err.to_string())));
        app.run("file.saveAs", json!({"path": path})).unwrap();
        let original = app.session.active().unwrap();
        let (uid, reverts, artboard) = (original.uid, original.reverts, original.doc.artboards[0].id);
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();

        open(&mut app).unwrap();
        set(&app, &[("name", json!("Stale Draft"))]).unwrap();
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let _ = std::fs::remove_file(&file);
        let reverted = app.session.active().unwrap();
        assert_eq!((reverted.uid, reverted.reverts, reverted.doc.artboards[0].id), (uid, reverts + 1, artboard));
        let undo = undo_len(&app);

        let answer = ok(&mut app);
        assert_eq!(app.session.active().unwrap().doc.artboards[0].name, "Artboard 1");
        assert_eq!(undo_len(&app), undo);
        assert_eq!(answer, Err("The document was reverted. Reopen this dialog to continue.".into()));
        assert!(is_open(&app));
        let host = app.dialogs().unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        assert_eq!(host.with(|h| h.get::<ArtboardOptionsDialog>().unwrap().value.name.clone()), "Stale Draft");
        host.with(|h| h.cancel_by_id(&ctx, id()));
        open(&mut app).unwrap();
        set(&app, &[("name", json!("Fresh Draft"))]).unwrap();
        ok(&mut app).unwrap();
        assert_eq!(app.session.active().unwrap().doc.artboards[0].name, "Fresh Draft");
    }

    /// Left and Right, with or without Shift, move the caret in Width and Height and leave the value; a digit typed
    /// where the caret went edits the number there. Up still steps the value (#11153).
    #[test]
    fn left_and_right_move_the_caret_in_width_and_height_and_leave_the_value() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers};

        for (label, want, stepped) in [("Width:", (2900.0, 150.0), "201 pt"), ("Height:", (200.0, 1950.0), "151 pt")] {
            let app = app();
            let document = app.session.active().unwrap().doc.clone();
            let undo = undo_len(&app);
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(1100.0, 1100.0));
            open(&mut panel.app()).unwrap();
            panel.frame();
            panel.click_role(label, Role::SPIN_BUTTON);
            let (shown, value) = (panel.value_role(label, Role::SPIN_BUTTON), actual_value(&panel));
            panel.key(Key::Home, Modifiers::NONE);
            for (key, mods) in [
                (Key::ArrowRight, Modifiers::SHIFT),
                (Key::ArrowLeft, Modifiers::SHIFT),
                (Key::ArrowRight, Modifiers::NONE),
                (Key::ArrowLeft, Modifiers::NONE),
                (Key::ArrowRight, Modifiers::NONE),
            ] {
                panel.key(key, mods);
                assert_eq!(panel.value_role(label, Role::SPIN_BUTTON), shown, "{key:?} with {mods:?} in {label} leaves the value shown");
                assert_eq!(actual_value(&panel), value, "{key:?} with {mods:?} in {label} leaves the dialog's value");
            }
            // The caret is after the first digit: "200" and "150" become "2900" and "1950".
            panel.type_text("9");
            panel.key(Key::Tab, Modifiers::NONE);
            panel.click("OK");
            panel.frame();
            assert!(!is_open(&panel.app()));
            {
                let app = panel.app();
                let rect = boards(&app)[0];
                assert_eq!((rect.width(), rect.height()), want, "the digit typed after Left and Right lands at the caret in {label}");
                assert_eq!(undo_len(&app), undo + 1);
            }
            panel.app().run("edit.undo", json!({})).unwrap();
            assert_eq!(panel.app().session.active().unwrap().doc, document);

            open(&mut panel.app()).unwrap();
            panel.frame();
            panel.click_role(label, Role::SPIN_BUTTON);
            panel.key(Key::ArrowUp, Modifiers::NONE);
            assert_eq!(panel.value_role(label, Role::SPIN_BUTTON).as_deref(), Some(stepped), "Up still steps {label} by one");
        }
    }
}
