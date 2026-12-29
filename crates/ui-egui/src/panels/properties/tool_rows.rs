//! The option rows of the tools' dialogs in the Tool Options section, and the value being edited in one of them.

use std::collections::BTreeMap;

use craft::behavior::{EditEvent, EditEvents, GestureId};
use craft::ui::contract::{Bind, LabelScheme, ShowContainer as _};
use craft::ui::form::{FieldGroup, SliderFieldLayout};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, ParamRows};
use craft::ui::runtime::{env::Env, measure};
use craft::ui::text::{RangeAlert, TextWords};
use egui::Ui;
use serde_json::{Map, Value};

use super::tool_section::{EditTarget, edits_text, focused_text_is_plain, painted_shapes};
use crate::VectorcraftApp;
use crate::dialogs::tool_options::ToolRows;
use crate::dialogs::{dimension, form};

/// Gives the option rows of a tool with their saved values.
pub(super) type RowsOf = fn(&VectorcraftApp, &str) -> ToolRows;

/// What the rows edit: the tool with its document and units, its options, and the values the rows show for them.
#[derive(Clone, Debug)]
struct Saved {
    target: EditTarget,
    dimension_per_document: bool,
    options: Value,
    values: Map<String, Value>,
}

impl Saved {
    fn of(app: &VectorcraftApp, tool: &str, rows: &ToolRows) -> Self {
        Saved {
            target: EditTarget::of(app),
            dimension_per_document: tool == "dimension" && app.session.prefs.dimension_options_per_document,
            options: app.session.tool_options_of(tool),
            values: form::json_of(&rows.params, &rows.fields),
        }
    }

    /// Whether `now` has the same document, tool, units, save destination, and saved values.
    fn holds(&self, now: &Self) -> bool {
        self.target.same_fields(&now.target)
            && self.dimension_per_document == now.dimension_per_document
            && self.options == now.options
            && self.values == now.values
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
    gesture: GestureId,
    focus: Option<egui::Id>,
    /// The values are what the edit stands for now. An expression or text that is no number is saved on commit only.
    ready: bool,
    /// The section was drawn since the end of the previous pass.
    pub(super) shown: bool,
}

/// A row edit saved on a canvas press that the field may still commit.
#[derive(Clone, Debug)]
pub(super) struct RowsSavedOnPress {
    target: EditTarget,
    dimension_per_document: bool,
    changes: BTreeMap<String, PressedValue>,
    /// The section was drawn since the end of the previous pass.
    pub(super) shown: bool,
}

#[derive(Clone, Debug)]
struct PressedValue {
    value: Value,
    gesture: GestureId,
    focus: Option<egui::Id>,
}

impl RowsSavedOnPress {
    fn matches(&self, saved: &Saved) -> bool {
        self.target.same_fields(&saved.target) && self.dimension_per_document == saved.dimension_per_document
    }
}

impl RowsDraft {
    /// Saves the values the edit proposed, if the rows still edit the same options.
    pub(super) fn commit(self, app: &mut VectorcraftApp) {
        let tool = self.saved.target.tool();
        let rows = (self.rows)(app, tool).in_panel();
        if self.ready && self.saved.holds(&Saved::of(app, tool, &rows)) {
            app.ui.properties_panel.remembered.keep(tool, &self.fields);
            let mut changes = self.saved.changes(&rows, &self.fields);
            let saved_on_press = &app.ui.properties_panel.rows_saved_on_press;
            if let Some(press) = saved_on_press.as_ref().filter(|press| press.matches(&self.saved)) {
                changes.retain(|key, value| !press.changes.get(key).is_some_and(|old| old.value == *value));
            }
            if save(app, tool, &rows, changes.clone()) {
                let state = &mut app.ui.properties_panel.rows_saved_on_press;
                let mut press = state.take().filter(|press| press.matches(&self.saved)).unwrap_or_else(|| RowsSavedOnPress {
                    target: self.saved.target,
                    dimension_per_document: self.saved.dimension_per_document,
                    changes: BTreeMap::new(),
                    shown: self.shown,
                });
                press.changes.extend(changes.into_iter().map(|(key, value)| (key, PressedValue { value, gesture: self.gesture, focus: self.focus })));
                press.shown |= self.shown;
                *state = Some(press);
            }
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

/// What the controls of a tool's options reported in a pass.
#[derive(Debug, Default)]
pub(crate) struct RowEdits {
    /// The latest gesture that proposed a value.
    updated: Option<GestureId>,
    /// The gestures that committed or canceled.
    ended: Vec<GestureId>,
    /// An edit ended with a value.
    pub committed: bool,
    /// The last edit ended without a value.
    pub canceled: bool,
    /// A field holds text that is not a value.
    pub unparsed: bool,
    /// The range of the entry that a field set to its nearest limit.
    pub out_of_range: Option<RangeAlert>,
}

impl RowEdits {
    /// Adds what one control reported.
    pub fn note<T>(&mut self, events: &EditEvents<T>, unparsed: bool, out_of_range: Option<RangeAlert>) {
        for event in events.iter() {
            match event {
                EditEvent::Update { id, .. } => self.updated = Some(*id),
                EditEvent::Commit { id, .. } | EditEvent::Cancel { id, .. } => self.ended.push(*id),
                _ => {}
            }
        }
        self.committed |= events.committed().is_some();
        if let Some(last) = events.last() {
            self.canceled = matches!(last, EditEvent::Cancel { .. });
        }
        self.unparsed |= unparsed;
        self.out_of_range = out_of_range.or(self.out_of_range.take());
    }
}

/// The options of the active tool while its controls are drawn.
struct Editing {
    tool: &'static str,
    rows_of: RowsOf,
    rows: ToolRows,
    saved: Saved,
    draft: Option<RowsDraft>,
    /// The values the controls show and edit: those of the edit that has not ended, or the saved ones.
    fields: DialogFields,
    /// The shapes painted before the controls.
    painted: usize,
}

impl Editing {
    /// Takes the options of the active tool, `tool`, and the edit in them that has not ended.
    fn begin(app: &VectorcraftApp, ui: &Ui, tool: &'static str, rows_of: RowsOf) -> Self {
        let mut rows = rows_of(app, tool).in_panel();
        let saved = Saved::of(app, tool, &rows);
        let draft = app.ui.properties_panel.rows_draft.clone().filter(|draft| draft.saved.holds(&saved));
        let fields = match &draft {
            Some(draft) => draft.fields.clone(),
            None => {
                app.ui.properties_panel.remembered.put_back(tool, &mut rows.fields);
                rows.fields.clone()
            }
        };
        Editing { tool, rows_of, rows, saved, draft, fields, painted: painted_shapes(ui) }
    }

    /// Identifies the controls by their document, tool, units, and save destination.
    fn id(&self) -> impl std::hash::Hash + std::fmt::Debug + use<> {
        ("tool-rows", self.saved.target.fields_id(), self.saved.dimension_per_document)
    }

    /// Keeps an edit that has not ended. A finished one saves the options it changed in one command, and Escape during
    /// an edit saves nothing. An error goes to the status bar.
    fn finish(self, app: &mut VectorcraftApp, ui: &Ui, edits: &RowEdits) {
        let Editing { tool, rows_of, rows, saved, draft, fields, painted } = self;
        if measure::active(ui.ctx()) {
            return;
        }
        let mut changes = saved.changes(&rows, &fields);
        let focus = ui.memory(|memory| memory.focused());
        let state = &mut app.ui.properties_panel.rows_saved_on_press;
        if let Some(mut press) = state.take().filter(|press| press.matches(&saved)) {
            // Skip each value the press saved until its own gesture ends or changes.
            press.changes.retain(|key, old| {
                let same = changes.get(key) == Some(&old.value);
                if same {
                    changes.remove(key);
                }
                !edits.ended.contains(&old.gesture)
                    && (edits.updated != Some(old.gesture) || same)
                    && !(edits.unparsed && focus.is_some() && focus == old.focus)
            });
            press.shown = true;
            *state = (!press.changes.is_empty()).then_some(press);
        }
        app.ui.properties_panel.rows_draft = if edits.committed || edits.canceled {
            None
        } else {
            edits.updated.or_else(|| draft.as_ref().map(|draft| draft.gesture)).map(|gesture| {
                // A field scrolled out of view keeps its number because it receives no input.
                let plain = focused_text_is_plain(ui, painted);
                let has_value = edits.updated.is_some() || draft.is_some_and(|draft| draft.ready);
                let ready = !edits.unparsed && plain.unwrap_or_else(|| !edits_text(ui) && has_value);
                RowsDraft { saved, rows: rows_of, fields: fields.clone(), gesture, focus, ready, shown: true }
            })
        };
        if let Some(alert) = &edits.out_of_range {
            app.status(range_message(alert, &Env::of(ui)));
        }
        if edits.committed {
            app.ui.properties_panel.remembered.keep(tool, &fields);
            save(app, tool, &rows, changes);
        }
    }
}

/// Draws the option rows of the active tool, `tool`.
pub(super) fn option_rows(app: &mut VectorcraftApp, ui: &mut Ui, tool: &'static str, rows_of: RowsOf) {
    let mut editing = Editing::begin(app, ui, tool, rows_of);
    let title = crate::dialogs::tool_options::title(tool);
    let mut edits = RowEdits::default();
    ui.push_id(editing.id(), |ui| {
        // The group sets the label scheme. `ParamRows::labels` would also draw a card under each heading's rows, and two
        // cards do not fit beside each other in the panel.
        FieldGroup::new(title.clone()).labels(LabelScheme::Inline).show(ui, |ui, _| {
            let rows = ParamRows::new(title.clone(), &editing.rows.params, Bind::bound(&mut editing.fields));
            let out = rows.sliders(SliderFieldLayout::Stacked).show(ui);
            edits.note(&out.events, out.unparsed, out.out_of_range);
        });
    });
    editing.finish(app, ui, &edits);
}

/// Draws the kind of dimension that the Dimension tool, `tool`, makes and the style of new dimensions.
pub(super) fn dimension_rows(app: &mut VectorcraftApp, ui: &mut Ui, tool: &'static str) {
    dimension::mode_control(app, ui);
    let mut editing = Editing::begin(app, ui, tool, |app, _| dimension::rows(app));
    let edits = ui.push_id(editing.id(), |ui| dimension::tool_style(app, ui, &mut editing.fields)).inner;
    editing.finish(app, ui, &edits);
}

/// Formats the range and units for a clamped entry using the dialog's range messages.
pub(crate) fn range_message(alert: &RangeAlert, env: &Env) -> String {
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

fn save(app: &mut VectorcraftApp, tool: &str, rows: &ToolRows, changes: Map<String, Value>) -> bool {
    if changes.is_empty() {
        return false;
    }
    if let Err(error) = (rows.save)(app, tool, changes) {
        app.status(error);
        return false;
    }
    true
}
