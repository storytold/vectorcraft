//! The dialog that playback shows at an action's step whose dialog mark is on: the step's recorded values, to change for
//! this playback. The recorded step stays as it is. An effect's step shows the rows of the effect's own dialog, and any
//! other step a row for each recorded value that [`command::step_rows`] edits. There is no preview.

use std::collections::{BTreeMap, HashSet};

use craft::automation::actions::{ActionList, ActionStep};
use craft::ui::contract::Bind;
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult, ParamTab};
use serde_json::{Map, Value};
use vectorcraft_doc::appearance::ON_ART;

use super::color_context::OwnerProfiles;
use super::command::{self, Setting};
use super::effect_params::{EffectCx, effect_params, heading, loads_texture};
use super::host::{HeldOptions, open_held_with};
use super::row_color::same_color;
use super::{effect, form};
use crate::VectorcraftApp;

/// The dialog's key.
pub(crate) const KEY: &str = "actionStep";

/// The command that applies an effect, whose dialog has the effect's own rows.
const APPLY_EFFECT: &str = "effect.apply";

/// The step's `onArt`, its `defaultOnArt` if omitted, or off if both are absent.
/// Returns `None` if either switch is invalid or the effect's targets do not all support the option.
fn step_on_art(app: &VectorcraftApp, id: &str, params: &Value) -> Option<bool> {
    app.session.effect_on_art(id, params, None)?;
    let default = params.get("defaultOnArt").map_or(Some(false), Value::as_bool)?;
    params.get("params").and_then(|values| values.get(ON_ART)).map_or(Some(default), Value::as_bool)
}

/// What a step's dialog edits.
#[derive(Clone)]
enum Rows {
    /// The recorded params of a command.
    Command { id: String, params: Map<String, Value>, setting: Setting },
    /// The values of the effect that an [`APPLY_EFFECT`] step applies.
    Effect(Box<EffectCx>),
}

impl Rows {
    fn of(app: &VectorcraftApp, step: &ActionStep, plays: Option<&Value>) -> Option<Self> {
        if step.command == APPLY_EFFECT {
            let id = effect_of(step)?;
            let mut cx = EffectCx::new(app, id, false);
            cx.on_art = plays.and_then(|params| step_on_art(app, id, params));
            return Some(Self::Effect(Box::new(cx)));
        }
        Some(Self::Command { id: step.command.clone(), params: step.params.as_object()?.clone(), setting: Setting::of(app) })
    }

    /// The rows and tabs while the dialog holds `fields`.
    fn layout(&self, fields: &DialogFields) -> (Vec<Param>, Vec<ParamTab>) {
        match self {
            Self::Command { id, params, setting } => {
                // Whether a scale or a size is a percentage or a distance follows the dialog's own box, such as Relative.
                let mut params = params.clone();
                for (key, value) in &mut params {
                    if let (Value::Bool(recorded), Some(on)) = (value, fields.bool(key)) {
                        *recorded = on;
                    }
                }
                (command::step_rows(id, &params, *setting), Vec::new())
            }
            Self::Effect(cx) => match vectorcraft_plugins::effect::installed(&cx.id) {
                Some(plugin) => form::plugin_layout(plugin.manifest()),
                None => (effect_params(cx, fields), Vec::new()),
            },
        }
    }

    /// The params that `fields` stand for.
    fn values(&self, fields: &DialogFields) -> Map<String, Value> {
        match self {
            Self::Command { id, params, setting } => form::json_in(command::color_form(id), &command::step_rows(id, params, *setting), fields),
            Self::Effect(cx) => effect::params_of_rows(&cx.id, &effect_params(cx, fields), fields),
        }
    }

    /// The values the dialog opens with.
    fn opening(&self, app: &VectorcraftApp, step: &ActionStep) -> DialogFields {
        match self {
            Self::Command { id, params, setting } => {
                let rows = command::step_rows(id, params, *setting);
                let shown = params.iter().filter(|(key, _)| rows.iter().any(|row| row.key == **key)).map(|(k, v)| (k.clone(), v.clone())).collect();
                form::fields_in(command::color_form(id), &rows, &shown)
            }
            Self::Effect(cx) => {
                let recorded = step.params.get("params").and_then(Value::as_object).cloned().unwrap_or_default();
                let mut values = effect::step_values(app, &cx.id, recorded);
                if vectorcraft_effects::takes_on_art(&cx.id) {
                    // Without the box, the step keeps the option it recorded.
                    match cx.on_art {
                        Some(on) => values.insert(ON_ART.into(), on.into()),
                        None => values.remove(ON_ART),
                    };
                }
                effect::fields_of_params(&cx.id, &effect_params(cx, &DialogFields::new()), &values)
            }
        }
    }

    /// `step` with the values of `fields` that differ from those of `opened`; every other param stays as it was recorded.
    /// Colors compare as the rows show them, since two of them can have the same `#rrggbb` in the working RGB space.
    fn edited(&self, step: &ActionStep, opened: &DialogFields, fields: &DialogFields) -> ActionStep {
        let (before, mut changed) = (self.values(opened), self.values(fields));
        changed.retain(|key, value| match (opened.color(key), fields.color(key)) {
            (Some(opened), Some(shown)) => !same_color(opened, shown),
            _ => before.get(key) != Some(value),
        });
        let mut params = step.params.as_object().cloned().unwrap_or_default();
        match self {
            Self::Command { .. } => {
                for (key, written) in &mut changed {
                    if let (Some(recorded), Some(picked)) = (params.get(key), fields.color(key))
                        && let Some(color) = command::picked_components(key, recorded, picked)
                    {
                        *written = color;
                    }
                }
                params.extend(changed);
            }
            Self::Effect(cx) => {
                if let Some(style) = effect::take_warp_style(&cx.id, fields, &mut changed) {
                    params.insert("effect".into(), Value::String(format!("warp.{style}")));
                }
                effect::keep_chosen_stack_order(&cx.id, fields, &mut changed, None);
                let mut values = params.get("params").and_then(Value::as_object).cloned().unwrap_or_default();
                values.extend(changed);
                params.insert("params".into(), Value::Object(values));
            }
        }
        ActionStep::new(step.command.clone(), Value::Object(params))
    }

    fn title(&self) -> String {
        match self {
            Self::Command { id, .. } => {
                let label = vectorcraft_engine::find_command(id).map_or(id.as_str(), |c| crate::i18n::t_id(id, c.label));
                label.trim_end_matches('…').trim_end().to_string()
            }
            Self::Effect(cx) => heading(cx),
        }
    }
}

/// The effect that an [`APPLY_EFFECT`] step applies, when its params read as an effect and its values.
fn effect_of(step: &ActionStep) -> Option<&str> {
    step.params.get("params").is_none_or(|values| values.is_null() || values.is_object()).then_some(())?;
    step.params.get("effect")?.as_str()
}

/// Whether effect `id` has rows that this dialog can show. A 3D effect and SVG Filters have dialogs of their own, and
/// Load Texture… needs the effect's own dialog.
fn effect_has_rows(app: &VectorcraftApp, id: &str) -> bool {
    if vectorcraft_effects::effect_info(id).is_none()
        || vectorcraft_effects::is_three_d(id)
        || id == vectorcraft_effects::SVG_FILTER
        || loads_texture(id)
    {
        return false;
    }
    effect_params(&EffectCx::new(app, id, false), &DialogFields::new()).iter().any(|row| !matches!(row.kind, ParamKind::Section))
}

/// The commands whose steps are commands of their own, which play without a dialog.
const BATCHES: [&str; 2] = ["command.batch", "action.batch"];

/// The steps of `list` that have a dialog, as (action, step).
pub(crate) fn steps_with_dialog(app: &VectorcraftApp, list: &ActionList) -> HashSet<(usize, usize)> {
    let setting = Setting::of(app);
    let mut effects: BTreeMap<&str, bool> = BTreeMap::new();
    let mut found = HashSet::new();
    let steps = list.actions().iter().enumerate().flat_map(|(at, action)| action.steps.iter().enumerate().map(move |(i, step)| ((at, i), step)));
    for (at, step) in steps {
        let command = step.command.as_str();
        let has_dialog = if command == APPLY_EFFECT {
            effect_of(step).is_some_and(|id| *effects.entry(id).or_insert_with(|| effect_has_rows(app, id)))
        } else {
            vectorcraft_engine::find_command(command).is_some()
                && !BATCHES.contains(&command)
                && !crate::menus::plays_in_app(command)
                && step.params.as_object().is_some_and(|params| !command::step_rows(command, params, setting).is_empty())
        };
        if has_dialog {
            found.insert(at);
        }
    }
    found
}

/// Opens the dialog of `step` on its recorded values. OK calls `ok` with the step as the dialog leaves it, whose `Err`
/// keeps the dialog open with the reason. Cancel calls `cancel`. An error when there is no window.
/// `plays` holds the resolved playback params for the `onArt` box. `None` omits the box.
pub(crate) fn open(
    app: &mut VectorcraftApp,
    step: ActionStep,
    plays: Option<&Value>,
    ok: impl Fn(&mut VectorcraftApp, ActionStep) -> Result<(), String> + 'static,
    cancel: impl FnOnce(&mut VectorcraftApp) + 'static,
) -> Result<DialogId, String> {
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let rows = Rows::of(app, &step, plays).ok_or("the step has no dialog")?;
    let fields = rows.opening(app, &step);
    let opened = fields.clone();
    let (shown, title) = (rows.clone(), rows.title());
    let dialog = HostedParamDialog::new(&ctx, KEY, fields, move |fields| {
        let (params, tabs) = shown.layout(fields);
        // These tabs contain form fields, so the dialog scrolls them.
        ParamDialog::new(KEY, title.clone(), params).tabs(tabs).collection_body(false).values(Bind::bound(fields))
    });
    let options = HeldOptions { cancel: Some(Box::new(cancel)), ..Default::default() };
    // The rows hold display colors. OK writes the numbers that show as them in the opening document, through the profiles
    // that it has by then.
    let document = app.session.active().map(|st| st.uid);
    let profiles = OwnerProfiles::of_active(app);
    let confirm = move |app: &mut VectorcraftApp, answer: &ParamResult| {
        profiles.follow(app.session.documents().iter().find(|st| Some(st.uid) == document).map(|st| &*st.doc));
        let edited = profiles.scoped(|| rows.edited(&step, &opened, &answer.fields));
        ok(app, edited)
    };
    open_held_with(app, dialog, confirm, options).ok_or_else(|| "no window".into())
}
