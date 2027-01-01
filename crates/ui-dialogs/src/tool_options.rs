//! What the Tool Options dialogs share: their title, setting a tool's options, the switches that show and set a
//! preference, the reference point row, and reading and setting a length a dialog holds.

use craft::behavior::Anchor9;
use craft::i18n::Word;
use craft::ui::contract::{Bind, Politeness, Show as _, announce};
use craft::ui::dialog::{FieldRefusal, dialog_id};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamKind};
use craft::ui::pickers::{ReferencePoint, ReferencePointLook};
use craft::ui::runtime::env::{Label, WordRows, WordsOverride, with_env};
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use vectorcraft_doc::Unit;
use vectorcraft_engine::Prefs;
use vectorcraft_engine::cmd::prefscmds::spec;

use super::form;
use crate::VectorcraftApp;

/// The title of `tool`'s options dialog: "{tool} Options".
pub fn title(tool: &str) -> String {
    let label = vectorcraft_tools::tool_info(tool).map_or("", |t| t.label);
    crate::i18n::fmt(tl!("{tool} Options"), &[("tool", tl!(label))])
}

/// The title of `tool`'s settings dialog, which holds preferences: "{tool} Settings".
pub fn settings_title(tool: &str) -> String {
    let label = vectorcraft_tools::tool_info(tool).map_or("", |t| t.label);
    crate::i18n::fmt(tl!("{tool} Settings"), &[("tool", tl!(label))])
}

/// The menu row that opens `tool`'s settings: "{tool} Settings…".
pub fn settings_entry(tool: &str) -> String {
    let label = vectorcraft_tools::tool_info(tool).map_or("", |t| t.label);
    crate::i18n::fmt(tl!("{tool} Settings…"), &[("tool", tl!(label))])
}

/// Sets `tool`'s options to `values` (`tool.setOption`), the options its next drag and click use.
pub fn set_options(app: &mut VectorcraftApp, tool: &str, values: Map<String, Value>) -> Result<(), String> {
    app.run("tool.setOption", json!({"tool": tool, "values": values})).map(|_| ())
}

/// The options `tool` has before any are set, which Reset in its options dialog puts back.
pub fn default_options(tool: &str) -> Value {
    vectorcraft_tools::create(tool).options()
}

/// The [`default_options`] of `tool` that `params` have rows for, as the rows hold them.
pub fn default_fields(tool: &str, params: &[Param]) -> DialogFields {
    let Value::Object(mut options) = default_options(tool) else { return DialogFields::new() };
    options.retain(|key, _| params.iter().any(|row| row.key == *key));
    form::fields_of(params, &options)
}

/// Sets the options of `tool` its dialog changed: those in `values` that differ from `opened`, the options the dialog
/// opened with. An option the dialog left alone is not sent, so a value set some other way while it was open stays.
pub fn set_changed_options(app: &mut VectorcraftApp, tool: &str, opened: &Map<String, Value>, mut values: Map<String, Value>) -> Result<(), String> {
    values.retain(|key, value| opened.get(key) != Some(value));
    if values.is_empty() { Ok(()) } else { set_options(app, tool, values) }
}

/// Saves values of a tool's option rows, by row key and in the rows' units.
pub type SaveOptions = fn(&mut VectorcraftApp, &str, Map<String, Value>) -> Result<(), String>;

/// The option rows of a tool: its options dialog shows them, and so does the Tool Options section of the Properties
/// panel.
pub struct ToolRows {
    /// The rows, in the dialog's order.
    pub params: Vec<Param>,
    /// The saved values as the rows hold them.
    pub fields: DialogFields,
    /// Saves the values the user changed.
    pub save: SaveOptions,
    /// Whether a panel section keeps the plain headings, because captions under two of them read the same or need them.
    /// A heading with a check box is a switch, and a panel section always shows it.
    pub headings: bool,
}

impl ToolRows {
    /// `params` with the values `fields`, which `save` saves. A panel section shows them without their headings.
    pub fn new(params: Vec<Param>, fields: DialogFields, save: SaveOptions) -> Self {
        ToolRows { params, fields, save, headings: false }
    }

    /// The rows with their headings in a panel section too.
    pub fn with_headings(mut self) -> Self {
        self.headings = true;
        self
    }

    /// `params` over the saved options of `tool`, which `tool.setOption` sets.
    pub fn of(app: &VectorcraftApp, tool: &str, params: Vec<Param>) -> Self {
        let options = app.session().tool_options_of(tool);
        let fields = options.as_object().map(|options| form::fields_of(&params, options)).unwrap_or_default();
        Self::new(params, fields, set_options)
    }

    /// The rows as a panel section shows them: without the dialog's notes, with its headings only if the rows need them
    /// ([`Self::with_headings`]), and with no room for the caption of a row that has none.
    pub fn in_panel(mut self) -> Self {
        let headings = self.headings;
        self.params.retain(|row| match row.kind {
            ParamKind::Section => headings,
            ParamKind::ReadOnlyText { .. } => false,
            _ => true,
        });
        self.params = self.params.into_iter().map(|row| if row.label.as_str().is_empty() { row.full_width() } else { row }).collect();
        self
    }
}

/// The key of the options dialog of the freehand tools (the Pencil, the Paintbrush, Smooth, the Blob Brush and the
/// Eraser).
pub const FREEHAND: &str = "freehandOptions";

/// A kept switch's last seen value, edit flag, and announcement baseline. These keys have no rows, and
/// [`form::json_of`] leaves them out.
const SEEN: &str = "__switchSeen";
const CHANGED: &str = "__switchChanged";
const ANNOUNCED: &str = "__switchAnnounced";

/// A switch of a tool's dialogs whose value is a preference.
struct KeptSpec {
    tool: &'static str,
    /// The key of the tool's dialogs.
    dialog: &'static str,
    /// The dialog's field.
    field: &'static str,
    /// The preference OK stores the switch in.
    pref: &'static str,
    read: fn(&Prefs) -> bool,
}

const KEPT: &[KeptSpec; 3] = &[
    KeptSpec { tool: "arc", dialog: "arc", field: "easeEnds", pref: "easeArcEnds", read: |prefs| prefs.ease_arc_ends },
    KeptSpec { tool: "ellipse", dialog: "ellipse", field: "live", pref: "keepEllipseAnchorsLive", read: |prefs| prefs.keep_ellipse_anchors_live },
    KeptSpec {
        tool: "paintbrush",
        dialog: FREEHAND,
        field: "clickDrawsDot",
        pref: "paintbrushClickDrawsDot",
        read: |prefs| prefs.paintbrush_click_draws_dot,
    },
];

/// The preferences that the tools' dialogs show and set, in the order of the table of their switches.
#[derive(Default)]
pub struct KeptPreferences {
    /// Their current values, which the open dialogs read.
    live: [Arc<AtomicBool>; KEPT.len()],
}

/// Each frame and before a dialog request of automation: gives the open dialogs the current values of the preferences
/// their switches follow.
pub fn sync(app: &VectorcraftApp) {
    for (spec, live) in KEPT.iter().zip(&app.open_dialogs().kept.live) {
        let now = (spec.read)(&app.session().prefs);
        if live.swap(now, Ordering::Relaxed) != now
            && let Some(ctx) = app.ui_ctx()
        {
            ctx.request_repaint();
        }
    }
}

/// The field and the current value of the switch of `tool`'s options that is a preference, if it has one.
pub fn kept_value(app: &VectorcraftApp, tool: &str) -> Option<(&'static str, bool)> {
    KEPT.iter().find(|spec| spec.tool == tool).map(|spec| (spec.field, (spec.read)(&app.session().prefs)))
}

/// Saves the options of `tool` in `values`, and its switch that is a preference in that preference (`prefs.set`).
pub fn set_options_and_kept(app: &mut VectorcraftApp, tool: &str, mut values: Map<String, Value>) -> Result<(), String> {
    let kept = KEPT.iter().find(|spec| spec.tool == tool).and_then(|spec| Some((spec.pref, values.remove(spec.field)?)));
    if !values.is_empty() {
        set_options(app, tool, values)?;
    }
    match kept {
        Some((pref, value)) => app.run("prefs.set", json!({"key": pref, "value": value})).map(|_| ()),
        None => Ok(()),
    }
}

/// Announces the switches of the window's dialogs that followed their preferences.
pub fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(dialogs) = app.dialogs() else { return };
    dialogs.with(|host| {
        for kept in KEPT {
            if let Some(dialog) = host.get_mut_by_id::<HostedParamDialog>(dialog_id(kept.dialog)) {
                announce_move(ctx, kept.pref, dialog);
            }
        }
    });
}

/// Announces a preference change in the dialog host's viewport and advances that dialog's baseline. A run that only
/// measures the window announces nothing, so it leaves the change for the run that draws.
pub fn announce_move(ctx: &egui::Context, pref: &str, dialog: &mut HostedParamDialog) {
    if craft::ui::runtime::measure::active(ctx) {
        return;
    }
    let fields = dialog.fields();
    if let Some(kept) = KEPT.iter().find(|kept| kept.pref == pref)
        && let (Some(before), Some(on)) = (fields.bool(ANNOUNCED), fields.bool(SEEN))
        && before != on
        && !switch_changed(fields, kept.field)
    {
        dialog.set_field(ANNOUNCED, on.into());
        let setting = spec(pref).map_or("", |spec| tl!(spec.label));
        let text = if on { tl!("{setting} is now on.") } else { tl!("{setting} is now off.") };
        announce(ctx, crate::i18n::fmt(text, &[("setting", setting)]), Politeness::Polite);
    }
}

/// The switch of an open dialog that shows and sets a preference. Until it is changed in the dialog, it follows the
/// preference.
#[derive(Clone)]
pub struct KeptSwitch {
    spec: &'static KeptSpec,
    live: Arc<AtomicBool>,
}

impl KeptSwitch {
    /// The switch of `tool`'s dialogs, if they have one.
    pub fn of(app: &VectorcraftApp, tool: &str) -> Option<Self> {
        let at = KEPT.iter().position(|spec| spec.tool == tool)?;
        let (spec, live) = (KEPT.get(at)?, app.open_dialogs().kept.live.get(at)?.clone());
        live.store((spec.read)(&app.session().prefs), Ordering::Relaxed);
        Some(Self { spec, live })
    }

    /// The dialog's field, which is also the parameter of the shape's command that takes its value.
    pub fn field(&self) -> &'static str {
        self.spec.field
    }

    /// Gives a dialog's start `values` the switch at the preference.
    pub fn start(&self, values: &mut Map<String, Value>) {
        let now = self.live.load(Ordering::Relaxed);
        values.insert(self.spec.field.into(), json!(now));
        values.insert(SEEN.into(), json!(now));
        values.insert(CHANGED.into(), json!(false));
        values.insert(ANNOUNCED.into(), json!(now));
    }

    /// Whether the switch in `fields` was changed in the dialog.
    pub fn changed(&self, fields: &DialogFields) -> bool {
        switch_changed(fields, self.spec.field)
    }

    /// Moves a switch that was not changed in the dialog to the preference's current value, which [`announce_move`]
    /// then announces. Returns the values Reset gives it.
    pub fn follow(&self, fields: &mut DialogFields) -> DialogFields {
        let now = self.live.load(Ordering::Relaxed);
        if self.changed(fields) {
            fields.set(CHANGED, true);
            fields.set(SEEN, fields.bool(self.spec.field).unwrap_or(now));
        } else if fields.bool(self.spec.field) != Some(now) {
            fields.set(self.spec.field, now);
            fields.set(SEEN, now);
        }
        // Reset takes the current preference silently and resumes following from that value.
        DialogFields::from_pairs([(self.spec.field, now), (SEEN, now), (CHANGED, false), (ANNOUNCED, now)])
    }

    /// The value OK uses: the switch as it was changed in the dialog, otherwise the preference as it is now.
    pub fn value(&self, app: &VectorcraftApp, fields: &DialogFields) -> bool {
        fields.bool(self.spec.field).filter(|_| self.changed(fields)).unwrap_or_else(|| (self.spec.read)(&app.session().prefs))
    }

    /// Stores a switch changed in the dialog in its preference (`prefs.set`), unless the preference holds that value.
    pub fn store(&self, app: &mut VectorcraftApp, fields: &DialogFields) -> Result<(), String> {
        let on = self.value(app, fields);
        if on == (self.spec.read)(&app.session().prefs) {
            return Ok(());
        }
        app.run("prefs.set", json!({"key": self.spec.pref, "value": on})).map(|_| ())
    }
}

/// Whether the [`KeptSwitch`] `field` of a dialog holding `fields` was changed there, also when it was then set back.
pub fn switch_changed(fields: &DialogFields, field: &str) -> bool {
    fields.bool(CHANGED) == Some(true) || fields.bool(field) != fields.bool(SEEN)
}

/// The reference point `key` holds as an index 0-8 into [`Anchor9::ALL`] (top left first, row by row); an
/// index past 8 is 8 and a missing or negative one is 0.
pub fn reference_index(fields: &DialogFields, key: &str) -> usize {
    fields.int(key).map_or(0, |n| n.clamp(0, 8) as usize)
}

/// The dialog reference picker's corner labels use the app catalog's existing title-case keys.
fn localized_reference_corners() -> WordRows {
    [
        (Word::keyed("referencePoint.topLeft", "Top left"), "Top Left"),
        (Word::keyed("referencePoint.topRight", "Top right"), "Top Right"),
        (Word::keyed("referencePoint.bottomLeft", "Bottom left"), "Bottom Left"),
        (Word::keyed("referencePoint.bottomRight", "Bottom right"), "Bottom Right"),
    ]
    .into_iter()
    .fold(WordRows::new(), |rows, (word, source)| {
        let translated = tl!(source);
        if translated == source { rows } else { rows.row(word, translated) }
    })
}

/// The set-time rule of a nine-point reference row: keeps a whole number from 0 to 8 as the index under `key` and
/// refuses any other value, so [`reference_index`] never reads one as another point.
pub fn set_reference(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    let index = form::whole_number(&value).filter(|index| (0..=8).contains(index)).ok_or_else(|| FieldRefusal::Rejects(&value).message(key))?;
    fields.set(key, index);
    Ok(())
}

/// A row of the nine-point reference picker over the index `key` holds ([`reference_index`]). Automation sets it by
/// [`set_reference`].
pub fn reference_param(key: &str, label: impl Into<Label>) -> Param {
    reference_row(key, label, false).on_set(set_reference)
}

/// A row of the nine-point reference picker for a dialog whose OK refuses a value that is not an index from 0 to 8:
/// such a value shows no point picked, so any pick replaces it.
pub fn exact_reference_param(key: &str, label: impl Into<Label>) -> Param {
    reference_row(key, label, true)
}

fn reference_row(key: &str, label: impl Into<Label>, exact: bool) -> Param {
    let name = key.to_owned();
    Param::custom(key, label, move |ui, fields, _| {
        let held = if exact {
            fields.int(&name).and_then(|n| usize::try_from(n).ok()).filter(|n| *n < Anchor9::ALL.len())
        } else {
            Some(reference_index(fields, &name))
        };
        let shown = held.unwrap_or(Anchor9::ALL.len());
        let mut anchor = held.and_then(|at| Anchor9::ALL.get(at).copied());
        let picker = ReferencePoint::new(tl!("Reference Point"), Bind::bound(&mut anchor)).look(ReferencePointLook::Squares);
        let show = |ui: &mut egui::Ui| picker.show(ui);
        let words = localized_reference_corners();
        let edit = if words.iter().next().is_some() {
            with_env(ui, |overrides| overrides.words = Some(WordsOverride::Overlay(words)), show)
        } else {
            show(ui)
        };
        if let Some(picked) = Anchor9::ALL.iter().position(|point| Some(*point) == anchor).filter(|at| *at != shown) {
            fields.set(name.clone(), picked as i64);
        }
        edit.response
    })
    .opens_with(0_i64)
}

/// The length `key` holds in points: a number as it is, a text as a length with or without a unit
/// ("25.4 mm"), so automation that types a unit still reads. `default` when the key is missing or does not read.
pub fn length_of(fields: &DialogFields, key: &str, default: f64) -> f64 {
    fields.number(key).or_else(|| fields.text(key).and_then(|text| Unit::Points.parse(text))).unwrap_or(default)
}

/// The points `value` gives: a number as it is, a text as the length it reads as ([`length_of`]).
pub fn length_value(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| Unit::Points.parse(value.as_str()?))
}

/// The set-time rule of a length a custom row keeps under `key` ([`length_value`]). Refuses any other value.
pub fn set_length(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    fields.set(key, length_value(&value).ok_or_else(|| FieldRefusal::Rejects(&value).message(key))?);
    Ok(())
}
