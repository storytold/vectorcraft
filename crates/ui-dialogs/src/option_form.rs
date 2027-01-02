//! The one dialog behind Live Paint Bucket Options, Live Paint Selection Tool Options, Shape Builder Tool
//! Options, Tile Edge Color and Gap Options: a form over JSON values on the window's dialog host. Each dialog is
//! an [`OptionSpec`]: its keys, its rows, what OK runs. OK files the values as a held answer; [`pump`] checks the
//! colours, runs the spec and answers it, so a refusal keeps the dialog open with its reason.
//! A dialog of a tool's options has a Reset button, which puts the tool's defaults in the form.

use std::ops::RangeInclusive;

use craft::color_ui::ui::ColorPickerDialog;
use craft::theme::variant::Tone;
use craft::ui::choice::{Checkbox, Radio, RadioGroup};
use craft::ui::contract::{Bind, Entry, Politeness, Props as _, Sampler as _, Show as _, ShowContainer as _, retire_drafts};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, FieldRefusal, HeldAnswer, HeldOk, StackDialog, dialog_id};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout_components::Row;
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::patterns::form_dialogs::{FormDialog, HostRequests};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::{Env, Label, LengthUnits, UnitKind};
use craft::ui::runtime::focus;
use craft::ui::runtime::overlay::CloseReason;
use craft::ui::runtime::requests::{ColorRequest, HostAnswer};
use craft::ui::text::NumberField;
use egui::{Context, Ui};
use serde_json::{Map, Value, json};

use super::host::preview_canvas;
use super::range_note::{RangeNote, holds_ok, latest, range_line, range_note};
use super::tile_edge_color::checked;
use super::tool_options::default_options;
pub(crate) use super::tool_options::title as tool_title;
use super::{layer_color, live_paint_bucket, live_paint_gaps, live_paint_selection, shape_builder_options, tile_edge_color};
use crate::VectorcraftApp;

/// What OK does with a dialog's checked values and its extra value.
type Run = fn(&mut VectorcraftApp, &Map<String, Value>, &Value) -> Result<Value, String>;

/// What one of the dialogs the form serves is.
pub struct OptionSpec {
    /// The dialog kind: the key automation and the host know the dialog by.
    pub key: &'static str,
    /// The title.
    pub title: fn() -> String,
    /// The tool whose options the dialog edits: Reset puts its defaults back. A dialog that edits something else has
    /// `None` and no Reset button; there Cancel, with Alt held, puts back the values the dialog opened with.
    pub tool: Option<&'static str>,
    /// The values the dialog edits; a field automation sets is one of them.
    pub keys: &'static [&'static str],
    /// The keys whose value is a colour: OK refuses a value that is not one.
    pub colors: &'static [&'static str],
    /// Whether the footer has the Preview check box (the `preview` field).
    pub preview: bool,
    /// The rows.
    pub body: fn(&mut Ui, &mut Rows<'_>),
    /// Whether the row of `key` takes no input with these values.
    pub inactive: fn(&Map<String, Value>, &str) -> bool,
    /// What OK does with the checked values and [`OptionForm::extra`].
    pub run: Run,
    /// What closing the dialog without OK releases (a running preview).
    pub cancelled: Option<fn(&mut VectorcraftApp)>,
}

/// Every dialog the form serves, to find the spec of a finished dialog by its kind.
static SPECS: [&OptionSpec; 5] =
    [&live_paint_bucket::SPEC, &live_paint_selection::SPEC, &shape_builder_options::SPEC, &tile_edge_color::SPEC, &live_paint_gaps::SPEC];

/// The rows of a dialog over its values: each row reads a key and writes it when the user changes it.
pub struct Rows<'a> {
    values: &'a mut Map<String, Value>,
    lengths: LengthUnits,
    inline_number: Option<&'a mut InlineNumber<'a>>,
    /// The Select Custom Color… request this pass filed.
    request: Option<ColorRequest>,
    /// The newest range message of a number field that holds the limit it set a typed number to.
    range: Option<RangeNote>,
}

/// `text` as a label; the caller has translated it.
fn word(text: &str) -> Label {
    Label::from(text.to_owned())
}

/// Whether `values[key]` is `true`.
pub(crate) fn is_on(values: &Map<String, Value>, key: &str) -> bool {
    values.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// A select of `labels` showing the entry at `current`; the entry picked this pass.
pub(crate) fn pick(ui: &mut Ui, label: &str, current: usize, labels: &[&str]) -> Option<usize> {
    let entries: Vec<Entry<usize>> = labels.iter().enumerate().map(|(at, text)| Entry::new(at, word(text))).collect();
    Select::new(word(label), Bind::given(current), &entries).show(ui).events.committed().copied()
}

impl Rows<'_> {
    /// `values[key]` as text.
    pub(crate) fn text(&self, key: &str) -> &str {
        self.values.get(key).and_then(Value::as_str).unwrap_or_default()
    }

    /// Whether `values[key]` is `true`.
    pub(crate) fn flag(&self, key: &str) -> bool {
        is_on(self.values, key)
    }

    /// `values[key]` as a number, `default` when it holds none.
    pub(crate) fn float(&self, key: &str, default: f64) -> f64 {
        self.values.get(key).and_then(Value::as_f64).unwrap_or(default)
    }

    /// Sets `values[key]`.
    pub(crate) fn set(&mut self, key: &str, value: Value) {
        self.values.insert(key.to_owned(), value);
    }

    /// A row named `label` over what `body` shows; `body` gets the label for its control. A disabled row takes no input.
    pub(crate) fn field(&mut self, ui: &mut Ui, label: &str, enabled: bool, mut body: impl FnMut(&mut Ui, &mut Self, &str)) {
        Field::new(word(label)).enabled(enabled).show(ui, |ui, _| body(ui, self, label));
    }

    /// A check box over `values[key]`.
    pub(crate) fn check(&mut self, ui: &mut Ui, key: &str, label: &str, enabled: bool) {
        let shown = Checkbox::new(Bind::given(self.flag(key))).label(word(label)).enabled(enabled).show(ui);
        if let Some(on) = shown.events.landed().copied() {
            self.set(key, json!(on));
        }
    }

    /// A select over `values[key]`, one of the `(value, label)` options.
    pub(crate) fn select(&mut self, ui: &mut Ui, key: &str, label: &str, options: &[(&str, &str)]) {
        let labels: Vec<&str> = options.iter().map(|(_, text)| *text).collect();
        let current = options.iter().position(|(value, _)| *value == self.text(key)).unwrap_or(0);
        if let Some((value, _)) = pick(ui, label, current, &labels).and_then(|at| options.get(at)) {
            self.set(key, json!(value));
        }
    }

    /// Radio buttons over `values[key]`, one of the `(value, label)` options, side by side.
    pub(crate) fn radios(&mut self, ui: &mut Ui, key: &str, label: &str, options: &[(&str, &str)]) {
        let mut chosen = self.text(key).to_owned();
        RadioGroup::new(word(label), Bind::bound(&mut chosen)).show(ui, |ui, _| {
            Row::new().wrap(true).show(ui, |ui, _| {
                for (value, text) in options {
                    Radio::new((*value).to_owned()).label(word(text)).show(ui);
                }
            });
        });
        if chosen != self.text(key) {
            self.set(key, json!(chosen));
        }
    }

    /// A number field over `values[key]`, counting `unit`, kept within `range`.
    pub(crate) fn number(&mut self, ui: &mut Ui, key: &'static str, label: &str, range: RangeInclusive<f64>, unit: UnitKind, enabled: bool) {
        let current = self.float(key, *range.start());
        let symbol = Env::of(ui).units().symbol(unit);
        let field = NumberField::new(word(label), Bind::given(Some(current))).range(range).unit_kind(unit).unit(symbol).enabled(enabled);
        let number = if let Some(show) = &mut self.inline_number {
            show(ui, key, field, current, enabled)
        } else {
            let out = field.show(ui);
            let landed = out.edit.events.landed().copied().flatten();
            self.note(range_note(ui, ("option-form", key), Some(current), out.out_of_range.as_ref(), landed), enabled);
            landed
        };
        if let Some(number) = number {
            self.set(key, json!(number));
        }
    }

    /// A length field over `values[key]`, kept in points and shown in the General unit, within `range` (points).
    pub fn length(&mut self, ui: &mut Ui, key: &str, label: &str, range: RangeInclusive<f64>, enabled: bool) {
        let current = self.values.get(key).and_then(Value::as_f64);
        let shown = NumberField::length(word(label), Bind::given(current), self.lengths).range(range).enabled(enabled).show(ui);
        let landed = shown.edit.events.landed().copied();
        self.note(range_note(ui, ("option-form", key), current, shown.out_of_range.as_ref(), landed.flatten()), enabled);
        if let Some(length) = landed {
            self.set(key, json!(length));
        }
    }

    /// Keeps the range message of a row that is `enabled`, to show under the rows.
    fn note(&mut self, note: Option<RangeNote>, enabled: bool) {
        self.range = latest(self.range.take(), note.filter(|_| enabled));
    }

    /// The layer-colour row over `values[key]`; its Select Custom Color… request goes to the host.
    pub(crate) fn color(&mut self, ui: &mut Ui, key: &str, label: &str, enabled: bool) {
        let request = layer_color::row(ui, self.values, key, word(label), enabled);
        self.request = request.or(self.request.take());
    }
}

/// An open dialog of the form.
pub struct OptionForm {
    spec: &'static OptionSpec,
    id: DialogId,
    /// The values the spec's keys hold.
    pub(crate) values: Map<String, Value>,
    /// The defaults of the spec's tool, which Reset puts back.
    defaults: Option<Map<String, Value>>,
    /// The layer the dialog was last drawn in, whose field drafts Reset ends.
    scope: Option<egui::Id>,
    /// What the spec's `run` needs beside the values: the groups Gap Options applies to.
    pub(crate) extra: Value,
    /// Lengths kept in points and shown in the General unit, read when the dialog opened.
    lengths: LengthUnits,
    /// The Preview check box.
    pub(crate) preview: bool,
    /// The current document does not own this dialog's preview.
    pub preview_paused: bool,
    /// The canvas a dialog with the Preview check box previews on (from [`preview_canvas`]): the modal layer leaves it
    /// undimmed, and the wheel over it still moves the view. `None` for a dialog without the check box.
    canvas: Option<egui::Id>,
    /// Whether the dialog's container is open.
    open: bool,
    /// The OK the dialog filed for [`pump`] to answer.
    pub(crate) held: HeldAnswer<Map<String, Value>>,
    requests: HostRequests,
    /// The gaps Gap Options' last preview found, as `livePaint.gapOptions` returns them; `null` while none.
    pub(crate) previewed: Value,
}

impl OptionForm {
    /// Whether the dialog is the one of kind `key`.
    pub(crate) fn is(&self, key: &str) -> bool {
        self.spec.key == key
    }
}

/// Opens the dialog `spec` describes on `values`; `None` without a window.
pub fn open(app: &mut VectorcraftApp, spec: &'static OptionSpec, values: Map<String, Value>, extra: Value) -> Option<DialogId> {
    let dialogs = app.dialogs()?;
    let lengths = crate::lengths::general_lengths(app);
    let canvas = if spec.preview { preview_canvas(app) } else { None };
    let form = OptionForm {
        spec,
        id: dialog_id(spec.key),
        values,
        defaults: spec.tool.map(|tool| tool_values(spec, &default_options(tool))),
        scope: None,
        extra,
        lengths,
        preview: false,
        preview_paused: false,
        canvas,
        open: true,
        held: HeldAnswer::new(),
        requests: HostRequests::new(),
        previewed: Value::Null,
    };
    Some(dialogs.with(|host| host.open(form)))
}

/// Opens the dialog `spec` describes on the options `tool` keeps for the spec's keys.
pub(crate) fn open_tool(app: &mut VectorcraftApp, spec: &'static OptionSpec, tool: &str) -> Result<Value, String> {
    let options = app.session().tool_options_of(tool);
    open(app, spec, tool_values(spec, &options), Value::Null).ok_or("no window")?;
    Ok(json!({ "dialog": spec.key }))
}

fn tool_values(spec: &OptionSpec, options: &Value) -> Map<String, Value> {
    spec.keys.iter().filter_map(|key| Some((key.to_string(), options.get(*key)?.clone()))).collect()
}

/// `form` with the Reset button, which sets `defaults` and ends what is typed in a field but not yet its value.
fn with_reset<'a>(form: FormDialog<'a, Map<String, Value>>, defaults: &'a Map<String, Value>, ctx: &Context) -> FormDialog<'a, Map<String, Value>> {
    let ctx = ctx.clone();
    form.reset_with(move |_, _, _| defaults.clone()).reset_button(true).on_reset(move |_| {
        if let Some(scope) = focus::open_scope(&ctx) {
            retire_drafts(&ctx, scope, None);
        }
    })
}

/// The Properties picker and the tool state it was opened on.
pub struct ToolColorPick {
    id: DialogId,
    document: (u64, u64),
    tool: &'static str,
    /// The color option of `tool` that the picker sets.
    key: &'static str,
    before: Value,
}

/// Draws the number field of an option, by its key, over the value it shows and whether it takes input. Answers the
/// field's new value.
type InlineNumber<'a> = dyn FnMut(&mut Ui, &'static str, NumberField<'_>, f64, bool) -> Option<f64> + 'a;

/// The rows the Properties panel shows for `tool`. The Fill Area tool shows the options it shares with the Shape
/// Builder.
fn tool_spec(tool: &str) -> Option<&'static OptionSpec> {
    Some(match tool {
        "livePaintBucket" => &live_paint_bucket::SPEC,
        "livePaintSelection" => &live_paint_selection::SPEC,
        "shapeBuilder" => &shape_builder_options::SPEC,
        "fillArea" => &shape_builder_options::FILL_AREA,
        _ => return None,
    })
}

/// The rows of `tool`'s options in the Properties panel. `show_number` draws a number field and answers its new value.
pub fn tool_properties(
    app: &mut VectorcraftApp,
    ui: &mut Ui,
    tool: &'static str,
    show_number: &mut impl FnMut(&mut Ui, &'static str, NumberField<'_>, f64, bool) -> Option<f64>,
) {
    let Some(spec) = tool_spec(tool) else { return };
    let options = app.session().tool_options_of(tool);
    let mut values = tool_values(spec, &options);
    let mut rows =
        Rows { values: &mut values, lengths: crate::lengths::general_lengths(app), inline_number: Some(show_number), request: None, range: None };
    (spec.body)(ui, &mut rows);
    let request = rows.request;
    if craft::ui::runtime::measure::active(ui.ctx()) {
        return;
    }
    values.retain(|key, value| options.get(key) != Some(value));
    if !values.is_empty()
        && let Err(error) = accept(app, spec, &values, &Value::Null)
    {
        app.status(error);
    }
    if let Some(mut request) = request
        && let Some(key) = spec.colors.first().copied()
        && let Some(doc) = app.session().active()
        && let Some(dialogs) = app.dialogs()
    {
        let document = (doc.uid, doc.reverts);
        let before = app.session().tool_options_of(tool)[key].clone();
        request.key = "toolOptionColor".into();
        let picker = app.with_picker_swatches(ColorPickerDialog::from_request(request));
        let id = dialogs.with(|host| host.open(picker));
        app.open_dialogs_mut().tool_color = Some(ToolColorPick { id, document, tool, key, before });
    }
}

fn settle_tool_color(app: &mut VectorcraftApp, dialogs: &craft::ui::shell::WindowDialogs) {
    let Some(pick) = &app.open_dialogs().tool_color else { return };
    let Some(answer) = dialogs.with(|host| host.take_by_id::<ColorPickerDialog>(pick.id)) else { return };
    let Some(pick) = app.open_dialogs_mut().tool_color.take() else { return };
    let Some(answer) = answer.ok() else { return };
    let Some(spec) = tool_spec(pick.tool) else { return };
    let options = app.session().tool_options_of(pick.tool);
    if !app.session().active().is_some_and(|doc| (doc.uid, doc.reverts) == pick.document)
        || app.session().tool_id() != pick.tool
        || options[pick.key] != pick.before
        || (spec.inactive)(&tool_values(spec, &options), pick.key)
    {
        return;
    }
    let mut values = Map::new();
    layer_color::apply_answers(
        &mut values,
        pick.key,
        &[HostAnswer::Color { key: craft::color_ui::ui::ColorChoice::CUSTOM_KEY.into(), color: answer.picked.color }],
    );
    if let Err(error) = set_tool_options(app, pick.tool, &values) {
        app.status(error);
    }
}

/// Sets `tool`'s options to `values`; the tool refuses a value it cannot take and sets none.
pub(crate) fn set_tool_options(app: &mut VectorcraftApp, tool: &str, values: &Map<String, Value>) -> Result<Value, String> {
    app.run("tool.setOption", json!({ "tool": tool, "values": values }))
}

/// Whether `new` is a value a field holding `current` takes: a switch, a number or a text, of the kind it has.
fn same_kind(current: Option<&Value>, new: &Value) -> bool {
    match current {
        Some(current) => {
            matches!((current, new), (Value::Bool(_), Value::Bool(_)) | (Value::Number(_), Value::Number(_)) | (Value::String(_), Value::String(_)))
        }
        None => matches!(new, Value::Bool(_) | Value::Number(_) | Value::String(_)),
    }
}

impl StackDialog for OptionForm {
    type Result = Map<String, Value>;

    fn id(&self) -> DialogId {
        self.id
    }

    fn key(&self) -> Option<&str> {
        Some(self.spec.key)
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<Self::Result>> {
        let measuring = craft::ui::runtime::measure::active(ui.ctx());
        // The app accepted the held OK: this pass closes the dialog with it. A measuring run closes nothing.
        let finish = self.held.is_accepted() && !measuring;
        let answers = if measuring { Vec::new() } else { self.requests.take_answers() };
        let OptionForm { spec, values, defaults, scope, lengths, preview, preview_paused, canvas, open, held, requests, .. } = self;
        let canvas = *canvas;
        let (spec, lengths) = (*spec, *lengths);
        let show_pause = *preview && *preview_paused;
        let title = (spec.title)();
        let refusal = held.refusal().map(|(reason, refused)| (reason.clone(), refused.clone()));
        let mut form = FormDialog::new(word(&title), Bind::bound(&mut *values))
            .opened(Bind::bound(open))
            .accept_stays_open(true)
            .ok_enabled(!held.is_waiting())
            .answers(answers);
        if spec.preview {
            form = form.preview(Some(Bind::bound(preview)));
        }
        if let Some(defaults) = defaults {
            form = with_reset(form, defaults, ui.ctx());
        }
        let shown = form.show(ui, |ui, form, values| {
            *scope = focus::open_scope(ui.ctx());
            if let Some(canvas) = canvas {
                form.keep_view_open(canvas);
            }
            let answers = form.take_answers();
            for key in spec.colors {
                layer_color::apply_answers(values, key, &answers);
            }
            let mut rows = Rows { values: &mut *values, lengths, inline_number: None, request: None, range: None };
            FieldGroup::new(word(&title)).show(ui, |ui, _| (spec.body)(ui, &mut rows));
            range_line(ui, rows.range.take());
            if let Some(request) = rows.request.take() {
                form.requests().request_color(request);
            }
            if let Some((reason, _)) = refusal.as_ref().filter(|(_, refused)| *refused == *values) {
                Notice::new(Tone::Bad, reason.clone()).layout(NoticeLayout::Inline).show(ui);
            }
            if show_pause {
                Notice::new(Tone::Info, tl!("Preview is paused. Return to the document this dialog was opened for.").to_owned())
                    .layout(NoticeLayout::Inline)
                    .announce(Politeness::Polite)
                    .show(ui);
            }
            if finish {
                form.request_close_as(CloseReason::Activated);
            }
            finish || !holds_ok(ui)
        });
        requests.extend(shown.requests);
        if held.refusal().is_some_and(|(_, refused)| *refused != *values) {
            held.clear_refusal();
        }
        // The pass reports a press only in the pass that took the input, so a second pass of the frame files nothing.
        if shown.picked == Some(0) && !held.is_waiting() {
            held.file(values.clone());
        }
        if finish && shown.closed == Some(CloseReason::Activated) {
            return Some(held.finish().map_or(DialogResult::Cancel, DialogResult::Ok));
        }
        shown.closed.map(|_| DialogResult::Cancel)
    }

    /// OK as the button: files the values for [`pump`] to answer, and answers them once the app accepted them.
    fn confirm(&mut self, _: &Context) -> Option<Self::Result> {
        if self.held.is_accepted() {
            return self.held.finish();
        }
        if !self.held.is_waiting() {
            self.held.file(self.values.clone());
        }
        None
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.held.state()
    }

    fn can_reset(&self) -> bool {
        self.defaults.is_some()
    }

    /// Reset as the button: the tool's defaults, with the dialog left open.
    fn reset(&mut self, ctx: &Context) -> bool {
        let Some(defaults) = &self.defaults else { return false };
        self.values.clone_from(defaults);
        if let Some(scope) = self.scope {
            retire_drafts(ctx, scope, None);
        }
        true
    }

    /// The values by key, and `preview` where the dialog has the check box.
    fn json_fields(&self) -> Option<Value> {
        let mut fields = self.values.clone();
        if self.spec.preview {
            fields.insert("preview".to_owned(), json!(self.preview));
        }
        Some(Value::Object(fields))
    }

    super::batch::sets_all_or_none!(values, preview);

    /// Sets a field as its row does: a key the dialog has, whose row takes input now, to a value of the kind the
    /// field holds. A colour is checked at OK, as the dialog's OK does.
    fn set_json_field(&mut self, _: &Context, field: &str, value: Value) -> Result<(), String> {
        if field == "preview" && self.spec.preview {
            self.preview = value.as_bool().ok_or_else(|| FieldRefusal::Rejects(&value).message(field))?;
            return Ok(());
        }
        if !self.spec.keys.contains(&field) {
            return Err(FieldRefusal::Unknown.message(field));
        }
        if (self.spec.inactive)(&self.values, field) {
            return Err(FieldRefusal::Inactive.message(field));
        }
        if !same_kind(self.values.get(field), &value) {
            return Err(FieldRefusal::Rejects(&value).message(field));
        }
        self.values.insert(field.to_owned(), value);
        Ok(())
    }

    fn take_color_request(&mut self) -> Option<ColorRequest> {
        self.requests.take_color()
    }

    fn answer_color(&mut self, key: &str, color: craft::theme::Srgba) {
        self.requests.answer_color(key, color);
    }

    fn cancelled(&mut self, _: &Context) {
        self.requests.cancel();
    }
}

/// Answers the OK the open dialog filed: its colours are checked, then its spec runs; a refusal keeps the dialog open
/// with the reason. Releases what a dialog closed without OK held. Once per frame, after the shell pass.
pub fn pump(app: &mut VectorcraftApp, ctx: &Context) {
    let Some(dialogs) = app.dialogs() else { return };
    settle_tool_color(app, &dialogs);
    let filed = dialogs.with(|host| {
        let form = host.get_mut::<OptionForm>()?;
        Some((form.spec, form.extra.clone(), form.held.take()?))
    });
    if let Some((spec, extra, answer)) = filed {
        let verdict = accept(app, spec, &answer, &extra);
        dialogs.with(|host| {
            if let Some(form) = host.get_mut::<OptionForm>() {
                form.held.answer(verdict.map_err(Label::from));
            }
        });
        ctx.request_repaint();
    }
    if let Some((DialogResult::Cancel, Some(key))) = dialogs.with(|host| host.take_keyed::<OptionForm>())
        && let Some(cancelled) = SPECS.iter().find(|spec| spec.key == key).and_then(|spec| spec.cancelled)
    {
        cancelled(app);
    }
}

/// `answer` accepted or refused: every colour is a colour, and the spec runs.
fn accept(app: &mut VectorcraftApp, spec: &OptionSpec, answer: &Map<String, Value>, extra: &Value) -> Result<(), String> {
    for key in spec.colors {
        if let Some(color) = answer.get(*key).and_then(Value::as_str) {
            checked(color)?;
        }
    }
    (spec.run)(app, answer, extra).map(|_| ())
}
