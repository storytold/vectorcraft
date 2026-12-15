//! The Properties panel's Tool Options section, shown with nothing selected: the active tool's main options and a
//! button that opens its Tool Options dialog.

use craft::behavior::EditEvent;
use craft::keymap::CommandRef;
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _, Sizing};
use craft::ui::form::Field;
use craft::ui::runtime::env::UnitKind;
use craft::ui::text::{NumberField, NumberOutput};
use egui::Ui;
use serde_json::{Map, json};
use vectorcraft_tools::distort::liquify::LiquifyKind;

use crate::VectorcraftApp;

/// A value being typed or scrubbed in the Tool Options section, not committed yet. The docked canvas is drawn before
/// the panels, so a press on it sets the value itself ([`commit_tool_draft`]).
#[derive(Clone, Debug)]
pub(super) struct ToolDraft {
    /// What the fields edited when the value was typed.
    target: EditTarget,
    /// The option's key in `tool.setOption`.
    key: &'static str,
    /// The value in the option's unit.
    value: f64,
    /// The section was drawn since [`drop_unshown_tool_draft`] last ran.
    shown: bool,
}

/// The document and tool the section edits, and the settings that affect its fields. A draft is dropped when its
/// field's target changes ([`EditTarget::holds`]).
#[derive(Clone, Copy, Debug)]
struct EditTarget {
    /// The active document's uid, used in the Properties field ids.
    document: Option<u64>,
    /// The active tool.
    tool: &'static str,
    /// The General unit's label.
    unit: &'static str,
    /// The Numbers Without Units Are Points preference.
    bare_points: bool,
    /// The tool's Use Pressure Pen, which dims Intensity.
    pressure: bool,
}

impl EditTarget {
    fn of(app: &VectorcraftApp) -> Self {
        let tool = app.session.tool_id();
        EditTarget {
            document: super::target_key(app),
            tool,
            unit: app.session.general_unit().label(),
            bare_points: app.session.prefs.numbers_without_units_are_points,
            pressure: app.session.tool_options_of(tool)["usePressure"].as_bool().unwrap_or(false),
        }
    }

    /// Whether option `key` still has the same document, tool, and field settings in `now`.
    fn holds(&self, key: &str, now: &Self) -> bool {
        self.document == now.document
            && self.tool == now.tool
            && match key {
                "width" | "height" => self.unit == now.unit && self.bare_points == now.bare_points,
                "intensity" => self.pressure == now.pressure,
                _ => true,
            }
    }
}

/// Sets the Tool Options draft before the tool handles the press. On the docked canvas, the field commits later in
/// the pass and finds the value set. In a floating document window, the field may still be editing when the press
/// arrives, and this sets the value the same way. An error goes to the status bar.
pub(crate) fn commit_tool_draft(app: &mut VectorcraftApp) {
    if let Some(draft) = app.ui.properties_panel.tool_draft.take()
        && draft.target.holds(draft.key, &EditTarget::of(app))
    {
        set_options(app, draft.target.tool, Map::from_iter([(draft.key.to_owned(), json!(draft.value))]));
    }
}

/// Forgets a draft whose section was not drawn in the pass that ends: its field is gone, and the edit with it.
pub(crate) fn drop_unshown_tool_draft(app: &mut VectorcraftApp) {
    let draft = &mut app.ui.properties_panel.tool_draft;
    if draft.as_mut().is_some_and(|draft| !std::mem::take(&mut draft.shown)) {
        *draft = None;
    }
}

/// The Tool Options section of the active tool, when [`crate::toolbar::has_options_dialog`] says it has a Tool Options
/// dialog: for a Liquify tool its Width, Height and Intensity and the tool's own Twirl Rate or Complexity, then a
/// Tool Options… button that opens the dialog (`tool.options`). Other tools show the button alone.
pub(super) fn tool_section(app: &mut VectorcraftApp, ui: &mut Ui) {
    let tool = app.session.tool_id();
    if !crate::toolbar::has_options_dialog(tool) {
        return;
    }
    super::section(tl!("Tool Options")).show(ui, |ui, _| {
        if let Some(kind) = LiquifyKind::parse(tool) {
            liquify_fields(app, ui, kind);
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
fn liquify_fields(app: &mut VectorcraftApp, ui: &mut Ui, kind: LiquifyKind) {
    let opts = app.session.tool_options_of(kind.id());
    let edit_target = EditTarget::of(app);
    let EditTarget { tool: target, unit, bare_points, pressure, .. } = edit_target;
    let length_target = (target, unit, bare_points);
    let lengths = crate::canvas::rulers::general_lengths(app);
    let mut set = Map::new();
    let mut draft = app.ui.properties_panel.tool_draft.take().filter(|draft| draft.target.holds(draft.key, &edit_target));
    // Takes one field's output. `shown` is the number the field was given, and `to_option` turns the field's number
    // into the option's value. A field back at the number it was given, or whose typed text it refused, holds no draft.
    let mut edited = |key: &'static str, shown: Option<f64>, out: &NumberOutput, to_option: fn(f64) -> f64| {
        let events = &out.edit.events;
        if let Some(v) = events.committed().copied().flatten().map(to_option)
            && opts[key].as_f64() != Some(v)
        {
            set.insert(key.to_owned(), json!(v));
        }
        if out.rejected {
            draft = draft.take().filter(|draft| draft.key != key);
            return;
        }
        match events.last() {
            Some(EditEvent::Update { value, .. }) => {
                draft = value.filter(|v| Some(*v) != shown).map(|v| ToolDraft { target: edit_target, key, value: to_option(v), shown: true });
            }
            None | Some(EditEvent::Begin { .. }) => {}
            Some(_) => draft = draft.take().filter(|draft| draft.key != key),
        }
    };
    for (key, name) in [("width", tl!("Width")), ("height", tl!("Height"))] {
        let now = opts[key].as_f64();
        Field::new(name).show(ui, |ui, _| {
            let out = NumberField::length(name, Bind::given(now), lengths).range(0.5..=10_000.0).scrub_by_label().edit_target(length_target).show(ui);
            edited(key, now, &out, |v| v);
        });
    }
    // The tool keeps Intensity as a fraction. The field shows a whole percentage, as the dialog does, and sets the one shown.
    let intensity = opts["intensity"].as_f64().map(|v| (v * 100.0).round());
    Field::new(tl!("Intensity")).show(ui, |ui, _| {
        let out = NumberField::new(tl!("Intensity"), Bind::given(intensity))
            .unit_kind(UnitKind::Percent)
            // The dialog's range.
            .range(1.0..=100.0)
            .whole_steps()
            .commit_decimals(0)
            .enabled(!pressure)
            .scrub_by_label()
            // A value typed is also dropped when Use Pressure Pen dims the field.
            .edit_target((target, pressure))
            .show(ui);
        edited("intensity", intensity, &out, |v| v.round() / 100.0);
    });
    if kind == LiquifyKind::Twirl {
        let now = opts["rate"].as_f64();
        Field::new(tl!("Twirl Rate")).show(ui, |ui, _| {
            let out = NumberField::new(tl!("Twirl Rate"), Bind::given(now))
                .unit_kind(UnitKind::Degrees)
                .range(-180.0..=180.0)
                .scrub_by_label()
                .edit_target(target)
                .show(ui);
            edited("rate", now, &out, |v| v);
        });
    }
    if kind.has_affects() {
        let now = opts["complexity"].as_f64();
        Field::new(tl!("Complexity")).show(ui, |ui, _| {
            let out = NumberField::new(tl!("Complexity"), Bind::given(now)).range(0.0..=15.0).step(1.0).scrub_by_label().edit_target(target).show(ui);
            edited("complexity", now, &out, |v| v);
        });
    }
    app.ui.properties_panel.tool_draft = draft.map(|draft| ToolDraft { shown: true, ..draft });
    if !set.is_empty() {
        set_options(app, target, set);
    }
}

/// Sets `tool`'s options to `values`. An error goes to the status bar.
fn set_options(app: &mut VectorcraftApp, tool: &str, values: Map<String, serde_json::Value>) {
    if let Err(e) = crate::dialogs::tool_options::set_options(app, tool, values) {
        app.status(e);
    }
}
