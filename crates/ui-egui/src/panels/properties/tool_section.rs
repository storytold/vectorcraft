//! The Properties panel's Tool Options section, shown with nothing selected: the active tool's main options and a
//! button that opens its Tool Options dialog.

use craft::behavior::{EditEvent, Mixed};
use craft::i18n::decimal_digit;
use craft::keymap::CommandRef;
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _, Sizing};
use craft::ui::form::Field;
use craft::ui::patterns::form_dialogs::{Param, ParamRows};
use craft::ui::runtime::env::{Env, UnitKind};
use craft::ui::text::{NumberField, NumberOutput};
use egui::{Context, Event, Id, ImeEvent, Key, RawInput, Shape, Ui, ViewportId};
use serde_json::{Map, Value, json};
use vectorcraft_tools::addons::{anchor_eraser, extend_path, measure_inspect, tangent_circle, trim};
use vectorcraft_tools::distort::liquify::LiquifyKind;
use vectorcraft_tools::settings::{LIQUIFY, SYMBOLISM};

use super::tool_rows::{RowsOf, dimension_rows, option_rows, range_message};
use crate::VectorcraftApp;
use crate::dialogs::tool_options::ToolRows;

/// A tool option being typed or scrubbed. A canvas press can set it before the field commits.
#[derive(Clone, Debug)]
pub(crate) struct ToolDraft {
    /// What the fields edited when the value was typed.
    target: EditTarget,
    /// The option's key in `tool.setOption`.
    pub(crate) key: &'static str,
    /// The press-ready value in option units, if the current edit has one.
    pub(crate) value: Option<f64>,
    /// The stored option at the time of the edit.
    before: Option<f64>,
    /// The section was drawn since [`drop_unshown_tool_draft`] last ran.
    shown: bool,
}

impl ToolDraft {
    /// Whether the field still edits the option it began with.
    fn matches(&self, target: &EditTarget, options: &Value) -> bool {
        self.target.holds(self.key, target) && options[self.key].as_f64() == self.before
    }

    /// Whether the Control bar field still shows the same option in the same units.
    pub(crate) fn matches_bar(&self, target: &EditTarget, options: &Value) -> bool {
        self.target.same_fields(target) && self.matches(target, options)
    }
}

/// The document and tool the section edits, and the settings that affect its fields. A draft is dropped when its
/// field's target changes ([`EditTarget::holds`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct EditTarget {
    /// The active document's uid, used in the Properties field ids.
    document: Option<u64>,
    /// The number of times the active document has been reverted.
    reverts: u64,
    /// The active tool.
    tool: &'static str,
    /// The General unit's label.
    unit: &'static str,
    /// The Numbers Without Units Are Points preference.
    bare_points: bool,
    /// The tool's Use Pressure Pen, which dims Intensity.
    pressure: bool,
    /// The Live Paint Bucket shows Width only while Highlight is on.
    highlight: bool,
    /// The Shape Builder and the Fill Area tool take a Gap Length only while Gap Detection is on.
    gap_detection: bool,
}

impl EditTarget {
    /// Captures the document, tool and field settings of the active Tool Options section.
    pub(crate) fn of(app: &VectorcraftApp) -> Self {
        let tool = app.session.tool_id();
        let options = app.session.tool_options_of(tool);
        EditTarget {
            document: super::target_key(app),
            reverts: app.session.active().map_or(0, |st| st.reverts),
            tool,
            unit: app.session.general_unit().label(),
            bare_points: app.session.prefs.numbers_without_units_are_points,
            pressure: options["usePressure"].as_bool().unwrap_or(false),
            highlight: options["highlight"].as_bool().unwrap_or(false),
            gap_detection: options["gapDetection"].as_bool().unwrap_or(false),
        }
    }

    /// Identifies the active tool and the loaded version of its document.
    fn document_tool(&self) -> (Option<u64>, u64, &'static str) {
        (self.document, self.reverts, self.tool)
    }

    /// Identifies rows by the active document, its revert count, the tool and the length settings.
    pub(crate) fn fields_id(&self) -> (Option<u64>, u64, &'static str, &'static str, bool) {
        (self.document, self.reverts, self.tool, self.unit, self.bare_points)
    }

    /// The active tool.
    pub(super) fn tool(&self) -> &'static str {
        self.tool
    }

    /// Whether `now` has the same document and tool, and reads and shows lengths the same way.
    pub(super) fn same_fields(&self, now: &Self) -> bool {
        self.fields_id() == now.fields_id()
    }

    /// Whether option `key` still has the same document, tool, and field settings in `now`.
    fn holds(&self, key: &str, now: &Self) -> bool {
        self.document_tool() == now.document_tool()
            && match key {
                "width" if self.tool == "livePaintBucket" => self.highlight == now.highlight,
                "width" if self.tool == "livePaintSelection" => true,
                "width" | "height" | "diameter" => self.unit == now.unit && self.bare_points == now.bare_points,
                "intensity" => self.pressure == now.pressure,
                "gapLength" => self.gap_detection == now.gap_detection,
                _ => true,
            }
    }
}

/// Sets pending tool options from the Control bar and Properties before the tool handles a press.
/// A field that commits later finds its value already set. An error goes to the status bar.
pub(crate) fn commit_tool_draft(app: &mut VectorcraftApp) {
    crate::toolbar::commit_bar_tool_draft(app);
    if let Some(draft) = app.ui.properties_panel.tool_draft.take()
        && let Some(value) = draft.value
        && panel_shows_options(app)
        && draft.target.holds(draft.key, &EditTarget::of(app))
        && app.session.tool_options_of(draft.target.tool)[draft.key].as_f64() == draft.before
    {
        set_options(app, draft.target.tool, Map::from_iter([(draft.key.to_owned(), json!(value))]));
    }
    if let Some(draft) = app.ui.properties_panel.rows_draft.take()
        && panel_shows_options(app)
    {
        draft.commit(app);
    }
}

/// Applies a pending tool option on canvas press unless the field can still receive text in this pass.
pub(crate) fn commit_tool_draft_on_press(app: &mut VectorcraftApp, ui: &Ui) {
    if !edits_text(ui) {
        commit_tool_draft(app);
    }
}

/// Forgets pending edits and saves on press when their section was hidden in the pass that ends.
pub(crate) fn drop_unshown_tool_draft(app: &mut VectorcraftApp) {
    let panel = &mut app.ui.properties_panel;
    for draft in [&mut panel.tool_draft, &mut panel.bar_tool_draft] {
        if draft.as_mut().is_some_and(|draft| !std::mem::take(&mut draft.shown)) {
            *draft = None;
        }
    }
    let draft = &mut app.ui.properties_panel.rows_draft;
    if draft.as_mut().is_some_and(|draft| !std::mem::take(&mut draft.shown)) {
        *draft = None;
    }
    let saved_on_press = &mut app.ui.properties_panel.rows_saved_on_press;
    if saved_on_press.as_mut().is_some_and(|press| !std::mem::take(&mut press.shown)) {
        *saved_on_press = None;
    }
}

/// Whether the current document and tool offer a Tool Options section.
pub(super) fn eligible(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| !st.selection.has_objects_or_guides() && st.selection.slices.is_empty())
        && crate::toolbar::has_options_dialog(app.session.tool_id())
}

/// The dock can change before the next panel pass. Check the actual panel body and section eligibility on press.
fn panel_shows_options(app: &VectorcraftApp) -> bool {
    crate::panel_docking::panel_body_shown(app, "properties") && eligible(app)
}

/// How the section shows a tool's options.
#[derive(Clone, Copy)]
enum Options {
    /// The rows of the tool's options dialog.
    Rows(RowsOf),
    /// Controls the function draws for the active tool.
    Fields(fn(&mut VectorcraftApp, &mut Ui, &'static str)),
}

/// The options the section shows, by tool. A tool with an options dialog that is not here has only the button that opens
/// the dialog.
static OPTIONS: &[(&[&str], Options)] = &[
    (&[vectorcraft_tools::circle::ID], Options::Fields(|app, ui, _| crate::toolbar::circle_options(app, ui))),
    (&[trim::ID], Options::Fields(|app, ui, _| crate::toolbar::trim_options(app, ui))),
    (LIQUIFY, Options::Fields(liquify_fields)),
    (SYMBOLISM, Options::Fields(symbolism_fields)),
    (&["livePaintBucket", "livePaintSelection", "shapeBuilder", "fillArea"], Options::Fields(option_form_fields)),
    (&["eyedropper"], Options::Fields(|app, ui, _| crate::dialogs::eyedropper::inline(ui, app))),
    (&[vectorcraft_tools::select_by_path::ID], Options::Rows(|app, _| crate::dialogs::select_by_path_options::rows(app))),
    (&["objectsOnPath"], Options::Rows(|app, _| crate::dialogs::objects_on_path_options::rows(app))),
    (&[vectorcraft_tools::three_point_arc::ID], Options::Rows(|app, _| crate::dialogs::three_point_arc_options::rows(app))),
    (&[vectorcraft_tools::curvature_circle::ID], Options::Rows(|app, _| crate::dialogs::curvature_circle_options::rows(app))),
    (&crate::dialogs::freehand::TOOLS, Options::Rows(crate::dialogs::freehand::rows)),
    (&[anchor_eraser::ID, extend_path::ID, measure_inspect::ID, tangent_circle::ID], Options::Rows(crate::addons::pathtools::rows)),
    (&crate::dialogs::shapes::OPTION_TOOLS, Options::Rows(|app, tool| crate::dialogs::shapes::rows(app, tool))),
    (&["flare"], Options::Rows(|app, _| crate::dialogs::flare_options::rows(app))),
    (&["blend"], Options::Rows(|app, _| crate::dialogs::blend_options::rows(app))),
    (&["dimension"], Options::Fields(dimension_rows)),
    (&["perspectiveGrid"], Options::Rows(|app, _| crate::dialogs::perspective_options::rows(app))),
];

/// How the section shows the options of `tool`, if it does.
fn options_of(tool: &str) -> Option<Options> {
    OPTIONS.iter().find(|(tools, _)| tools.contains(&tool)).map(|(_, options)| *options)
}

/// Whether the section shows options of `tool` beside the button that opens its dialog.
#[cfg(test)]
pub(super) fn shows_options(tool: &str) -> bool {
    options_of(tool).is_some()
}

/// Draws the active tool's supported fields and the button that opens its dialog.
pub(super) fn tool_section(app: &mut VectorcraftApp, ui: &mut Ui) {
    let tool = app.session.tool_id();
    super::section(tl!("Tool Options")).show(ui, |ui, _| {
        match options_of(tool) {
            Some(Options::Rows(rows)) => option_rows(app, ui, tool, rows),
            Some(Options::Fields(show)) => show(app, ui, tool),
            None => {}
        }
        Button::command(CommandRef::with_params("tool.options", json!({ "tool": tool })))
            .label(tl!("Tool Options…"))
            .sizing(Sizing::FillWidth)
            .show(ui);
    });
}

/// The Liquify tool `kind`'s Width and Height (the Global Brush Dimensions the seven tools share), Intensity, and its
/// Twirl Rate (Twirl) or Complexity (Scallop, Crystallize, Wrinkle). Intensity is dimmed while Use Pressure Pen is on,
/// as in the dialog. Changed values are set with one `tool.setOption` on commit (Enter, Tab, a step or scrub release, or
/// a press elsewhere). Escape cancels a typed edit or scrub without setting a value. An error goes to the status bar.
/// The other rows of the tool's dialog follow them.
fn liquify_fields(app: &mut VectorcraftApp, ui: &mut Ui, tool: &'static str) {
    let Some(kind) = LiquifyKind::parse(tool) else { return };
    let opts = app.session.tool_options_of(kind.id());
    let edit_target = EditTarget::of(app);
    let pressure = edit_target.pressure;
    let target = edit_target.document_tool();
    let lengths = crate::canvas::rulers::general_lengths(app);
    let mut edits = ToolEdits::begin(app, &opts, edit_target);
    for (key, name) in [("width", tl!("Width")), ("height", tl!("Height"))] {
        let now = opts[key].as_f64();
        Field::new(name).show(ui, |ui, _| {
            let field =
                NumberField::length(name, Bind::given(now), lengths).range(0.5..=10_000.0).scrub_by_label().edit_target(edit_target.fields_id());
            let (out, text) = show_number(ui, field, &mut edits.range_status);
            edits.edited(key, now, &out, text, |v| v);
        });
    }
    // The tool keeps Intensity as a fraction. The field shows a whole percentage, as the dialog does, and sets the one shown.
    let intensity = opts["intensity"].as_f64().map(|v| (v * 100.0).round());
    Field::new(tl!("Intensity")).show(ui, |ui, _| {
        let field = NumberField::new(tl!("Intensity"), Bind::given(intensity))
            .unit_kind(UnitKind::Percent)
            .range(0.0..=100.0)
            .whole_steps()
            .commit_decimals(0)
            .enabled(!pressure)
            .scrub_by_label()
            // A value typed is also dropped when Use Pressure Pen dims the field, and when the saved fraction changes
            // without changing the whole percentage shown.
            .edit_target((target, pressure, opts["intensity"].as_f64().map(f64::to_bits)));
        let (out, text) = show_number(ui, field, &mut edits.range_status);
        edits.edited("intensity", intensity, &out, text, |v| v.round() / 100.0);
    });
    if kind == LiquifyKind::Twirl {
        let now = opts["rate"].as_f64();
        Field::new(tl!("Twirl Rate")).show(ui, |ui, _| {
            let field = NumberField::new(tl!("Twirl Rate"), Bind::given(now))
                .unit_kind(UnitKind::Degrees)
                .range(-180.0..=180.0)
                .scrub_by_label()
                .edit_target(target);
            let (out, text) = show_number(ui, field, &mut edits.range_status);
            edits.edited("rate", now, &out, text, |v| v);
        });
    }
    if kind.has_affects() {
        let now = opts["complexity"].as_f64();
        Field::new(tl!("Complexity")).show(ui, |ui, _| {
            let field = NumberField::new(tl!("Complexity"), Bind::given(now)).range(0.0..=15.0).step(1.0).scrub_by_label().edit_target(target);
            let (out, text) = show_number(ui, field, &mut edits.range_status);
            edits.edited("complexity", now, &out, text, |v| v);
        });
    }
    edits.finish(app);
    option_rows(app, ui, tool, liquify_rows);
}

/// The rows of Liquify tool `tool`'s dialog that [`liquify_fields`] does not draw itself.
fn liquify_rows(app: &VectorcraftApp, tool: &str) -> ToolRows {
    let Some(kind) = LiquifyKind::parse(tool) else { return ToolRows::of(app, tool, Vec::new()) };
    let mut rows = crate::dialogs::liquify::panel_rows(app, kind);
    rows.params.retain(|row| !matches!(row.key.as_str(), "width" | "height" | "intensity" | "rate" | "complexity"));
    rows
}

/// The active Symbolism tool's shared brush settings and the rows appropriate to that tool.
fn symbolism_fields(app: &mut VectorcraftApp, ui: &mut Ui, tool: &'static str) {
    let opts = app.session.tool_options_of(tool);
    let target = EditTarget::of(app);
    let lengths = crate::canvas::general_lengths(app);
    let mut rows = crate::dialogs::symbolism_options::params(lengths);
    let pressure: Vec<_> = rows.iter().filter(|row| row.key == "usePressure").cloned().collect();
    rows.retain(|row| !matches!(row.key.as_str(), "tool" | "diameter" | "intensity" | "usePressure" | "density"));
    let mut edits = ToolEdits::begin(app, &opts, target);

    let diameter = opts["diameter"].as_f64();
    Field::new(tl!("Diameter")).show(ui, |ui, _| {
        let field =
            NumberField::length(tl!("Diameter"), Bind::given(diameter), lengths).range(2.0..=2000.0).scrub_by_label().edit_target(target.fields_id());
        let (out, text) = show_number(ui, field, &mut edits.range_status);
        edits.edited("diameter", diameter, &out, text, |v| v);
    });
    symbolism_number(ui, &mut edits, "intensity", tl!("Intensity"), tool != "symbolSprayer");
    ui.push_id("symbolism-pressure", |ui| symbolism_choices(ui, &pressure, &mut edits));
    symbolism_number(ui, &mut edits, "density", tl!("Symbol Set Density:").trim_end_matches([':', '：', ' ', '\u{a0}']), true);
    ui.push_id("symbolism-options", |ui| symbolism_choices(ui, &rows, &mut edits));
    edits.finish(app);
}

fn symbolism_number(ui: &mut Ui, edits: &mut ToolEdits<'_>, key: &'static str, name: &'static str, enabled: bool) {
    let value = edits.opts[key].as_f64();
    Field::new(name).show(ui, |ui, _| {
        let field = NumberField::new(name, Bind::given(value))
            .range(1.0..=10.0)
            .enabled(enabled)
            .scrub_by_label()
            .edit_target((edits.target.document_tool(), key));
        let (out, text) = show_number(ui, field, &mut edits.range_status);
        edits.edited(key, value, &out, text, |v| v);
    });
}

/// Reuse the dialog's choice and checkbox rows, including the active-tool conditions.
fn symbolism_choices(ui: &mut Ui, rows: &[Param], edits: &mut ToolEdits<'_>) {
    let mut values = edits.opts.as_object().cloned().unwrap_or_default();
    values.insert("tool".into(), json!(edits.target.tool));
    let mut fields = crate::dialogs::form::fields_of(rows, &values);
    let out = ParamRows::new(tl!("Symbolism Tools Options"), rows, Bind::bound(&mut fields)).show(ui);
    let changed = crate::dialogs::form::json_of(rows, &fields);
    for key in out.edited {
        if let Some(value) = changed.get(&key).filter(|value| edits.opts.get(&key) != Some(*value)) {
            edits.set.insert(key, value.clone());
        }
    }
}

/// The pending numeric field and committed tool settings for one pass of Tool Options.
struct ToolEdits<'a> {
    opts: &'a Value,
    target: EditTarget,
    set: Map<String, Value>,
    draft: Option<ToolDraft>,
    range_status: Option<String>,
}

impl<'a> ToolEdits<'a> {
    fn begin(app: &mut VectorcraftApp, opts: &'a Value, target: EditTarget) -> Self {
        let draft = take_number_draft(app, opts, &target);
        Self { opts, target, set: Map::new(), draft, range_status: None }
    }

    fn edited(&mut self, key: &'static str, shown: Option<f64>, out: &NumberOutput, text: Option<Option<bool>>, to_option: fn(f64) -> f64) {
        let before = self.opts[key].as_f64();
        let events = &out.edit.events;
        if let Some(value) = events.committed().copied().flatten().map(to_option)
            && before != Some(value)
        {
            self.set.insert(key.to_owned(), json!(value));
        }

        track_number_draft(&mut self.draft, self.target, key, before, shown, (out, text), to_option);
    }

    fn finish(self, app: &mut VectorcraftApp) {
        app.ui.properties_panel.tool_draft = self.draft.map(|draft| ToolDraft { shown: true, ..draft });
        if let Some(message) = self.range_status {
            app.status(message);
        }
        if !self.set.is_empty() {
            set_options(app, self.target.tool, self.set);
        }
    }
}

fn take_number_draft(app: &mut VectorcraftApp, options: &serde_json::Value, target: &EditTarget) -> Option<ToolDraft> {
    app.ui.properties_panel.tool_draft.take().filter(|draft| draft.matches(target, options))
}

/// Keeps a typed number for a canvas press and clears the field's draft when the edit ends or is rejected.
/// The painted text can be a known plain number or known nonliteral input, which withdraws the pending value.
/// A focused field with unseen text can keep its draft while nothing edits the text. With no focused text,
/// the tracker uses the widget's update, if there is one.
pub(crate) fn track_number_draft(
    draft: &mut Option<ToolDraft>,
    edit_target: EditTarget,
    key: &'static str,
    before: Option<f64>,
    shown: Option<f64>,
    (out, text): (&NumberOutput, Option<Option<bool>>),
    to_option: impl FnOnce(f64) -> f64,
) {
    let events = &out.edit.events;
    let current = draft.as_ref().is_some_and(|draft| draft.key == key);
    let update = match events.last() {
        Some(EditEvent::Update { value, .. }) => Some(*value),
        None | Some(EditEvent::Begin { .. }) => None,
        Some(_) => {
            *draft = draft.take().filter(|draft| draft.key != key);
            return;
        }
    };
    if out.rejected || out.edit.rejected || out.escaped || out.submitted || out.text_lost_focus {
        *draft = draft.take().filter(|draft| draft.key != key);
    } else if current || update.is_some() {
        let text = match text {
            // Retain the draft when the clipped field receives no input that could edit its text.
            Some(None) if update.is_none() && !out.unparsed && current => return,
            Some(text) => Some(text.unwrap_or(false)),
            None => None,
        };
        let value = match (text, &out.edit.shown) {
            // A field can coalesce an update when the user re-enters the last proposed value.
            (Some(true), Some(Mixed::Same(value))) if !out.unparsed => **value,
            (Some(_), _) => None,
            (None, _) if out.unparsed => None,
            (None, _) => match update {
                Some(value) => value.filter(|value| Some(*value) != shown),
                None => return,
            },
        };
        // Keep the edit after an expression or a blank withdraws its number.
        let value = value.map(to_option).filter(|value| before != Some(*value));
        *draft = Some(ToolDraft { target: edit_target, key, value, before, shown: true });
    }
}

/// The rows of the Live Paint tools, the Shape Builder and the Fill Area tool, whose dialogs are option forms.
fn option_form_fields(app: &mut VectorcraftApp, ui: &mut Ui, tool: &'static str) {
    let target = EditTarget::of(app);
    let options = app.session.tool_options_of(tool);
    let mut draft = take_number_draft(app, &options, &target);
    let mut shown = false;
    let mut range_status = None;
    let status_sets = app.ui.status_sets;
    crate::dialogs::option_form::tool_properties(app, ui, tool, &mut |ui, key, field, current, enabled| {
        let before = options[key].as_f64();
        let field = field.edit_target((target.document_tool(), target.highlight, target.gap_detection, before.map(f64::to_bits)));
        let (out, text) = show_number(ui, field, &mut range_status);
        if enabled {
            shown = true;
            track_number_draft(&mut draft, target, key, before, Some(current), (&out, text), |value| value);
        }
        out.edit.events.committed().copied().flatten()
    });
    if let Some(message) = range_status
        && app.ui.status_sets == status_sets
    {
        app.status(message);
    }
    app.ui.properties_panel.tool_draft = draft.filter(|_| shown).map(|draft| ToolDraft { shown: true, ..draft });
}

/// Records a range message on commit and reads the field's painted text. A focused field that paints no text counts
/// as unknown while the input leaves its text alone. If input may have edited the unseen text, the field has no
/// press-ready number.
pub(crate) fn show_number(ui: &mut Ui, field: NumberField<'_>, range_status: &mut Option<String>) -> (NumberOutput, Option<Option<bool>>) {
    let ctx = ui.ctx().clone();
    let layer = ui.layer_id();
    let start = painted_shapes(ui);
    let out = field.show(ui);
    if let Some(alert) = &out.out_of_range {
        *range_status = Some(range_message(alert, &Env::of(ui)));
    }
    let text = out.caret.map(|_| {
        let decimal = Env::of(ui).format().separators().0;
        ctx.graphics(|graphics| {
            graphics.get(layer)?.all_entries().skip(start).find_map(|entry| match &entry.shape {
                Shape::Text(run) => Some(is_literal(&run.galley.job.text, decimal)),
                _ => None,
            })
        })
        .or_else(|| edits_text(ui).then_some(false))
    });
    (out, text)
}

/// The number of shapes painted on the layer of `ui` so far, for [`focused_text_is_plain`].
pub(super) fn painted_shapes(ui: &Ui) -> usize {
    ui.ctx().graphics(|graphics| graphics.get(ui.layer_id()).map_or(0, |paint| paint.next_idx().0))
}

/// Whether the focused control shows a plain number, from the text painted in it after the first `start` shapes of the
/// layer. `None` when it painted no text.
pub(super) fn focused_text_is_plain(ui: &Ui, start: usize) -> Option<bool> {
    let ctx = ui.ctx();
    let rect = ctx.memory(|memory| memory.focused()).and_then(|id| ctx.read_response(id))?.rect;
    let decimal = Env::of(ui).format().separators().0;
    ctx.graphics(|graphics| {
        graphics.get(ui.layer_id())?.all_entries().skip(start).find_map(|entry| match &entry.shape {
            Shape::Text(run) if rect.contains(run.visual_bounding_rect().center()) => Some(is_literal(&run.galley.job.text, decimal)),
            _ => None,
        })
    })
}

/// Installs the input observer before the host installs Craft's input router.
pub fn install_tool_draft_input(ctx: &Context) {
    ctx.add_plugin(ToolDraftInput);
}

struct ToolDraftInput;

impl egui::Plugin for ToolDraftInput {
    fn debug_name(&self) -> &'static str {
        "VectorCraft Tool Options text input"
    }

    fn input_hook(&mut self, ctx: &Context, input: &mut RawInput) {
        note_routed_text_input(ctx, input.viewport_id, &input.events);
    }
}

fn routed_text_input_id(viewport: ViewportId) -> Id {
    Id::unique(("vectorcraft.tool_options.routed_text_input", viewport))
}

/// Records whether the next pass has input that may edit text before Craft routes it.
pub(crate) fn note_routed_text_input(ctx: &Context, viewport: ViewportId, events: &[Event]) {
    if events.iter().any(routed_text_edit) {
        let pass = ctx.cumulative_pass_nr_for(viewport);
        ctx.data_mut(|data| data.insert_temp(routed_text_input_id(viewport), pass));
    }
}

fn routed_text_edit(event: &Event) -> bool {
    match event {
        Event::Text(text) | Event::Paste(text) | Event::MiddleClickPaste { text, .. } => !text.is_empty(),
        Event::Cut | Event::Ime(ImeEvent::Commit(_) | ImeEvent::Preedit { .. }) => true,
        Event::Ime(ImeEvent::DeleteSurrounding { before_chars, after_chars }) => *before_chars != 0 || *after_chars != 0,
        Event::Ime(ImeEvent::DeleteSurroundingBytes { before_bytes, after_bytes }) => *before_bytes != 0 || *after_bytes != 0,
        Event::AccessKitActionRequest(request) => {
            use egui::accesskit::{Action, ActionData};
            matches!(request.action, Action::SetValue | Action::ReplaceSelectedText) && matches!(&request.data, Some(ActionData::Value(_)))
        }
        _ => false,
    }
}

/// Whether the focused field could have received a text edit in this pass.
pub(super) fn edits_text(ui: &Ui) -> bool {
    let ctx = ui.ctx();
    let pass = ctx.cumulative_pass_nr();
    let id = routed_text_input_id(ctx.viewport_id());
    ctx.data(|data| data.get_temp::<u64>(id)) == Some(pass)
        || ui.input(|input| {
            input.events.iter().any(|event| match event {
                Event::Key { key, pressed: true, modifiers, .. } => match key {
                    Key::Backspace | Key::Delete => true,
                    Key::H | Key::K | Key::U | Key::W => modifiers.ctrl,
                    Key::Z | Key::Y => modifiers.command,
                    _ => false,
                },
                _ => routed_text_edit(event),
            })
        })
}

/// Classifies text the field's codec has already read. An x followed by a numeric operand is
/// multiplication, while a unit spelling such as px can contain x.
fn is_literal(text: &str, decimal: char) -> bool {
    let text = text.trim();
    let text = text.strip_prefix('-').unwrap_or(text).trim_start();
    let number_char = |ch| ch == decimal || decimal_digit(ch).is_some();
    text.starts_with(number_char)
        && !text.contains(['+', '-', '*', '/', '×', '÷', '(', ')'])
        && !text.match_indices(['x', 'X']).any(|(at, sign)| text[at + sign.len()..].trim_start().starts_with(number_char))
}

/// Sets `tool`'s options to `values`. An error goes to the status bar.
fn set_options(app: &mut VectorcraftApp, tool: &str, values: Map<String, serde_json::Value>) {
    if let Err(e) = crate::dialogs::tool_options::set_options(app, tool, values) {
        app.status(e);
    }
}
