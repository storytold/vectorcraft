//! The option rows of the tools' dialogs in the Tool Options section, and the value being edited in one of them.

use std::collections::BTreeMap;

use craft::behavior::EditEvent;
use craft::ui::contract::{Bind, LabelScheme};
use craft::ui::form::SliderFieldLayout;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, ParamRows};
use craft::ui::runtime::{env::Env, measure};
use craft::ui::text::{RangeAlert, TextWords};
use egui::Ui;
use serde_json::{Map, Value};

use super::tool_section::{EditTarget, edits_text, focused_text_is_plain, painted_shapes};
use crate::VectorcraftApp;
use crate::dialogs::form;
use crate::dialogs::tool_options::ToolRows;

/// Gives the option rows of a tool with their saved values.
pub(super) type RowsOf = fn(&VectorcraftApp, &str) -> ToolRows;

/// What the rows edit: the tool with its document and units, its options, and the values the rows show for them.
#[derive(Clone, Debug)]
struct Saved {
    target: EditTarget,
    options: Value,
    values: Map<String, Value>,
}

impl Saved {
    fn of(app: &VectorcraftApp, tool: &str, rows: &ToolRows) -> Self {
        Saved { target: EditTarget::of(app), options: app.session.tool_options_of(tool), values: form::json_of(&rows.params, &rows.fields) }
    }

    /// Whether `now` has the same document, tool, units and saved values.
    fn holds(&self, now: &Self) -> bool {
        self.target.same_fields(&now.target) && self.options == now.options && self.values == now.values
    }

    /// The options in `fields` that differ from the saved ones.
    fn changes(&self, rows: &ToolRows, fields: &DialogFields) -> Map<String, Value> {
        let mut values = form::json_of(&rows.params, fields);
        values.retain(|key, value| self.values.get(key).is_some_and(|saved| saved != value));
        values
    }
}

/// The values the rows show during an edit that has not ended: a number being typed or a slider being dragged.
#[derive(Clone, Debug)]
pub(super) struct RowsDraft {
    /// What the rows edited when the edit began.
    saved: Saved,
    rows: RowsOf,
    fields: DialogFields,
    /// The values are what the edit stands for now. An expression or text that is no number is saved on commit only.
    ready: bool,
    /// The section was drawn since the end of the previous pass.
    pub(super) shown: bool,
}

impl RowsDraft {
    /// Saves the values the edit proposed, if the rows still edit the same options.
    pub(super) fn commit(self, app: &mut VectorcraftApp) {
        let tool = self.saved.target.tool();
        let rows = (self.rows)(app, tool).in_panel();
        if self.ready && self.saved.holds(&Saved::of(app, tool, &rows)) {
            app.ui.properties_panel.remembered.keep(tool, &self.fields);
            save(app, tool, &rows, self.saved.changes(&rows, &self.fields));
        }
    }
}

/// The distances that the switched-off rows of each tool come back with, which are not options of the tool.
#[derive(Clone, Debug, Default)]
pub(super) struct Remembered(BTreeMap<&'static str, Vec<(String, FieldValue)>>);

impl Remembered {
    fn keep(&mut self, tool: &'static str, fields: &DialogFields) {
        let kept: Vec<_> = fields.iter().filter(|(key, _)| key.starts_with("__")).map(|(key, value)| (key.to_owned(), value.clone())).collect();
        if !kept.is_empty() {
            self.0.insert(tool, kept);
        }
    }

    fn put_back(&self, tool: &str, fields: &mut DialogFields) {
        for (key, value) in self.0.get(tool).into_iter().flatten() {
            fields.set(key.as_str(), value.clone());
        }
    }
}

/// Draws the option rows of the active tool, `tool`. A finished edit saves the options it changed in one command.
/// Escape during an edit saves nothing. An error goes to the status bar.
pub(super) fn option_rows(app: &mut VectorcraftApp, ui: &mut Ui, tool: &'static str, rows_of: RowsOf) {
    let mut rows = rows_of(app, tool).in_panel();
    let saved = Saved::of(app, tool, &rows);
    let draft = app.ui.properties_panel.rows_draft.clone().filter(|draft| draft.saved.holds(&saved));
    let mut fields = match &draft {
        Some(draft) => draft.fields.clone(),
        None => {
            app.ui.properties_panel.remembered.put_back(tool, &mut rows.fields);
            rows.fields.clone()
        }
    };
    let title = crate::dialogs::tool_options::title(tool);
    let painted = painted_shapes(ui);
    let out = ui
        .push_id(("tool-rows", saved.target.fields_id()), |ui| {
            ParamRows::new(title, &rows.params, Bind::bound(&mut fields)).sliders(SliderFieldLayout::Stacked).labels(LabelScheme::Inline).show(ui)
        })
        .inner;
    if measure::active(ui.ctx()) {
        return;
    }
    let updated = out.events.iter().any(|event| matches!(event, EditEvent::Update { .. }));
    let committed = out.events.committed().is_some();
    let canceled = matches!(out.events.last(), Some(EditEvent::Cancel { .. }));
    let changes = saved.changes(&rows, &fields);
    app.ui.properties_panel.rows_draft = if committed || canceled || (draft.is_none() && !updated) {
        None
    } else {
        // A field scrolled out of view paints no text: its number stands while no input can have edited it.
        let plain = focused_text_is_plain(ui, painted);
        let ready = !out.unparsed && plain.unwrap_or_else(|| !edits_text(ui) && (updated || draft.is_some_and(|draft| draft.ready)));
        Some(RowsDraft { saved, rows: rows_of, fields: fields.clone(), ready, shown: true })
    };
    if let Some(alert) = &out.out_of_range {
        app.status(range_message(alert, &Env::of(ui)));
    }
    if committed {
        app.ui.properties_panel.remembered.keep(tool, &fields);
        save(app, tool, &rows, changes);
    }
}

/// Formats the range and units for a clamped entry using the dialog's range messages.
pub(super) fn range_message(alert: &RangeAlert, env: &Env) -> String {
    let words = env.words::<TextWords>();
    let units = env.units();
    let unit = alert.unit.as_ref().map(|unit| env.view().resolve(unit));
    let end = |n| match (&unit, alert.unit_kind) {
        (Some(unit), _) => {
            let number = units.number(n, alert.decimals.clone());
            words.range_end.fill(&[("n", number.as_str()), ("unit", unit.as_str())])
        }
        (None, Some(kind)) => units.text(kind, n, alert.decimals.clone()),
        (None, None) => units.number(n, alert.decimals.clone()),
    };
    let sentence = if alert.whole {
        &words.range_integer
    } else if unit.is_some() || alert.unit_kind.is_some() {
        &words.range_value
    } else {
        &words.range_number
    };
    sentence.fill(&[("low", &end(*alert.range.start())), ("high", &end(*alert.range.end()))])
}

fn save(app: &mut VectorcraftApp, tool: &str, rows: &ToolRows, changes: Map<String, Value>) {
    if !changes.is_empty()
        && let Err(error) = (rows.save)(app, tool, changes)
    {
        app.status(error);
    }
}
