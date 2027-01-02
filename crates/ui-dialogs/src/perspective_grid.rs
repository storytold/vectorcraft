//! View → Perspective Grid → Define Grid…: the grid's type, units and scale, gridline spacing,
//! viewing angle and distance, horizon height and third vanishing point, and the planes' gridline
//! colours and opacity, prefilled from the grid (`perspective.grid.get`). OK runs
//! `perspective.grid.define`: one undo step, nothing when nothing changed.
//!
//! The Preset menu loads a preset's fields (it reads [Custom] once they differ); Save Preset…
//! asks for a name and saves the fields as a preset (`perspective.presets.save`), then comes back.
//! The same dialog is View → Perspective Grid → Save Grid as Preset… and the preset editor of
//! Edit → Perspective Grid Presets (New…, Edit…), whose OK returns to the presets.
//!
//! Fields: the keys of `GridDefinition` (lengths are real-world lengths in `units`; `name` the
//! preset). What the dialog is (Define Grid, Save Grid as Preset, the preset editor) is its mode,
//! not a field.

use std::cell::Cell;

use craft::behavior::NumberCodec;
use craft::theme::variant::Tone;
use craft::theme::{Rgba, Srgba};
use craft::ui::buttons::Button;
use craft::ui::choice::Swatch;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _, clicked};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, FieldRefusal, HeldAnswer, HeldOk, StackDialog, dialog_id};
use craft::ui::display::{Shade, Text};
use craft::ui::form::{Field, FieldGroup, SliderField, SliderFieldLayout};
use craft::ui::layout_components::Row;
use craft::ui::patterns::form_dialogs::FormDialog;
use craft::ui::patterns::presets::{PresetPicker, PresetRow, PresetRowMenu, PresetState};
use craft::ui::pickers::Select;
use craft::ui::runtime::access::{Politeness, announce};
use craft::ui::runtime::edit::watch_gestures;
use craft::ui::runtime::env::{Env, Label, LengthUnits, UnitKind};
use craft::ui::runtime::focus;
use craft::ui::runtime::measure;
use craft::ui::runtime::overlay::CloseReason;
use craft::ui::style::TypeRole;
use craft::ui::text::{NumberField, NumberValue, TextField};
use serde_json::{Value, json};
use vectorcraft_doc::Unit;
use vectorcraft_tools::distort::perspective::define::{first_artboard, is_builtin};
use vectorcraft_tools::distort::perspective::{GridDefinition, PerspectiveGrid, Rgb};

use crate::VectorcraftApp;
use crate::canvas::rulers::{general_lengths, unit_kind};
use crate::panels::label_or_name;
use crate::panels::rename_key::fixed_presets;
use crate::range_note::{holds_ok, latest, range_line, range_note};

/// The dialog kind of Define Perspective Grid.
pub const KIND: &str = "perspectiveGrid";

/// The Preset menu's entry for fields no preset has.
const CUSTOM: &str = "[Custom]";

/// The scale choices: (label, [artboard, real world]).
const SCALES: [(&str, [f64; 2]); 9] = [
    ("1:1", [1.0, 1.0]),
    ("1:2", [1.0, 2.0]),
    ("1:4", [1.0, 4.0]),
    ("1:8", [1.0, 8.0]),
    ("1:12", [1.0, 12.0]),
    ("1:24", [1.0, 24.0]),
    ("1:48", [1.0, 48.0]),
    ("1:96", [1.0, 96.0]),
    ("1:100", [1.0, 100.0]),
];

const TYPES: [&str; 3] = ["One Point Perspective", "Two Point Perspective", "Three Point Perspective"];

/// The least and greatest custom scale part, as `GridDefinition::validate` takes them.
const SCALE_RANGE: std::ops::RangeInclusive<f64> = f64::from_bits(1)..=1.0e6;

/// Add decimal places only where the ordinary precision would hide a small positive part.
fn scale_decimals(value: f64) -> usize {
    if value < 0.001 { value.to_string().split_once('.').map_or(3, |(_, fraction)| fraction.len().max(3)) } else { 3 }
}

/// The translated English string `s` as a label.
pub(crate) fn word(s: &str) -> Label {
    Label::from(crate::i18n::t(s).to_owned())
}

/// What the dialog is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum GridMode {
    /// Define Grid: OK defines the document's grid.
    Define,
    /// Save Grid as Preset: OK saves a new preset; `back` returns to Define Grid on it (Save Preset…).
    Save {
        /// Whether the dialog goes back to Define Grid once the preset is saved.
        back: bool,
    },
    /// The preset editor: OK saves `original`'s changes, or a new preset when there is none; the presets
    /// manager opens again on it.
    Edit {
        /// The saved preset the editor changes.
        original: Option<String>,
    },
}

/// The fields the dialog edits.
#[derive(Clone, Debug, Default)]
pub(crate) struct GridDraft {
    /// The grid as the dialog shows it.
    def: GridDefinition,
    /// When Scale shows Custom.
    scale_row: ScaleRow,
    /// How many scales a script has set.
    write: u32,
    /// The script write that set each scale part, or 0 for a number set in the dialog.
    writes: [u32; 2],
}

/// Compares the grid definition and scale row, ignoring the write counts.
impl PartialEq for GridDraft {
    fn eq(&self, other: &Self) -> bool {
        self.def == other.def && self.scale_row == other.scale_row
    }
}

/// The value of the Artboard or Real World field.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ScalePart {
    /// The number; none for empty text.
    number: Option<f64>,
    /// [`GridDraft::write`], or 0 in a value that the field makes.
    write: u32,
}

impl NumberValue for ScalePart {
    fn number(&self) -> Option<f64> {
        self.number
    }

    fn of_number(number: f64) -> Self {
        ScalePart { number: Some(number), write: 0 }
    }

    fn blank() -> Option<Self> {
        Some(ScalePart { number: None, write: 0 })
    }

    /// A field ends its own edit and drops its pending text when the number it is given has another name, also when both
    /// numbers read the same. No preset lists the name, so the field shows the number.
    fn named(&self) -> Option<u32> {
        (self.write != 0).then_some(self.write)
    }

    fn from_name(_: u32) -> Option<Self> {
        None
    }
}

/// When Scale shows Custom and its Artboard and Real World fields.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum ScaleRow {
    /// Only at a ratio that is none of [`SCALES`].
    #[default]
    AtOtherRatios,
    /// At any ratio: Custom was chosen, or the fields showed or set a ratio of their own.
    AtAnyRatio,
    /// Keeps Custom visible at a scripted named ratio while the fields are held or an edit is pending, and becomes
    /// [`Self::AtAnyRatio`] when a different ratio commits.
    WhileFocused([f64; 2]),
}

/// Visibility and keyboard focus for the Artboard and Real World scale fields in the last live pass.
#[derive(Default)]
struct ScaleFields {
    /// The fields, while they show.
    ids: [Option<egui::Id>; 2],
    /// Whether a number typed, scrubbed or wheeled in one of them waits for its commit.
    proposing: bool,
    /// Whether they showed; none before the first pass.
    shown: Option<bool>,
    /// Whether one of the fields or a menu over the dialog had keyboard focus while the fields showed. The rows keep
    /// their place under a menu that takes keyboard focus. A dropdown leaves focus on its opener.
    held: bool,
}

impl ScaleFields {
    fn has_focus(&self, ctx: &egui::Context) -> bool {
        self.ids.iter().flatten().any(|id| focus::is_focused(ctx, *id))
    }
}

impl GridDraft {
    /// The entry of [`SCALES`] with the draft's ratio.
    fn ratio_entry(&self) -> Option<usize> {
        SCALES.iter().position(|(_, scale)| *scale == self.def.scale)
    }

    /// The entry of [`SCALES`] that Scale shows; none when it shows Custom.
    fn named_scale(&self) -> Option<usize> {
        self.ratio_entry().filter(|_| self.scale_row == ScaleRow::AtOtherRatios)
    }

    /// The type, 1 to 3.
    fn kind(&self) -> u8 {
        self.def.kind.clamp(1, 3)
    }

    /// Shows the lengths in `unit`: they keep their size, so their numbers convert.
    fn set_units(&mut self, unit: Unit) {
        let before = self.def.unit();
        if unit == before {
            return;
        }
        let f = before.points() / unit.points();
        let d = &mut self.def;
        for v in [&mut d.gridline, &mut d.distance, &mut d.horizon_height].into_iter().chain(d.third_vp.iter_mut()) {
            *v *= f;
        }
        d.units = unit.key().into();
    }

    /// The name of the preset among `presets` whose fields these are; a draft that is no preset's loses its name
    /// (the Preset row reads [Custom]).
    fn matched(&mut self, presets: &[GridDefinition]) -> Option<String> {
        let found = presets.iter().find(|p| p.name == self.def.name && self.def.same(p)).map(|p| p.name.clone());
        if found.is_none() {
            self.def.name.clear();
        }
        found
    }
}

/// The active document's grid as Define Grid fields.
fn grid_fields(app: &mut VectorcraftApp) -> Result<Value, String> {
    Ok(app.session_mut().execute("perspective.grid.get", &json!({})).map_err(|e| e.to_string())?["define"].take())
}

/// Opens the dialog on `def` as `mode`.
fn open_on(app: &mut VectorcraftApp, def: GridDefinition, mode: GridMode) -> Result<Value, String> {
    let dialog = GridDialog::new(def, mode, app);
    app.dialogs().ok_or("no window")?.with(|host| host.open(dialog));
    Ok(Value::Null)
}

/// Open Define Grid on the active document's grid.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let def = serde_json::from_value(grid_fields(app)?).map_err(|e| e.to_string())?;
    open_on(app, def, GridMode::Define)
}

/// View → Perspective Grid → Save Grid as Preset…: the grid's fields under a new preset name. An error when
/// the document's grid can't be read.
pub fn open_save(app: &mut VectorcraftApp) -> Result<Value, String> {
    if let Some(cause) = app.session().active().and_then(|st| PerspectiveGrid::unreadable(&st.doc)) {
        return Err(cause);
    }
    let mut def: GridDefinition = serde_json::from_value(grid_fields(app)?).map_err(|e| e.to_string())?;
    def.name = app.session().new_perspective_preset_name();
    open_on(app, def, GridMode::Save { back: false })
}

/// The preset editor: the saved preset `original` (Edit…), or a new preset starting from `base`
/// (New…). Its OK returns to Edit → Perspective Grid Presets.
pub fn open_edit(app: &mut VectorcraftApp, original: Option<&str>, base: &str) -> Result<(), String> {
    let name = original.unwrap_or(base);
    let mut def = app.session().perspective_preset(name).ok_or_else(|| format!("no perspective grid preset named `{name}`"))?;
    if original.is_none() {
        def.name = app.session().new_perspective_preset_name();
    }
    open_on(app, def, GridMode::Edit { original: original.map(str::to_owned) }).map(|_| ())
}

/// Define Perspective Grid, Save Grid as Preset and the preset editor, on the window's dialog host. OK files the
/// fields for [`pump`], which runs the command and answers it.
pub struct GridDialog {
    id: DialogId,
    mode: GridMode,
    /// The document and loaded contents whose grid Define Grid edits.
    source_document: Option<(u64, u64)>,
    draft: GridDraft,
    /// The presets the Preset row offers, as the document and the preferences have them.
    presets: Vec<GridDefinition>,
    /// The Preset row's rows, for `presets`.
    rows: Vec<PresetRow<String>>,
    /// The first artboard, UI language and saved presets that the last list and proposed name came from.
    preset_inputs: Option<(Option<craft_geom::Rect>, crate::i18n::Lang, Vec<GridDefinition>)>,
    /// The name Save Preset… starts from.
    new_name: String,
    /// The document's pixels per inch, which sizes lengths shown in pixels.
    ppi: f64,
    /// Numbers Without Units Are Points.
    bare_points: bool,
    picker: PresetState<String>,
    scale_fields: ScaleFields,
    held: HeldAnswer<GridDefinition>,
    /// The grid the filed answer was refused for: the reason shows until the grid changes.
    refused_at: Option<GridDefinition>,
    open: bool,
}

impl GridDialog {
    fn new(def: GridDefinition, mode: GridMode, app: &VectorcraftApp) -> Self {
        let mut dialog = GridDialog {
            id: dialog_id(KIND),
            mode,
            source_document: app.session().active().map(|st| (st.uid, st.reverts)),
            draft: GridDraft { def, scale_row: ScaleRow::AtOtherRatios, write: 0, writes: [0; 2] },
            presets: Vec::new(),
            rows: Vec::new(),
            preset_inputs: None,
            new_name: String::new(),
            ppi: general_lengths(app).pixels_per_inch,
            bare_points: app.session().prefs.numbers_without_units_are_points,
            picker: PresetState::default(),
            scale_fields: ScaleFields::default(),
            held: HeldAnswer::new(),
            refused_at: None,
            open: true,
        };
        dialog.refresh_presets(app);
        dialog
    }

    /// The presets and the name a new preset starts from, as the app has them now.
    fn refresh_presets(&mut self, app: &VectorcraftApp) {
        let artboard = app.session().active().map(|st| first_artboard(&st.doc));
        let language = crate::i18n::current();
        let saved = &app.session().prefs.perspective_presets;
        if self.preset_inputs.as_ref().is_some_and(|(board, lang, presets)| *board == artboard && *lang == language && presets == saved) {
            return;
        }
        self.new_name = app.session().new_perspective_preset_name();
        self.presets = app.session().perspective_presets();
        self.rows = self.presets.iter().map(|p| PresetRow::item(p.name.clone(), label_or_name(&p.name, is_builtin(&p.name)).to_owned(), 0)).collect();
        self.preset_inputs = Some((artboard, language, saved.clone()));
    }

    /// Save Preset…: the fields under a new name, back to Define Grid once saved.
    pub fn start_save(&mut self) {
        self.mode = GridMode::Save { back: true };
        self.draft.def.name = self.new_name.clone();
    }

    /// The saved preset `name` is the fields now: Define Grid again, on it.
    fn back_to_define(&mut self, name: String) {
        self.mode = GridMode::Define;
        self.draft.def.name = name;
        self.draft.scale_row = ScaleRow::AtOtherRatios;
        self.held = HeldAnswer::new();
        self.refused_at = None;
    }

    /// The app refused the filed answer for `reason`.
    fn refuse(&mut self, reason: Label) {
        self.refused_at = Some(self.draft.def.clone());
        self.held.answer(Err(reason));
    }

    /// Sets a field as `GridDefinition::merged` reads it; `units` converts the lengths. The angle takes no input
    /// in a one-point grid, nor the third vanishing point outside a three-point one.
    fn set_field(&mut self, ctx: &egui::Context, field: &str, value: Value) -> Result<(), String> {
        let rejects = || FieldRefusal::Rejects(&value).message(field);
        let known = serde_json::to_value(&self.draft.def).map_err(|e| e.to_string())?;
        if known.get(field).is_none() {
            return Err(FieldRefusal::Unknown.message(field));
        }
        let kind = self.draft.kind();
        if (field == "angle" && kind == 1) || (field == "thirdVp" && kind != 3) {
            return Err(FieldRefusal::Inactive.message(field));
        }
        if field == "units" {
            let unit = value.as_str().and_then(Unit::named).filter(|u| *u != Unit::FeetInches).ok_or_else(rejects)?;
            self.draft.set_units(unit);
            return Ok(());
        }
        self.draft.def = self.draft.def.merged(&json!({ field: value.clone() })).map_err(|_| rejects())?;
        if field == "scale" {
            self.draft.write = self.draft.write.saturating_add(1);
            self.draft.writes = [self.draft.write; 2];
            self.draft.scale_row = if (self.scale_fields.held || self.scale_fields.has_focus(ctx)) && self.draft.ratio_entry().is_some() {
                ScaleRow::WhileFocused(self.draft.def.scale)
            } else {
                ScaleRow::AtOtherRatios
            };
        }
        Ok(())
    }

    fn title(&self) -> Label {
        match self.mode {
            GridMode::Define => word("Define Perspective Grid"),
            GridMode::Save { .. } => word("Save Grid as Preset"),
            GridMode::Edit { .. } => word("Perspective Grid Preset"),
        }
    }
}

/// What a pass reads besides the draft.
struct Pass<'p> {
    mode: &'p GridMode,
    presets: &'p [GridDefinition],
    rows: &'p [PresetRow<String>],
    ppi: f64,
    bare_points: bool,
    scale_fields: &'p mut ScaleFields,
    /// Why the app refused the last OK.
    refusal: Option<&'p Label>,
}

impl Pass<'_> {
    /// The rows; whether the draft can be accepted. `save` is set when Save Preset… was pressed.
    fn body(&mut self, ui: &mut egui::Ui, draft: &mut GridDraft, picker: &mut PresetState<String>, save: &mut bool) -> bool {
        self.name(ui, draft, picker, save);
        // Each section's labels share one column, so its controls start at one x.
        crate::panels::section(word("Perspective Grid Settings"))
            .id_salt("settings")
            .show(ui, |ui, _| FieldGroup::new(word("Perspective Grid Settings")).show(ui, |ui, _| self.settings(ui, draft)));
        crate::panels::section(word("Grid Color & Opacity"))
            .id_salt("colors")
            .show(ui, |ui, _| FieldGroup::new(word("Grid Color & Opacity")).show(ui, |ui, _| colors(ui, draft)));
        let valid = draft.def.validate();
        if let Err(why) = &valid {
            Text::new(why.clone()).role(TypeRole::Caption).tone(Tone::Bad).show(ui);
        } else if let Some(reason) = self.refusal {
            Text::new(reason.clone()).role(TypeRole::Caption).tone(Tone::Bad).show(ui);
        }
        valid.is_ok()
    }

    /// The Name row: in Define Grid the Preset menu (choosing a preset loads its fields) and Save Preset…, else the
    /// preset's name.
    fn name(&mut self, ui: &mut egui::Ui, draft: &mut GridDraft, picker: &mut PresetState<String>, save: &mut bool) {
        if *self.mode != GridMode::Define {
            let label = word("Name:");
            row(ui, &label, "name", |ui| {
                if let Some(name) = TextField::new(label.clone(), Bind::given(draft.def.name.clone())).show(ui).value().cloned() {
                    draft.def.name = name;
                }
            });
            return;
        }
        let current = draft.matched(self.presets);
        Row::new().id_salt("preset").show(ui, |ui, _| {
            let shown = PresetPicker::new(word("Preset:"), Bind::given(current.clone()), &fixed_presets(self.rows), Bind::bound(picker))
                .placeholder(CUSTOM)
                .row_menu(PresetRowMenu::Off)
                .show(ui);
            if let Some(preset) = shown.picked.and_then(|name| self.presets.iter().find(|p| p.name == name)) {
                *draft = GridDraft { def: preset.clone(), scale_row: ScaleRow::AtOtherRatios, write: draft.write, writes: [0; 2] };
            }
            let button = Button::new(word("Save Preset…")).tooltip(word("Save these settings as a preset")).show(ui);
            *save |= clicked(&button);
        });
    }

    fn settings(&mut self, ui: &mut egui::Ui, draft: &mut GridDraft) {
        let kind = draft.kind();
        let types: Vec<Entry<u8>> = (1..=3).zip(TYPES).map(|(k, name)| Entry::new(k, word(name))).collect();
        choose(ui, "Type:", "type", &types, kind, |k| draft.def.kind = k);
        let units: Vec<Entry<Unit>> = Unit::ALL.iter().filter(|u| **u != Unit::FeetInches).map(|u| Entry::new(*u, word(u.label()))).collect();
        choose(ui, "Units:", "units", &units, draft.def.unit(), |u| draft.set_units(u));

        let unit = draft.def.unit();
        let lengths = crate::fields::bare_points(LengthUnits::new(unit_kind(unit), unit_kind(unit), self.ppi), self.bare_points);
        // A sizing or measuring pass leaves the record of the fields, and the row it decides, as they were.
        let live = !ui.is_sizing_pass() && measure::effect(ui.ctx(), "Define Grid records its custom scale fields");
        let mut scales: Vec<Entry<usize>> = SCALES.iter().enumerate().map(|(i, (label, _))| Entry::new(i, *label)).collect();
        scales.push(Entry::new(SCALES.len(), word("Custom")));
        // Custom starts from the scale shown.
        choose(ui, "Scale:", "scale", &scales, draft.named_scale().unwrap_or(SCALES.len()), |i| {
            draft.scale_row = match SCALES.get(i) {
                Some((_, scale)) => {
                    draft.def.scale = *scale;
                    draft.writes = [0; 2];
                    ScaleRow::AtOtherRatios
                }
                None => ScaleRow::AtAnyRatio,
            };
        });
        let shown = draft.named_scale().is_none();
        let was_hidden = self.scale_fields.shown == Some(false);
        if live {
            self.scale_fields.ids = [None; 2];
            self.scale_fields.proposing = false;
            if self.scale_fields.shown.replace(shown).is_some_and(|before| before != shown) {
                let message = if shown {
                    tl!("The Artboard and Real World scale fields are shown.")
                } else {
                    tl!("The Artboard and Real World scale fields are hidden.")
                };
                announce(ui.ctx(), message, Politeness::Polite);
            }
        }
        let scale = draft.def.scale;
        let mut scale_range = None;
        if shown {
            if live && draft.scale_row == ScaleRow::AtOtherRatios {
                draft.scale_row = ScaleRow::AtAnyRatio;
            }
            Row::new().id_salt("custom-scale").show(ui, |ui, _| {
                for (i, label) in [word("Artboard:"), word(tl_later!("Real World:"))].into_iter().enumerate() {
                    let value = ScalePart { number: Some(scale[i]), write: draft.writes[i] };
                    let codec = NumberCodec::new(Env::of(ui).units().reader(None), scale_decimals(scale[i]));
                    let field = NumberField::named(label, Bind::given(value)).codec(codec).range(SCALE_RANGE);
                    let ctx = ui.ctx().clone();
                    let (shown, proposing) = watch_gestures(&ctx, || field.show(ui));
                    let landed = shown.edit.events.landed().and_then(|part| part.number);
                    let range = range_note(ui, ("perspective-scale", i), Some(scale[i]), shown.out_of_range.as_ref(), landed);
                    scale_range = latest(scale_range.take(), range);
                    let edit = shown.edit;
                    if live {
                        self.scale_fields.ids[i] = Some(edit.response.id);
                        self.scale_fields.proposing |= proposing;
                    }
                    // Ignore the value a reopened field reports from before an edit it lost while hidden.
                    if !was_hidden && let Some(ScalePart { number: Some(v), write }) = edit.events.landed().copied() {
                        draft.def.scale[i] = v;
                        draft.writes[i] = write;
                    }
                    if let ScaleRow::WhileFocused(scripted) = draft.scale_row
                        && edit.events.committed().and_then(|part| part.number).is_some_and(|v| v != scripted[i])
                    {
                        draft.scale_row = ScaleRow::AtAnyRatio;
                    }
                }
            });
        }
        range_line(ui, scale_range);
        // This follows the fields, which commit their typing in the pass that moves the focus away.
        if live {
            self.scale_fields.held = shown && (self.scale_fields.has_focus(ui.ctx()) || popup_has_focus(ui));
        }
        if live && matches!(draft.scale_row, ScaleRow::WhileFocused(_)) && !self.scale_fields.held && !self.scale_fields.proposing {
            draft.scale_row = ScaleRow::AtOtherRatios;
            ui.ctx().request_repaint();
        }
        length(ui, "Gridline every:", "gridline", &mut draft.def.gridline, lengths);
        if scale[0] != scale[1] {
            let real = unit.number(unit.to_pt(scale[1] / scale[0]));
            let note = crate::i18n::fmt(
                tl!("1 {unit} on the artboard stands for {real} {unit} in the scene."),
                &[("unit", unit.suffix()), ("real", real.as_str())],
            );
            Text::new(note).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
        }
        let label = word("Viewing Angle:");
        let mut angle_range = None;
        row(ui, &label, "angle", |ui| {
            let field = NumberField::named(label.clone(), Bind::given(draft.def.angle)).unit_kind(UnitKind::Degrees);
            let out = field.range(0.01..=89.99).enabled(kind != 1).show(ui);
            let landed = out.edit.events.landed().copied();
            // The field's own decimals would round the limits to 0 and 90, which it does not take.
            let alert = out.out_of_range.map(|mut alert| {
                alert.decimals = 2..=2;
                alert
            });
            angle_range = range_note(ui, "perspective-angle", Some(draft.def.angle), alert.as_ref(), landed);
            if let Some(v) = landed {
                draft.def.angle = v;
            }
        });
        range_line(ui, angle_range.filter(|_| kind != 1));
        length(ui, "Viewing Distance:", "distance", &mut draft.def.distance, lengths);
        length(ui, "Horizon Height:", "horizonHeight", &mut draft.def.horizon_height, lengths);
        let label = word("Third Vanishing Point:");
        row(ui, &label, "third-vp", |ui| {
            Row::new().id_salt("third-vp-row").show(ui, |ui, _| {
                for (i, axis) in ["X:", "Y:"].into_iter().enumerate() {
                    let field = NumberField::named(word(axis), Bind::given(draft.def.third_vp[i])).lengths(lengths).enabled(kind == 3);
                    if let Some(v) = field.show(ui).edit.events.landed().copied() {
                        draft.def.third_vp[i] = v;
                    }
                }
            });
        });
    }
}

/// Whether the keyboard focus is on a control in another layer than the one `ui` draws in: an open menu.
fn popup_has_focus(ui: &egui::Ui) -> bool {
    let focused = ui.ctx().memory(|m| m.focused()).and_then(|id| ui.ctx().read_response(id));
    focused.is_some_and(|control| control.layer_id != ui.layer_id())
}

/// Shows `body` in a field named `name`.
fn row(ui: &mut egui::Ui, name: &Label, salt: &str, mut body: impl FnMut(&mut egui::Ui)) {
    Field::new(name.clone()).id_salt(salt).show(ui, |ui, _| body(ui));
}

/// A select of `entries` named `name` (an English label), over `value`; `set` takes the entry chosen, not one only
/// highlighted.
fn choose<T: craft::behavior::Value>(ui: &mut egui::Ui, name: &str, salt: &str, entries: &[Entry<T>], value: T, mut set: impl FnMut(T)) {
    let label = word(name);
    row(ui, &label, salt, |ui| {
        if let Some(picked) = Select::new(label.clone(), Bind::given(value.clone()), entries).show(ui).events.committed().cloned() {
            set(picked);
        }
    });
}

/// A required length field named `name` (an English label) over `value`, in the dialog's unit.
fn length(ui: &mut egui::Ui, name: &str, salt: &str, value: &mut f64, lengths: LengthUnits) {
    let label = word(name);
    row(ui, &label, salt, |ui| {
        if let Some(v) = NumberField::named(label.clone(), Bind::given(*value)).lengths(lengths).show(ui).edit.events.landed().copied() {
            *value = v;
        }
    });
}

/// The three planes' gridline colours, and the opacity.
fn colors(ui: &mut egui::Ui, draft: &mut GridDraft) {
    let d = &mut draft.def;
    for (name, salt, rgb) in [
        (tl_later!("Left Grid:"), "left", &mut d.left_color),
        (tl_later!("Right Grid:"), "right", &mut d.right_color),
        (tl_later!("Horizontal Grid:"), "ground", &mut d.ground_color),
    ] {
        let label = word(name);
        let shown = Rgba::rgb(rgb.0[0], rgb.0[1], rgb.0[2]);
        row(ui, &label, salt, |ui| {
            Row::new().id_salt((salt, "color")).show(ui, |ui, _| {
                Swatch::new(label.clone(), Srgba::from(shown)).show(ui);
                if let Some(Rgba([r, g, b, _])) = TextField::hex(label.clone(), Bind::given(shown)).show(ui).value().copied() {
                    *rgb = Rgb([r, g, b]);
                }
            });
        });
    }
    let label = word("Opacity:");
    row(ui, &label, "opacity", |ui| {
        let field = SliderField::new(label.clone(), Bind::given(d.opacity), 0.0..=100.0).step(1.0).layout(SliderFieldLayout::Inline).show(ui);
        if let Some(v) = field.value().map(|v| v.round().clamp(0.0, 100.0)) {
            d.opacity = v;
        }
    });
}

impl StackDialog for GridDialog {
    type Result = ();

    /// Files the fields as OK does, for the app to run; answers none until the app accepted them.
    fn confirm(&mut self, _ctx: &egui::Context) -> Option<()> {
        if self.held.is_accepted() {
            return self.held.finish().map(|_| ());
        }
        if self.held.is_waiting() || self.draft.def.validate().is_err() {
            return None;
        }
        self.held.file(self.draft.def.clone());
        None
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.held.state()
    }

    /// The keys of `GridDefinition`.
    fn json_fields(&self) -> Option<Value> {
        serde_json::to_value(&self.draft.def).ok()
    }

    fn set_json_field(&mut self, ctx: &egui::Context, field: &str, value: Value) -> Result<(), String> {
        self.set_json_fields(ctx, &[(field.to_owned(), value)])
    }

    /// Restores the whole draft, including Custom's display mode, when any field is refused.
    fn set_json_fields(&mut self, ctx: &egui::Context, fields: &[(String, Value)]) -> Result<(), String> {
        let before = self.draft.clone();
        for (field, value) in fields {
            if let Err(reason) = self.set_field(ctx, field, value.clone()) {
                self.draft = before;
                return Err(reason);
            }
        }
        Ok(())
    }

    fn id(&self) -> DialogId {
        self.id
    }

    fn key(&self) -> Option<&str> {
        Some(KIND)
    }

    fn show(&mut self, ui: &mut egui::Ui, _: &DialogStack) -> Option<DialogResult<()>> {
        let finish = self.held.is_accepted();
        if self.refused_at.as_ref().is_some_and(|at| *at != self.draft.def) {
            self.refused_at = None;
            self.held.clear_refusal();
        }
        let mut save = false;
        let title = self.title();
        let mut pass = Pass {
            mode: &self.mode,
            presets: &self.presets,
            rows: &self.rows,
            ppi: self.ppi,
            bare_points: self.bare_points,
            scale_fields: &mut self.scale_fields,
            refusal: self.held.refusal().map(|(reason, _)| reason),
        };
        let picker = &mut self.picker;
        let accepted = Cell::new(false);
        // OK files the answer and the dialog stays; it closes once the app accepted it.
        let shown = FormDialog::new(title, Bind::bound(&mut self.draft))
            .opened(Bind::bound(&mut self.open))
            .ok_enabled(finish || !self.held.is_waiting())
            .accept_stays_open(true)
            .show(ui, |ui, form, draft| {
                if finish {
                    form.request_close_as(CloseReason::Activated);
                }
                let valid = pass.body(ui, draft, picker, &mut save) && (finish || !holds_ok(ui));
                accepted.set(valid);
                valid
            });
        if save {
            self.start_save();
            ui.ctx().request_repaint();
        }
        if shown.picked == Some(0) && accepted.get() && !self.held.is_waiting() {
            self.held.file(self.draft.def.clone());
            ui.ctx().request_repaint();
        }
        if finish && shown.accepted.is_some() {
            self.held.finish();
            return Some(DialogResult::Ok(()));
        }
        shown.closed.map(|_| DialogResult::Cancel)
    }
}

/// Runs the OK the open dialog filed: Define Grid defines the grid, the other modes save the preset.
enum Next {
    /// The dialog closes.
    Close,
    /// Save Preset… saved `name`: back to Define Grid on it.
    Define(String),
    /// The preset editor saved `name`: the presets manager opens on it.
    Presets(String),
}

fn file(app: &mut VectorcraftApp, mode: &GridMode, source_document: Option<(u64, u64)>, def: &GridDefinition) -> Result<Next, String> {
    let mut params = serde_json::to_value(def).map_err(|e| e.to_string())?;
    if *mode == GridMode::Define {
        let active = app.session().active().map(|st| (st.uid, st.reverts));
        if active.map(|(uid, _)| uid) != source_document.map(|(uid, _)| uid) {
            return Err(tl!("Define Grid can only change the document where it was opened.").to_owned());
        }
        if active != source_document {
            return Err(tl!("The document was reverted. Reopen this dialog to continue.").to_owned());
        }
        app.run("perspective.grid.define", params)?;
        return Ok(Next::Close);
    }
    if let GridMode::Edit { original: Some(original) } = mode {
        params["newName"] = params["name"].take();
        params["name"] = json!(original);
    }
    let saved = app.run("perspective.presets.save", params)?;
    let name = saved["name"].as_str().unwrap_or_default().to_string();
    Ok(match mode {
        GridMode::Edit { .. } => Next::Presets(name),
        GridMode::Save { back: true } => Next::Define(name),
        _ => Next::Close,
    })
}

/// Once a frame: gives the open dialog the app's presets and runs the OK it filed. A failure shows under the rows
/// and on the status line; the dialog stays.
pub fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(dialogs) = app.dialogs() else { return };
    let filed = dialogs.with(|host| {
        let dialog = host.get_mut::<GridDialog>()?;
        dialog.refresh_presets(app);
        dialog.held.take().map(|def| (dialog.mode.clone(), dialog.source_document, def))
    });
    let Some((mode, source_document, def)) = filed else { return };
    let next = file(app, &mode, source_document, &def);
    if let Err(why) = &next {
        app.status(why.clone());
    }
    // The new preset is in the list the dialog reads next.
    dialogs.with(|host| {
        let Some(dialog) = host.get_mut::<GridDialog>() else { return };
        dialog.refresh_presets(app);
        match &next {
            Ok(Next::Define(name)) => dialog.back_to_define(name.clone()),
            Ok(_) => {
                dialog.held.answer(Ok(()));
            }
            Err(why) => dialog.refuse(Label::from(why.clone())),
        }
    });
    if let Ok(Next::Presets(name)) = next
        && let Err(why) = super::perspective_presets::open(app, Some(&name))
    {
        app.status(why);
    }
}
