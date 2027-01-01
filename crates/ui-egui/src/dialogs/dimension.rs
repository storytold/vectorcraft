//! Dimension Tool Options, the tool's control strip, and the Properties panel's Dimension section.
//! Dialog values are drafts until Save, which sets the style of new dimensions.
use crate::chrome::rank;
use crate::dialogs::tool_options::{ToolRows, set_options};
use crate::edits::apply_number;
use crate::font_library::LibraryFonts;
use crate::font_menu::{self, picker_settings, store_picker_settings};
use crate::panels::properties::{RowEdits, range_message};
use crate::panels::{color_key, live_run, srgba, stroke};
use crate::{VectorcraftApp, i18n};
use craft::behavior::{ColumnWidth, Proposal};
use craft::color_ui::ui::{ColorPickerDialog, ColorPickerResult};
use craft::font_manager::picker::{FamilySet, FontFilters, FontPicker, FontPickerSettings};
use craft::theme::variant::Tone;
use craft::theme::{Rgba, Srgba};
use craft::ui::buttons::Button;
use craft::ui::choice::{Checkbox, Segmented, Swatch};
use craft::ui::contract::overlay::{Dismiss, Outside};
use craft::ui::contract::{
    Bind, EditResponse, Entry, FieldLabelRole, LeastWidth, Overlay, POPOVER_PAD, Props as _, Show as _, ShowContainer as _, SideLabel, WrapWidth,
    pad_of,
};
use craft::ui::dialog::{
    DialogId, DialogResult, DialogStack, FieldRefusal, HeldAnswer, HeldOk, StackDialog, dialog_id, serde_fields, set_serde_field,
};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout::CellAlign;
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, FormCx, FormDialog, FormOutput, HostRequests, ResetFooter, ResetPick};
use craft::ui::pickers::Select;
use craft::ui::popover::Popover;
use craft::ui::runtime::env::{Env, Label};
use craft::ui::runtime::measure;
use craft::ui::runtime::overlay::CloseReason;
use craft::ui::runtime::requests::{ColorRequest, HostAnswer};
use craft::ui::sections::GroupBox;
use craft::ui::style::TypeRole;
use craft::ui::text::{NumberField, NumberOutput, TextField};
use egui::{Rect, Ui};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};
use vectorcraft_color::cms;
use vectorcraft_doc::dimension::{ArrowStyle, DimensionInk, DimensionInks, DimensionOptions};
use vectorcraft_doc::{Arrowhead, ColorMode, Document, NodeId};
use vectorcraft_engine::cmd::colormgmt::doc_cms;
use vectorcraft_engine::cmd::{dimension_cmyk_ink, dimension_option_paint};
use vectorcraft_text::FontDb;

/// The key of the Tool Options dialog: its id on the host and the name `ui.dialog.set` and the control channel know it by.
pub const KIND: &str = "dimensionOptions";

/// (value, label) of each choice.
type Choices = &'static [(&'static str, &'static str)];
const UNITS: Choices = &[
    ("in", "Inches"),
    ("mm", "Millimeters"),
    ("pt", "Points"),
    ("pc", "Picas"),
    ("px", "Pixels"),
    ("cm", "Centimeters"),
    ("m", "Meters"),
    ("ft", "Feet"),
    ("yd", "Yards"),
];
const LINE_TYPES: Choices = &[("solid", "Solid"), ("dashed", "Dashed"), ("dotted", "Dotted")];
/// One Arrow Style entry: the `arrowStyle` and `arrowHead` values it sets, and its name.
struct ArrowChoice {
    style: ArrowStyle,
    head: Option<Arrowhead>,
    name: &'static str,
}
impl ArrowChoice {
    /// The arrowhead the dimension line draws with this entry.
    fn drawn(&self) -> Option<Arrowhead> {
        self.head.clone().or_else(|| self.style.arrowhead())
    }
}
/// The Arrow Style entries: Filled, Open, Tick and None, then the other built-in stroke arrowheads
/// in the Stroke panel's order. A stroke arrowhead keeps `filled` as its `arrowStyle`, the head that
/// versions which do not read `arrowHead` draw when they draw the dimension again.
fn arrow_choices() -> Vec<ArrowChoice> {
    let named = [(ArrowStyle::Filled, "Filled"), (ArrowStyle::Open, "Open"), (ArrowStyle::Tick, "Tick"), (ArrowStyle::None, "None")];
    let heads = Arrowhead::ALL.into_iter().filter(|h| !named.iter().any(|(s, _)| s.arrowhead().as_ref() == Some(h)));
    named
        .into_iter()
        .map(|(style, name)| ArrowChoice { style, head: None, name })
        .chain(heads.map(|h| ArrowChoice { style: ArrowStyle::Filled, name: h.label(), head: Some(h) }))
        .collect()
}
const POSITIONS: Choices = &[("away", "Away from the Line"), ("between", "Between Line and Object")];
const ALIGNMENTS: Choices = &[("left", "Left"), ("center", "Center"), ("right", "Right")];
const SCALES: [&str; 11] = ["1:1", "1:2", "1:5", "1:10", "1:20", "1:50", "1:100", "1:200", "2:1", "5:1", "10:1"];
/// The kinds of dimension the strip switches between: (`mode` value, label).
const MODES: [(&str, &str); 3] = [("linear", "Linear"), ("angular", "Angular"), ("radial", "Radial")];
/// The floating strip's hint for each kind of dimension: linear, angular, radial.
const HINTS: [&str; 3] = [
    "Drag out from a segment, or click two points, then click to place.",
    "Drag out from a corner, or click two straight lines, then click to place.",
    "Drag out from a circle or arc for its radius, inwards for its diameter.",
];
/// Where the floating strip sits from the canvas corner.
const STRIP_OFFSET: egui::Vec2 = egui::vec2(24.0, 24.0);

/// The columns of the dialog's fields.
const FIELD_PAIR: [ColumnWidth; 2] = [ColumnWidth::fill(1.0), ColumnWidth::fill(1.0)];

/// The option a number field edits.
type NumSlot = fn(&mut DimensionOptions) -> &mut f64;

/// A number field of the options: its labels, the number it edits and the range and unit it shows.
#[derive(Clone, Copy)]
struct Num {
    /// The label beside the field.
    label: &'static str,
    /// The field's accessible name, which starts with the label.
    name: &'static str,
    /// The part of the dimension whose title the accessible name adds, for a field that shares its label with another.
    part: Option<&'static str>,
    slot: NumSlot,
    min: f64,
    max: f64,
    unit: &'static str,
}
const LINE_WEIGHT: Num =
    Num { label: "Line Weight", name: "Line Weight", part: None, slot: |o| &mut o.line_weight, min: 0.1, max: 100.0, unit: "pt" };
const ARROW_SCALE: Num =
    Num { label: "Arrow Scale", name: "Arrow Scale", part: None, slot: |o| &mut o.arrow_scale, min: 1.0, max: 1000.0, unit: "%" };
const EXTENSION_WEIGHT: Num = Num {
    label: "Line Weight",
    name: "Line Weight",
    part: Some("Extension Lines"),
    slot: |o| &mut o.extension_weight,
    min: 0.1,
    max: 100.0,
    unit: "pt",
};
const EXTENSION_OFFSET: Num =
    Num { label: "Offset", name: "Offset", part: Some("Extension Lines"), slot: |o| &mut o.extension_offset, min: 0.0, max: 10000.0, unit: "pt" };
const EXTENSION_LENGTH: Num =
    Num { label: "Extension", name: "Extension Length", part: None, slot: |o| &mut o.extension_length, min: 0.0, max: 10000.0, unit: "pt" };
const FONT_SIZE: Num = Num { label: "Font Size", name: "Font Size", part: None, slot: |o| &mut o.font_size, min: 1.0, max: 1000.0, unit: "pt" };
const TEXT_OFFSET: Num =
    Num { label: "Offset", name: "Offset", part: Some("Dimension Text"), slot: |o| &mut o.text_offset, min: 0.0, max: 10000.0, unit: "pt" };

/// The accessible name of a control that shares its visible `label` with another: the label, then `part`, the title of
/// what the control belongs to. Both are translated.
fn named(label: &str, part: &str) -> String {
    format!("{label}, {part}")
}

/// A colour of the options: the swatch's name where it has no caption, the title of the part of the dimension it
/// colors, the key its picker request carries and the colour it edits.
#[derive(Clone, Copy)]
struct Tint {
    name: &'static str,
    part: &'static str,
    key: &'static str,
    slot: fn(&mut DimensionOptions) -> &mut [u8; 3],
    ink: fn(&DimensionInks) -> Option<DimensionInk>,
}
const LINE_TINT: Tint = Tint { name: "Line Color", part: "Dimension Lines", key: "lineColor", slot: |o| &mut o.line_color, ink: |inks| inks.line };
const EXTENSION_TINT: Tint = Tint {
    name: "Extension Line Color",
    part: "Extension Lines",
    key: "extensionColor",
    slot: |o| &mut o.extension_color,
    ink: |inks| inks.extension,
};
const TEXT_TINT: Tint = Tint { name: "Text Color", part: "Dimension Text", key: "textColor", slot: |o| &mut o.text_color, ink: |inks| inks.text };
const TINTS: [Tint; 3] = [LINE_TINT, EXTENSION_TINT, TEXT_TINT];

/// What the rows report to their caller, and whether they draw colors as a CMYK document prints them.
#[derive(Default)]
struct Edited {
    /// The active document is in CMYK mode, so the swatches draw the colors the dimension paints with.
    cmyk: bool,
    /// The fields of a part stand one to a line at any width.
    one_column: bool,
    inks: DimensionInks,
    /// A control other than a number field or the Scale field changed a value.
    set: bool,
    /// What the number fields and the Scale field reported.
    typed: RowEdits,
    /// The number fields' edits of the pass, with the number each one edits.
    numbers: Vec<(NumSlot, EditResponse<Option<f64>>)>,
    /// A swatch asked for a colour picker.
    pick: Option<ColorRequest>,
}

/// The colour picker of the Properties panel's Dimension or Tool Options section, and the swatch, document and style it
/// edits.
#[derive(Clone, Debug)]
pub(crate) struct Pick {
    /// The open colour picker.
    pub id: DialogId,
    /// The key of the swatch that asked.
    pub key: String,
    /// The document and loaded contents that were active when the picker opened.
    pub document: (u64, u64),
    /// The dimension the colour goes to, or `None` for the style of new dimensions.
    pub target: Option<NodeId>,
    /// The ink the picker's swatches preview; `pump` keeps its profiles those of the document.
    pub ink: PickedInk,
}

/// The saved ink of the swatch a Properties picker opened on, and the profiles of the document it opened in, which the
/// picker's swatches draw through while another document is active.
#[derive(Clone, Debug)]
pub(crate) struct PickedInk {
    saved: Option<DimensionInk>,
    profiles: Arc<RwLock<Arc<cms::Cms>>>,
}

impl PickedInk {
    fn new(saved: Option<DimensionInk>, doc: &Document) -> Self {
        PickedInk { saved, profiles: Arc::new(RwLock::new(doc_cms(doc))) }
    }

    /// The color a swatch showing `color` draws: the paint the dimension takes from it in its document.
    pub(super) fn printed(&self, color: Srgba) -> Srgba {
        let profiles = self.profiles.read().unwrap_or_else(PoisonError::into_inner).clone();
        cms::with_active(profiles, || printed_picker_color(color, self.saved))
    }

    /// Takes the profiles `doc` has now; whether they changed.
    fn follow(&self, doc: &Document) -> bool {
        let now = doc_cms(doc);
        let mut profiles = self.profiles.write().unwrap_or_else(PoisonError::into_inner);
        let changed = !Arc::ptr_eq(&profiles, &now);
        *profiles = now;
        changed
    }
}

/// The Tool Options dialog: a draft of the style that Save files for the app to set on the tool. Its body takes
/// nothing from the app, so everything it draws is taken when it opens.
pub(crate) struct DimensionDialog {
    id: DialogId,
    draft: DimensionOptions,
    /// The style the dialog opened with, which the footer's Reset restores.
    opened: DimensionOptions,
    font: FontPickerSettings,
    /// The settings the app holds, to tell when the picker changed them.
    font_stored: FontPickerSettings,
    filters: FontFilters,
    /// The user's font library, whose filters the family picker offers. `pump` keeps it current.
    library: Arc<LibraryFonts>,
    requests: HostRequests,
    held: HeldAnswer<DimensionOptions>,
    document: Option<(u64, u64)>,
    /// The active document is in CMYK mode, so the swatches draw the colors the dimension paints with. `pump` keeps it current.
    cmyk: bool,
}

impl DimensionDialog {
    /// The dialog over `style`, tied to the document it opened for and its color mode.
    fn new(style: DimensionOptions, font: FontPickerSettings, library: Arc<LibraryFonts>, document: Option<(u64, u64)>, cmyk: bool) -> Self {
        DimensionDialog {
            id: dialog_id(KIND),
            draft: style.clone(),
            opened: style,
            font_stored: font.clone(),
            font,
            filters: FontFilters::default(),
            library,
            requests: HostRequests::new(),
            held: HeldAnswer::new(),
            document,
            cmyk,
        }
    }

    /// The picker settings as (the app's, the picker's) when the picker changed them since the last call.
    fn font_change(&mut self) -> Option<(FontPickerSettings, FontPickerSettings)> {
        if self.font == self.font_stored {
            return None;
        }
        let before = std::mem::replace(&mut self.font_stored, self.font.clone());
        Some((before, self.font.clone()))
    }
}

impl StackDialog for DimensionDialog {
    type Result = DimensionOptions;

    fn id(&self) -> DialogId {
        self.id
    }

    fn key(&self) -> Option<&str> {
        Some(KIND)
    }

    /// Files the draft as Save does, and closes with it once `pump` accepted it.
    fn confirm(&mut self, _: &egui::Context) -> Option<DimensionOptions> {
        if self.held.is_accepted() {
            return self.held.finish();
        }
        if self.held.is_waiting() || read(&self.draft).is_err() {
            return None;
        }
        self.held.file(self.draft.clone());
        None
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.held.state()
    }

    fn json_fields(&self) -> Option<Value> {
        serde_fields(&self.draft)
    }

    super::batch::sets_all_or_none!(draft);

    /// For `ui.dialog.set`, as the Arrow Style menu sets them: an `arrowStyle` set alone draws that style's own head,
    /// and a built-in head set as `arrowHead` sets both values of its Arrow Style entry (`tick` with no `arrowHead` for
    /// `Slash`, `filled` with `Barbed` for `Barbed`). The default style has no `arrowHead` field and still takes one.
    fn set_json_field(&mut self, _: &egui::Context, field: &str, value: Value) -> Result<(), String> {
        match field {
            "arrowStyle" => {
                let mut draft = self.draft.clone();
                draft.arrow_head = None;
                set_serde_field(&mut draft, field, value)?;
                self.draft = draft;
            }
            "arrowHead" if value.is_null() => self.draft.arrow_head = None,
            "arrowHead" => {
                let head = built_in_head(&value);
                let choice = arrow_choices().into_iter().find(|ch| head.is_some() && ch.drawn() == head);
                let choice = choice.ok_or_else(|| FieldRefusal::Rejects(&value).message(field))?;
                self.draft.arrow_style = choice.style;
                self.draft.arrow_head = choice.head;
            }
            _ => set_serde_field(&mut self.draft, field, value)?,
        }
        Ok(())
    }

    fn take_color_request(&mut self) -> Option<ColorRequest> {
        self.requests.take_color()
    }

    fn answer_color(&mut self, key: &str, color: Srgba) {
        self.requests.answer_color(key, color);
    }

    fn cancelled(&mut self, _: &egui::Context) {
        self.requests.cancel();
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<DimensionOptions>> {
        let DimensionDialog { draft, opened, font, filters, library, requests, held, cmyk, .. } = self;
        let cmyk = *cmyk;
        let sets: Vec<_> = library.family_sets().collect();
        let finish = held.is_accepted();
        let reset = ResetFooter::new(ui, None, true);
        let refused = held.refusal().map(|(reason, at)| (reason.clone(), at.clone()));
        let invalid = read(draft).err();
        let mut dialog = FormDialog::new(tl!("Dimension Tool Options"), Bind::bound(&mut *draft))
            .ok_label(tl!("Save"))
            .ok_enabled(invalid.is_none() && !held.is_waiting())
            .accept_stays_open(true)
            .opening(opened.clone())
            .answers(requests.take_answers());
        if let Some(reason) = invalid {
            dialog = dialog.ok_reason(reason);
        }
        let shown = dialog.show(ui, |ui, form, o| {
            // A measuring run closes nothing: the real run of the pass makes the close.
            if finish && !measure::active(ui.ctx()) {
                form.request_close_as(CloseReason::Activated);
            }
            dialog_rows(ui, form, o, &mut FontList { settings: &mut *font, filters: &mut *filters, sets: &sets }, refused.as_ref(), cmyk)
        });
        let FormOutput { closed, picked, requests: filed, .. } = shown;
        requests.extend(filed);
        if reset.pick(picked) == Some(ResetPick::Accept) && read(draft).is_ok() {
            held.file(draft.clone());
        }
        // The refusal shows until the values it refused change.
        if held.refusal().is_some_and(|(_, at)| *at != *draft) {
            held.clear_refusal();
        }
        match closed {
            None => None,
            Some(CloseReason::Activated) if finish => Some(held.finish().map_or(DialogResult::Cancel, DialogResult::Ok)),
            Some(_) => {
                requests.cancel();
                Some(DialogResult::Cancel)
            }
        }
    }
}

/// Opens the Tool Options on the tool's current style.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    if app.session.tool_id() == "dimension" && app.session.tool_busy() {
        app.run("tool.select", json!({"tool":"selection"}))?;
        app.run("tool.select", json!({"tool":"dimension"}))?;
    }
    let o = new_style(app);
    let document = app.session.active().map(|state| (state.uid, state.reverts));
    let library = crate::font_library::fonts(app);
    let dialog = DimensionDialog::new(o, picker_settings(app), library, document, crate::panels::color::cmyk_document(app));
    let dialogs = app.dialogs().ok_or("no window")?;
    dialogs.with(|host| host.open(dialog));
    Ok(json!({"dialog":KIND}))
}

/// Runs once a frame: sets the tool's style from a Save the dialog filed and answers it, keeps the family picker's
/// settings, and applies the colour the Properties section's picker answered.
/// Keeps the dialog's color mode and font library current and requests a repaint when one of them changes.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(dialogs) = app.dialogs() else { return };
    let id = dialog_id(KIND);
    let cmyk = crate::panels::color::cmyk_document(app);
    let library = app.font_library.current();
    let (filed, font) = dialogs.with(|host| match host.get_mut_by_id::<DimensionDialog>(id) {
        Some(dialog) => {
            if dialog.cmyk != cmyk {
                dialog.cmyk = cmyk;
                ctx.request_repaint();
            }
            if !Arc::ptr_eq(&dialog.library, library) {
                dialog.library = Arc::clone(library);
                library.keep_known_sets(&mut dialog.filters.sets);
                ctx.request_repaint();
            }
            let document = dialog.document;
            let filed = dialog.held.take().map(|style| {
                let picked = (style.font_family != dialog.opened.font_family).then(|| style.font_family.clone());
                (style, document, picked)
            });
            (filed, dialog.font_change())
        }
        None => (None, None),
    });
    if let Some((before, after)) = font {
        store_picker_settings(app, &before, after);
    }
    if let Some((style, document, picked)) = filed {
        let active = app.session.active().map(|state| (state.uid, state.reverts));
        let answer = if app.session.prefs.dimension_options_per_document && document != active {
            Err(Label::from("The active document changed. Reopen Dimension Tool Options to save its measurements."))
        } else {
            app.run("tool.setOption", json!({"tool":"dimension","values":{"style":style}})).map(drop).map_err(Label::from)
        };
        // `tool.setOption` is none of the commands that note a font as recent.
        if let (Ok(()), Some(family)) = (&answer, picked) {
            app.note_recent_font(&family);
        }
        dialogs.with(|host| {
            if let Some(dialog) = host.get_mut_by_id::<DimensionDialog>(id) {
                dialog.held.answer(answer);
            }
        });
    }
    let Some(pick) = app.object_dialogs.dimension.clone() else { return };
    if let Some(source) = app.session.documents().iter().find(|st| st.uid == pick.document.0)
        && pick.ink.follow(&source.doc)
    {
        ctx.request_repaint();
    }
    let Some(finished) = dialogs.with(|host| host.take_by_id::<ColorPickerDialog>(pick.id)) else { return };
    app.object_dialogs.dimension = None;
    let Some(ColorPickerResult { picked, .. }) = finished.ok() else { return };
    let Some(source) = app.session.active().filter(|st| st.uid == pick.document.0) else {
        app.status("The active document changed while the Color Picker was open");
        return;
    };
    if source.reverts != pick.document.1 {
        app.status("The document was reverted. Reopen this dialog to continue.");
        return;
    }
    let style = match pick.target {
        Some(id) => options_of(app, id),
        None => Some(new_style(app)),
    };
    if let Some(mut o) = style
        && set_color(&mut o, &pick.key, picked.color)
    {
        match pick.target {
            Some(id) => update(app, id.0, &o),
            None => {
                if let Err(e) = save_tool_style(app, "dimension", Map::from_iter([(STYLE.into(), json!(o))])) {
                    app.status(e);
                }
            }
        }
    }
}

/// The style of new dimensions.
fn new_style(app: &vectorcraft_ui_dialogs::VectorcraftApp) -> DimensionOptions {
    let style = app.session().tool_options_of("dimension")["style"].clone();
    serde_json::from_value(style).unwrap_or_default()
}

/// The built-in stroke arrowhead `value` names. Only a short name is read: a draft may hold anything.
fn built_in_head(value: &Value) -> Option<Arrowhead> {
    let name = value.as_str().filter(|name| name.len() <= 64)?;
    serde_json::from_value::<Arrowhead>(Value::String(name.into())).ok().filter(|h| !matches!(h, Arrowhead::Custom(_)))
}

fn read(o: &DimensionOptions) -> Result<(), String> {
    o.validate()
}

/// Writes `color` into the colour the swatch `key` edits; whether `key` names one.
fn set_color(o: &mut DimensionOptions, key: &str, color: Srgba) -> bool {
    let Some(tint) = TINTS.iter().find(|tint| tint.key == key) else { return false };
    *(tint.slot)(o) = option_bytes(color);
    true
}

fn option_bytes(color: Srgba) -> [u8; 3] {
    let Rgba([r, g, b, _]) = color.to_rgba();
    [r, g, b]
}

pub(super) fn printed_picker_color(color: Srgba, ink: Option<DimensionInk>) -> Srgba {
    let rgb = option_bytes(color);
    if let Some(ink) = ink.filter(|ink| ink.option == rgb && dimension_cmyk_ink(ink.color)) {
        return srgba(&ink.color);
    }
    let settings = color_key();
    CMYK_SWATCHES.with_borrow_mut(|colors| {
        if colors.len() >= CMYK_SWATCH_CACHE_MAX && !colors.contains_key(&(settings, rgb)) {
            colors.clear();
        }
        *colors.entry((settings, rgb)).or_insert_with(|| dimension_option_paint(rgb, ColorMode::Cmyk).color().map_or(color, |paint| srgba(&paint)))
    })
}

/// Runs `dimension.update` with the whole style, or reports why it is not one.
fn update(app: &mut VectorcraftApp, id: u64, o: &DimensionOptions) {
    let ran = read(o).and_then(|()| app.run("dimension.update", json!({"ids":[id],"options":o})).map(drop));
    if let Err(e) = ran {
        app.status(e);
    }
}

/// What the dialog's family picker draws with.
struct FontList<'a> {
    settings: &'a mut FontPickerSettings,
    filters: &'a mut FontFilters,
    sets: &'a [FamilySet<'a>],
}

/// The fields of one part of a dimension's style, under the heading `title`.
struct Part {
    title: &'static str,
    rows: fn(&mut Ui, &mut DimensionOptions, &mut Edited, &mut FontList<'_>),
}

const UNITS_AND_SCALE: &str = "Units & Scale";

/// The parts of a dimension's style, for the dialog and the Properties panel's Tool Options section.
const PARTS: [Part; 4] = [
    Part { title: UNITS_AND_SCALE, rows: |ui, o, e, _| units_fields(ui, o, e) },
    Part { title: "Dimension Lines", rows: |ui, o, e, _| line_fields(ui, o, e) },
    Part { title: "Extension Lines", rows: |ui, o, e, _| extension_fields(ui, o, e) },
    Part { title: "Dimension Text", rows: text_fields },
];

fn units_fields(ui: &mut Ui, o: &mut DimensionOptions, e: &mut Edited) {
    field_grid(ui, tl!("Units & Scale"), e.one_column, |ui| {
        units_row(ui, o, e);
        precision_row(ui, o, e);
        scale_rows(ui, o, e);
    });
    e.set |= check_row(ui, "Hide Units", &mut o.hide_units);
}

fn line_fields(ui: &mut Ui, o: &mut DimensionOptions, e: &mut Edited) {
    field_grid(ui, tl!("Dimension Lines"), e.one_column, |ui| {
        number_row(ui, o, e, LINE_WEIGHT);
        e.set |= choose_in(ui, "Line Type", Some("Dimension Lines"), LINE_TYPES, &mut o.line_type);
        arrow_style_row(ui, o, e);
        number_row(ui, o, e, ARROW_SCALE);
        captioned_color_row(ui, o, e, LINE_TINT);
    });
}

fn extension_fields(ui: &mut Ui, o: &mut DimensionOptions, e: &mut Edited) {
    field_grid(ui, tl!("Extension Lines"), e.one_column, |ui| {
        number_row(ui, o, e, EXTENSION_WEIGHT);
        e.set |= choose_in(ui, "Line Type", Some("Extension Lines"), LINE_TYPES, &mut o.extension_type);
        number_row(ui, o, e, EXTENSION_OFFSET);
        number_row(ui, o, e, EXTENSION_LENGTH);
        captioned_color_row(ui, o, e, EXTENSION_TINT);
    });
    e.set |= check_row(ui, "Hide Extension Lines", &mut o.hide_extensions);
}

fn text_fields(ui: &mut Ui, o: &mut DimensionOptions, e: &mut Edited, font: &mut FontList<'_>) {
    field_grid(ui, tl!("Dimension Text"), e.one_column, |ui| {
        font_rows(ui, o, e, font);
        number_row(ui, o, e, FONT_SIZE);
        captioned_color_row(ui, o, e, TEXT_TINT);
        e.set |= choose(ui, "Position", POSITIONS, &mut o.text_position);
        number_row(ui, o, e, TEXT_OFFSET);
        e.set |= choose(ui, "Alignment", ALIGNMENTS, &mut o.text_alignment);
    });
}

/// The option that holds the style of new dimensions.
const STYLE: &str = "style";

/// Saves the style of new dimensions, including measurement fields only when they changed.
fn save_tool_style(app: &mut vectorcraft_ui_dialogs::VectorcraftApp, tool: &str, mut values: Map<String, Value>) -> Result<(), String> {
    const MEASUREMENT_KEYS: [&str; 3] = ["units", "precision", "scale"];
    let current = json!(new_style(app));
    if let Some(style) = values.get_mut(STYLE).and_then(Value::as_object_mut)
        && MEASUREMENT_KEYS.iter().all(|&key| style.get(key) == current.get(key))
    {
        for key in MEASUREMENT_KEYS {
            style.remove(key);
        }
    }
    set_options(app, tool, values)
}

/// The style of new dimensions as one value of a Tool Options section, which [`tool_style`] draws.
pub(crate) fn rows(app: &vectorcraft_ui_dialogs::VectorcraftApp) -> ToolRows {
    let mut fields = DialogFields::new();
    fields.set(STYLE, FieldValue::Json(json!(new_style(app))));
    ToolRows::new(Vec::new(), fields, save_tool_style)
}

/// Draws the style of new dimensions that `fields` hold as the dialog's fields, in a section for each part, and returns
/// what they reported. A swatch opens a color picker, whose color [`pump`] saves.
pub(crate) fn tool_style(app: &mut VectorcraftApp, ui: &mut Ui, fields: &mut DialogFields) -> RowEdits {
    let Some(FieldValue::Json(style)) = fields.get(STYLE) else { return RowEdits::default() };
    let mut o: DimensionOptions = serde_json::from_value(style.clone()).unwrap_or_default();
    let mut edited = Edited { cmyk: crate::panels::color::cmyk_document(app), one_column: true, ..Edited::default() };
    let mut hold = font_menu::hold(app);
    let before = hold.settings.clone();
    let sets = font_menu::family_sets(hold.document.as_deref(), &hold.recently_added, &hold.library);
    let mut font = FontList { settings: &mut hold.settings, filters: &mut hold.filters, sets: &sets };
    for part in PARTS {
        crate::panels::section(tl!(part.title)).show(ui, |ui, _| (part.rows)(ui, &mut o, &mut edited, &mut font));
    }
    hold.store(app, &before);
    fields.set(STYLE, FieldValue::Json(json!(o)));
    let Edited { cmyk, inks, set, mut typed, pick, .. } = edited;
    if let Some(request) = pick {
        open_picker(app, request, None, &inks, cmyk);
    }
    typed.committed |= set;
    typed
}

/// Opens the color picker that `request` asks for, over the color of the dimension `target` or of new dimensions.
fn open_picker(app: &mut VectorcraftApp, request: ColorRequest, target: Option<NodeId>, inks: &DimensionInks, cmyk: bool) {
    let Some(source) = app.session.active() else { return };
    let Some(dialogs) = app.dialogs() else { return };
    let document = (source.uid, source.reverts);
    let key = request.key.clone();
    let saved = TINTS.iter().find(|tint| tint.key == key).and_then(|tint| (tint.ink)(inks));
    let ink = PickedInk::new(saved, &source.doc);
    let preview = super::color_picker::SwatchPreview::Dimension(Some(ink.clone()));
    let picker = super::color_picker::with_swatch_view(app, ColorPickerDialog::from_request(request), cmyk, None, preview);
    let id = dialogs.with(|host| host.open(picker));
    app.object_dialogs.dimension = Some(Pick { id, key, document, target, ink });
}

/// The rows of the dialog's body, in a box for each part of a dimension, with the colors drawn as [`Edited::cmyk`]
/// says. Returns whether the draft can be saved.
fn dialog_rows(
    ui: &mut Ui,
    form: &mut FormCx<'_, '_>,
    o: &mut DimensionOptions,
    font: &mut FontList<'_>,
    refused: Option<&(Label, DimensionOptions)>,
    cmyk: bool,
) -> bool {
    for answer in form.take_answers() {
        if let HostAnswer::Color { key, color, .. } = answer {
            set_color(o, &key, color);
        }
    }
    let mut edited = Edited { cmyk, ..Edited::default() };
    for part in PARTS {
        GroupBox::new(tl!(part.title), None).show(ui, |ui, _| {
            (part.rows)(ui, o, &mut edited, font);
            if part.title == UNITS_AND_SCALE {
                Text::new(tl!("Drawing : real size — 1:10 labels 1 unit on the page as 10.")).role(TypeRole::Caption).shade(Shade::Faint).show(ui);
            }
        });
    }
    if let Some(request) = edited.pick {
        form.requests().request_color(request);
    }
    match read(o) {
        Ok(()) => {
            let sample = o.label(72.0, false).unwrap_or_default();
            Text::new(format!("{} {sample}", i18n::colon(tl!("Preview (1 inch on the page)")))).show(ui);
        }
        Err(reason) => {
            Text::new(reason).show(ui);
        }
    }
    if Button::new(tl!("Reset")).show(ui).clicked() {
        *o = DimensionOptions::default();
    }
    // The host's refusal of the held Save stays under the rows until the values change.
    if let Some((reason, at)) = refused
        && *at == *o
    {
        Notice::new(Tone::Bad, reason.clone()).layout(NoticeLayout::Inline).show(ui);
    }
    read(o).is_ok()
}

/// The fields of the box `title`, two to a line, or one to a line with `one_column` or where the window is too narrow
/// for two. The captions one above another share a label column.
fn field_grid(ui: &mut Ui, title: &'static str, one_column: bool, mut fields: impl FnMut(&mut Ui)) {
    let columns = if one_column { &FIELD_PAIR[..1] } else { &FIELD_PAIR[..] };
    FieldGroup::new(title).show(ui, |ui, _| {
        Row::new().wrap_width(WrapWidth::Room).show(ui, |ui, _| {
            Grid::new(columns).cells(CellAlign::Top).show(ui, |ui, _| fields(ui));
        });
    });
}

/// A labelled dropdown over `choices`, whose values are the serde names of `slot`'s type; whether it changed `slot`.
fn choose<T: Serialize + DeserializeOwned>(ui: &mut Ui, label: &'static str, choices: Choices, slot: &mut T) -> bool {
    choose_in(ui, label, None, choices, slot)
}

/// [`choose`] for a dropdown that shares its label with another: its accessible name adds the title `part`.
fn choose_in<T: Serialize + DeserializeOwned>(ui: &mut Ui, label: &'static str, part: Option<&'static str>, choices: Choices, slot: &mut T) -> bool {
    let entries: Vec<Entry<String>> = choices.iter().map(|&(value, name)| Entry::new(value.to_owned(), tl!(name).to_owned())).collect();
    let current = serde_json::to_value(&*slot).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
    let role = if part.is_none() { FieldLabelRole::Names } else { FieldLabelRole::Describes };
    let name = part.map_or_else(|| tl!(label).to_owned(), |part| named(tl!(label), tl!(part)));
    let mut picked = None;
    Field::new(tl!(label))
        .side(SideLabel::new().role(role))
        .show(ui, |ui, _| picked = Select::new(name.clone(), Bind::given(current.clone()), &entries).show(ui).events.committed().cloned());
    match picked.and_then(|name| serde_json::from_value(Value::String(name)).ok()) {
        Some(value) => {
            *slot = value;
            true
        }
        None => false,
    }
}

fn check_row(ui: &mut Ui, label: &'static str, value: &mut bool) -> bool {
    let picked = Checkbox::new(Bind::given(*value)).label(tl!(label)).show(ui).events.committed().copied();
    if let Some(on) = picked {
        *value = on;
    }
    picked.is_some()
}

/// A labelled number field over the number `num` names. The value goes into `o` as it is edited and the field's
/// edits go to `e`, for a caller that applies gestures itself.
fn number_row(ui: &mut Ui, o: &mut DimensionOptions, e: &mut Edited, num: Num) {
    let value = *(num.slot)(o);
    let mut out = None;
    // A field whose visible label repeats another's adds its part of the dimension to its name, so the label only
    // describes it.
    let role = if num.name == num.label && num.part.is_none() { FieldLabelRole::Names } else { FieldLabelRole::Describes };
    let name = num.part.map_or_else(|| tl!(num.name).to_owned(), |part| named(tl!(num.name), tl!(part)));
    Field::new(tl!(num.label)).side(SideLabel::new().role(role)).show(ui, |ui, _| {
        let field = NumberField::new(name.clone(), Bind::given(Some(value))).range(num.min..=num.max).unit(num.unit).fixed_decimals(2);
        out = Some(field.show(ui));
    });
    if let Some(NumberOutput { edit, out_of_range, .. }) = out {
        e.typed.note(&edit.events, edit.unparsed, out_of_range);
        if let Some(Some(v)) = edit.events.landed().copied() {
            *(num.slot)(o) = v;
        }
        e.numbers.push((num.slot, edit));
    }
}

/// How many option colors [`CMYK_SWATCHES`] holds before it starts again.
const CMYK_SWATCH_CACHE_MAX: usize = 64;

thread_local! {
    /// The display colors of the CMYK paints of option colors, by color settings key and option color.
    static CMYK_SWATCHES: RefCell<HashMap<(u64, [u8; 3]), Srgba>> = RefCell::default();
}

/// A colour swatch over the colour of `tint`, with the accessible name `name`; a click asks for a picker through `e`. With [`Edited::cmyk`] the
/// swatch draws the color `dimension.update` paints the option color with under the current color settings
/// ([`dimension_option_paint`]: its CMYK conversion, black as K only). Artwork drawn before a color settings change
/// keeps its inks until the dimension is drawn again. The swatch still reports and picks the stored RGB color.
fn color_row(ui: &mut Ui, o: &mut DimensionOptions, e: &mut Edited, tint: Tint, name: impl Into<Label>) {
    let [r, g, b] = *(tint.slot)(o);
    let stored = Srgba::from(Rgba::rgb(r, g, b));
    let drawn = if e.cmyk { printed_picker_color(stored, (tint.ink)(&e.inks)) } else { stored };
    let swatch = Swatch::new(name, stored).drawn(drawn).picker(tint.key).show(ui);
    if let Some(request) = swatch.pick_color {
        e.pick = Some(request);
    }
}

/// A [`color_row`] after the caption Color, for the dialog. Its name is the caption and the part of the dimension.
fn captioned_color_row(ui: &mut Ui, o: &mut DimensionOptions, e: &mut Edited, tint: Tint) {
    Field::new(tl!("Color"))
        .side(SideLabel::new().role(FieldLabelRole::Describes))
        .show(ui, |ui, _| color_row(ui, o, e, tint, named(tl!("Color"), tl!(tint.part))));
}

fn units_row(ui: &mut Ui, o: &mut DimensionOptions, e: &mut Edited) {
    e.set |= choose(ui, "Units", UNITS, &mut o.units);
}

fn precision_row(ui: &mut Ui, o: &mut DimensionOptions, e: &mut Edited) {
    let entries: Vec<Entry<usize>> = (0..=6).map(|n| Entry::new(n, n.to_string())).collect();
    let mut picked = None;
    Field::new(tl!("Precision"))
        .show(ui, |ui, _| picked = Select::new(tl!("Precision"), Bind::given(o.precision), &entries).show(ui).events.committed().copied());
    if let Some(precision) = picked {
        o.precision = precision;
        e.set = true;
    }
}

/// The drawing:real scale as text, and the presets.
fn scale_rows(ui: &mut Ui, o: &mut DimensionOptions, e: &mut Edited) {
    let presets: Vec<Entry<String>> = SCALES.iter().map(|&scale| Entry::new(scale.to_owned(), scale)).collect();
    Field::new(tl!("Scale")).show(ui, |ui, _| {
        let edit = TextField::new(tl!("Scale"), Bind::bound(&mut o.scale)).show(ui);
        e.typed.note(&edit.events, edit.unparsed, None);
    });
    let mut picked = None;
    Field::new(tl!("Presets")).side(SideLabel::new().role(FieldLabelRole::Describes)).show(ui, |ui, _| {
        let select = Select::new(named(tl!("Presets"), tl!("Scale")), Bind::given(o.scale.clone()), &presets).placeholder(tl!("Presets"));
        picked = select.show(ui).events.committed().cloned();
    });
    if let Some(scale) = picked {
        o.scale = scale;
        e.set = true;
    }
}

/// The weight and color of a line, for the Properties section.
fn line_row(ui: &mut Ui, o: &mut DimensionOptions, e: &mut Edited, weight: Num, tint: Tint) {
    Row::new().wrap(true).show(ui, |ui, _| {
        number_row(ui, o, e, weight);
        color_row(ui, o, e, tint, tl!(tint.name));
    });
}

/// The Arrow Style dropdown: Filled, Open, Tick and None, then the other built-in stroke arrowheads. Each style
/// shows a drawn preview of its arrowhead before its name, in the open list and in the closed field.
fn arrow_style_row(ui: &mut Ui, o: &mut DimensionOptions, e: &mut Edited) {
    let choices = arrow_choices();
    let entries: Vec<Entry<Option<usize>>> =
        choices.iter().enumerate().map(|(at, ch)| Entry::new(Some(at), stroke::builtin_arrow_name(ch.name).to_owned())).collect();
    let drawn = o.arrowhead();
    let shown = choices.iter().position(|ch| ch.drawn() == drawn);
    let mut picked = None;
    Field::new(tl!("Arrow Style")).show(ui, |ui, _| {
        picked = Select::new(tl!("Arrow Style"), Bind::given(shown), &entries)
            .picture(|at, cx, rect| {
                if let Some(ch) = (*at).and_then(|at| choices.get(at)) {
                    stroke::arrow_thumb(cx, rect, ch.drawn().as_ref(), false);
                }
            })
            .show(ui)
            .events
            .committed()
            .copied();
    });
    if let Some(ch) = picked.flatten().and_then(|at| choices.get(at)) {
        o.arrow_style = ch.style;
        o.arrow_head = ch.head.clone();
        e.set = true;
    }
}

/// The dimension text's family and style.
fn font_rows(ui: &mut Ui, o: &mut DimensionOptions, e: &mut Edited, font: &mut FontList<'_>) {
    let catalog = FontDb::global().catalog();
    Field::new(tl!("Font Family")).show(ui, |ui, _| {
        let before = o.font_family.clone();
        let picked = FontPicker::new(tl!("Font Family"), Bind::bound(&mut o.font_family), catalog)
            .settings(Bind::bound(&mut *font.settings))
            .filters(Bind::bound(&mut *font.filters))
            .sets(font.sets)
            .properties(true)
            .preview_text("123.45")
            .show(ui)
            .picked_style;
        if o.font_family != before || picked.is_some() {
            o.font_style = picked.unwrap_or_else(|| "Regular".to_owned());
            e.set = true;
        }
    });
    let styles = FontDb::global().styles(&o.font_family);
    let entries: Vec<Entry<String>> = styles.iter().map(|style| Entry::new(style.clone(), style.clone())).collect();
    Field::new(tl!("Font Style")).show(ui, |ui, _| {
        if let Some(style) = Select::new(tl!("Font Style"), Bind::given(o.font_style.clone()), &entries).show(ui).events.committed().cloned() {
            o.font_style = style;
            e.set = true;
        }
    });
}

/// The text's size and color, its position and its alignment, for the Properties section.
fn text_rows(ui: &mut Ui, o: &mut DimensionOptions, e: &mut Edited) {
    line_row(ui, o, e, FONT_SIZE, TEXT_TINT);
    e.set |= choose(ui, "Position", POSITIONS, &mut o.text_position);
    e.set |= choose(ui, "Alignment", ALIGNMENTS, &mut o.text_alignment);
}

/// The kind of dimension the tool makes, as a row of segments; a change cancels previews and unfinished picks, which
/// reselecting the tool does. The current kind reports nothing when clicked. The floating strip, the Control bar and
/// the Contextual Task Bar show it.
pub(crate) fn mode_control(app: &mut VectorcraftApp, ui: &mut Ui) {
    let mode = app.session.tool_options()["mode"].as_str().unwrap_or("linear").to_owned();
    let entries: Vec<Entry<String>> = MODES.iter().map(|&(id, label)| Entry::new(id.to_owned(), tl!(label).to_owned())).collect();
    if let Some(picked) = Segmented::new(tl!("Dimension Type"), Bind::given(mode), &entries).show(ui).events.committed().cloned()
        && let Err(e) = select_mode(app, &picked)
    {
        app.status(e);
    }
}

fn select_mode(app: &mut VectorcraftApp, mode: &str) -> Result<(), String> {
    app.run("tool.select", json!({"tool":"selection"}))?;
    app.run("tool.select", json!({"tool":"dimension"}))?;
    app.run("tool.setOption", json!({"tool":"dimension","values":{"mode":mode}}))?;
    Ok(())
}

fn options_button(app: &mut VectorcraftApp, ui: &mut Ui) {
    if Button::new(tl!("Tool Options…")).show(ui).clicked()
        && let Err(e) = open(app)
    {
        app.status(e);
    }
}

/// The Dimension tool's strip in the Control bar: the kind of dimension, and Tool Options. Tool Options leaves the
/// row first when room is short.
pub fn controls(app: &mut VectorcraftApp, ui: &mut Ui) -> bool {
    Divider::vertical().show(ui);
    Row::new().fit_rank(rank::GROUP).show(ui, |ui, _| mode_control(app, ui));
    Row::new().fit_rank(rank::DETAIL).show(ui, |ui, _| options_button(app, ui));
    true
}

/// Always available while measuring, including workspaces with the main Control bar hidden. It floats over the canvas
/// `area` without taking the focus from it.
pub fn floating(app: &mut VectorcraftApp, ui: &mut Ui, area: Rect) {
    if app.session.tool_id() != "dimension" || app.dialog_has_keys() {
        return;
    }
    // On a canvas too narrow for the wider control beside the offset, the offset gives way before the hint does.
    let padding = 2.0 * pad_of(&Env::of(ui).tokens, POPOVER_PAD);
    let window = Rect::from_min_size(ui.max_rect().min, ui.ctx().content_rect().size());
    let room = ui.new_child(egui::UiBuilder::new().max_rect(window).sizing_pass().invisible());
    let chooser = Row::new().measure_in(&room, Proposal::Ideal, |ui, _| mode_control(app, ui)).x;
    let options = Row::new().measure_in(&room, Proposal::Ideal, |ui, _| options_button(app, ui)).x;
    let inset = (area.width() - padding - chooser.max(options).ceil()).clamp(0.0, STRIP_OFFSET.x);
    let across = (area.width() - inset).floor().clamp(0.0, f32::from(u16::MAX)) as u16;
    Popover::new(tl!("Dimension Tool"), Bind::given(true))
        .overlay(|_| Overlay::floating().modeless().bounds(area).placed_at(area.min + egui::vec2(inset, STRIP_OFFSET.y)))
        .max_width(LeastWidth::Points(across))
        .dismiss(Dismiss::new().outside(Outside::Keep))
        .escape(false)
        .show(ui, |ui, _| {
            Text::new(tl!("Dimension Tool")).show(ui);
            // The popover's own room: its text can be styled unlike the canvas's.
            let window = Rect::from_min_size(ui.max_rect().min, ui.ctx().content_rect().size());
            let room = ui.new_child(egui::UiBuilder::new().max_rect(window).sizing_pass().invisible());
            let available = (area.width() - inset - padding).max(0.0);
            let mut controls = |ui: &mut Ui| {
                mode_control(app, ui);
                options_button(app, ui);
            };
            let controls_width = Row::new().measure_in(&room, Proposal::Ideal, |ui, _| controls(ui)).x;
            if controls_width > available {
                Stack::new().show(ui, |ui, _| controls(ui));
            } else {
                Row::new().show(ui, |ui, _| controls(ui));
            }
            let hint = match app.session.tool_options()["mode"].as_str().unwrap_or("linear") {
                "angular" => HINTS[1],
                "radial" | "radius" | "diameter" => HINTS[2],
                _ => HINTS[0],
            };
            // The hint line is as wide as the widest of the three unwrapped hints, measured in an invisible room as large
            // as the window, and at most the room the canvas leaves, where a longer hint wraps.
            let widest = HINTS.iter().map(|h| hint_text(h).measure_in(&room, Proposal::Ideal).x).fold(0.0, f32::max);
            let width = LeastWidth::Points(widest.ceil().min(available.floor()).min(f32::from(u16::MAX)) as u16);
            Stack::new().width(width).show(ui, |ui, _| {
                hint_text(hint).show(ui);
            });
        });
}

/// The floating strip's `hint` line.
fn hint_text(hint: &'static str) -> Text {
    Text::new(tl!(hint)).role(TypeRole::Caption).shade(Shade::Faint)
}

/// The style of the dimension `id`, if it is one.
fn options_of(app: &VectorcraftApp, id: NodeId) -> Option<DimensionOptions> {
    let dimension = app.session.active()?.doc.node(id)?.extras().dimension.as_deref()?;
    Some(dimension.options.clone())
}

/// The selected dimension, if one is selected alone: its id and style.
pub fn selected(app: &VectorcraftApp) -> Option<(u64, DimensionOptions)> {
    let st = app.session.active()?;
    let [id] = st.selection.objects.as_slice() else { return None };
    Some((id.0, options_of(app, *id)?))
}

/// The Properties panel's Dimension section: the selected dimension's style, Apply to All and Set as Default. Its
/// scale is set in the Tool Options.
pub fn properties_section(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some((id, o)) = selected(app) else { return };
    let mut next = o.clone();
    let cmyk = crate::panels::color::cmyk_document(app);
    let inks = app
        .session
        .active()
        .and_then(|state| state.doc.node(NodeId(id)))
        .and_then(|node| node.extras().dimension.as_deref())
        .map_or_else(DimensionInks::default, |dimension| dimension.inks);
    let mut edited = Edited { cmyk, inks, ..Edited::default() };
    let e = &mut edited;
    crate::panels::section(tl!("Dimension")).show(ui, |ui, _| {
        units_row(ui, &mut next, e);
        precision_row(ui, &mut next, e);
        line_row(ui, &mut next, e, LINE_WEIGHT, LINE_TINT);
        arrow_style_row(ui, &mut next, e);
        crate::panels::section(tl!("Extension Lines")).show(ui, |ui, _| line_row(ui, &mut next, e, EXTENSION_WEIGHT, EXTENSION_TINT));
        crate::panels::section(tl!("Dimension Text")).show(ui, |ui, _| text_rows(ui, &mut next, e));
    });
    if edited.set {
        update(app, id, &next);
    }
    // A scrub or a wheel run is one undo step: the whole style runs with the number it edits.
    for (slot, response) in &edited.numbers {
        apply_number(app, response, |app, value, live| {
            let mut style = o.clone();
            *slot(&mut style) = value;
            match read(&style) {
                Ok(()) => live_run(app, "Update Dimensions", "dimension.update", json!({"ids":[id],"options":style}), live),
                Err(e) => app.status(e),
            }
        });
    }
    if let Some(alert) = &edited.typed.out_of_range {
        app.status(range_message(alert, &Env::of(ui)));
    }
    if let Some(request) = edited.pick {
        open_picker(app, request, Some(NodeId(id)), &edited.inks, cmyk);
    }
    Row::new().show(ui, |ui, _| {
        if Button::new(tl!("Apply to All")).show(ui).clicked()
            && let Err(e) = app.run("dimension.applyToAll", json!({"id":id}))
        {
            app.status(e);
        }
        if Button::new(tl!("Set as Default")).show(ui).clicked()
            && let Err(e) = app.run("tool.setOption", json!({"tool":"dimension","values":{"style":o}}))
        {
            app.status(e);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft::ui::runtime::env::WindowKey;
    use craft::ui::shell::WindowDialogs;
    use craft::ui::testing::Fixture;
    use std::rc::Rc;

    /// The app in a `Fixture`, after its first frame: the window's dialog host exists from then on.
    fn driven() -> (Rc<RefCell<VectorcraftApp>>, Fixture) {
        let app = Rc::new(RefCell::new(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default())));
        let shown = Rc::clone(&app);
        let mut fx = Fixture::new(move |ui| {
            let mut app = shown.borrow_mut();
            app.tick(ui.ctx());
            app.ui(ui);
        });
        fx.frame(vec![]);
        (app, fx)
    }

    /// Opens the dialog through the tool's command and returns its id.
    fn reopen(app: &Rc<RefCell<VectorcraftApp>>, host: &WindowDialogs) -> DialogId {
        app.borrow_mut().run("tool.options", json!({"tool":"dimension"})).unwrap();
        host.with(|h| h.open_dialogs()).into_iter().find(|d| d.key.as_deref() == Some(KIND)).unwrap().id
    }

    /// Save as the user takes it: the dialog files its answer, the pump sets the style, the dialog closes.
    fn save(app: &Rc<RefCell<VectorcraftApp>>, host: &WindowDialogs, ctx: &egui::Context, id: DialogId) -> bool {
        host.with(|h| h.confirm_by_id(ctx, id));
        pump(&mut app.borrow_mut(), ctx);
        host.with(|h| h.confirm_by_id(ctx, id))
    }

    fn saved_style(app: &Rc<RefCell<VectorcraftApp>>) -> DimensionOptions {
        serde_json::from_value(app.borrow().session.tool_options_of("dimension")["style"].clone()).unwrap()
    }

    #[test]
    fn dimension_tool_options_refuse_to_save_into_another_open_document() {
        let (app, fx) = driven();
        {
            let mut app = app.borrow_mut();
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            app.run("prefs.set", json!({"key": "dimensionOptionsPerDocument", "value": true})).unwrap();
        }
        let host = WindowDialogs::of(fx.ctx(), &WindowKey::main());
        let id = reopen(&app, &host);
        host.with(|h| h.get_mut_by_id::<DimensionDialog>(id).unwrap().draft.precision = 4);
        app.borrow_mut().session.add_document(vectorcraft_doc::Document::new(200.0, 200.0), None);
        assert!(!save(&app, &host, fx.ctx(), id));
        let app = app.borrow();
        let documents = app.session.documents();
        assert_eq!(documents.len(), 2);
        assert!(documents.iter().all(|state| state.doc.dimension_measurement.is_none()));
    }

    /// A family picked for the dimension text becomes the newest recent font once Save is accepted, not on Cancel and
    /// not when the family stayed.
    #[test]
    fn a_family_saved_in_tool_options_becomes_the_newest_recent_font() {
        let (app, fx) = driven();
        app.borrow_mut().ui.recent_fonts = vec!["Inter".into()];
        let host = WindowDialogs::of(fx.ctx(), &WindowKey::main());
        let pick = |family: &str| {
            let id = reopen(&app, &host);
            host.with(|h| h.get_mut_by_id::<DimensionDialog>(id).unwrap().draft.font_family = family.into());
            id
        };
        let id = pick("Source Serif 4");
        pump(&mut app.borrow_mut(), fx.ctx());
        assert!(host.with(|h| h.cancel_by_id(fx.ctx(), id)));
        assert_eq!(app.borrow().ui.recent_fonts, ["Inter"], "Cancel applies no font");

        let id = pick("Source Serif 4");
        assert!(save(&app, &host, fx.ctx(), id));
        assert_eq!(app.borrow().ui.recent_fonts, ["Source Serif 4", "Inter"]);

        app.borrow_mut().ui.recent_fonts = vec!["Inter".into()];
        let id = reopen(&app, &host);
        assert!(save(&app, &host, fx.ctx(), id));
        assert_eq!(app.borrow().ui.recent_fonts, ["Inter"], "the family stayed");
    }

    /// The controls of Tool Options that share a caption have names that start with it and add their part.
    #[test]
    fn controls_with_the_same_caption_are_named_after_it_and_their_part() {
        fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
        }
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let mut panel = crate::tests::panel_harness::Panel::new(app, draw);
        panel.room(egui::vec2(1000.0, 1400.0));
        open(&mut panel.app()).unwrap();
        panel.frame();
        for name in [
            "Line Weight",
            "Line Weight, Extension Lines",
            "Line Type, Dimension Lines",
            "Line Type, Extension Lines",
            "Offset, Extension Lines",
            "Offset, Dimension Text",
            "Color, Dimension Lines",
            "Color, Extension Lines",
            "Color, Dimension Text",
            "Presets, Scale",
        ] {
            assert!(panel.shows(name), "{name}");
        }
    }

    #[test]
    fn canceled_tool_options_controls_do_not_leak_into_the_saved_style() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;

        fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
            super::super::host::pump(app, ui.ctx());
        }

        for (commit, save) in [(false, true), (true, true), (true, false)] {
            let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            let initial = DimensionOptions::default();
            app.run("tool.setOption", json!({"tool": "dimension", "values": {"style": initial}})).unwrap();
            let original = app.session.active().unwrap().doc.clone();
            let undo = app.session.active().unwrap().history.undo.len();
            let mut panel = Panel::new(app, draw);
            panel.room(egui::vec2(1000.0, 1400.0));
            open(&mut panel.app()).unwrap();
            panel.frame();
            for name in ["Units", "Precision", "Presets, Scale", "Arrow Style"] {
                panel.click_role(name, Role::COMBO_BOX);
                panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
                panel.key(if commit { egui::Key::Enter } else { egui::Key::Escape }, egui::Modifiers::NONE);
            }
            let mut expected = initial.clone();
            if commit {
                panel.click_role("Line Weight", Role::SPIN_BUTTON);
                panel.key(egui::Key::A, egui::Modifiers::COMMAND);
                panel.type_text("2");
                panel.key(egui::Key::Tab, egui::Modifiers::NONE);
                expected.units = serde_json::from_value(json!("pc")).unwrap();
                expected.precision = 3;
                expected.scale = "1:2".into();
                expected.arrow_style = ArrowStyle::Open;
                expected.line_weight = 2.0;
            }
            assert_eq!(panel.app().dialogs().unwrap().with(|host| host.get::<DimensionDialog>().unwrap().draft.clone()), expected);
            panel.click(if save { "Save" } else { "Cancel" });
            panel.frame();
            assert!(!panel.app().dialogs().unwrap().with(|host| host.is_open::<DimensionDialog>()));
            let style: DimensionOptions = serde_json::from_value(panel.app().session.tool_options_of("dimension")["style"].clone()).unwrap();
            assert_eq!(style, if save { expected } else { initial });
            assert_eq!(panel.app().session.active().unwrap().doc, original);
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
        }
    }

    /// Both Dimension pickers preview the paint made from the bytes they store, using a working profile other than sRGB.
    #[test]
    fn line_color_pickers_draw_a_cmyk_documents_swatches_as_they_print() {
        use crate::tests::panel_harness::{Panel, previews_of};
        use vectorcraft_color::cms::{DISPLAY_P3, GENERIC_CMYK};

        fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
            properties_section(app, ui);
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
            super::super::host::pump(app, ui.ctx());
            super::super::color_picker::pump(app, ui.ctx());
            pump(app, ui.ctx());
        }

        if !crate::testing::in_own_process("dialogs::dimension::tests::line_color_pickers_draw_a_cmyk_documents_swatches_as_they_print") {
            return;
        }
        let swatch = vectorcraft_color::Color::lab(36.0, 72.0, -102.0);
        for options in [false, true] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.run("edit.colorSettings", json!({"rgb": DISPLAY_P3, "cmyk": GENERIC_CMYK, "intent": "relative", "bpc": true})).unwrap();
            app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
            let Rgba([r, g, b, _]) = srgba(&swatch).to_rgba();
            app.run("swatch.new", json!({"name": "Vivid", "color": crate::panels::color_json(&swatch), "keepModel": true})).unwrap();
            let made = app.run("dimension.create", json!({"a": [0, 0], "b": [72, 0]})).unwrap()["id"].clone();
            let selected = if options { json!([]) } else { json!([made]) };
            app.run("select.set", json!({"ids": selected})).unwrap();
            let mut panel = Panel::new(app, draw);
            panel.room(egui::vec2(1000.0, 1400.0));
            if options {
                open(&mut panel.app()).unwrap();
                panel.frame();
            }
            panel.click(if options { "Color, Dimension Lines" } else { "Line Color" });
            panel.frame();
            let (dialogs, ctx) = (panel.app().dialogs().unwrap(), panel.ctx().clone());
            let picker = dialogs.with(|h| h.get::<ColorPickerDialog>().map(StackDialog::id)).expect("the Color Picker opens");
            dialogs.with(|h| h.set_json_field(&ctx, picker, "swatches", json!(true))).unwrap();
            panel.frame();
            panel.frame();
            let paint = dimension_option_paint([r, g, b], ColorMode::Cmyk).color().unwrap();
            assert_eq!(previews_of(&mut panel, paint), 1, "the swatch previews the paint Dimension saves");
            panel.click("Vivid");
            assert!(dialogs.with(|h| h.confirm_by_id(&ctx, picker)));
            // The picker pump forwards the answer after the parent has drawn its first frame.
            panel.frame();
            panel.frame();
            let app = panel.app();
            if options {
                let draft = dialogs.with(|h| h.get::<DimensionDialog>().unwrap().draft.line_color);
                assert_eq!(draft, [r, g, b]);
            } else {
                let id = NodeId(made.as_u64().unwrap());
                let state = app.session.active().unwrap();
                let dimension = state.doc.node(id).unwrap().extras().dimension.as_deref().unwrap();
                assert_eq!(dimension.options.line_color, [r, g, b]);
                assert_eq!(dimension.inks.line, Some(DimensionInk { option: [r, g, b], color: paint }));
            }
        }
    }

    /// A Properties picker opened in one CMYK drawing keeps drawing its swatches through that drawing's profile when
    /// another drawing with a different one comes in front, a swatch in the dimension's saved ink included, and
    /// follows a change of its own drawing's profile. The test runs in its own process to isolate the active color
    /// settings.
    #[test]
    fn dimension_properties_picker_draws_swatches_through_its_source_drawings_profile() {
        use crate::tests::panel_harness::{Panel, previews_of};
        use vectorcraft_color::{Color, cms::FOGRA52_CMYK};

        fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
            properties_section(app, ui);
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
            super::super::host::pump(app, ui.ctx());
            super::super::color_picker::pump(app, ui.ctx());
            pump(app, ui.ctx());
        }

        if !crate::testing::in_own_process(
            "dialogs::dimension::tests::dimension_properties_picker_draws_swatches_through_its_source_drawings_profile",
        ) {
            return;
        }
        let vivid = [3, 7, 250];
        let displayed = |paint: Color| Color::from_hex(&srgba(&paint).to_hex()).unwrap();
        for line in [[0, 0, 0], vivid] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
            app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
            app.run("document.activate", json!({"index": 0})).unwrap();
            app.run("edit.assignProfile", json!({"cmyk": FOGRA52_CMYK})).unwrap();
            app.run("swatch.new", json!({"name": "Vivid", "color": "#0307fa", "keepModel": true})).unwrap();
            let made = app.run("dimension.create", json!({"a": [0, 0], "b": [72, 0], "options": {"lineColor": line}})).unwrap()["id"].clone();
            app.run("select.set", json!({"ids": [made]})).unwrap();
            let paint = dimension_option_paint(vivid, ColorMode::Cmyk).color().unwrap();
            let own = displayed(paint);

            let mut panel = Panel::new(app, draw);
            panel.room(egui::vec2(1000.0, 1400.0));
            panel.click("Line Color");
            panel.frame();
            let (dialogs, ctx) = (panel.app().dialogs().unwrap(), panel.ctx().clone());
            let picker = dialogs.with(|h| h.get::<ColorPickerDialog>().map(StackDialog::id)).expect("the Color Picker opens");

            panel.app().run("document.activate", json!({"index": 1})).unwrap();
            let front = displayed(dimension_option_paint(vivid, ColorMode::Cmyk).color().unwrap());
            let own_ink_in_front = displayed(paint);
            assert!(own.to_hex() != front.to_hex() && own.to_hex() != own_ink_in_front.to_hex(), "the two profiles print the color differently");
            dialogs.with(|h| h.set_json_field(&ctx, picker, "swatches", json!(true))).unwrap();
            panel.frame();
            panel.frame();
            assert!(panel.shows("Vivid"), "the opening drawing's swatch is listed");
            let previews = [own, front, own_ink_in_front].map(|color| previews_of(&mut panel, color));
            assert_eq!(previews, [1, 0, 0], "another drawing in front, line color {line:?}");

            // Without its own profile, the opening drawing prints through the one the other drawing uses.
            panel.app().run("document.activate", json!({"index": 0})).unwrap();
            panel.app().run("select.set", json!({"ids": []})).unwrap();
            panel.app().run("edit.assignProfile", json!({"cmyk": null})).unwrap();
            panel.frame();
            panel.frame();
            let now = if line == vivid { own_ink_in_front } else { front };
            let previews = [own, now].map(|color| previews_of(&mut panel, color));
            assert_eq!(previews, [0, 1], "after a profile change, line color {line:?}");
        }
    }

    /// The Properties panel and Dimension Tool Options draw the dimension's paint in CMYK and the stored RGB in RGB
    /// mode. The test runs in its own process to isolate the active color settings.
    #[test]
    fn color_swatches_draw_a_cmyk_documents_colors_as_they_print() {
        use crate::tests::panel_harness::{Panel, previews_of};

        fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
            properties_section(app, ui);
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
        }

        if !crate::testing::in_own_process("dialogs::dimension::tests::color_swatches_draw_a_cmyk_documents_colors_as_they_print") {
            return;
        }
        let vivid = vectorcraft_color::Color::rgb8(3, 7, 250);
        for (mode, options) in [("cmyk", false), ("cmyk", true), ("rgb", false), ("rgb", true)] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.run("file.new", json!({"width": 200, "height": 200, "colorMode": mode})).unwrap();
            let style = DimensionOptions { line_color: [3, 7, 250], extension_color: [3, 7, 250], text_color: [3, 7, 250], ..Default::default() };
            app.run("tool.setOption", json!({"tool": "dimension", "values": {"style": style}})).unwrap();
            let made = app.run("dimension.create", json!({"a": [0, 0], "b": [72, 0]})).unwrap()["id"].clone();
            app.run("dimension.update", json!({"ids": [made], "options": style})).unwrap();
            let selected = if options { json!([]) } else { json!([made]) };
            app.run("select.set", json!({"ids": selected})).unwrap();
            let mut panel = Panel::new(app, draw);
            panel.room(egui::vec2(1000.0, 1400.0));
            if options {
                open(&mut panel.app()).unwrap();
            }
            panel.frame();
            panel.frame();
            if mode == "cmyk" {
                let paint = dimension_option_paint([3, 7, 250], ColorMode::Cmyk).color().unwrap();
                assert_ne!(paint.to_rgba8(1.0), vivid.to_rgba8(1.0));
                assert_eq!(previews_of(&mut panel, paint), 3);
                assert_eq!(previews_of(&mut panel, vivid), 0);
            } else {
                assert_eq!(previews_of(&mut panel, vivid), 3, "an RGB document's swatches draw the stored color");
            }
            let app = panel.app();
            let stored = match options {
                true => app.dialogs().unwrap().with(|h| h.get::<DimensionDialog>().map(|d| d.draft.clone())).expect("the dialog is open"),
                false => options_of(&app, NodeId(made.as_u64().unwrap())).expect("the dimension's style"),
            };
            assert_eq!((stored.line_color, stored.extension_color, stored.text_color), ([3, 7, 250], [3, 7, 250], [3, 7, 250]), "{mode}");
        }
    }

    /// Open Dimension Tool Options swatches follow the dimension's paint when the document changes to CMYK.
    /// The test runs in its own process to isolate the active color settings.
    #[test]
    fn tool_options_swatches_follow_a_color_mode_change() {
        use crate::tests::panel_harness::{Panel, previews_of};

        fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
            pump(app, ui.ctx());
        }

        if !crate::testing::in_own_process("dialogs::dimension::tests::tool_options_swatches_follow_a_color_mode_change") {
            return;
        }
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "rgb"})).unwrap();
        let style = DimensionOptions { line_color: [3, 7, 250], extension_color: [3, 7, 250], text_color: [3, 7, 250], ..Default::default() };
        app.run("tool.setOption", json!({"tool": "dimension", "values": {"style": style}})).unwrap();
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(1000.0, 1400.0));
        open(&mut panel.app()).unwrap();
        panel.frame();
        let vivid = vectorcraft_color::Color::rgb8(3, 7, 250);
        assert_eq!(previews_of(&mut panel, vivid), 3, "an RGB document's swatches draw the stored color");
        panel.app().run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        panel.frame();
        assert!(panel.next_frame_asked(), "the color mode change requests a frame to redraw the swatches");
        panel.frame();
        let paint = dimension_option_paint([3, 7, 250], ColorMode::Cmyk).color().unwrap();
        assert_ne!(paint.to_rgba8(1.0), vivid.to_rgba8(1.0));
        assert_eq!(previews_of(&mut panel, paint), 3);
        assert_eq!(previews_of(&mut panel, vivid), 0);
    }

    /// After a rendering intent change, Dimension Tool Options draws the color new dimensions are painted with
    /// and refreshes the cached swatch color. The test runs in its own process to isolate the active color settings.
    #[test]
    fn cmyk_swatches_follow_a_rendering_intent_change() {
        use crate::tests::panel_harness::{Panel, previews_of};
        use vectorcraft_color::cms::{GENERIC_CMYK, SRGB};

        fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
            pump(app, ui.ctx());
        }

        if !crate::testing::in_own_process("dialogs::dimension::tests::cmyk_swatches_follow_a_rendering_intent_change") {
            return;
        }
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("edit.colorSettings", json!({"rgb": SRGB, "cmyk": GENERIC_CMYK, "intent": "relative", "bpc": true})).unwrap();
        app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
        let red = [204, 64, 64];
        let style = DimensionOptions { line_color: red, ..Default::default() };
        app.run("tool.setOption", json!({"tool": "dimension", "values": {"style": style}})).unwrap();
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(1000.0, 1400.0));
        open(&mut panel.app()).unwrap();
        panel.frame();
        let relative = dimension_option_paint(red, ColorMode::Cmyk).color().unwrap();
        assert_eq!(previews_of(&mut panel, relative), 1);

        panel.app().run("edit.colorSettings", json!({"intent": "perceptual"})).unwrap();
        let perceptual = dimension_option_paint(red, ColorMode::Cmyk).color().unwrap();
        assert_ne!(relative.to_rgba8(1.0), perceptual.to_rgba8(1.0));
        assert_eq!(previews_of(&mut panel, perceptual), 1);
        assert_eq!(previews_of(&mut panel, relative), 0);

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("edit.colorSettings", json!({"rgb": SRGB, "cmyk": GENERIC_CMYK, "intent": "relative", "bpc": true})).unwrap();
        app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
        let made = app.run("dimension.create", json!({"a": [0, 0], "b": [72, 0], "options": style})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [made]})).unwrap();
        let mut properties = Panel::new(app, properties_section);
        assert_eq!(previews_of(&mut properties, relative), 1);
        properties.app().run("edit.colorSettings", json!({"intent": "perceptual"})).unwrap();
        assert_eq!(previews_of(&mut properties, relative), 1, "the selected dimension keeps its saved ink");
        assert_eq!(previews_of(&mut properties, perceptual), 0);
    }

    /// A CMYK document's black swatches draw the dimension's K-only paint. The test runs in its own process to
    /// isolate the active color settings.
    #[test]
    fn black_swatches_of_a_cmyk_document_draw_k_only() {
        use crate::tests::panel_harness::{Panel, previews_of};

        if !crate::testing::in_own_process("dialogs::dimension::tests::black_swatches_of_a_cmyk_document_draw_k_only") {
            return;
        }
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
        let made = app.run("dimension.create", json!({"a": [0, 0], "b": [72, 0]})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [made]})).unwrap();
        let stored = vectorcraft_color::Color::BLACK;
        let rich = crate::panels::color::printable_color(true, stored);
        let paint = dimension_option_paint([0, 0, 0], ColorMode::Cmyk).color().unwrap();
        let invalid = DimensionInk { option: [0, 0, 0], color: vectorcraft_color::Color::rgb8(255, 0, 0) };
        assert_eq!(printed_picker_color(srgba(&stored), Some(invalid)), srgba(&paint));
        let mut panel = Panel::new(app, properties_section);
        panel.room(egui::vec2(1000.0, 1400.0));
        panel.frame();
        assert_ne!(paint.to_rgba8(1.0), stored.to_rgba8(1.0));
        assert_ne!(paint.to_rgba8(1.0), rich.to_rgba8(1.0), "K only draws differently from rich black");
        assert_eq!(previews_of(&mut panel, paint), 3, "the Line, Extension Line and Text Color swatches draw K only");
        assert_eq!(previews_of(&mut panel, stored), 0);
        assert_eq!(previews_of(&mut panel, rich), 0);
    }

    #[test]
    fn dimension_properties_reports_a_clamped_line_weight() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::text::TextWords;

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let made = app.run("dimension.create", json!({"a": [0, 0], "b": [72, 0]})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [made]})).unwrap();
        let mut panel = Panel::new(app, properties_section);
        panel.type_into("Line Weight", "200");

        let env = Env::of_root(panel.ctx());
        let words = env.words::<TextWords>();
        let end = |value| words.range_end.fill(&[("n", &env.units().number(value, 2..=2)), ("unit", "pt")]);
        let expected = words.range_value.fill(&[("low", &end(0.1)), ("high", &end(100.0))]);
        assert_eq!(selected(&panel.app()).unwrap().1.line_weight, 100.0);
        assert_eq!(panel.app().ui.status, expected);
    }

    #[test]
    fn dimension_properties_picker_keeps_its_source_document() {
        use crate::tests::panel_harness::Panel;

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let mut add_dimension = |line_color: [u8; 3]| {
            app.run("file.new", json!({"width":200,"height":200})).unwrap();
            let created = app.run("dimension.create", json!({"a":[0,0],"b":[72,0],"options":{"lineColor":line_color}})).unwrap();
            let id = created["id"].as_u64().unwrap();
            app.run("select.set", json!({"ids":[id]})).unwrap();
            NodeId(id)
        };
        let source = add_dimension([17, 34, 51]);
        let other = add_dimension([51, 34, 17]);
        assert_eq!(source, other, "each drawing allocates its own object ids");
        app.run("document.activate", json!({"index":0})).unwrap();

        let mut panel = Panel::new(app, properties_section);
        let ctx = panel.ctx().clone();
        let host = WindowDialogs::of(&ctx, &WindowKey::main());
        panel.click("Line Color");
        let picker = panel.app().object_dialogs.dimension.as_ref().unwrap().id;
        host.with(|h| h.set_json_field(&ctx, picker, "color", json!("#123456"))).unwrap();
        panel.app().run("document.activate", json!({"index":1})).unwrap();
        assert!(host.with(|h| h.confirm_by_id(&ctx, picker)));
        pump(&mut panel.app(), &ctx);
        assert_eq!(options_of(&panel.app(), other).unwrap().line_color, [51, 34, 17]);

        panel.app().run("document.activate", json!({"index":0})).unwrap();
        assert_eq!(options_of(&panel.app(), source).unwrap().line_color, [17, 34, 51]);
        panel.click("Line Color");
        let picker = panel.app().object_dialogs.dimension.as_ref().unwrap().id;
        host.with(|h| h.set_json_field(&ctx, picker, "color", json!("#123456"))).unwrap();
        assert!(host.with(|h| h.confirm_by_id(&ctx, picker)));
        pump(&mut panel.app(), &ctx);
        assert_eq!(options_of(&panel.app(), source).unwrap().line_color, [18, 52, 86]);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(options_of(&panel.app(), source).unwrap().line_color, [17, 34, 51]);
    }

    #[test]
    fn dimension_properties_picker_cannot_edit_a_dimension_restored_by_file_revert() {
        use crate::tests::panel_harness::Panel;

        let dir = vectorcraft_testkit::TempDir::new("dimension-color-revert");
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let made = app.run("dimension.create", json!({"a": [0, 0], "b": [72, 0], "options": {"lineColor": [17, 34, 51]}})).unwrap();
        let dimension = NodeId(made["id"].as_u64().unwrap());
        app.run("file.saveAs", json!({"path": dir.join("Dimension.vectorcraft")})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [dimension.0]})).unwrap();
        let state = app.session.active().unwrap();
        let opening = (state.uid, state.reverts);
        let mut panel = Panel::new(app, properties_section);
        let ctx = panel.ctx().clone();
        let host = WindowDialogs::of(&ctx, &WindowKey::main());
        let choose = |panel: &mut Panel| {
            panel.click("Line Color");
            let id = panel.app().object_dialogs.dimension.as_ref().unwrap().id;
            host.with(|h| h.set_json_field(&ctx, id, "color", json!("#123456"))).unwrap();
            id
        };
        let stale = choose(&mut panel);
        panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
        let (drawing, undo) = {
            let app = panel.app();
            let state = app.session.active().unwrap();
            ((state.uid, state.reverts), state.history.undo.len())
        };
        assert_eq!(drawing, (opening.0, opening.1 + 1));
        assert!(host.with(|h| h.confirm_by_id(&ctx, stale)));
        pump(&mut panel.app(), &ctx);
        assert_eq!(options_of(&panel.app(), dimension).unwrap().line_color, [17, 34, 51]);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);

        panel.app().run("select.set", json!({"ids": [dimension.0]})).unwrap();
        let fresh = choose(&mut panel);
        assert!(host.with(|h| h.confirm_by_id(&ctx, fresh)));
        pump(&mut panel.app(), &ctx);
        assert_eq!(options_of(&panel.app(), dimension).unwrap().line_color, [18, 52, 86]);
    }

    /// The Arrow Style rule of `ui.dialog.set` and the saved style: a head clears with `arrowStyle`, a built-in head
    /// sets its entry's two values, a name that is no built-in head is refused, and a draft that does not validate
    /// cannot be saved.
    #[test]
    fn dimension_dialog_fields_save_and_cancel() {
        let (app, fx) = driven();
        let ctx = fx.ctx().clone();
        let host = WindowDialogs::of(&ctx, &WindowKey::main());
        let set = |id: DialogId, field: &str, value: Value| host.with(|h| h.set_json_field(&ctx, id, field, value));
        let fields = |id: DialogId| host.with(|h| h.open_dialogs()).into_iter().find(|d| d.id == id).and_then(|d| d.fields).unwrap();

        let id = reopen(&app, &host);
        // The default style has no `arrowHead`, and the dialog still takes one.
        assert!(fields(id).get("arrowHead").is_none());
        set(id, "scale", json!("1:10")).unwrap();
        set(id, "units", json!("pc")).unwrap();
        set(id, "arrowHead", json!("Barbed")).unwrap();
        assert!(save(&app, &host, &ctx, id));
        let style = saved_style(&app);
        assert_eq!((style.arrowhead(), style.scale.as_str(), style.units.suffix()), (Some(Arrowhead::Barbed), "1:10", "pc"));

        let id = reopen(&app, &host);
        set(id, "scale", json!("1:0")).unwrap();
        assert!(!save(&app, &host, &ctx, id), "an invalid scale keeps Save disabled");
        assert!(host.with(|h| h.cancel_by_id(&ctx, id)));
        assert_eq!(saved_style(&app).scale, "1:10");

        // An arrow style set by `ui.dialog.set` replaces the Barbed head, as the menu does.
        let id = reopen(&app, &host);
        set(id, "arrowStyle", json!("none")).unwrap();
        assert!(save(&app, &host, &ctx, id));
        let style = saved_style(&app);
        assert_eq!((style.arrow_style, style.arrowhead()), (ArrowStyle::None, None));

        // A stroke head keeps Filled as the arrow style, and a name that is no built-in head is refused and leaves
        // the arrow style as it was.
        let id = reopen(&app, &host);
        set(id, "arrowStyle", json!("tick")).unwrap();
        assert!(set(id, "arrowHead", json!("Nope")).is_err());
        assert_eq!(fields(id)["arrowStyle"], "tick");
        set(id, "arrowHead", json!("Barbed")).unwrap();
        assert!(save(&app, &host, &ctx, id));
        let style = saved_style(&app);
        assert_eq!((style.arrow_style, style.arrowhead()), (ArrowStyle::Filled, Some(Arrowhead::Barbed)));

        // The head of an older style sets that style and no `arrowHead`, as its menu entry does.
        let id = reopen(&app, &host);
        set(id, "arrowHead", json!("Slash")).unwrap();
        assert_eq!(fields(id)["arrowStyle"], "tick");
        assert!(fields(id).get("arrowHead").is_none());
    }

    /// A refused batch keeps a stroke arrowhead, which setting its Arrow Style again would clear.
    #[test]
    fn a_refused_batch_keeps_the_arrowhead() {
        let (app, fx) = driven();
        let ctx = fx.ctx().clone();
        let host = WindowDialogs::of(&ctx, &WindowKey::main());
        let id = reopen(&app, &host);
        host.with(|h| h.set_json_field(&ctx, id, "arrowHead", json!("Barbed"))).unwrap();
        host.with(|h| {
            let dialog = h.get_mut_by_id::<DimensionDialog>(id).unwrap();
            let before = dialog.draft.clone();
            crate::dialogs::batch::refused(dialog, &[("scale", json!("1:10")), ("arrowHead", json!("Nope"))]);
            assert_eq!(dialog.draft, before);
        });
    }

    /// The Arrow Style list names each arrowhead once, with the four older styles first, and each
    /// stroke arrowhead keeps Filled as its `arrowStyle`.
    #[test]
    fn arrow_style_list_names_each_style_once() {
        let choices = arrow_choices();
        let names: Vec<&str> = choices.iter().map(|c| c.name).collect();
        assert_eq!(names[..4], ["Filled", "Open", "Tick", "None"]);
        for name in ["Triangle", "Triangle (open)", "Slash"] {
            assert!(!names.contains(&name), "{name} is listed as Filled, Open or Tick");
        }
        assert_eq!(names.len(), Arrowhead::ALL.len() + 1, "None and each built-in head: {names:?}");
        let drawn: Vec<_> = choices.iter().map(|c| format!("{:?}", c.drawn())).collect();
        assert_eq!(drawn.iter().collect::<std::collections::HashSet<_>>().len(), drawn.len(), "{drawn:?}");
        assert!(choices[4..].iter().all(|c| c.style == ArrowStyle::Filled && c.head.is_some()));
    }

    /// The strip's frame and hint lines for each kind of dimension on `area`.
    fn strip_frames(area: Rect) -> Vec<(&'static str, Rect, Vec<Rect>)> {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("tool.select", json!({"tool":"dimension"})).unwrap();
        let mut panel = Panel::showing(app, move |app, ui| floating(app, ui, area));
        panel.room(egui::vec2(1200.0, 800.0));
        let mut frames = Vec::new();
        for (mode, hint) in [("linear", HINTS[0]), ("angular", HINTS[1]), ("radial", HINTS[2])] {
            panel.app().run("tool.setOption", json!({"tool":"dimension","values":{"mode":mode}})).unwrap();
            panel.frame();
            panel.frame();
            let lines = panel.texts().into_iter().filter(|(text, _)| hint.contains(text.as_str()) && text.len() > 1).map(|(_, r)| r).collect();
            frames.push((mode, panel.rect_role("Dimension Tool", Role::DIALOG), lines));
        }
        frames
    }

    #[test]
    fn a_narrow_dimension_strip_wraps_the_options_button_and_keeps_it_usable() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;
        use std::cell::Cell;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("tool.select", json!({"tool": "dimension"})).unwrap();
        let wide = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 500.0));
        let area = Rc::new(Cell::new(wide));
        let seen = Rc::clone(&area);
        let mut panel = Panel::showing(app, move |app, ui| floating(app, ui, seen.get()));
        panel.frame();
        let mode = |panel: &Panel| panel.rect("Linear").union(panel.rect("Radial"));
        let modes = mode(&panel);
        let options = panel.rect("Tool Options…");
        assert!(modes.center().y == options.center().y, "the controls share the wide row");
        let both = modes.union(options).width();
        let one = modes.width().max(options.width());
        let padding = (modes.left() - panel.rect_role("Dimension Tool", Role::DIALOG).left()) * 2.0;
        let enough_for_one = STRIP_OFFSET.x + padding + one;
        let enough_for_both = padding + both;
        assert!(enough_for_one < enough_for_both, "the fixture has room to exercise wrapping");
        let narrow = Rect::from_min_size(wide.min, egui::vec2(enough_for_one.midpoint(enough_for_both), wide.height()));
        area.set(narrow);
        panel.frame();
        panel.frame();

        let modes = mode(&panel);
        let options = panel.rect("Tool Options…");
        assert!(narrow.contains_rect(modes), "the chooser fits its canvas: {modes:?} in {narrow:?}");
        assert!(narrow.contains_rect(options), "the options button fits its canvas: {options:?} in {narrow:?}");
        assert!(options.top() >= modes.bottom(), "the options button wraps below the chooser: {options:?}, {modes:?}");

        // Without room for the offset beside the wider control, the strip moves left and the hint keeps that width.
        let tight = Rect::from_min_size(wide.min, egui::vec2((padding + one).ceil() + 2.0, wide.height()));
        area.set(tight);
        panel.frame();
        panel.frame();
        let frame = panel.rect_role("Dimension Tool", Role::DIALOG);
        assert!(tight.contains_rect(frame), "the strip fits its canvas: {frame:?} in {tight:?}");
        let lines: Vec<_> = panel.texts().into_iter().filter(|(text, _)| HINTS[0].contains(text.trim()) && text.trim().len() > 1).collect();
        let hint = lines.iter().fold(Rect::NOTHING, |all, (_, line)| all.union(*line));
        assert!(hint.width() > 0.5 * one, "the hint keeps the room of the controls: {lines:?}, {one}");
        assert!(frame.contains_rect(hint), "the hint stays in the strip: {hint:?} in {frame:?}");
        area.set(narrow);
        panel.frame();
        panel.frame();
        panel.click("Tool Options…");
        assert!(panel.app().any_dialog_open(), "the wrapped button still opens the options");
    }

    /// The floating strip stays over the canvas while a panel shows in its icon column's flyout.
    #[test]
    fn floating_strip_stays_beside_an_open_flyout() {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
        app.run("tool.select", json!({"tool": "dimension"})).unwrap();
        let (mut app, _frame) = crate::opening::tests::panel_in_flyout(app);
        let ctx = app.ui_ctx.clone().expect("the app has a window");
        let out = crate::testing::app_frame(&mut app, &ctx, egui::RawInput { time: Some(1.0), ..Default::default() });
        let nodes = out.platform_output.accesskit_update.expect("the window's access tree is on").nodes;
        let strips = nodes.iter().filter(|(_, node)| node.role() == egui::accesskit::Role::Dialog && node.label() == Some("Dimension Tool"));
        assert_eq!(strips.count(), 1, "the canvas shows the strip");
        crate::opening::tests::assert_only_the_flyout(&app);
    }

    /// The floating strip keeps its size when the kind of dimension changes its hint.
    #[test]
    fn floating_strip_keeps_its_size_across_kinds() {
        let area = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));
        let frames = strip_frames(area);
        let (_, first, _) = &frames[0];
        for (mode, frame, lines) in &frames {
            assert!(!lines.is_empty(), "{mode} shows its hint");
            assert_eq!(frame.size(), first.size(), "{mode}: the strip keeps the size it has for linear ({frames:?})");
        }
    }

    /// The strip keeps its size on a canvas with just enough room for the widest hint.
    #[test]
    fn floating_strip_keeps_its_size_on_narrow_canvases() {
        let area = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));
        let wide = strip_frames(area);
        let mut narrow = area;
        narrow.max.x = STRIP_OFFSET.x + wide[0].1.width().ceil();
        for (mode, frame, lines) in strip_frames(narrow) {
            assert!(!lines.is_empty(), "{mode} shows its hint");
            assert_eq!(frame.size(), wide[0].1.size(), "{mode} keeps the strip size on a narrow canvas");
        }
    }

    /// On a canvas too narrow for the widest hint, the linear strip still fits inside the canvas.
    #[test]
    fn floating_linear_strip_fits_canvas_narrower_than_widest_hint() {
        let area = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));
        let wide = strip_frames(area);
        let linear_hint = wide[0].2[0].width();
        let widest_hint = wide.iter().flat_map(|(_, _, lines)| lines).map(Rect::width).fold(0.0, f32::max);
        assert!(linear_hint < widest_hint);
        let available = wide[0].1.width() - (widest_hint - linear_hint) / 2.0;
        let mut narrow = area;
        narrow.max.x = STRIP_OFFSET.x + available;
        let frames = strip_frames(narrow);
        let (_, first, _) = &frames[0];
        for (mode, frame, lines) in &frames {
            assert!(!lines.is_empty(), "{mode} shows its hint");
            assert!(frame.width() <= available && narrow.contains_rect(*frame), "the {mode} strip {frame:?} fits inside {narrow:?}");
            assert_eq!(frame.min.x, first.min.x, "{mode} keeps the left edge of the linear strip");
            assert_eq!(frame.max.x, first.max.x, "{mode} keeps the right edge of the linear strip");
        }
    }
}
