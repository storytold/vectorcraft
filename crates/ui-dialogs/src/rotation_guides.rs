//! The rows for the angle ticks of a rotation, in the Rotate tool's dialog and in the Selection tool's settings: Angle
//! Ticks While Rotating and Angle Tick Step. Both dialogs edit the `rotationAngleTicks` and `rotationTickStep`
//! preferences, which the Smart Guides menu and page also set, and save them on OK.

use craft::ui::contract::{Bind, Entry, Props as _, Show as _};
use craft::ui::dialog::FieldRefusal;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamKind};
use craft::ui::text::{NumberField, NumberPick};
use serde_json::{Map, Value, json};
use vectorcraft_engine::Prefs;
use vectorcraft_tools::rotation_step;

use crate::menus::smart_guides::{ANGLE_TICK_STEP, ANGLE_TICKS, STEP_CHOICES};

/// The switch and the step as a dialog opened with them.
#[derive(Clone, Copy, Debug)]
pub struct RotationGuides {
    ticks: bool,
    step: f64,
}

impl RotationGuides {
    /// The switch and the step in `prefs`.
    pub fn of(prefs: &Prefs) -> Self {
        RotationGuides { ticks: ANGLE_TICKS.is_on(prefs), step: ANGLE_TICK_STEP.step(prefs) }
    }

    /// The rows: the switch, then the step, which takes a value while the switch is on. `guides` says that Smart Guides
    /// is on; the tooltips tell that the rows have no effect while it is off.
    pub fn rows(&self, guides: bool) -> Vec<Param> {
        let ticks = Param::new(ANGLE_TICKS.key, tl!(ANGLE_TICKS.label), ParamKind::bool(self.ticks)).not_remembered();
        let step = step_row().opens_with(self.step).enabled_when(ANGLE_TICKS.key, true);
        vec![ticks.tooltip(ANGLE_TICKS.tip(guides)), step.tooltip(ANGLE_TICK_STEP.tip(guides))]
    }

    /// Puts the opening values in `fields`.
    pub fn fill(&self, fields: &mut DialogFields) {
        fields.set(ANGLE_TICKS.key, self.ticks);
        fields.set(ANGLE_TICK_STEP.key, self.step);
    }

    /// The preferences that `fields` changed since the dialog opened, with their new values.
    pub fn changed(&self, fields: &DialogFields) -> Map<String, Value> {
        let mut values = Map::new();
        if let Some(ticks) = fields.bool(ANGLE_TICKS.key).filter(|ticks| *ticks != self.ticks) {
            values.insert(ANGLE_TICKS.key.to_owned(), json!(ticks));
        }
        if let Some(step) = fields.number(ANGLE_TICK_STEP.key).filter(|step| *step != self.step) {
            values.insert(ANGLE_TICK_STEP.key.to_owned(), json!(step));
        }
        values
    }
}

/// The step: a field that takes 1° to 180° and lists the ready steps of the Smart Guides menu.
fn step_row() -> Param {
    let key = ANGLE_TICK_STEP.key;
    Param::custom(key, tl!(ANGLE_TICK_STEP.label), move |ui, fields, _| {
        let ready: Vec<Entry<NumberPick>> =
            STEP_CHOICES.iter().map(|&(label, degrees)| Entry::new(NumberPick::Number(f64::from(degrees)), tl!(label))).collect();
        let field = NumberField::new(tl!(ANGLE_TICK_STEP.label), Bind::given(fields.number(key)));
        let out = field.unit("°").range(rotation_step::RANGE).presets(&ready).id_salt(key).show(ui);
        if let Some(step) = out.edit.value().copied().flatten() {
            fields.set(key, step);
        }
        out.edit.response.clone()
    })
    .on_set(|fields, key, value| match value.as_f64().filter(|step| rotation_step::RANGE.contains(step)) {
        Some(step) => {
            fields.set(key, FieldValue::Number(step));
            Ok(())
        }
        None => Err(FieldRefusal::Rejects(&value).message(key)),
    })
}
