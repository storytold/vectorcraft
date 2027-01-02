//! Live effect dialogs (Effect menu, Appearance panel): the effect's rows with a live Preview that
//! OK keeps as one undo step and Cancel rolls back. With an index the dialog edits that applied
//! effect in place (`effect.setParams`) instead of adding one (`effect.apply`).
//!
//! Choosing an effect that the target already carries first asks whether to edit it or add
//! another one. The question and the dialog share the one `effect` slot of [`EffectDialogs`].
//!
//! OK sends only the rows whose value differs from [`Open::opened`], the applied effect's values
//! for an edit and the effect's defaults for a new one: an edit keeps every other stored value, and
//! a new effect takes the effect's defaults for the rest. A new Warp or Vector Halftone effect's
//! dialog opens with the values of its last OK that applied, until the app quits.

use std::path::PathBuf;
use std::sync::{Arc, Weak};

use craft::host::{PickRequest, Picked};
use craft::ui::contract::Bind;
use craft::ui::dialog::{DialogId, PromptChoice, StandardPrompt};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamResult};
use craft::ui::runtime::memory::{Lifetime, SaveKey};
use serde_json::{Map, Value, json};
use vectorcraft_doc::Selection;
use vectorcraft_doc::appearance::ON_ART;
use vectorcraft_effects::pixel::{LOADED, TEXTURE_IMAGE, texture};

use super::effect_params::{EffectCx, effect_params, heading, label};
use super::form::{self, RecordedColors};
use super::host::{HeldOptions, open_held_with};
use super::offset_preview::OffsetPreview;
use super::preview::LivePreview;
use super::row_color::ColorForm;
use crate::VectorcraftApp;
use crate::file_asks::{self, Owner};

/// The reply while the Edit or Add New question is open.
const EXISTS: &str = "effectExists";

/// Where an effect's Warp rows remember the last values until the app quits.
const WARP_KEY: SaveKey = SaveKey::new("effect.warp");
/// Where a new Vector Halftone effect's rows remember the last values until the app quits.
const HALFTONE_KEY: SaveKey = SaveKey::new("effect.halftone");

/// Where the dialog of a new effect `id` keeps the values it was last confirmed with until the
/// app quits: Warp's and Vector Halftone's. Other effects open from their defaults.
fn remember_key(id: &str) -> Option<SaveKey> {
    if super::warp_effect::is_warp(id) {
        Some(WARP_KEY)
    } else if id == vectorcraft_effects::addons::halftone::HALFTONE {
        Some(HALFTONE_KEY)
    } else {
        None
    }
}

/// The record of every open effect-area dialog.
#[derive(Default)]
pub(crate) struct EffectDialogs {
    /// The effect dialog, or the question that comes before it.
    pub effect: Option<Open>,
    /// The Halftone dialog.
    pub halftone: Option<super::halftone::Open>,
    /// The envelope dialogs.
    pub envelope: Option<super::envelope::Open>,
    /// The Effect Gallery.
    pub gallery: Option<super::effect_gallery::Open>,
}

/// One effect dialog: what OK needs to build its command, and its live preview.
pub(crate) struct Open {
    /// The dialog's id; while [`asking`](Open::asking), the question's.
    pub id: DialogId,
    /// Identity of this opening, since effect dialogs reuse the same dialog ID.
    opening: Arc<()>,
    /// The drawing and its file generation when the dialog was opened.
    source: Option<(u64, u64)>,
    /// The item the effect goes to, resolved.
    target: Value,
    /// The parameters that find the applied effect (`item`, `aligned`).
    edit_target: Value,
    /// The applied effect being edited; none for a new one.
    index: Option<usize>,
    /// What the edit read in its objects when the dialog, or the question before it, opened; none for a new effect.
    read: Option<ReadEffects>,
    /// The item the command names: the edited effect's, or the one the caller gave.
    item: Option<Value>,
    /// A shared row of a mixed selection: OK edits each object's own copy.
    aligned: bool,
    /// The values the command's absent keys stand for, as the rows show them: the stored ones for
    /// an edit, the effect's defaults for a new effect.
    opened: Map<String, Value>,
    /// For an edited Transform effect, the `stackOrder` that every edited object stored before opening
    /// ([`stored_stack_order`]); `None` for a new one.
    stored_stack_order: Option<String>,
    /// The live preview OK keeps and Cancel rolls back.
    pub preview: LivePreview,
    preview_owner: Option<PreviewOwner>,
    /// The offsets that the preview of an Offset Path effect draws, made off the UI thread.
    offsets: OffsetPreview,
    /// What the rows need from the app.
    pub cx: EffectCx,
    /// Whether the Edit or Add New question is still open.
    asking: bool,
    /// When opened from Action Studio's Effect Settings…, `(doc_uid, reverts, entry_id)`:
    /// OK updates that entry's params in place instead of recording a new effect command.
    action_studio_entry: Option<(u64, u64, u64)>,
    /// The colors of the values that the dialog opened with, which the preview and OK keep until their rows are edited.
    recorded: RecordedColors,
    /// Last Effect had `onArt` off and the dialog has no box for it: OK applies the effect with it off.
    off_art: bool,
}

/// The interaction and preview last written by this opening.
struct PreviewOwner {
    selection: Weak<Selection>,
    command: Option<(String, Value)>,
}

fn active_drawing(app: &VectorcraftApp) -> Option<(u64, u64)> {
    app.session.active().map(|doc| (doc.uid, doc.reverts))
}

impl Open {
    pub(crate) fn owner(&self) -> Option<(DialogId, u64)> {
        self.source.map(|(uid, _)| (self.id, uid))
    }

    /// Finds what the Apply to Fills and Strokes box opens at ([`EffectCx::on_art`]) and puts it in the values: in
    /// `baseline`, and in `shown` unless Last Effect gives one. Without the box, both leave the option out. A
    /// recorded step has no box, since the objects it plays on aren't known here, and keeps its values.
    fn resolve_on_art(&mut self, app: &VectorcraftApp, baseline: &mut Map<String, Value>, shown: &mut Map<String, Value>) {
        if self.action_studio_entry.is_some() || !vectorcraft_effects::takes_on_art(&self.cx.id) {
            return;
        }
        let (_, params) = command_for(&self.cx.id, self.item.as_ref(), self.index, &self.edit_target, self.aligned, Map::new(), None);
        self.cx.on_art = app.session.effect_on_art(&self.cx.id, &params, self.index);
        let given = shown.remove(ON_ART).filter(Value::is_boolean);
        if let Some(on) = self.cx.on_art {
            baseline.insert(ON_ART.into(), on.into());
            shown.insert(ON_ART.into(), given.unwrap_or_else(|| on.into()));
        } else {
            baseline.remove(ON_ART);
            self.off_art = self.index.is_none() && given == Some(Value::Bool(false));
        }
    }

    fn check_source(&self, app: &VectorcraftApp) -> Result<(), String> {
        let active = active_drawing(app);
        if active == self.source {
            Ok(())
        } else if active.map(|(id, _)| id) == self.source.map(|(id, _)| id) {
            Err(tl!("The document was reverted. Reopen this dialog to continue.").into())
        } else {
            Err(tl!("Return to the original drawing to apply the effect").into())
        }
    }

    /// What answering the question with `choice` opens a dialog on: the values of the applied effect for Edit, which the
    /// dialog shows and OK edits, and none for Add New or Cancel. The refusal when the drawing is no longer the one the
    /// question was asked in, or, for Edit, once what the question read has changed.
    fn answered(&self, app: &VectorcraftApp, choice: PromptChoice) -> Result<Option<Map<String, Value>>, String> {
        if choice == PromptChoice::Cancel {
            return Ok(None);
        }
        self.check_source(app)?;
        let (PromptChoice::Proceed, Some(index)) = (choice, self.index) else { return Ok(None) };
        let read = self.read.as_ref().filter(|read| read.unchanged(app, &self.edit_target));
        read.and_then(|read| read.effect(&self.edit_target, index)).map(params_of).map(Some).ok_or_else(|| changed().into())
    }

    /// The params that the rows show for `fields`, in the numbers of the drawing that the dialog opened on. A row that
    /// still shows a recorded color keeps that color.
    fn row_params(&self, fields: &DialogFields) -> Map<String, Value> {
        let mut params = self.cx.profiles.scoped(|| params_of_rows(&self.cx.id, &effect_params(&self.cx, fields), fields));
        self.recorded.restore(&mut params, fields);
        params
    }

    fn owns_preview(&self, app: &VectorcraftApp) -> bool {
        self.source == active_drawing(app)
            && self.preview_owner.as_ref().is_some_and(|owner| {
                app.session.active().and_then(|doc| doc.interaction.as_ref()).is_some_and(|interaction| {
                    owner.selection.upgrade().is_some_and(|selection| Arc::ptr_eq(&selection, &interaction.selection))
                        && owner.command == interaction.preview
                })
            })
    }

    fn cancel_preview(mut self, app: &mut VectorcraftApp) {
        self.offsets.stop(app);
        if self.owns_preview(app) {
            self.preview.cancel(app);
        }
    }

    fn ready_to_edit(&mut self, app: &mut VectorcraftApp) -> Result<bool, String> {
        if self.owns_preview(app) {
            return Ok(true);
        }
        // A tab switch normally rolls the preview back. A new edit can now hold the interaction.
        self.preview = LivePreview::default();
        self.preview_owner = None;
        if app.session.in_interaction() {
            app.keep_typing()?;
        }
        Ok(!app.session.in_interaction())
    }
}

/// Match an automation request's blend-mode spelling to the mode shown in the targeted effect dialog.
pub(crate) fn normalize_set_mode(app: &VectorcraftApp, id: DialogId, params: &mut Value) {
    let Some(open) = app.effect_dialogs.effect.as_ref() else { return };
    if id != open.id || open.asking || !vectorcraft_effects::takes_blend_mode(&open.cx.id, "mode") {
        return;
    }
    let normalize = |field: &mut Value| {
        if field["field"] == "mode"
            && let Some(mode) = field["value"].as_str().and_then(vectorcraft_effects::parse_blend_mode)
        {
            field["value"] = json!(vectorcraft_effects::blend_mode_id(mode));
        }
    };
    if let Some(fields) = params.get_mut("fields").and_then(Value::as_array_mut) {
        fields.iter_mut().for_each(normalize);
    } else {
        normalize(params);
    }
}

/// Map Art's surfaces come from a selected object, so its dialogs need one even with a layer target.
pub(crate) fn can_open(app: &VectorcraftApp, effect: &str) -> bool {
    !vectorcraft_effects::takes_map_art(effect) || app.session.active().is_some_and(|d| !d.selection.objects.is_empty())
}

fn check_target(app: &VectorcraftApp, effect: &str) -> Result<(), String> {
    if can_open(app, effect) { Ok(()) } else { Err(tl!("Select artwork to open a dialog with Map Art").into()) }
}

/// `effect.dialog {effect, index?, item?}`: edit applied effect `index` of `item` (null: the
/// object's effects; omitted: the active item's, else the object's) prefilled with its values,
/// or add `effect`, first asking when that list already has it.
pub fn open(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    if p.get("aligned").is_some_and(|value| !value.is_boolean()) {
        return Err("`aligned` must be a boolean".into());
    }
    let id = p.get("effect").and_then(Value::as_str).unwrap_or_default();
    // An SVG filter is chosen and edited in Apply SVG Filter.
    if id == vectorcraft_effects::SVG_FILTER {
        return super::svg_filter::open(app, p);
    }
    vectorcraft_effects::effect_info(id).ok_or_else(|| format!("unknown effect `{id}`"))?;
    check_target(app, id)?;
    // The list the effect goes to: `item` as given, else the active item's (the object's without
    // one). A new effect keeps `item` unresolved, so `effect.apply` targets each object as usual.
    let given = p.get("item").cloned();
    let target = given.clone().unwrap_or_else(|| json!(app.session.appearance_item()));
    let (edit_target, applied) = target_effects(app, p);
    let target = edit_target.get("item").cloned().unwrap_or(target);
    let mut open = Open {
        id: DialogId::NULL,
        opening: Arc::new(()),
        source: active_drawing(app),
        target: target.clone(),
        edit_target,
        index: None,
        read: None,
        item: given,
        aligned: p.get("aligned").and_then(Value::as_bool) == Some(true),
        opened: Map::new(),
        stored_stack_order: None,
        preview: LivePreview::default(),
        preview_owner: None,
        offsets: OffsetPreview::default(),
        cx: EffectCx::new(app, id, false),
        asking: false,
        action_studio_entry: None,
        recorded: RecordedColors::default(),
        off_art: false,
    };
    match p.get("index").and_then(Value::as_u64) {
        Some(k) => {
            let k = k as usize;
            let e = applied.get(k).ok_or_else(|| format!("no effect at index {k}"))?;
            if e.id != id {
                return Err(format!("effect {k} is `{}`, not `{id}`", e.id));
            }
            open.index = Some(k);
            open.read = Some(ReadEffects::of(app, &open.edit_target).ok_or_else(|| format!("no effect at index {k}"))?);
            open.item = Some(target);
            open.cx.editing = true;
            launch(app, open, params_of(e), Map::new())
        }
        None => match applied.iter().rposition(|e| e.id == id) {
            Some(k) => {
                open.index = Some(k);
                // `k` is a place in the list read above, the first target's, and says nothing about another target's
                // list. Unless the caller or an active row aligned the edit already, Edit changes that effect and its
                // match in each other target (`aligned`), and keeps a named row as it keeps the active one. A Warp of
                // another style at `k` is no match, and Warp Options edits those together: it keeps the index and
                // leaves out the targets that have no Warp there.
                if open.edit_target["aligned"] != true {
                    if super::warp_effect::is_warp(id) {
                        keep_warps_at(app, &mut open.edit_target, k);
                    } else {
                        open.aligned = true;
                        open.edit_target["aligned"] = json!(true);
                        if open.edit_target["item"].is_u64() {
                            open.edit_target["itemFallback"] = json!(true);
                        }
                    }
                }
                // The question is about this effect: Edit opens it only while it is still there.
                open.read = Some(ReadEffects::of(app, &open.edit_target).ok_or_else(|| format!("no effect at index {k}"))?);
                ask(app, open)
            }
            None => launch(app, open, defaults_of(id), Map::new()),
        },
    }
}

/// Leaves in the `ids` of `target` the objects that have a Warp, of any style, at `index` of the list its `item` names.
fn keep_warps_at(app: &VectorcraftApp, target: &mut Value, index: usize) {
    let Some(doc) = app.session.active().map(|st| &st.doc) else { return };
    let item = target["item"].as_u64().map(|i| i as usize);
    if let Some(ids) = target["ids"].as_array_mut() {
        ids.retain(|id| {
            let node = id.as_u64().and_then(|id| doc.node(vectorcraft_doc::NodeId(id)));
            node.and_then(|n| n.appearance.effects_at(item)?.get(index)).is_some_and(|e| super::warp_effect::is_warp(&e.id))
        });
    }
}

/// Last Effect…: a new dialog of `effect` opened with the values it was last applied with.
/// `params` is those values, or a recorded step's whole params (Action Studio's Effect Settings…
/// passes those): an object under `params` unwraps to the effect's own values, so the step's
/// `effect` and `ids` never become dialog fields that `effect.apply` would refuse. The values of an effect
/// plug-in are those the installed version of it takes.
pub(crate) fn open_last(app: &mut VectorcraftApp, effect: &str, params: Value) -> Result<Value, String> {
    vectorcraft_effects::effect_info(effect).ok_or_else(|| format!("unknown effect `{effect}`"))?;
    check_target(app, effect)?;
    let open = Open {
        id: DialogId::NULL,
        opening: Arc::new(()),
        source: active_drawing(app),
        target: Value::Null,
        edit_target: json!({}),
        index: None,
        read: None,
        item: None,
        aligned: false,
        opened: Map::new(),
        stored_stack_order: None,
        preview: LivePreview::default(),
        preview_owner: None,
        offsets: OffsetPreview::default(),
        cx: EffectCx::new(app, effect, false),
        asking: false,
        action_studio_entry: None,
        recorded: RecordedColors::default(),
        off_art: false,
    };
    let seed = match params.get("params").and_then(Value::as_object) {
        Some(inner) => inner.clone(),
        None => {
            let mut m = params.as_object().cloned().unwrap_or_default();
            m.remove("effect");
            m.remove("ids");
            m
        }
    };
    let seed = match super::plugin::effect_values(effect, Value::Object(seed)) {
        Value::Object(seed) => seed,
        _ => Map::new(),
    };
    launch(app, open, defaults_of(effect), seed)
}

/// Action Studio › Effect Settings…: opens `effect` prefilled from the recorded entry's params.
/// OK updates that entry via `actionStudio.setParams` instead of applying or recording a new step.
pub(crate) fn open_for_action_studio(app: &mut VectorcraftApp, entry_id: u64, effect: &str, params: Value) -> Result<Value, String> {
    vectorcraft_effects::effect_info(effect).ok_or_else(|| format!("unknown effect `{effect}`"))?;
    let (doc_uid, reverts) = active_drawing(app).ok_or("no document open")?;
    let open = Open {
        id: DialogId::NULL,
        opening: Arc::new(()),
        source: Some((doc_uid, reverts)),
        target: Value::Null,
        edit_target: json!({}),
        index: None,
        read: None,
        item: None,
        aligned: false,
        opened: Map::new(),
        stored_stack_order: None,
        preview: LivePreview::default(),
        preview_owner: None,
        offsets: OffsetPreview::default(),
        cx: EffectCx::new(app, effect, true),
        asking: false,
        action_studio_entry: Some((doc_uid, reverts, entry_id)),
        recorded: RecordedColors::default(),
        off_art: false,
    };
    let seed = match params.get("params").and_then(Value::as_object) {
        Some(inner) => inner.clone(),
        None => {
            let mut m = params.as_object().cloned().unwrap_or_default();
            m.remove("effect");
            m.remove("ids");
            m
        }
    };
    launch(app, open, defaults_of(effect), seed)
}

/// Update an Action Studio effect entry's stored params in place (no new entry or undo step).
pub(super) fn update_action_studio_effect(
    app: &mut VectorcraftApp,
    entry_id: u64,
    effect_id: &str,
    edited: Map<String, Value>,
    warp_style: Option<String>,
) -> Result<(), String> {
    let mut outer = app
        .session
        .active()
        .and_then(|st| st.action_studio.find_entry(entry_id))
        .and_then(|e| e.params.as_object().cloned())
        .ok_or_else(|| tl!("The Action Studio entry is no longer available").to_string())?;
    if let Some(style) = warp_style
        && super::warp_effect::is_warp(effect_id)
    {
        outer.insert("effect".to_string(), json!(format!("warp.{style}")));
    }
    let mut inner = outer.get("params").and_then(Value::as_object).cloned().unwrap_or_default();
    inner.extend(edited);
    let inner_val = Value::Object(inner);
    let validated_id = outer.get("effect").and_then(Value::as_str).unwrap_or(effect_id);
    vectorcraft_engine::cmd::validate_effect_params("effect.apply", validated_id, &inner_val).map_err(|e| e.to_string())?;
    outer.insert("params".to_string(), inner_val);
    app.run("actionStudio.setParams", json!({ "id": entry_id, "params": Value::Object(outer) })).map(|_| ())
}

/// The function returns target parameters and effects at `item` (an index or null).
/// An omitted `item` uses the active row.
fn target_effects(app: &VectorcraftApp, p: &Value) -> (Value, Vec<vectorcraft_doc::Effect>) {
    let mut params = json!({"aligned": p.get("aligned").and_then(Value::as_bool).unwrap_or(false)});
    if let Some(item) = p.get("item") {
        params["item"] = item.clone();
    }
    app.session.appearance_effect_target(&params).map(|(target, effects)| (target, effects.to_vec())).unwrap_or_else(|| (json!({}), vec![]))
}

/// A Pathfinder effect's Pathfinder Options in `fields`, where they are missing: for a new effect
/// (`fresh`) the Pathfinder panel's current options, as `effect.apply` takes them; for an applied
/// one saved without them, the values it evaluates with. A precision out of range (one that Scale
/// Strokes & Effects took past it) or not a number opens at the value it evaluates with.
fn fill_pathfinder_options(app: &VectorcraftApp, id: &str, fields: &mut Map<String, Value>, fresh: bool) {
    if !vectorcraft_effects::takes_pathfinder_options(id) {
        return;
    }
    let options =
        if fresh { super::pathfinder_options::options_in_force(app) } else { vectorcraft_effects::PathfinderEffectOptions::default().to_params() };
    for (key, v) in options.as_object().into_iter().flatten() {
        fields.entry(key.clone()).or_insert_with(|| v.clone());
    }
    if fields.get("precision").is_some_and(|v| !v.as_f64().is_some_and(|p| vectorcraft_effects::PATHFINDER_EFFECT_PRECISION.contains(&p))) {
        let evaluated = vectorcraft_effects::PathfinderEffectOptions::from_params(&json!({"precision": fields["precision"]})).precision;
        fields.insert("precision".into(), json!(evaluated));
    }
}

/// An applied effect's values over its defaults.
fn params_of(e: &vectorcraft_doc::Effect) -> Map<String, Value> {
    match vectorcraft_effects::merged_params(&e.id, &e.params) {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// The defaults of effect `id`.
fn defaults_of(id: &str) -> Map<String, Value> {
    vectorcraft_effects::default_params(id).and_then(|v| v.as_object().cloned()).unwrap_or_default()
}

/// The values that applying effect `id` with `recorded` params uses, as its dialog's rows show them: `recorded` over the
/// effect's defaults.
pub(super) fn step_values(app: &VectorcraftApp, id: &str, recorded: Map<String, Value>) -> Map<String, Value> {
    let values = vectorcraft_effects::merged_params(id, &Value::Object(recorded));
    normalized(app, id, values.as_object().cloned().unwrap_or_default(), true)
}

/// `values` as the dialog's rows show them: in the effect's current form, with the numbers and switches that
/// it draws with ([`vectorcraft_effects::type_params`]), a Pathfinder effect's options filled in, Duotone's
/// tones padded, Radial Blur's centre within its bounds and Rasterize's resolution as its preset.
fn normalized(app: &VectorcraftApp, id: &str, values: Map<String, Value>, fresh: bool) -> Map<String, Value> {
    let mut values = match vectorcraft_effects::upgrade_params(id, &Value::Object(values)) {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    vectorcraft_effects::type_params(id, &mut values);
    fill_pathfinder_options(app, id, &mut values, fresh);
    if id == vectorcraft_effects::addons::duotone::DUOTONE {
        super::duotone::pad_tones(&mut values);
    } else if id == super::effect_params::RADIAL_BLUR {
        super::effect_rows::clamp_blur_center(&mut values);
    } else if id == vectorcraft_effects::RASTERIZE {
        super::raster_effects::preset_of(&mut values);
    } else if id == vectorcraft_effects::addons::halftone::HALFTONE {
        super::halftone::canonical_choices(&mut values);
    } else if id == "distort.transform" {
        values.entry("stackOrder").or_insert_with(|| json!("below"));
    }
    values
}

/// What `rows` show for the params `params` of the effect `id`.
pub(crate) fn fields_of_params(id: &str, rows: &[Param], params: &Map<String, Value>) -> DialogFields {
    form::fields_in(ColorForm::of_effect(id), rows, params)
}

/// The params `rows` show for `fields`, as the effect `id` takes them: Rasterize's preset back to its resolution, and
/// only the parameters that an installed effect plug-in declares.
pub(crate) fn params_of_rows(id: &str, rows: &[Param], fields: &DialogFields) -> Map<String, Value> {
    let mut params = form::json_in(ColorForm::of_effect(id), rows, fields);
    // Drop the slider table's custom row key only for the built-in adjustment dialogs that add it;
    // plug-ins may declare parameters named `sliders` or `effect`.
    if let Some(plugin) = vectorcraft_plugins::effect::installed(id) {
        let declared = &plugin.manifest().params;
        params.retain(|key, _| declared.iter().any(|(name, _)| name == key));
    } else if rows.iter().any(|r| r.key == super::effect_adjust::SLIDERS_ROW) {
        params.remove(super::effect_adjust::SLIDERS_ROW);
    }
    if id == vectorcraft_effects::RASTERIZE {
        super::raster_effects::resolution_of(&mut params);
    }
    params
}

/// Asks whether to edit the applied effect or add another one; [`pump`] reads the answer.
fn ask(app: &mut VectorcraftApp, mut open: Open) -> Result<Value, String> {
    let name = label(&open.cx.id);
    let prompt = StandardPrompt::custom(crate::i18n::fmt(tl!("{effect} is already applied"), &[("effect", &name)]))
        .paragraph(tl!("Edit the applied effect, or add another one?").to_string())
        .button(PromptChoice::Proceed, tl!("Edit").to_string())
        .button(PromptChoice::Alternate, tl!("Add New").to_string())
        .button(PromptChoice::Cancel, tl!("Cancel").to_string());
    let Some(dialogs) = app.dialogs() else { return Err("no window".into()) };
    if let Some(old) = app.effect_dialogs.effect.take() {
        old.cancel_preview(app);
    }
    open.id = dialogs.with(|h| h.open(prompt));
    open.asking = true;
    app.effect_dialogs.effect = Some(open);
    Ok(json!({ "pending": EXISTS }))
}

/// Opens the dialog of `open`: `baseline` is what the command's absent keys stand for, `seed`
/// the values shown over it.
fn launch(app: &mut VectorcraftApp, mut open: Open, baseline: Map<String, Value>, seed: Map<String, Value>) -> Result<Value, String> {
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    if let Some(old) = app.effect_dialogs.effect.take() {
        old.cancel_preview(app);
    }
    let id = open.cx.id.clone();
    let fresh = open.index.is_none();
    let mut shown = baseline.clone();
    shown.extend(seed.clone());
    // A 3D effect has its own dialog: it takes the resolved record and the values to start from.
    if vectorcraft_effects::is_three_d(&id) {
        let params = normalized(app, &id, shown, fresh);
        let mut record = json!({"effect": id, "editTarget": open.edit_target, "aligned": open.aligned, "params": params});
        if let Some(item) = open.item {
            record["item"] = item;
        }
        if let Some(index) = open.index {
            record["index"] = json!(index);
        }
        if let Some((_, _, entry_id)) = open.action_studio_entry {
            record["actionStudioEntry"] = json!(entry_id);
        }
        return super::three_d::open(app, &record, open.read);
    }
    open.stored_stack_order = open.index.and_then(|index| stored_stack_order(app, &open.edit_target, index));
    // The order that Last Effect or an Action Studio entry gives counts as chosen, also when it is the default.
    let given_stack_order = fresh && id == "distort.transform" && seed.get("stackOrder").and_then(Value::as_str).is_some();
    let (mut baseline, mut shown) = (normalized(app, &id, baseline, fresh), normalized(app, &id, shown, fresh));
    open.resolve_on_art(app, &mut baseline, &mut shown);
    let rows = effect_params(&open.cx, &DialogFields::new());
    let baseline_fields = fields_of_params(&id, &rows, &baseline);
    open.opened = params_of_rows(&id, &rows, &baseline_fields);
    RecordedColors::new(&rows, baseline, &baseline_fields).restore(&mut open.opened, &baseline_fields);
    let mut fields = fields_of_params(&id, &rows, &shown);
    let opened_without_texture = is_loaded_texture(fields.text("texture")) && fields.text(TEXTURE_IMAGE).and_then(texture).is_none();
    if given_stack_order {
        fields.set(super::effect_rows::STACK_ORDER_CHOSEN, true);
    }
    shown.extend(seed);
    open.recorded = RecordedColors::new(&rows, shown, &fields);

    let (cx, title) = (open.cx.clone(), heading(&open.cx));
    // A new effect's dialog opens with the values it was last confirmed with; an edit (or an
    // Action Studio entry's Effect Settings…) shows the item's own values.
    let remember = if fresh && open.action_studio_entry.is_none() { remember_key(&id) } else { None };
    // Free Distort's Reset puts the corners back on the box, wherever they were when it opened.
    let reset_to = (id == super::free_distort::FREE_DISTORT)
        .then(|| form::fields_of(&rows, &Map::from_iter([("corners".to_string(), json!(super::free_distort::IDENTITY))])));
    let canvas = crate::doc_windows::current(app).map(crate::canvas::canvas_id);
    let dialog = HostedParamDialog::new(&ctx, "effect", fields, move |f| {
        let (rows, tabs) = if let Some(plugin) = vectorcraft_plugins::effect::installed(&cx.id) {
            form::plugin_layout(plugin.manifest())
        } else {
            (effect_params(&cx, f), Vec::new())
        };
        // These tabs contain form fields, so the outer dialog owns their scrolling.
        let dialog = ParamDialog::new("effect", title.clone(), rows).tabs(tabs).collection_body(false).values(Bind::bound(f)).previews(true);
        let dialog = match canvas {
            Some(canvas) => dialog.canvas(canvas),
            None => dialog,
        };
        let dialog = match &reset_to {
            Some(target) => dialog.reset_to(target.clone()),
            None => dialog,
        };
        match &remember {
            Some(key) => dialog.remember(key.clone()).remember_for(Lifetime::Run),
            None => dialog,
        }
    });
    let cancelled = Arc::clone(&open.opening);
    let confirmed = Arc::clone(&open.opening);
    let cancel: Box<dyn FnOnce(&mut VectorcraftApp)> = Box::new(move |app| {
        if let Some(open) = take_opening(app, &cancelled) {
            open.cancel_preview(app);
        }
    });
    let options = HeldOptions { cancel: Some(cancel), ..Default::default() };
    let dialog_id =
        open_held_with(app, dialog, move |app, result| finish(app, &ctx, &confirmed, result, opened_without_texture), options).ok_or("no window")?;
    open.id = dialog_id;
    open.asking = false;
    app.effect_dialogs.effect = Some(open);
    Ok(Value::Null)
}

/// Take the current effect only when it is the opening that registered the callback.
fn take_opening(app: &mut VectorcraftApp, opening: &Arc<()>) -> Option<Open> {
    app.effect_dialogs.effect.as_ref().filter(|open| Arc::ptr_eq(opening, &open.opening))?;
    app.effect_dialogs.effect.take()
}

/// What OK runs: the command keeps the preview as one undo step. An `Err` keeps the dialog open
/// with the reason, and the record with a fresh preview.
fn finish(
    app: &mut VectorcraftApp,
    ctx: &egui::Context,
    opening: &Arc<()>,
    result: &ParamResult,
    opened_without_texture: bool,
) -> Result<(), String> {
    let Some(mut open) = take_opening(app, opening) else { return Ok(()) };
    if let Err(why) = open.check_source(app) {
        app.effect_dialogs.effect = Some(open);
        return Err(why);
    }
    if let Err(why) = ReadEffects::check(open.read.as_ref(), app, &open.edit_target) {
        app.effect_dialogs.effect = Some(open);
        return Err(why);
    }
    if !opened_without_texture && let Err(why) = check_loaded_texture(&open.cx.id, result.fields.text("texture"), result.fields.text(TEXTURE_IMAGE)) {
        app.effect_dialogs.effect = Some(open);
        return Err(why);
    }
    if let Some((_, _, entry_id)) = open.action_studio_entry {
        let mut edited = open.row_params(&result.fields);
        let style = take_warp_style(&open.cx.id, &result.fields, &mut edited);
        if super::effect_params::loads_texture(&open.cx.id) {
            edited.remove("texturePath");
        }
        if open.cx.id == "distort.transform" {
            edited.remove(super::effect_rows::STACK_ORDER_CHOSEN);
            if result.fields.bool(super::effect_rows::STACK_ORDER_CHOSEN) != Some(true)
                && edited.get("stackOrder").and_then(Value::as_str) == Some("below")
            {
                let had = app
                    .session
                    .active()
                    .and_then(|st| st.action_studio.find_entry(entry_id))
                    .and_then(|e| e.params.get("params").and_then(|p| p.get("stackOrder")))
                    .is_some();
                if !had {
                    edited.remove("stackOrder");
                }
            }
        }
        if let Err(why) = update_action_studio_effect(app, entry_id, &open.cx.id, edited, style) {
            app.effect_dialogs.effect = Some(open);
            return Err(why);
        }
        open.cancel_preview(app);
        return Ok(());
    }
    let (cmd, params) = command(&open, &result.fields);
    // An edit that sends nothing changes nothing and records no step: the preview rolls back.
    if cmd == "effect.setParams" && params.get("warpStyle").is_none() && params["params"].as_object().is_some_and(Map::is_empty) {
        open.cancel_preview(app);
        return Ok(());
    }
    let ready =
        open.ready_to_edit(app).and_then(|ready| if ready { Ok(()) } else { Err(tl!("Finish the current edit before applying the effect").into()) });
    if let Err(why) = ready {
        app.effect_dialogs.effect = Some(open);
        return Err(why);
    }
    // Commit refuses OK during a gesture that suspended the preview, so nothing waits for offsets then.
    if !app.session.dialog_preview_suspended() {
        open.offsets.finish(app, cmd, &params);
    }
    let preview = std::mem::take(&mut open.preview);
    match preview.commit(app, cmd, params.clone()) {
        Ok(_) => {
            // Last Effect repeats applied effects, not edits.
            if cmd == "effect.apply" {
                let effect = params["effect"].as_str().unwrap_or(&open.cx.id).to_string();
                app.last_effect = Some((effect, params["params"].clone()));
            }
            // Only a new effect's dialog stores its values: an edit's stores nothing. Vector Halftone
            // also keeps the values of the rows its choices hid.
            match remember_key(&open.cx.id) {
                Some(key) if open.index.is_none() && open.cx.id == vectorcraft_effects::addons::halftone::HALFTONE => {
                    super::halftone::remember(ctx, &key, true, &result.fields);
                }
                Some(_) => result.remember(ctx),
                None => {}
            }
            Ok(())
        }
        Err(e) => {
            open.preview_owner = None;
            app.effect_dialogs.effect = Some(open);
            Err(e)
        }
    }
}

fn is_loaded_texture(selected: Option<&str>) -> bool {
    selected.is_some_and(|id| id.eq_ignore_ascii_case(LOADED))
}

/// Refuses Loaded Texture on an effect with a texture menu when its stored image is missing or unreadable.
pub(super) fn check_loaded_texture(effect: &str, selected: Option<&str>, image: Option<&str>) -> Result<(), String> {
    if super::effect_params::loads_texture(effect) && is_loaded_texture(selected) && image.and_then(texture).is_none() {
        return Err(tl!("Load a texture image before applying the effect.").into());
    }
    Ok(())
}

/// What an edit of an applied effect read in the objects it names, kept to tell at OK whether the command would still
/// edit what the dialog shows. The command finds its effects by position: in the first object by the index, and in each
/// other object through the first one's, by equal effects for an object's own effects and by equal fills and strokes
/// for a row's. So an edit of the objects' own effects keeps those lists, and an edit of a row's effects keeps the
/// fills and strokes with their effects; what the edit does not look at may change.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadEffects {
    /// Whether the edit is of a fill's or stroke's effects.
    rows: bool,
    /// The appearance of each named object, the one the dialog shows first.
    objects: Vec<vectorcraft_doc::Shared<vectorcraft_doc::Appearance>>,
}

impl ReadEffects {
    /// What the edit `edit_target` names reads now, in the drawing as it shows, which is where the dialog's rows come
    /// from; `None` when an object is gone.
    fn of(app: &VectorcraftApp, edit_target: &Value) -> Option<Self> {
        let doc = &app.session.active()?.doc;
        let ids = edit_target["ids"].as_array().into_iter().flatten();
        let objects = ids.map(|id| Some(doc.node(vectorcraft_doc::NodeId(id.as_u64()?))?.appearance.clone())).collect::<Option<_>>()?;
        Some(Self { rows: edit_target["item"].is_u64(), objects })
    }

    /// The effect at `index` of the list the edit names in the first object, as it was read.
    fn effect(&self, edit_target: &Value, index: usize) -> Option<&vectorcraft_doc::Effect> {
        let item = edit_target["item"].as_u64().and_then(|item| usize::try_from(item).ok());
        self.objects.first()?.effects_at(item)?.get(index)
    }

    /// Whether the objects are all in the confirmed drawing with what was read as it was. While a preview runs, the
    /// drawing on show has the preview's edit, the dialog's own included: the confirmed drawing is the one the
    /// interaction began with. A preview that another dialog showed when this one read its rows, and that opening
    /// this one canceled, is a change too.
    fn unchanged(&self, app: &VectorcraftApp, edit_target: &Value) -> bool {
        let Some(state) = app.session.active() else { return false };
        let doc = state.interaction.as_ref().map_or(&state.doc, |interaction| &interaction.doc);
        let ids = edit_target["ids"].as_array().map_or(&[][..], Vec::as_slice);
        ids.len() == self.objects.len()
            && ids.iter().zip(&self.objects).all(|(id, read)| {
                let now = id.as_u64().and_then(|id| doc.node(vectorcraft_doc::NodeId(id)));
                now.is_some_and(|now| if self.rows { now.appearance.items == read.items } else { now.appearance.effects == read.effects })
            })
    }

    /// Refuses the OK of an edit when what it read has changed: a command from outside the dialog (the control port,
    /// an agent) removed the effect, changed it, put another one in its place or deleted an object. A new effect's
    /// dialog read nothing.
    pub(crate) fn check(read: Option<&Self>, app: &VectorcraftApp, edit_target: &Value) -> Result<(), String> {
        if read.is_none_or(|read| read.unchanged(app, edit_target)) { Ok(()) } else { Err(changed().into()) }
    }
}

/// An applied effect that a control outside the effect's dialog edits later, with what the edit read when it began.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AppliedEffect {
    /// The objects and the effect list that the edit names.
    edit_target: Value,
    /// The effect's index in that list.
    index: usize,
    read: ReadEffects,
}

impl AppliedEffect {
    /// The effect at `index` of the list that `target` names in the selected objects: its `item`, with `aligned` for a
    /// row that different stacks share. `None` when there is none.
    pub(crate) fn of(app: &VectorcraftApp, target: &Value, index: usize) -> Option<Self> {
        let (edit_target, _) = target_effects(app, target);
        let read = ReadEffects::of(app, &edit_target)?;
        let applied = Self { edit_target, index, read };
        applied.effect().is_some().then_some(applied)
    }

    /// The effect as it was read.
    pub(crate) fn effect(&self) -> Option<&vectorcraft_doc::Effect> {
        self.read.effect(&self.edit_target, self.index)
    }

    /// Why an edit would no longer change the effect that was read, in English.
    pub(crate) fn problem(&self, app: &VectorcraftApp) -> Option<&'static str> {
        (!self.read.unchanged(app, &self.edit_target)).then(changed)
    }

    /// Sets `params` on the effect, as one undo step.
    pub(crate) fn set(&self, app: &mut VectorcraftApp, params: Map<String, Value>) -> Result<(), String> {
        let mut edit = self.edit_target.clone();
        edit["index"] = json!(self.index);
        edit["params"] = Value::Object(params);
        app.run("effect.setParams", edit).map(|_| ())
    }
}

/// What a dialog says when the effects it read have changed, in English.
fn changed() -> &'static str {
    tl_later!("The effects of the artwork changed while this dialog was open. Reopen this dialog to continue.")
}

/// What OK runs: `effect.setParams` on the edited effect, else `effect.apply` of the dialog's
/// effect, with the rows whose value differs from the opening values.
fn command(open: &Open, fields: &DialogFields) -> (&'static str, Value) {
    let mut params = open.row_params(fields);
    params.retain(|k, v| open.opened.get(k) != Some(v));
    if open.off_art {
        params.insert(ON_ART.into(), false.into());
    }
    let style = take_warp_style(&open.cx.id, fields, &mut params);
    keep_chosen_stack_order(&open.cx.id, fields, &mut params, open.stored_stack_order.as_deref());
    // Load Texture's path is the dialog's: the image it loaded is in `textureImage`.
    if super::effect_params::loads_texture(&open.cx.id) {
        params.remove("texturePath");
    }
    command_for(&open.cx.id, open.item.as_ref(), open.index, &open.edit_target, open.aligned, params, style)
}

/// The `stackOrder` stored in every Transform effect that `effect.setParams` of `index` edits with the parameters
/// `target`; `None` when one leaves it out or they differ.
pub(crate) fn stored_stack_order(app: &VectorcraftApp, target: &Value, index: usize) -> Option<String> {
    let doc = &app.session.active()?.doc;
    let targets = app.session.effect_dialog_targets(target, Some(index)).ok()?;
    let effects = targets.iter().filter_map(|&(id, item, index)| doc.node(id)?.appearance.effects_at(item)?.get(index));
    let mut orders = effects.filter(|e| e.id == "distort.transform").map(|e| e.params.get("stackOrder").and_then(Value::as_str));
    let first = orders.next()??;
    orders.all(|order| order == Some(first)).then(|| first.to_owned())
}

/// Drops the internal `stackOrderChosen` companion from `params` (only for `distort.transform`)
/// and, when the user explicitly used Transform's `Stacking Order:` row in `fields`, ensures
/// `"stackOrder"` stays in `params` unless it already matches `stored`.
pub(crate) fn keep_chosen_stack_order(id: &str, fields: &DialogFields, params: &mut Map<String, Value>, stored: Option<&str>) {
    if id != "distort.transform" {
        return;
    }
    params.remove(super::effect_rows::STACK_ORDER_CHOSEN);
    if fields.bool(super::effect_rows::STACK_ORDER_CHOSEN) == Some(true)
        && let Some(order) = fields.text("stackOrder")
        && stored != Some(order)
    {
        params.insert("stackOrder".to_string(), json!(order));
    }
}

/// Takes the Style row's fields out of the `params` a Warp effect's rows gave (`id` another effect: nothing) and
/// returns the style the user chose in `fields`, which `effect.setParams` takes as `warpStyle`. The dialog's OK and
/// the Appearance panel's inline editor both send a Warp's rows this way.
pub(crate) fn take_warp_style(id: &str, fields: &DialogFields, params: &mut Map<String, Value>) -> Option<String> {
    if !super::warp_effect::is_warp(id) {
        return None;
    }
    // Warp's Style row is `style` (`warp_effect::params`); the style is the effect's id, no parameter.
    params.remove("style");
    params.remove("styleChosen");
    // The Style row's companion says the user chose a style: the other targets keep their own
    // Warp ids otherwise.
    (fields.bool("styleChosen") == Some(true)).then(|| fields.text("style").map(str::to_string)).flatten()
}

/// The command an effect dialog's OK runs with `params`: `effect.setParams` on the applied effect `index` (found by
/// `edit_target`; `aligned` edits each object's own copy of a shared row), else `effect.apply` of `effect` to `item`.
/// `style` is the Warp style the user chose.
pub(super) fn command_for(
    effect: &str,
    item: Option<&Value>,
    index: Option<usize>,
    edit_target: &Value,
    aligned: bool,
    params: Map<String, Value>,
    style: Option<String>,
) -> (&'static str, Value) {
    if let Some(index) = index {
        let mut p = if edit_target.is_object() { edit_target.clone() } else { json!({}) };
        p["index"] = json!(index);
        p["item"] = item.cloned().unwrap_or(Value::Null);
        p["params"] = Value::Object(params);
        if let Some(style) = style {
            p["warpStyle"] = json!(style);
        }
        if aligned {
            p["aligned"] = json!(true);
        }
        return ("effect.setParams", p);
    }
    let effect = match style {
        Some(style) if super::warp_effect::is_warp(effect) => format!("warp.{style}"),
        _ => effect.to_string(),
    };
    let mut p = json!({"effect": effect, "params": params});
    if let Some(item) = item {
        p["item"] = item.clone();
    }
    ("effect.apply", p)
}

/// Each frame: the answer of the question, then the open dialog's live preview, colour and file
/// requests.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let _ = ctx;
    let Some(open) = app.effect_dialogs.effect.take() else { return };
    if open.asking {
        answer(app, open);
    } else {
        drive(app, open);
    }
}

/// The answer of the Edit or Add New question; retain the opening while the question is still visible.
fn answer(app: &mut VectorcraftApp, mut open: Open) {
    let Some(dialogs) = app.dialogs() else { return };
    let (waiting, result) = dialogs.with(|host| {
        if host.get_by_id::<StandardPrompt>(open.id).is_some() { (true, None) } else { (false, host.take_by_id::<StandardPrompt>(open.id)) }
    });
    if waiting {
        app.effect_dialogs.effect = Some(open);
        return;
    }
    let choice = result.and_then(|result| result.ok()).map_or(PromptChoice::Cancel, |answer| answer.choice);
    let stored = match open.answered(app, choice) {
        Ok(stored) => stored,
        Err(why) => {
            app.status(why);
            return;
        }
    };
    let id = open.cx.id.clone();
    let launched = match (choice, stored) {
        (PromptChoice::Proceed, Some(stored)) => {
            open.item = Some(open.target.clone());
            open.cx.editing = true;
            launch(app, open, stored, Map::new())
        }
        (PromptChoice::Alternate, _) => {
            open.index = None;
            open.read = None;
            launch(app, open, defaults_of(&id), Map::new())
        }
        _ => return,
    };
    if let Err(e) = launched {
        app.status(e);
    }
}

/// The reason `ui.dialog.confirm` with `params` fails, when it would give the question an answer that opens no dialog
/// ([`Open::answered`]): the reply would otherwise be a success with no dialog open. The question stays open. Also
/// the reason when it would confirm a 3D dialog whose effects changed ([`super::three_d::check_confirm`]).
pub(crate) fn check_confirm(app: &VectorcraftApp, host: &craft::ui::dialog::DialogHost, params: &Value) -> Result<(), String> {
    use craft::ui::dialog::StackDialog as _;
    let Ok(id) = craft::automation::dialogs::dialog_id(host, params) else { return Ok(()) };
    super::three_d::check_confirm(app, id)?;
    let Some(open) = app.effect_dialogs.effect.as_ref().filter(|open| open.asking && open.id == id) else { return Ok(()) };
    // The confirm's own `choice` is set on the question before OK, so it is the answer given, not the one stored.
    let choice = match params.get("choice") {
        Some(choice) => choice.clone(),
        None => match host.get_by_id::<StandardPrompt>(id).and_then(|prompt| prompt.json_fields()) {
            Some(fields) => fields["choice"].clone(),
            None => return Ok(()),
        },
    };
    // A choice the question does not have is the framework's to refuse.
    let Ok(choice) = serde_json::from_value::<PromptChoice>(choice) else { return Ok(()) };
    open.answered(app, choice).map(|_| ())
}

/// The fields show what the effect stores, also for a value set while the dialog is open: Scribble's 270° angle
/// reads -90°.
fn show_stored(cx: &EffectCx, d: &mut HostedParamDialog) {
    let rows = effect_params(cx, d.fields());
    let shown = form::json_in(ColorForm::of_effect(&cx.id), &rows, d.fields());
    let Value::Object(stored) = vectorcraft_effects::upgrade_params(&cx.id, &Value::Object(shown.clone())) else { return };
    let same = |a: &Value, b: &Value| a.as_f64().zip(b.as_f64()).map_or(a == b, |(x, y)| x == y);
    let changed: Map<String, Value> = stored.into_iter().filter(|(k, v)| shown.get(k).is_some_and(|s| !same(s, v))).collect();
    if changed.is_empty() {
        return;
    }
    for (k, v) in fields_of_params(&cx.id, &rows, &changed).iter() {
        d.set_field(k, v.clone());
    }
}

/// Previews the dialog's values while `previewing`, or takes its preview back. The preview of an Offset Path effect
/// waits until its offsets are made, with the art or the last preview on show.
fn preview(app: &mut VectorcraftApp, open: &mut Open, fields: &DialogFields, previewing: bool) {
    let (cmd, params) = command(open, fields);
    if !open.preview.due(app, previewing, cmd, &params) {
        if previewing {
            open.offsets.stop(app);
        } else {
            open.offsets.clear(app);
            open.preview_owner = None;
        }
        return;
    }
    if !open.offsets.ready(app, cmd, &params) {
        return;
    }
    let english = vectorcraft_effects::effect_info(&open.cx.id).map(|i| i.label.trim_end_matches('…').to_string()).unwrap_or_default();
    if open.preview.run(app, previewing, &english, cmd, &params).is_some() {
        open.preview_owner = app
            .session
            .active()
            .and_then(|doc| doc.interaction.as_ref())
            .map(|interaction| PreviewOwner { selection: Arc::downgrade(&interaction.selection), command: interaction.preview.clone() });
    }
}

/// One frame of the open dialog: the preview of its values, and the requests its rows filed.
fn drive(app: &mut VectorcraftApp, mut open: Open) {
    let Some(dialogs) = app.dialogs() else { return };
    if open.check_source(app).is_err() {
        open.offsets.clear(app);
        app.effect_dialogs.effect = Some(open);
        return;
    }
    let Some((fields, previewing, path)) = dialogs.with(|h| {
        h.get_mut_by_id::<HostedParamDialog>(open.id).map(|d| {
            show_stored(&open.cx, d);
            (d.fields().clone(), d.is_previewing(), d.pick_path())
        })
    }) else {
        app.effect_dialogs.effect = Some(open);
        return;
    };
    // Nothing previews on an effect that is not the one the dialog read: OK would refuse what the canvas showed.
    let previewing = previewing && ReadEffects::check(open.read.as_ref(), app, &open.edit_target).is_ok();
    if previewing || open.owns_preview(app) {
        match open.ready_to_edit(app) {
            Ok(true) => preview(app, &mut open, &fields, previewing),
            Ok(false) => open.offsets.clear(app),
            Err(why) => {
                open.offsets.clear(app);
                app.status(why);
            }
        }
    } else {
        open.offsets.clear(app);
    }
    if let Some(request) = path {
        let (id, key) = (open.id, request.key);
        let opening = Arc::clone(&open.opening);
        let is_current = move |app: &VectorcraftApp| {
            app.effect_dialogs.effect.as_ref().is_some_and(|current| current.id == id && Arc::ptr_eq(&opening, &current.opening))
        };
        let same_opening = is_current.clone();
        let source = open.source;
        let is_live = move |app: &VectorcraftApp| {
            same_opening(app)
                && app.session.documents().iter().any(|doc| Some((doc.uid, doc.reverts)) == source)
                && app.dialogs().is_some_and(|dialogs| dialogs.with(|host| host.get_by_id::<HostedParamDialog>(id).is_some()))
        };
        pick_texture_while(app, Owner::Document, is_live, move |app, path, fields| {
            if !is_current(app) {
                return;
            }
            let Some(dialogs) = app.dialogs() else { return };
            dialogs.with(|h| {
                if let Some(d) = h.get_mut_by_id::<HostedParamDialog>(id) {
                    for (k, v) in fields {
                        d.set_field(k, v);
                    }
                    d.answer_path(key, path);
                }
            });
        });
    }
    app.effect_dialogs.effect = Some(open);
}

/// Load Texture…: reads the picked image while `current` holds, then gives `then` its path and fields.
/// A file that can't be read or isn't an image is reported in the status bar.
pub(super) fn pick_texture_while(
    app: &mut VectorcraftApp,
    owner: Owner,
    current: impl FnOnce(&VectorcraftApp) -> bool + 'static,
    then: impl FnOnce(&mut VectorcraftApp, PathBuf, [(&'static str, FieldValue); 2]) + 'static,
) {
    use vectorcraft_engine::cmd::fileio;
    let rasters = fileio::read_formats().filter(|f| f.raster);
    let request = rasters.fold(PickRequest::open("texture"), |r, f| r.filter(f.label, fileio::read_extensions(f)));
    file_asks::ask_while(app, request, owner, current, move |app: &mut VectorcraftApp, picked: Picked| {
        if let Picked::Failed(reason) = picked {
            return Err(reason);
        }
        let Some(path) = picked.first_path() else { return Ok(Value::Null) };
        let bytes = match picked {
            Picked::Contents(mut files) if !files.is_empty() => files.swap_remove(0).1,
            _ => {
                let read = app.services.read.as_ref().ok_or("files can't be read here")?;
                read(&path.to_string_lossy())?
            }
        };
        then(app, path, texture_fields(&bytes)?);
        Ok(Value::Null)
    });
}

/// The fields a texture image sets: `textureImage` as the effect stores it and `texture` at Loaded
/// Texture.
pub(super) fn texture_fields(bytes: &[u8]) -> Result<[(&'static str, FieldValue); 2], String> {
    let stored = vectorcraft_engine::cmd::fileio::texture_image(bytes).map_err(|e| e.to_string())?;
    Ok([(TEXTURE_IMAGE, FieldValue::Text(stored)), ("texture", FieldValue::Text(LOADED.to_string()))])
}

#[cfg(test)]
mod tests {
    use super::super::effect_params::{DROP_SHADOW, GAUSSIAN_BLUR, GLASS, RADIAL_BLUR, ROUGH_PASTELS, TEXTURIZER, choices, own_choices};
    use super::*;

    include!("../tests/support/dialogs/effect/tests.rs");

    #[test]
    fn drop_shadow_opacity_is_a_bounded_percentage() {
        use crate::dialogs::tests::{frame, settle};

        let mut app = app();
        let node = rect(&mut app, 10);
        app.run("select.all", json!({})).unwrap();
        app.run("effect.dialog", json!({"effect": DROP_SHADOW})).unwrap();
        settle(&mut app);
        let output = frame(&mut app, vec![]);
        let update = output.platform_output.accesskit_update.unwrap();
        let (_, opacity) = update
            .nodes
            .iter()
            .find(|(_, node)| node.label().is_some_and(|label| label.starts_with("Opacity")) && node.numeric_value() == Some(75.0))
            .expect("the opacity number field");
        assert!(opacity.value().is_some_and(|value| value.ends_with('%')));
        assert_eq!((opacity.min_numeric_value(), opacity.max_numeric_value()), (Some(0.0), Some(100.0)));

        let (ctx, dialog) = (app.ui_ctx.clone().unwrap(), id(&app));
        let original_offsets = (number(&mut app, "x"), number(&mut app, "blur"));
        for (bound, outside) in [(0.0, -5.0), (100.0, 125.0)] {
            set(&mut app, "opacity", json!(bound));
            let result = app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog, "opacity", json!(outside)));
            assert!(result.is_err(), "out-of-range opacity {outside}");
            assert_eq!(number(&mut app, "opacity"), Some(bound));
        }
        set(&mut app, "opacity", json!(40.5));
        ok(&mut app);
        let stored = params(&app, node);
        assert_eq!(stored["opacity"].as_f64(), Some(40.5));
        assert_eq!((stored["x"].as_f64(), stored["blur"].as_f64()), original_offsets);
        app.run("effect.dialog", json!({"effect": DROP_SHADOW, "index": 0})).unwrap();
        assert_eq!(number(&mut app, "opacity"), Some(40.5));
    }

    #[test]
    fn generic_effect_fields_take_the_documented_upper_bound() {
        for (effect, key, end, outside) in
            [(DROP_SHADOW, "blur", 1000.0, 1001.0), ("stylize.feather", "radius", 1000.0, 1001.0), ("path.offsetPath", "miterLimit", 500.0, 501.0)]
        {
            let mut app = app();
            let node = rect(&mut app, 10);
            app.run("select.set", json!({"ids": [node]})).unwrap();
            app.run("effect.dialog", json!({"effect": effect, "item": null})).unwrap();
            let original = number(&mut app, key).unwrap();
            let (ctx, dialog) = (app.ui_ctx.clone().unwrap(), id(&app));
            let result = app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog, key, json!(outside)));
            assert!(result.is_err(), "{effect}.{key} accepted {outside}");
            assert_eq!(number(&mut app, key), Some(original), "{effect}.{key}");
            set(&mut app, key, json!(end));
            assert_eq!(number(&mut app, key), Some(end), "{effect}.{key}");

            // A small blur or radius keeps raster work down when OK applies the effect.
            let applied = if key == "miterLimit" { end } else { 6.0 };
            if applied != end {
                set(&mut app, key, json!(applied));
            }
            ok(&mut app);
            assert_eq!(params(&app, node)[key].as_f64(), Some(applied), "{effect}.{key}");
        }
    }

    #[test]
    fn feather_keeps_an_unedited_radius_outside_the_dialog_range() {
        let mut app = app();
        let node = rect(&mut app, 10);
        let effect = "stylize.feather";
        app.run("effect.apply", json!({"ids": [node], "effect": effect, "item": null})).unwrap();
        app.run("select.set", json!({"ids": [node]})).unwrap();
        let stored = json!({"radius": 1500.0});
        let doc = Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
        doc.node_mut(vectorcraft_doc::NodeId(node)).unwrap().appearance.effects[0].params = stored.clone();
        let before = steps(&app);

        app.run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
        assert_eq!(number(&mut app, "radius"), Some(1500.0));
        ok(&mut app);
        assert!(app.effect_dialogs.effect.is_none());
        assert_eq!(params(&app, node), stored);
        assert_eq!(steps(&app), before);
    }

    #[test]
    fn halftone_dialog_normalizes_stored_style_case() {
        let mut app = app();
        let node = rect(&mut app, 10);
        let effect = vectorcraft_effects::addons::halftone::HALFTONE;
        app.run("effect.apply", json!({"ids": [node], "effect": effect, "item": null, "params": {"style": "GRIDDOTS"}})).unwrap();
        app.run("select.set", json!({"ids": [node]})).unwrap();
        app.run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
        let open = app.effect_dialogs.effect.as_ref().unwrap();
        assert_eq!(open.opened["style"], json!("gridDots"));
        assert_eq!(fields(&app, id(&app)).text("style"), Some("gridDots"));
    }

    /// Reopening Hue/Saturation from a recorded step's whole params (Action Studio's Effect
    /// Settings… passes those) seeds the dialog with the step's effect values: the step's own
    /// `effect` and `ids` must not become effect values that `effect.apply` refuses.
    #[test]
    fn open_last_unwraps_a_recorded_step_to_the_effect_values() {
        let mut app = app();
        let node = rect(&mut app, 10);
        app.run("select.set", json!({"ids": [node]})).unwrap();
        super::open_last(&mut app, "adjust.hueSaturation", json!({"ids": [node], "effect": "adjust.hueSaturation", "params": {"hue": 15.0}}))
            .unwrap();
        assert_eq!(number(&mut app, "hue"), Some(15.0), "the dialog opens on the step's values");
        set(&mut app, "saturation", json!(-10.0));
        ok(&mut app);
        assert!(app.effect_dialogs.effect.is_none(), "OK applies the reopened effect");
        let stored = params(&app, node);
        assert_eq!((stored["hue"].as_f64(), stored["saturation"].as_f64()), (Some(15.0), Some(-10.0)));
        assert!(
            stored.get("effect").is_none() && stored.get("ids").is_none() && stored.get("params").is_none() && stored.get("sliders").is_none(),
            "no step or UI-only keys leak into effect params: {stored}"
        );
    }

    /// Apply Last Effect and Last Effect give an effect plug-in the values it was last applied with that its installed
    /// version declares, also when the version they come from declared one more.
    #[test]
    fn last_effect_leaves_out_a_value_the_installed_plugin_no_longer_takes() {
        use vectorcraft_plugins::wat as tpl;

        let id = "test.ui.last_effect.updated";
        let effect = vectorcraft_plugins::effect::effect_id(id);
        let manifest = tpl::manifest(id, "effect", r#"{"size":{"type":"number","min":0,"max":10,"default":3}}"#);
        let wasm = wat::parse_str(tpl::returning(&manifest, r#"{"objects":[]}"#)).unwrap();
        for command in ["effect.applyLast", "effect.last"] {
            let mut app = app();
            app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "replace": true})).unwrap();
            let node = rect(&mut app, 10);
            app.run("select.set", json!({"ids": [node]})).unwrap();
            app.last_effect = Some((effect.clone(), json!({"size": 4, "old": 1})));
            app.run(command, json!({})).unwrap();
            if command == "effect.last" {
                ok(&mut app);
            }
            let stored = params(&app, node);
            assert_eq!((stored["size"].as_f64(), stored.get("old")), (Some(4.0), None), "{command}");
        }
        app().run("plugin.remove", json!({"id": id})).unwrap();
    }

    /// When a plug-in is replaced while its effect dialog is open, OK applies the effect without a changed value of a
    /// parameter that the new plug-in does not declare.
    #[test]
    fn ok_leaves_out_a_changed_value_that_a_replaced_plugin_no_longer_takes() {
        use vectorcraft_plugins::wat as tpl;

        let id = "test.ui.effect_dialog.replaced";
        let install = |app: &mut VectorcraftApp, declared: &str| {
            let wasm = wat::parse_str(tpl::returning(&tpl::manifest(id, "effect", declared), r#"{"objects":[]}"#)).unwrap();
            app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "replace": true})).unwrap();
        };
        let number = r#"{"type":"number","min":0,"max":10,"default":3}"#;
        let mut app = app();
        install(&mut app, &format!(r#"{{"size":{number},"old":{number}}}"#));
        let node = rect(&mut app, 10);
        app.run("select.set", json!({"ids": [node]})).unwrap();
        super::open_last(&mut app, &vectorcraft_plugins::effect::effect_id(id), json!({})).unwrap();
        set(&mut app, "size", json!(4));
        set(&mut app, "old", json!(5));
        install(&mut app, &format!(r#"{{"size":{number}}}"#));
        ok(&mut app);
        assert!(app.effect_dialogs.effect.is_none(), "OK applies the effect");
        let stored = params(&app, node);
        assert_eq!((stored["size"].as_f64(), stored.get("old")), (Some(4.0), None));
        app.run("plugin.remove", json!({"id": id})).unwrap();
    }

    /// The rows show the numbers and switches that the effect draws with, whichever way a file stores them.
    /// Opening the dialog and its OK without an edit keep the stored values and record no undo step.
    #[test]
    fn the_rows_show_text_and_numbers_for_switches_as_the_effect_draws_them() {
        use vectorcraft_effects::RASTERIZE;

        let shown = |effect: &str, stored: &Value, row: &str| {
            let mut app = app();
            let node = rect(&mut app, 10);
            app.run("effect.apply", json!({"ids": [node], "effect": effect, "item": null})).unwrap();
            app.run("select.set", json!({"ids": [node]})).unwrap();
            let doc = Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
            doc.node_mut(vectorcraft_doc::NodeId(node)).unwrap().appearance.effects[0].params = stored.clone();
            let before = steps(&app);
            app.run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
            let values = form::json_of(&[], &fields(&app, id(&app)));
            ok(&mut app);
            assert_eq!((&params(&app, node), steps(&app)), (stored, before), "{effect}");
            values[row].clone()
        };
        let radii = [json!({"radius": "8 pt"}), json!({"radius": 8.0})].map(|stored| shown(GAUSSIAN_BLUR, &stored, "radius"));
        assert_eq!(radii, [json!(8), json!(8)]);
        let presets = [
            json!({"useDocumentResolution": 1}),
            json!({"useDocumentResolution": true}),
            json!({"useDocumentResolution": 0, "resolution": "300 ppi"}),
            json!({"useDocumentResolution": false, "resolution": 300}),
        ]
        .map(|stored| shown(RASTERIZE, &stored, "resolutionPreset"));
        assert_eq!(presets, ["document", "document", "300", "300"].map(Value::from));
    }

    #[test]
    fn edit_and_add_new_still_open_after_an_idle_effect_prompt() {
        for (choice, editing) in [("proceed", true), ("alternate", false)] {
            let mut app = app();
            let node = rect(&mut app, 10);
            app.run("effect.apply", json!({"ids": [node], "effect": "distort.roughen", "item": null, "params": {"size": 19, "detail": 8}})).unwrap();
            app.run("select.set", json!({"ids": [node]})).unwrap();
            let undo = steps(&app);
            assert_eq!(app.run("effect.dialog", json!({"effect": "distort.roughen"})).unwrap(), json!({"pending": "effectExists"}));
            let prompt = id(&app);
            let ctx = app.ui_ctx.clone().unwrap();
            let host = app.dialogs().unwrap();
            for _ in 0..3 {
                super::super::host::pump(&mut app, &ctx);
                assert!(host.with(|h| h.get_by_id::<StandardPrompt>(prompt).is_some()));
            }

            host.with(|h| {
                h.set_json_field(&ctx, prompt, "choice", json!(choice)).unwrap();
                assert!(h.confirm_by_id(&ctx, prompt));
            });
            super::super::host::pump(&mut app, &ctx);
            let open = app.effect_dialogs.effect.as_ref().expect("the accepted choice opens the effect options");
            assert!(!open.asking);
            assert_eq!(open.cx.editing, editing);
            assert_eq!(open.index, editing.then_some(0));
            if editing {
                assert_eq!(number(&mut app, "size"), Some(19.0));
            }
            assert_eq!(steps(&app), undo, "choosing the options has not yet committed an edit");
        }
    }

    const CONTROL_ADD_NEW: &str = r#"ui.dialog.set {field: "choice", value: "alternate"}"#;

    /// The requests docs/control-protocol.md gives for the `effectExists` question, sent as an agent sends them:
    /// confirm alone edits the applied effect, and the Add New choice opens a fresh dialog.
    #[test]
    fn the_documented_effect_exists_answers_edit_or_add_new() {
        crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../docs/control-protocol.md"), &[CONTROL_ADD_NEW]);
        for (requests, editing) in [
            (vec![("ui.dialog.confirm", json!({}))], true),
            (vec![("ui.dialog.set", json!({"field": "choice", "value": "alternate"})), ("ui.dialog.confirm", json!({}))], false),
        ] {
            let mut app = app();
            let node = rect(&mut app, 10);
            app.run("effect.apply", json!({"ids": [node], "effect": "distort.roughen", "item": null, "params": {"size": 19, "detail": 8}})).unwrap();
            app.run("select.set", json!({"ids": [node]})).unwrap();
            assert_eq!(app.run("effect.dialog", json!({"effect": "distort.roughen"})).unwrap(), json!({"pending": "effectExists"}));
            let ctx = app.ui_ctx.clone().unwrap();
            let listed = crate::control::inspect(&app, &ctx)["dialogs"].as_array().and_then(|d| d.last().cloned()).expect("the question is listed");
            assert_eq!((listed["key"].clone(), listed["fields"].clone()), (json!(null), json!({"choice": "proceed"})), "{listed}");
            for (method, params) in requests {
                let r = crate::testing::control_reply(&mut app, method, params.clone());
                assert_eq!(r["ok"], true, "{method} {params} is refused: {r}");
            }
            let open = app.effect_dialogs.effect.as_ref().expect("the answer opens the effect options");
            assert!(!open.asking);
            assert_eq!(open.cx.editing, editing, "edits the applied effect: {editing}");
        }
    }

    /// Zig Zag's Ridges per segment is a plain count and Roughen's Detail a count per inch: neither row shows a
    /// percent sign, while Size with Relative, a share of the object's size, shows one.
    #[test]
    fn zig_zag_ridges_and_roughen_detail_show_their_count_units() {
        use craft::ui::runtime::env::UnitKind;
        let app = app();
        for (effect, key, expected) in [("distort.zigZag", "ridges", None), ("distort.roughen", "detail", Some(UnitKind::PerInch))] {
            let cx = EffectCx::new(&app, effect, false);
            let rows = super::super::effect_rows::distort(&cx, &DialogFields::new());
            let unit = |k: &str| rows.iter().find(|p| p.key == k).map(|p| p.unit);
            assert_eq!(unit(key), Some(expected), "{effect} {key}");
            assert_eq!(unit("size"), Some(Some(UnitKind::Percent)), "{effect} size");
        }
    }

    /// The lists the dialogs draw hold the values the effect's parameter documentation lists, in
    /// its order; Rasterize's Color Model names the document's mode first.
    #[test]
    fn lists_drawn_in_a_dialogs_body_are_the_documented_values() {
        let documented = |effect: &str, key: &str| {
            let doc = vectorcraft_effects::effect_info(effect).unwrap().params;
            doc.split(&format!("{key}: ")).nth(1).unwrap().split([',', '}', ' ']).next().unwrap().replace('"', "")
        };
        for (effect, key) in [
            ("path.offsetPath", "joins"),
            ("distort.zigZag", "points"),
            ("distort.roughen", "points"),
            ("stylize.innerGlow", "source"),
            (DROP_SHADOW, "shade"),
            ("artistic.paintDaubs", "brushType"),
        ] {
            let values: Vec<&str> = choices(effect, key).unwrap().iter().map(|(_, v)| *v).collect();
            assert_eq!(values.join("|"), documented(effect, key), "{effect} {key}");
        }
        for (effect, key) in [
            (vectorcraft_effects::REVOLVE, "edge"),
            (vectorcraft_effects::EXTRUDE, "bevel"),
            (vectorcraft_effects::CLASSIC_EXTRUDE, "bevel"),
            (vectorcraft_effects::CLASSIC_EXTRUDE, "surface"),
            (vectorcraft_effects::CLASSIC_EXTRUDE, "shadingColor"),
            (vectorcraft_effects::CLASSIC_REVOLVE, "edge"),
            (vectorcraft_effects::CLASSIC_REVOLVE, "surface"),
            (vectorcraft_effects::CLASSIC_REVOLVE, "shadingColor"),
            (vectorcraft_effects::CLASSIC_ROTATE, "surface"),
            (vectorcraft_effects::CLASSIC_ROTATE, "shadingColor"),
            ("warp.arc", "orientation"),
            ("warp.twist", "orientation"),
            (vectorcraft_effects::RASTERIZE, "background"),
            (vectorcraft_effects::RASTERIZE, "antiAlias"),
            ("adjust.levels", "channel"),
            ("adjust.curves", "channel"),
        ] {
            let values: Vec<&str> = own_choices(effect, key, false).unwrap().iter().map(|(_, v)| *v).collect();
            assert_eq!(values.join("|"), documented(effect, key), "{effect} {key}");
        }
    }

    /// Glass, Texturizer and Rough Pastels: a picked image goes into `textureImage` and
    /// `texture: "loaded"`, the Texture options end with Loaded Texture, and OK applies both.
    #[test]
    fn load_texture_reads_the_picked_image_into_the_effect() {
        let mut png = Vec::new();
        let img: image::DynamicImage = image::RgbaImage::from_fn(6, 4, |x, y| image::Rgba([(x * 40) as u8, (y * 60) as u8, 90, 255])).into();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        for effect in [GLASS, TEXTURIZER, ROUGH_PASTELS] {
            let mut app = app();
            let node = rect(&mut app, 10);
            app.run("select.all", json!({})).unwrap();
            app.run("effect.dialog", json!({"effect": effect})).unwrap();
            let pairs = texture_fields(&png).unwrap();
            let dialog = id(&app);
            let stored = app.dialogs().unwrap().with(|h| {
                let d = h.get_mut_by_id::<HostedParamDialog>(dialog).unwrap();
                for (k, v) in pairs {
                    d.set_field(k, v);
                }
                assert_eq!(d.fields().text("texture"), Some("loaded"), "{effect}");
                d.fields().text(vectorcraft_effects::pixel::TEXTURE_IMAGE).unwrap().to_string()
            });
            // The Texture menu lists Loaded Texture while the stored image reads as a texture.
            assert!(vectorcraft_effects::pixel::texture(&stored).is_some(), "{effect}");
            ok(&mut app);
            let p = params(&app, node);
            assert_eq!((&p["texture"], &p["textureImage"]), (&json!("loaded"), &json!(stored)), "{effect}");
        }
    }

    #[test]
    fn texture_source_objects_are_decoded_for_the_row_preview_and_ok() {
        let mut png = Vec::new();
        let img: image::DynamicImage = image::RgbaImage::from_pixel(6, 4, image::Rgba([40, 60, 90, 255])).into();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let dir = vectorcraft_testkit::TempDir::new("effect-texture-source");
        let path = dir.join("texture.png");
        std::fs::write(&path, &png).unwrap();
        let inline = json!({"name": "texture.png", "dataBase64": vectorcraft_format::base64_encode(&png)});
        let on_disk = json!({"path": path});

        for (effect, source, built_in) in [(GLASS, inline.clone(), "blocks"), (TEXTURIZER, inline, "brick"), (ROUGH_PASTELS, on_disk, "brick")] {
            let mut app = app();
            let node = rect(&mut app, 10);
            app.run("select.all", json!({})).unwrap();
            app.run("effect.dialog", json!({"effect": effect})).unwrap();
            let (ctx, dialog) = (app.ui_ctx().clone().unwrap(), id(&app));
            for bad in [json!({"name": "texture.png"}), json!({"name": "texture.png", "dataBase64": "bm90IGFuIGltYWdl"})] {
                let result = app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog, "textureImage", bad));
                assert!(result.is_err(), "{effect}");
            }
            let initial = fields(&app, dialog);
            set(&mut app, "textureImage", source.clone());
            let row = fields(&app, dialog);
            let stored = row.text("textureImage").unwrap();
            assert_eq!(vectorcraft_effects::pixel::texture(stored).unwrap().size(), (6, 4), "{effect}");
            assert_eq!(row.text("texture"), initial.text("texture"), "{effect}");

            let selection = ("texture".to_owned(), json!(built_in));
            let image = ("textureImage".to_owned(), source);
            for batch in [[selection.clone(), image.clone()], [image, selection]] {
                app.dialogs().unwrap().with(|h| h.set_json_fields(&ctx, dialog, &batch)).unwrap();
                let row = fields(&app, dialog);
                assert_eq!(row.text("texture"), Some(built_in), "{effect}");
                assert_eq!(row.text("textureImage"), Some(stored), "{effect}");
            }

            set(&mut app, "texture", json!("loaded"));
            set(&mut app, "preview", json!(true));
            effect_frame(&mut app);
            assert!(app.session.active().unwrap().interaction.is_some(), "{effect}");
            let preview = params(&app, node);
            assert_eq!(preview["textureImage"], stored, "{effect}");
            assert_eq!(preview["texture"], "loaded", "{effect}");
            ok(&mut app);
            assert!(app.session.active().unwrap().interaction.is_none(), "{effect}");
            assert_eq!(params(&app, node), preview, "{effect}");
        }
    }

    /// An app that makes the offsets of previews off the UI thread, with the Offset Path dialog open on two rectangles and
    /// its Preview on → the app and the rectangles.
    fn offset_dialog() -> (VectorcraftApp, [u64; 2]) {
        let mut app = app();
        app.trace_runs.off_the_ui_thread = true;
        let nodes = [rect(&mut app, 10), rect(&mut app, 90)];
        app.run("select.all", json!({})).unwrap();
        app.run("effect.dialog", json!({"effect": "path.offsetPath", "item": null})).unwrap();
        set(&mut app, "preview", json!(true));
        (app, nodes)
    }

    fn offsets(app: &mut VectorcraftApp) -> &mut OffsetPreview {
        &mut app.effect_dialogs.effect.as_mut().expect("an effect dialog is open").offsets
    }

    /// The offset of each of `nodes` in the document as it shows, and `None` for one without the effect.
    fn shown_offsets(app: &VectorcraftApp, nodes: [u64; 2]) -> [Option<f64>; 2] {
        nodes.map(|node| effects_of(app, node, None).first().and_then(|e| e.params["offset"].as_f64()))
    }

    /// Measures the effect and drawing bounds of both rectangles in the document as it shows.
    fn measure_offsets(app: &VectorcraftApp, nodes: [u64; 2]) {
        let doc = &app.session.doc().unwrap().doc;
        let symbols = doc.symbol_boxes();
        for node in nodes {
            let node = doc.node(vectorcraft_doc::NodeId(node)).unwrap();
            vectorcraft_render::effect_bounds(&symbols, node).unwrap();
            vectorcraft_render::drawn_bounds_with(&symbols, node).unwrap();
        }
    }

    const UPDATING: &str = "Updating the preview…";

    /// The window goes on while the offsets of a preview are made, a new value cancels those of the old one, and the
    /// preview then draws without making any on the UI thread. OK keeps it as one step.
    #[test]
    fn offset_path_preview_makes_its_offsets_off_the_ui_thread() {
        let (mut app, nodes) = offset_dialog();
        let undo = steps(&app);
        let gate = offsets(&mut app).gate.clone();
        let held = gate.lock().unwrap();
        set(&mut app, "offset", json!(5.25));
        effect_frame(&mut app);
        let first = offsets(&mut app).token().expect("offsets are in progress");
        assert_eq!(app.ui.status, UPDATING);
        effect_frame(&mut app);
        assert!(!first.is_cancelled(), "the same values go on");
        assert_eq!(shown_offsets(&app, nodes), [None, None]);

        set(&mut app, "offset", json!(6.25));
        effect_frame(&mut app);
        assert!(first.is_cancelled(), "the offsets of the old value stop");
        assert_eq!(offsets(&mut app).started, 1, "the canceled ones end before others start");
        drop(held);
        offsets(&mut app).wait();
        let held = gate.lock().unwrap();
        effect_frame(&mut app);
        assert_eq!(offsets(&mut app).started, 2);
        assert_eq!(shown_offsets(&app, nodes), [None, None]);
        drop(held);
        offsets(&mut app).wait();

        let before = vectorcraft_effects::offsets_made();
        effect_frame(&mut app);
        assert_eq!(shown_offsets(&app, nodes), [Some(6.25); 2]);
        assert_eq!(app.ui.status, "");
        measure_offsets(&app, nodes);
        assert_eq!(vectorcraft_effects::offsets_made(), before, "the preview draws the offsets made for it");
        ok(&mut app);
        assert!(app.effect_dialogs.effect.is_none(), "OK closes the dialog");
        assert_eq!((shown_offsets(&app, nodes), steps(&app)), ([Some(6.25); 2], undo + 1));

        // Values that nothing was made for are offset where they are drawn.
        app.run("effect.setParams", json!({"index": 0, "params": {"offset": 7.75}})).unwrap();
        measure_offsets(&app, nodes);
        assert!(vectorcraft_effects::offsets_made() > before);
    }

    /// Preview off and Cancel each stop the offsets in progress and leave the document as it was.
    #[test]
    fn offset_path_preview_stops_with_the_dialog() {
        let (mut app, nodes) = offset_dialog();
        let undo = steps(&app);
        let gate = offsets(&mut app).gate.clone();
        let held = gate.lock().unwrap();
        effect_frame(&mut app);
        let first = offsets(&mut app).token().expect("offsets are in progress");
        set(&mut app, "preview", json!(false));
        effect_frame(&mut app);
        assert!(first.is_cancelled());
        assert_eq!(app.ui.status, "");
        drop(held);
        offsets(&mut app).wait();

        let held = gate.lock().unwrap();
        set(&mut app, "preview", json!(true));
        effect_frame(&mut app);
        let second = offsets(&mut app).token().expect("offsets are in progress");
        let (ctx, dialog) = (app.ui_ctx().clone().unwrap(), id(&app));
        assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, dialog)));
        effect_frame(&mut app);
        assert!(app.effect_dialogs.effect.is_none(), "Cancel closes the dialog");
        assert!(second.is_cancelled());
        assert_eq!(app.ui.status, "");
        drop(held);
        assert_eq!((shown_offsets(&app, nodes), steps(&app)), ([None, None], undo));
    }

    /// OK before the offsets are made waits for them and applies the effect as one step.
    #[test]
    fn ok_waits_for_the_offsets_in_progress() {
        let (mut app, nodes) = offset_dialog();
        let undo = steps(&app);
        let gate = offsets(&mut app).gate.clone();
        let (locked, is_locked) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            let _held = gate.lock().unwrap();
            locked.send(()).unwrap();
            released.recv().unwrap();
        });
        is_locked.recv().unwrap();
        set(&mut app, "offset", json!(8.5));
        effect_frame(&mut app);
        let token = offsets(&mut app).token().expect("offsets are in progress");
        let before = vectorcraft_effects::offsets_made();
        release.send(()).unwrap();
        ok(&mut app);
        holder.join().unwrap();
        assert!(app.effect_dialogs.effect.is_none(), "OK closes the dialog");
        assert!(app.ui.status != UPDATING && token.is_cancelled());
        assert_eq!((shown_offsets(&app, nodes), steps(&app)), ([Some(8.5); 2], undo + 1));
        measure_offsets(&app, nodes);
        assert_eq!(vectorcraft_effects::offsets_made(), before, "OK draws the offsets made for it");
    }

    /// OK cancels the pending offsets for older values and applies the current values as one step.
    #[test]
    fn ok_applies_new_values_while_offsets_are_pending() {
        let (mut app, nodes) = offset_dialog();
        let undo = steps(&app);
        let gate = offsets(&mut app).gate.clone();
        let held = gate.lock().unwrap();
        set(&mut app, "offset", json!(10.5));
        effect_frame(&mut app);
        let pending = offsets(&mut app).token().expect("offsets are in progress");

        set(&mut app, "offset", json!(11.5));
        let (ctx, dialog) = (app.ui_ctx().clone().unwrap(), id(&app));
        let opening = app.effect_dialogs.effect.as_ref().unwrap().opening.clone();
        // Take the answer before another preview frame can cancel the pending run.
        let answer = app.dialogs().unwrap().with(|host| {
            host.confirm_by_id(&ctx, dialog);
            host.get_mut_by_id::<HostedParamDialog>(dialog).unwrap().take_ok().unwrap()
        });
        finish(&mut app, &ctx, &opening, &answer, false).unwrap();
        assert!(pending.is_cancelled());
        drop(held);
        assert!(app.effect_dialogs.effect.is_none());
        assert_eq!((shown_offsets(&app, nodes), steps(&app)), ([Some(11.5); 2], undo + 1));
    }

    /// Turning Preview off restores the art and clears the status while canceling the new offsets.
    #[test]
    fn preview_off_restores_the_art_while_offsets_are_pending() {
        let (mut app, nodes) = offset_dialog();
        let undo = steps(&app);
        let original = app.session.doc().unwrap().doc.clone();
        let gate = offsets(&mut app).gate.clone();
        let held = gate.lock().unwrap();
        set(&mut app, "offset", json!(12.5));
        effect_frame(&mut app);
        drop(held);
        offsets(&mut app).wait();
        effect_frame(&mut app);
        assert_eq!(shown_offsets(&app, nodes), [Some(12.5); 2]);

        let held = gate.lock().unwrap();
        set(&mut app, "offset", json!(13.5));
        effect_frame(&mut app);
        let pending = offsets(&mut app).token().expect("offsets are in progress");
        assert_eq!(shown_offsets(&app, nodes), [Some(12.5); 2]);
        assert_eq!(app.ui.status, UPDATING);

        set(&mut app, "preview", json!(false));
        effect_frame(&mut app);
        assert!(pending.is_cancelled());
        assert_eq!(app.session.doc().unwrap().doc, original);
        assert_eq!(steps(&app), undo);
        assert_eq!(app.ui.status, "");
        drop(held);
        offsets(&mut app).wait();
    }

    /// A thread that ends without its offsets leaves them to the preview, and the preview of another effect starts none.
    #[test]
    fn a_preview_runs_without_offsets_made_for_it() {
        let (mut app, nodes) = offset_dialog();
        let gate = offsets(&mut app).gate.clone();
        let held = gate.lock().unwrap();
        set(&mut app, "offset", json!(9.5));
        effect_frame(&mut app);
        offsets(&mut app).lose_result();
        effect_frame(&mut app);
        assert_eq!(shown_offsets(&app, nodes), [Some(9.5); 2]);
        assert!(offsets(&mut app).token().is_none());
        drop(held);
        ok(&mut app);

        app.run("effect.dialog", json!({"effect": "distort.roughen", "item": null})).unwrap();
        set(&mut app, "preview", json!(true));
        effect_frame(&mut app);
        assert_eq!(nodes.map(|node| effects_of(&app, node, None).len()), [2, 2]);
        assert_eq!(offsets(&mut app).started, 0);
    }

    #[test]
    fn ok_refuses_a_new_loaded_texture_without_an_image() {
        let mut app = app();
        let node = rect(&mut app, 10);
        app.run("select.all", json!({})).unwrap();
        app.run("effect.dialog", json!({"effect": GLASS, "item": null})).unwrap();
        let dialog = id(&app);
        set(&mut app, "preview", json!(false));
        set(&mut app, "texture", json!("loaded"));
        ok(&mut app);

        let held = app.dialogs().unwrap().with(|h| h.held_state(dialog));
        assert!(matches!(held, Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("Load a texture image")));
        assert_eq!(id(&app), dialog);
        assert!(effects_of(&app, node, None).is_empty());

        set(&mut app, "texture", json!("blocks"));
        ok(&mut app);
        assert_eq!(params(&app, node)["texture"], "blocks");
    }

    #[test]
    fn ok_keeps_an_effect_that_opened_with_a_loaded_texture_and_no_image() {
        let mut app = app();
        let node = rect(&mut app, 10);
        app.run("select.all", json!({})).unwrap();
        app.run("effect.apply", json!({"effect": GLASS, "item": null, "params": {"texture": "loaded"}})).unwrap();
        app.run("effect.dialog", json!({"effect": GLASS, "item": null, "index": 0})).unwrap();

        set(&mut app, "distortion", json!(12));
        ok(&mut app);
        assert!(app.effect_dialogs.effect.is_none());
        assert_eq!(params(&app, node)["texture"], "loaded");
        assert_eq!(params(&app, node)["distortion"], 12);
    }

    #[test]
    fn a_null_texture_image_is_refused_and_the_stored_image_stays() {
        let mut app = app();
        let node = rect(&mut app, 10);
        app.run("select.all", json!({})).unwrap();
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([40, 60, 90, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let source = json!({"name": "texture.png", "dataBase64": vectorcraft_format::base64_encode(&png)});
        app.run("effect.apply", json!({"effect": GLASS, "item": null, "params": {"textureImage": source, "texture": "blocks"}})).unwrap();
        let before = params(&app, node);
        assert!(before["textureImage"].is_string());
        app.run("effect.dialog", json!({"effect": GLASS, "item": null, "index": 0})).unwrap();
        let (ctx, dialog) = (app.ui_ctx().clone().unwrap(), id(&app));
        let refused = app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog, "textureImage", Value::Null));
        assert!(refused.is_err());
        assert_eq!(fields(&app, dialog).text("textureImage"), before["textureImage"].as_str());
        ok(&mut app);
        assert!(app.effect_dialogs.effect.is_none());
        assert_eq!(params(&app, node), before);
    }

    #[test]
    fn a_delayed_texture_reply_only_reaches_the_effect_opening_that_requested_it() {
        use std::cell::RefCell;
        use std::rc::Rc;

        use craft::ui::testing::{Fixture, Room};
        use vectorcraft_effects::pixel::TEXTURE_IMAGE;

        let mut png = Vec::new();
        let img: image::DynamicImage = image::RgbaImage::from_pixel(6, 4, image::Rgba([40, 60, 90, 255])).into();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        for (reopen, switch_document) in [(true, false), (false, true), (false, false)] {
            let mut app = app();
            rect(&mut app, 10);
            app.run("select.all", json!({})).unwrap();
            let app = Rc::new(RefCell::new(app));
            let shown = Rc::clone(&app);
            let mut fixture = Fixture::new(move |ui| crate::tests::picks::dialogs(&mut shown.borrow_mut(), ui));
            fixture.in_room(Room::Window);
            let ctx = fixture.ctx().clone();
            app.borrow_mut().ui_ctx = Some(ctx.clone());
            let picker = crate::tests::picks::scripted(&mut app.borrow_mut());
            let open = || app.borrow_mut().run("effect.dialog", json!({"effect": ROUGH_PASTELS})).unwrap();
            open();
            fixture.settle();
            let browse = fixture.by_label("Browse…").expect("the Load Texture Browse button");
            fixture.click(&browse).settle();
            assert_eq!(picker.requests().len(), 1, "Browse requested a file");

            if reopen || switch_document {
                let dialog = id(&app.borrow());
                assert!(app.borrow().dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, dialog)));
            }
            if switch_document {
                let mut app = app.borrow_mut();
                let original = app.session.active().unwrap().uid;
                // The reply arrives before the host pump has cleared the closed effect's app record.
                app.session.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
                let active = app.session.active().unwrap().uid;
                assert_ne!(active, original, "a different document is active");
                let status = app.ui.status.clone();
                picker.answer_contents(&[("invalid.png", b"not an image")]);
                crate::file_asks::poll(&mut app);
                assert_eq!(app.session.active().unwrap().uid, active, "a stale reply cannot switch documents");
                assert_eq!(app.ui.status, status, "a stale reply cannot report a texture error");
                continue;
            }
            if reopen {
                fixture.settle();
                open();
                fixture.settle();
            }
            let current = || {
                let app = app.borrow();
                fields(&app, id(&app))
            };
            let before = current();
            picker.answer_contents(&[("texture.png", &png)]);
            crate::file_asks::poll(&mut app.borrow_mut());
            fixture.settle();
            let after = current();
            if reopen {
                assert_eq!(after.text("texture"), before.text("texture"), "a reopened effect keeps its own texture choice");
                assert_eq!(after.text(TEXTURE_IMAGE), before.text(TEXTURE_IMAGE), "the previous effect's image is absent");
            } else {
                assert_eq!(after.text("texture"), Some("loaded"), "the originating effect loads the picked texture");
                assert!(after.text(TEXTURE_IMAGE).and_then(vectorcraft_effects::pixel::texture).is_some());
            }
        }
    }

    /// A Radial Blur whose saved Blur Center lies outside the object's bounds opens with the
    /// center at the nearest edge. OK with nothing changed sends no center, so the stored value is
    /// neither refused nor rewritten; a typed center replaces it.
    #[test]
    fn radial_blur_center_outside_the_bounds_opens_at_the_edge_and_ok_keeps_it() {
        let mut app = app();
        let node = rect(&mut app, 10);
        app.run("select.all", json!({})).unwrap();
        app.run("effect.apply", json!({"effect": RADIAL_BLUR, "params": {"amount": 20}})).unwrap();
        {
            let st = app.session.doc_mut().unwrap();
            let d = std::sync::Arc::make_mut(&mut st.doc);
            let fx = &mut d.node_mut(vectorcraft_doc::NodeId(node)).unwrap().appearance.effects[0];
            fx.params["centerX"] = json!(1.5);
            fx.params["centerY"] = json!(-0.25);
        }
        app.run("effect.dialog", json!({"effect": RADIAL_BLUR, "index": 0})).unwrap();
        // The frames after the open start the preview, which OK keeps.
        crate::dialogs::tests::settle(&mut app);
        assert_eq!((number(&mut app, "centerX"), number(&mut app, "centerY")), (Some(1.0), Some(0.0)), "the rows hold the center the box shows");
        let before = steps(&app);
        ok(&mut app);
        let p = params(&app, node);
        assert_eq!((steps(&app), p["centerX"].as_f64(), p["centerY"].as_f64()), (before, Some(1.5), Some(-0.25)), "nothing sent, nothing rewritten");
        app.run("effect.dialog", json!({"effect": RADIAL_BLUR, "index": 0})).unwrap();
        set(&mut app, "centerX", json!(0.5));
        ok(&mut app);
        assert_eq!(params(&app, node)["centerX"].as_f64(), Some(0.5));
    }

    #[test]
    fn old_effect_approval_does_not_answer_a_new_edit_or_add_question() {
        let mut app = app();
        let first = rect(&mut app, 10);
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let second = rect(&mut app, 80);
        app.run("effect.apply", json!({"ids": [second], "effect": "distort.roughen", "params": {"size": 19, "detail": 8}})).unwrap();
        app.run("select.set", json!({"ids": [second]})).unwrap();
        app.run("document.activate", json!({"index": 0})).unwrap();

        app.run("effect.dialog", json!({"effect": "distort.roughen"})).unwrap();
        set(&mut app, "size", json!(16.0));
        let old_id = id(&app);
        let ctx = app.ui_ctx.clone().unwrap();
        let host = app.dialogs().unwrap();
        assert!(!host.with(|h| h.confirm_by_id(&ctx, old_id)));
        assert_eq!(host.with(|h| h.held_state(old_id)), Some(craft::ui::dialog::HeldOk::Waiting));

        app.run("document.activate", json!({"index": 1})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let undo = steps(&app);
        assert_eq!(app.run("effect.dialog", json!({"effect": "distort.roughen"})).unwrap(), json!({"pending": "effectExists"}));
        let question = id(&app);
        assert_ne!(question, old_id);
        effect_frame(&mut app);
        assert_eq!(app.session.active().unwrap().doc, before, "old approval leaves the second drawing intact");
        assert_eq!(steps(&app), undo);
        let current = app.effect_dialogs.effect.as_ref().expect("the new question still has its opening");
        assert_eq!(current.id, question);
        assert!(current.asking);

        host.with(|h| {
            h.set_json_field(&ctx, question, "choice", json!("proceed")).unwrap();
            assert!(h.confirm_by_id(&ctx, question));
        });
        effect_frame(&mut app);
        set(&mut app, "size", json!(28.0));
        ok(&mut app);
        assert_eq!(params(&app, second)["size"], 28.0);
        assert_eq!(steps(&app), undo + 1);
        app.run("document.activate", json!({"index": 0})).unwrap();
        assert!(app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(first)).unwrap().appearance.effects.is_empty());
    }

    #[test]
    fn standalone_effect_color_row_follows_the_opening_drawing() {
        use crate::tests::panel_harness::{Panel, assert_shown_printable, previews_of};
        use vectorcraft_color::Color;

        let raw = Color::rgb8(3, 7, 250);
        let picked = [3.0 / 255.0, 7.0 / 255.0, 250.0 / 255.0];
        for (opening_mode, other_mode) in [("cmyk", "rgb"), ("rgb", "cmyk")] {
            let mut app = app();
            let original = rect(&mut app, 10);
            app.run("select.all", json!({})).unwrap();
            app.run("file.documentColorMode", json!({"mode": opening_mode})).unwrap();
            let mut panel = Panel::new(app, |app, ui| {
                if let Some(dialogs) = app.dialogs() {
                    dialogs.with(|host| host.run(ui));
                }
                super::super::host::pump(app, ui.ctx());
            });
            panel.room(egui::vec2(900.0, 700.0));
            {
                let mut app = panel.app();
                app.run("effect.dialog", json!({"effect": DROP_SHADOW})).unwrap();
                set(&mut app, "shade", json!("color"));
                set(&mut app, "color", json!(picked));
            }
            panel.frame();
            panel.frame();
            let dialog = id(&panel.app());
            assert_eq!(fields(&panel.app(), dialog).color("color"), Some(picked));
            let expected = if opening_mode == "cmyk" {
                assert_shown_printable(&mut panel, raw, 1);
                let app = panel.app();
                let doc = &app.session.active().unwrap().doc;
                let gamut = crate::panels::color::gamut_of(vectorcraft_engine::cmd::colormgmt::doc_cms(doc));
                let shown = gamut.nearest(craft::theme::Srgba::rgb(picked[0], picked[1], picked[2])).unwrap();
                let printable = Color::rgb(shown.r, shown.g, shown.b);
                assert_ne!(printable.to_hex(), raw.to_hex());
                printable
            } else {
                assert_eq!(previews_of(&mut panel, raw), 1);
                raw
            };

            panel.app().run("file.new", json!({"width": 200, "height": 200, "colorMode": other_mode})).unwrap();
            panel.app().run("document.activate", json!({"index": 1})).unwrap();
            panel.frame();
            panel.frame();
            assert_eq!(previews_of(&mut panel, expected), 1, "the row still follows the {opening_mode} drawing over {other_mode}");
            if opening_mode == "cmyk" {
                assert_eq!(previews_of(&mut panel, raw), 0);
            }
            assert_eq!(fields(&panel.app(), dialog).color("color"), Some(picked), "the row keeps the picked value");

            let mut app = panel.app();
            app.run("document.activate", json!({"index": 0})).unwrap();
            ok(&mut app);
            assert_eq!(params(&app, original)["color"], "#0307fa", "OK stores the picked color");
        }
    }

    /// A dialog that edits several objects read an effect in each of them. One of those replaced, in an object other
    /// than the one the dialog shows, refuses OK too: the command names the index, and would write the changed row into
    /// the Zig Zag there.
    #[test]
    fn ok_leaves_a_replacement_in_another_of_the_dialogs_objects_alone() {
        let mut app = app();
        let (a, b) = (rect(&mut app, 10), rect(&mut app, 80));
        for node in [a, b] {
            app.run("effect.apply", json!({"ids": [node], "effect": "distort.roughen", "item": null, "params": {"size": 5, "detail": 3}})).unwrap();
        }
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        let shown = app.effect_dialogs.effect.as_ref().unwrap().edit_target["ids"][0].as_u64().unwrap();
        let other = if shown == a { b } else { a };
        replace_first_effect(&mut app, other, "distort.zigZag", json!({"size": 7}));
        let before = [a, b].map(|node| effects_of(&app, node, None));
        set(&mut app, "size", json!(20));
        ok(&mut app);
        assert_eq!([a, b].map(|node| effects_of(&app, node, None)), before, "OK edited an object after another one's effect was replaced");
        assert!(asks_to_reopen(&app), "{}", app.ui.status);
    }

    /// The control port's confirm of that question does not reply success with no dialog open: it fails with the
    /// sentence, alone or as a set's `action`, and the question stays open for Add New, which reads no applied effect.
    #[test]
    fn a_control_confirm_of_edit_after_the_effect_was_replaced_fails_and_keeps_the_question() {
        for request in [("ui.dialog.confirm", json!({})), ("ui.dialog.set", json!({"field": "choice", "value": "proceed", "action": "confirm"}))] {
            let mut app = app();
            let node = roughened(&mut app);
            assert_eq!(app.run("effect.dialog", json!({"effect": "distort.roughen"})).unwrap(), json!({"pending": "effectExists"}));
            replace_first_effect(&mut app, node, "distort.zigZag", json!({"size": 7}));
            let (method, params) = request;
            let r = crate::testing::control_reply(&mut app, method, params);
            assert!(r["ok"] == false && r["error"].as_str().is_some_and(|e| e.contains("Reopen this dialog")), "{method}: {r}");
            effect_frame(&mut app);
            assert!(app.effect_dialogs.effect.as_ref().is_some_and(|open| open.asking), "{method}: the question closed");
            let add = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "choice", "value": "alternate", "action": "confirm"}));
            assert_eq!(add["ok"], true, "{method}: {add}");
            effect_frame(&mut app);
            assert!(app.effect_dialogs.effect.as_ref().is_some_and(|open| !open.asking && !open.cx.editing), "{method}: Add New opened no dialog");
        }
    }

    /// A confirm that names its `choice` is checked on that answer, not on the one the question holds: Add New over a
    /// held Edit opens a fresh dialog on a changed effect, and Edit over a held Add New fails and keeps the question.
    #[test]
    fn a_control_confirm_is_checked_on_the_choice_it_names_and_not_the_one_the_question_holds() {
        for (held, named, opens) in [("proceed", "alternate", true), ("alternate", "proceed", false)] {
            let at = format!("{named} over a held {held}");
            let mut app = app();
            let node = roughened(&mut app);
            assert_eq!(app.run("effect.dialog", json!({"effect": "distort.roughen"})).unwrap(), json!({"pending": "effectExists"}));
            replace_first_effect(&mut app, node, "distort.zigZag", json!({"size": 7}));
            let set = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "choice", "value": held}));
            assert_eq!(set["ok"], true, "{at}: {set}");
            let r = crate::testing::control_reply(&mut app, "ui.dialog.confirm", json!({"choice": named}));
            effect_frame(&mut app);
            let open = app.effect_dialogs.effect.as_ref();
            if opens {
                assert_eq!(r["ok"], true, "{at}: {r}");
                assert!(open.is_some_and(|open| !open.asking && !open.cx.editing), "{at}: Add New opened no dialog");
            } else {
                assert!(r["ok"] == false && r["error"].as_str().is_some_and(|e| e.contains("Reopen this dialog")), "{at}: {r}");
                assert!(open.is_some_and(|open| open.asking), "{at}: the question closed");
            }
        }
    }

    /// Neither answer of the question opens a dialog once the drawing was reverted, even to the same effects, or is not
    /// the active one: the control port's confirm fails with the reason the answer would show, and not with a success
    /// or with the changed effects' sentence.
    #[test]
    fn a_control_confirm_of_the_question_fails_after_a_revert_or_in_another_drawing() {
        for (revert, choice) in [(true, "proceed"), (true, "alternate"), (false, "proceed"), (false, "alternate")] {
            let at = format!("revert {revert}, {choice}");
            let mut app = app();
            app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
            app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
            let folder = vectorcraft_testkit::TempDir::new("effect-question-source");
            let node = roughened(&mut app);
            app.run("file.saveAs", json!({"path": folder.join("drawing.vectorcraft")})).unwrap();
            rect(&mut app, 80);
            app.run("select.set", json!({"ids": [node]})).unwrap();
            assert_eq!(app.run("effect.dialog", json!({"effect": "distort.roughen"})).unwrap(), json!({"pending": "effectExists"}));
            let reason = if revert {
                app.run("file.revert", json!({"confirmed": true})).unwrap();
                app.run("select.set", json!({"ids": [node]})).unwrap();
                "The document was reverted"
            } else {
                app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
                "Return to the original drawing"
            };
            let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "choice", "value": choice, "action": "confirm"}));
            assert!(r["ok"] == false && r["error"].as_str().is_some_and(|e| e.contains(reason)), "{at}: {r}");
            effect_frame(&mut app);
            assert!(app.effect_dialogs.effect.as_ref().is_some_and(|open| open.asking), "{at}: the question closed");
        }
    }

    #[test]
    fn transform_dialog_leaves_default_stack_order_out_and_keeps_unchanged_edit_clean() {
        let mut app = app();
        let node = rect(&mut app, 40);
        app.run("select.set", json!({"ids": [node]})).unwrap();

        // A new Transform confirmed without touching Stacking Order stores no stackOrder key.
        assert!(app.run("effect.dialog", json!({"effect": "distort.transform"})).is_ok());
        effect_frame(&mut app);
        set(&mut app, "copies", json!(2));
        ok(&mut app);
        assert!(params(&app, node).get("stackOrder").is_none(), "new Transform dialog should omit stackOrder");

        // Re-opening and confirming without changes stores no stackOrder and adds no undo step.
        let undo = steps(&app);
        assert!(app.run("effect.dialog", json!({"effect": "distort.transform", "index": 0})).is_ok());
        effect_frame(&mut app);
        ok(&mut app);
        assert_eq!(steps(&app), undo, "unchanged Transform edit must not add an undo step");
        assert!(params(&app, node).get("stackOrder").is_none(), "unchanged Transform edit should omit stackOrder");
    }

    /// Below picked for two objects goes to both when one of them has another order or none, and changes nothing when
    /// both have it.
    #[test]
    fn transform_dialog_picking_an_order_reaches_every_selected_object() {
        for (other, added) in [(Some("above"), 1), (None, 1), (Some("below"), 0)] {
            let mut app = app();
            let nodes = [rect(&mut app, 10), rect(&mut app, 80)];
            for (node, order) in nodes.into_iter().zip([Some("below"), other]) {
                let mut given = json!({"copies": 2, "moveH": 10});
                if let Some(order) = order {
                    given["stackOrder"] = json!(order);
                }
                app.run("effect.apply", json!({"ids": [node], "effect": "distort.transform", "item": null, "params": given})).unwrap();
            }
            app.run("select.set", json!({"ids": nodes})).unwrap();
            let undo = steps(&app);
            app.run("effect.dialog", json!({"effect": "distort.transform", "index": 0, "item": null})).unwrap();
            assert_eq!(app.effect_dialogs.effect.as_ref().unwrap().edit_target["ids"], json!(nodes), "the first object's values show");
            set(&mut app, "stackOrder", json!("below"));
            ok(&mut app);
            assert_eq!(nodes.map(|node| params(&app, node)["stackOrder"].clone()), [json!("below"), json!("below")], "{other:?}");
            assert_eq!(steps(&app), undo + added, "{other:?}");
        }
    }

    #[test]
    fn transform_dialog_picking_below_on_brushed_stroke_stores_stack_order() {
        let brushed_rect = |app: &mut VectorcraftApp| {
            let node = rect(app, 40);
            let nid = vectorcraft_doc::NodeId(node);
            app.session
                .edit("Brushed stroke only", |d, _| {
                    let n = d.node_mut(nid).unwrap();
                    n.appearance.items.retain(|i| !i.is_fill());
                    n.appearance.stroke_mut().unwrap().brush = Some("Charcoal".into());
                    Ok(())
                })
                .unwrap();
            app.run("select.set", json!({"ids": [node]})).unwrap();
            (node, nid)
        };

        // New Transform dialog: explicitly picking Below stores "below" and splits brushed copies.
        let mut app1 = app();
        let (node, nid) = brushed_rect(&mut app1);
        assert!(app1.run("effect.dialog", json!({"effect": "distort.transform"})).is_ok());
        effect_frame(&mut app1);
        set(&mut app1, "copies", json!(2));
        set(&mut app1, "stackOrder", json!("below"));
        ok(&mut app1);
        assert_eq!(params(&app1, node).get("stackOrder"), Some(&json!("below")));
        assert!(params(&app1, node).get(super::super::effect_rows::STACK_ORDER_CHOSEN).is_none());
        let n = app1.session.active().unwrap().doc.node(nid).unwrap();
        assert!(vectorcraft_effects::has_transform_art(n));

        // Editing an existing brushed-stroke Transform with no stored stackOrder: picking Below stores it.
        let mut app2 = app();
        let (node, nid) = brushed_rect(&mut app2);
        app2.run("effect.apply", json!({"effect": "distort.transform", "params": {"copies": 2, "moveH": 10}})).unwrap();
        assert!(params(&app2, node).get("stackOrder").is_none());
        assert!(!vectorcraft_effects::has_transform_art(app2.session.active().unwrap().doc.node(nid).unwrap()));
        assert!(app2.run("effect.dialog", json!({"effect": "distort.transform", "index": 0})).is_ok());
        effect_frame(&mut app2);
        set(&mut app2, "stackOrder", json!("below"));
        ok(&mut app2);
        assert_eq!(params(&app2, node).get("stackOrder"), Some(&json!("below")));
        assert!(params(&app2, node).get(super::super::effect_rows::STACK_ORDER_CHOSEN).is_none());
        assert!(vectorcraft_effects::has_transform_art(app2.session.active().unwrap().doc.node(nid).unwrap()));

        // Re-clicking the already-stored stackOrder ("below" or "above") adds no undo step.
        for order in ["below", "above"] {
            if order == "above" {
                app2.run("effect.setParams", json!({"index": 0, "params": {"stackOrder": "above"}})).unwrap();
            }
            let undo = steps(&app2);
            assert!(app2.run("effect.dialog", json!({"effect": "distort.transform", "index": 0})).is_ok());
            effect_frame(&mut app2);
            set(&mut app2, "stackOrder", json!(order));
            ok(&mut app2);
            assert_eq!(steps(&app2), undo, "re-picking stored {order} must not add an undo step");
        }

        // Last Effect… preserves a stored "below" on a second brushed stroke.
        let (second, second_nid) = brushed_rect(&mut app1);
        let (last_id, last_params) = app1.last_effect.clone().expect("last_effect recorded");
        super::open_last(&mut app1, &last_id, last_params).unwrap();
        effect_frame(&mut app1);
        ok(&mut app1);
        assert_eq!(params(&app1, second).get("stackOrder"), Some(&json!("below")));
        assert!(params(&app1, second).get(super::super::effect_rows::STACK_ORDER_CHOSEN).is_none());
        assert!(vectorcraft_effects::has_transform_art(app1.session.active().unwrap().doc.node(second_nid).unwrap()));
    }
}
