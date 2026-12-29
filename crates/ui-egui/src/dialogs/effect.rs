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

use super::effect_params::{EffectCx, effect_params, heading, label};
use super::form;
use super::host::{HeldOptions, open_held_with};
use super::preview::LivePreview;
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
    /// The live preview OK keeps and Cancel rolls back.
    pub preview: LivePreview,
    preview_owner: Option<PreviewOwner>,
    /// What the rows need from the app.
    pub cx: EffectCx,
    /// Whether the Edit or Add New question is still open.
    asking: bool,
    /// When opened from Action Studio's Effect Settings…, `(doc_uid, reverts, entry_id)`:
    /// OK updates that entry's params in place instead of recording a new effect command.
    action_studio_entry: Option<(u64, u64, u64)>,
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

    fn owns_preview(&self, app: &VectorcraftApp) -> bool {
        self.source == active_drawing(app)
            && self.preview_owner.as_ref().is_some_and(|owner| {
                app.session.active().and_then(|doc| doc.interaction.as_ref()).is_some_and(|interaction| {
                    owner.selection.upgrade().is_some_and(|selection| Arc::ptr_eq(&selection, &interaction.selection))
                        && owner.command == interaction.preview
                })
            })
    }

    fn cancel_preview(self, app: &mut VectorcraftApp) {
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
        preview: LivePreview::default(),
        preview_owner: None,
        cx: EffectCx::new(app, id, false),
        asking: false,
        action_studio_entry: None,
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
/// `effect` and `ids` never become dialog fields that `effect.apply` would refuse.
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
        preview: LivePreview::default(),
        preview_owner: None,
        cx: EffectCx::new(app, effect, false),
        asking: false,
        action_studio_entry: None,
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
        preview: LivePreview::default(),
        preview_owner: None,
        cx: EffectCx::new(app, effect, true),
        asking: false,
        action_studio_entry: Some((doc_uid, reverts, entry_id)),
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

/// Is `id` a Pathfinder effect whose only options are its Pathfinder Options (every one but Soft
/// Mix, which also has a Mixing Rate)?
pub(super) fn has_only_pathfinder_options(id: &str) -> bool {
    vectorcraft_effects::takes_pathfinder_options(id)
        && vectorcraft_effects::default_params(id).is_some_and(|d| d.as_object().is_none_or(Map::is_empty))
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

/// `values` as the dialog's rows show them: in the effect's current form, a Pathfinder effect's
/// options filled in, Duotone's tones padded, Radial Blur's centre within its bounds and Rasterize's
/// resolution as its preset.
fn normalized(app: &VectorcraftApp, id: &str, values: Map<String, Value>, fresh: bool) -> Map<String, Value> {
    let mut values = match vectorcraft_effects::upgrade_params(id, &Value::Object(values)) {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    fill_pathfinder_options(app, id, &mut values, fresh);
    if id == vectorcraft_effects::addons::duotone::DUOTONE {
        super::duotone::pad_tones(&mut values);
    } else if id == super::effect_params::RADIAL_BLUR {
        super::effect_rows::clamp_blur_center(&mut values);
    } else if id == vectorcraft_effects::RASTERIZE {
        super::raster_effects::preset_of(&mut values);
    } else if id == vectorcraft_effects::addons::halftone::HALFTONE {
        super::halftone::canonical_choices(&mut values);
    }
    values
}

/// The params `rows` show for `fields`, as the effect `id` takes them: Rasterize's preset back to its resolution.
pub(crate) fn params_of_rows(id: &str, rows: &[Param], fields: &DialogFields) -> Map<String, Value> {
    let mut params = form::json_of(rows, fields);
    // Drop the slider table's custom row key only for the built-in adjustment dialogs that add it;
    // plug-ins may declare parameters named `sliders` or `effect`.
    if vectorcraft_plugins::effect::installed(id).is_none() && rows.iter().any(|r| r.key == super::effect_adjust::SLIDERS_ROW) {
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
    shown.extend(seed);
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
    let (baseline, shown) = (normalized(app, &id, baseline, fresh), normalized(app, &id, shown, fresh));
    let rows = effect_params(&open.cx, &DialogFields::new());
    open.opened = params_of_rows(&id, &rows, &form::fields_of(&rows, &baseline));
    let fields = form::fields_of(&rows, &shown);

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
    let dialog_id = open_held_with(app, dialog, move |app, result| finish(app, &ctx, &confirmed, result), options).ok_or("no window")?;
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
fn finish(app: &mut VectorcraftApp, ctx: &egui::Context, opening: &Arc<()>, result: &ParamResult) -> Result<(), String> {
    let Some(mut open) = take_opening(app, opening) else { return Ok(()) };
    if let Err(why) = open.check_source(app) {
        app.effect_dialogs.effect = Some(open);
        return Err(why);
    }
    if let Err(why) = ReadEffects::check(open.read.as_ref(), app, &open.edit_target) {
        app.effect_dialogs.effect = Some(open);
        return Err(why);
    }
    if let Some((_, _, entry_id)) = open.action_studio_entry {
        let rows = effect_params(&open.cx, &result.fields);
        let mut edited = params_of_rows(&open.cx.id, &rows, &result.fields);
        let style = take_warp_style(&open.cx.id, &result.fields, &mut edited);
        if super::effect_params::loads_texture(&open.cx.id) {
            edited.remove("texturePath");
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

/// What an edit of an applied effect read in the objects it names, kept to tell at OK whether the command would still
/// edit what the dialog shows. The command finds its effects by position: in the first object by the index, and in each
/// other object through the first one's, by equal effects for an object's own effects and by equal fills and strokes
/// for a row's. So an edit of the objects' own effects keeps those lists, and an edit of a row's effects keeps the
/// fills and strokes with their effects; what the edit does not look at may change.
#[derive(Clone)]
pub(crate) struct ReadEffects {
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

/// What a dialog says when the effects it read have changed.
fn changed() -> &'static str {
    tl!("The effects of the artwork changed while this dialog was open. Reopen this dialog to continue.")
}

/// What OK runs: `effect.setParams` on the edited effect, else `effect.apply` of the dialog's
/// effect, with the rows whose value differs from the opening values.
fn command(open: &Open, fields: &DialogFields) -> (&'static str, Value) {
    let rows = effect_params(&open.cx, fields);
    let mut params = params_of_rows(&open.cx.id, &rows, fields);
    params.retain(|k, v| open.opened.get(k) != Some(v));
    let style = take_warp_style(&open.cx.id, fields, &mut params);
    // Load Texture's path is the dialog's: the image it loaded is in `textureImage`.
    if super::effect_params::loads_texture(&open.cx.id) {
        params.remove("texturePath");
    }
    command_for(&open.cx.id, open.item.as_ref(), open.index, &open.edit_target, open.aligned, params, style)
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
    let shown = form::json_of(&rows, d.fields());
    let Value::Object(stored) = vectorcraft_effects::upgrade_params(&cx.id, &Value::Object(shown.clone())) else { return };
    let same = |a: &Value, b: &Value| a.as_f64().zip(b.as_f64()).map_or(a == b, |(x, y)| x == y);
    let changed: Map<String, Value> = stored.into_iter().filter(|(k, v)| shown.get(k).is_some_and(|s| !same(s, v))).collect();
    if changed.is_empty() {
        return;
    }
    for (k, v) in form::fields_of(&rows, &changed).iter() {
        d.set_field(k, v.clone());
    }
}

/// One frame of the open dialog: the preview of its values, and the requests its rows filed.
fn drive(app: &mut VectorcraftApp, mut open: Open) {
    let Some(dialogs) = app.dialogs() else { return };
    if open.check_source(app).is_err() {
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
            Ok(true) => {
                let (cmd, params) = command(&open, &fields);
                let english = vectorcraft_effects::effect_info(&open.cx.id).map(|i| i.label.trim_end_matches('…').to_string()).unwrap_or_default();
                let ran = open.preview.run(app, previewing, &english, cmd, &params);
                if !previewing {
                    open.preview_owner = None;
                } else if ran.is_some() {
                    open.preview_owner = app
                        .session
                        .active()
                        .and_then(|doc| doc.interaction.as_ref())
                        .map(|interaction| PreviewOwner { selection: Arc::downgrade(&interaction.selection), command: interaction.preview.clone() });
                }
            }
            Ok(false) => {}
            Err(why) => app.status(why),
        }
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
    let rasters = fileio::FORMATS.iter().filter(|f| f.read && f.raster);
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
    Ok([
        (vectorcraft_effects::pixel::TEXTURE_IMAGE, FieldValue::Text(stored)),
        ("texture", FieldValue::Text(vectorcraft_effects::pixel::LOADED.to_string())),
    ])
}

#[cfg(test)]
mod tests {
    use super::super::effect_params::{DROP_SHADOW, GLASS, RADIAL_BLUR, ROUGH_PASTELS, TEXTURIZER, choices, own_choices};
    use super::*;

    fn app() -> VectorcraftApp {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app
    }

    fn rect(app: &mut VectorcraftApp, x: u32) -> u64 {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap()
    }

    fn id(app: &VectorcraftApp) -> DialogId {
        app.effect_dialogs.effect.as_ref().unwrap().id
    }

    fn set(app: &mut VectorcraftApp, key: &str, value: Value) {
        let (ctx, id) = (app.ui_ctx.clone().unwrap(), id(app));
        app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, id, key, value)).unwrap();
    }

    fn number(app: &mut VectorcraftApp, key: &str) -> Option<f64> {
        let id = id(app);
        fields(app, id).number(key)
    }

    fn ok(app: &mut VectorcraftApp) {
        let (ctx, id) = (app.ui_ctx.clone().unwrap(), id(app));
        app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, id));
        super::super::host::pump(app, &ctx);
    }

    /// The values of the open dialog `id`.
    fn fields(app: &VectorcraftApp, id: DialogId) -> DialogFields {
        app.dialogs().unwrap().with(|h| h.get_mut_by_id::<HostedParamDialog>(id).unwrap().fields().clone())
    }

    fn params(app: &VectorcraftApp, node: u64) -> Value {
        app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(node)).unwrap().appearance.effects[0].params.clone()
    }

    fn steps(app: &VectorcraftApp) -> usize {
        app.session.doc().unwrap().history.undo.len()
    }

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

    /// A new Vector Halftone effect opens with the values its last applied OK confirmed, a hidden
    /// row's included, and OK applies them; Cancel keeps nothing, and editing an applied effect
    /// shows that effect's own values and keeps nothing either (#11930).
    #[test]
    fn a_new_halftone_effect_opens_with_the_last_applied_values() {
        let effect = vectorcraft_effects::addons::halftone::HALFTONE;
        let mut app = app();
        rect(&mut app, 10);
        app.run("effect.dialog", json!({"effect": effect, "item": null})).unwrap();
        assert_eq!(number(&mut app, "frequency"), Some(20.0), "the first dialog opens at the default");
        set(&mut app, "frequency", json!(33));
        set(&mut app, "shape", json!("diamond"));
        set(&mut app, "color", json!([1.0, 0.0, 0.0]));
        // Dot Color from Art hides the Color row; its value is still kept.
        set(&mut app, "fromArt", json!(true));
        ok(&mut app);
        assert!(app.effect_dialogs.effect.is_none(), "OK applied the effect");

        rect(&mut app, 80);
        app.run("effect.dialog", json!({"effect": effect, "item": null})).unwrap();
        let shown = fields(&app, id(&app));
        assert_eq!((shown.number("frequency"), shown.text("shape"), shown.bool("fromArt")), (Some(33.0), Some("diamond"), Some(true)));
        set(&mut app, "frequency", json!(50));
        let (ctx, dialog) = (app.ui_ctx.clone().unwrap(), id(&app));
        assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, dialog)));
        super::super::host::pump(&mut app, &ctx);

        let edited = rect(&mut app, 140);
        app.run("effect.apply", json!({"ids": [edited], "effect": effect, "item": null, "params": {"frequency": 12}})).unwrap();
        app.run("select.set", json!({"ids": [edited]})).unwrap();
        app.run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
        let shown = fields(&app, id(&app));
        assert_eq!((shown.number("frequency"), shown.text("shape")), (Some(12.0), Some("circle")), "an edit shows the applied effect's values");
        set(&mut app, "frequency", json!(14));
        ok(&mut app);
        assert_eq!(params(&app, edited)["frequency"].as_f64(), Some(14.0), "OK applied the edit");

        let last = rect(&mut app, 20);
        app.run("effect.dialog", json!({"effect": effect, "item": null})).unwrap();
        assert_eq!(number(&mut app, "frequency"), Some(33.0), "Cancel and an edit's OK keep the last applied values");
        set(&mut app, "fromArt", json!(false));
        ok(&mut app);
        let applied = params(&app, last);
        assert_eq!(
            (applied["frequency"].as_f64(), applied["shape"].as_str(), applied["color"].as_str()),
            (Some(33.0), Some("diamond"), Some("#ff0000")),
            "OK applies the remembered values, the hidden Color included: {applied}"
        );
    }

    /// A new Vector Halftone effect whose OK fails keeps the values of the last OK that applied,
    /// the hidden Color included (#11930).
    #[test]
    fn a_failed_halftone_ok_keeps_the_last_applied_values() {
        let effect = vectorcraft_effects::addons::halftone::HALFTONE;
        let mut app = app();
        rect(&mut app, 10);
        app.run("effect.dialog", json!({"effect": effect, "item": null})).unwrap();
        set(&mut app, "frequency", json!(33));
        set(&mut app, "color", json!([1.0, 0.0, 0.0]));
        set(&mut app, "fromArt", json!(true));
        ok(&mut app);
        assert!(app.effect_dialogs.effect.is_none(), "OK applied the effect");

        rect(&mut app, 80);
        app.run("effect.dialog", json!({"effect": effect, "item": null})).unwrap();
        set(&mut app, "frequency", json!(50));
        app.run("select.none", json!({})).unwrap();
        ok(&mut app);
        assert!(app.effect_dialogs.effect.is_some(), "OK with nothing selected fails and the dialog stays open");
        let (ctx, dialog) = (app.ui_ctx.clone().unwrap(), id(&app));
        assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, dialog)));
        super::super::host::pump(&mut app, &ctx);

        let last = rect(&mut app, 140);
        app.run("effect.dialog", json!({"effect": effect, "item": null})).unwrap();
        assert_eq!(number(&mut app, "frequency"), Some(33.0), "the failed OK kept the last applied values");
        set(&mut app, "fromArt", json!(false));
        ok(&mut app);
        assert_eq!(params(&app, last)["color"].as_str(), Some("#ff0000"), "the hidden Color is kept too");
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

    #[test]
    fn effect_dialog_rejects_non_boolean_alignment_before_opening() {
        for aligned in [json!("true"), json!(1), json!([]), json!({}), Value::Null] {
            let mut app = app();
            rect(&mut app, 10);
            let before = app.session.active().unwrap().doc.clone();
            let undo = steps(&app);
            let error = app.run("effect.dialog", json!({"effect": "distort.roughen", "aligned": aligned})).unwrap_err();
            assert!(error.contains("aligned"), "{error}");
            assert!(app.effect_dialogs.effect.is_none(), "an invalid request must not open a dialog");
            assert_eq!(app.session.active().unwrap().doc, before);
            assert_eq!(steps(&app), undo);
        }
    }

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

    /// An applied effect's dialog opened on a shared row of a mixed selection (`aligned`) edits
    /// each object's own copy on OK: the row changed is sent, every other value stays as stored.
    #[test]
    fn a_shared_rows_dialog_edits_each_objects_copy() {
        let mut app = app();
        let (a, b) = (rect(&mut app, 10), rect(&mut app, 80));
        for (node, detail) in [(a, 3), (b, 8)] {
            app.run("effect.apply", json!({"ids": [node], "effect": "distort.roughen", "item": null, "params": {"size": 5, "detail": detail}}))
                .unwrap();
        }
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null, "aligned": true})).unwrap();
        set(&mut app, "size", json!(20));
        ok(&mut app);
        let (pa, pb) = (params(&app, a), params(&app, b));
        assert_eq!((pa["size"].as_f64(), pb["size"].as_f64()), (Some(20.0), Some(20.0)));
        assert_eq!((pa["detail"].as_f64(), pb["detail"].as_f64()), (Some(3.0), Some(8.0)), "each keeps its untouched value");
    }

    /// Chooses `effect` as the Effect menu does, with nothing but the effect's ID, and answers Edit to the question.
    fn edit_from_the_menu(app: &mut VectorcraftApp, effect: &str) {
        assert_eq!(app.run("effect.dialog", json!({"effect": effect})).unwrap(), json!({"pending": "effectExists"}));
        let (ctx, question) = (app.ui_ctx.clone().unwrap(), id(app));
        app.dialogs().unwrap().with(|h| {
            h.set_json_field(&ctx, question, "choice", json!("proceed")).unwrap();
            assert!(h.confirm_by_id(&ctx, question));
        });
        effect_frame(app);
    }

    /// The effects of `node`: its own, or those of its fill or stroke `item`.
    fn effects_of(app: &VectorcraftApp, node: u64, item: Option<usize>) -> Vec<vectorcraft_doc::Effect> {
        app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(node)).unwrap().appearance.effects_at(item).unwrap().clone()
    }

    /// Edit, answered to an effect chosen again from the Effect menu with several objects selected, changes the effect
    /// the dialog shows, the backmost object's, and the same effect of another object, which keeps the settings the
    /// dialog did not change. An object that has another effect at that index keeps it.
    #[test]
    fn edit_from_the_effect_menu_leaves_another_objects_other_effect_alone() {
        let mut app = app();
        let [back, middle, front] = [10, 80, 140].map(|x| rect(&mut app, x));
        for (node, effect, params) in [
            (back, "distort.roughen", json!({"size": 5, "detail": 3})),
            (middle, "distort.zigZag", json!({"size": 7})),
            (front, "distort.roughen", json!({"size": 6, "detail": 8})),
        ] {
            app.run("effect.apply", json!({"ids": [node], "effect": effect, "item": null, "params": params})).unwrap();
        }
        app.run("select.set", json!({"ids": [front, middle, back]})).unwrap();
        let (zig_zag, details) = (params(&app, middle), [back, front].map(|node| params(&app, node)["detail"].clone()));
        edit_from_the_menu(&mut app, "distort.roughen");
        assert_eq!(number(&mut app, "detail"), details[0].as_f64(), "the dialog shows the backmost object's Roughen");
        set(&mut app, "size", json!(20));
        ok(&mut app);
        let (b, f) = (params(&app, back), params(&app, front));
        assert_eq!((b["size"].as_f64(), f["size"].as_f64()), (Some(20.0), Some(20.0)), "both Roughens take the size");
        assert_eq!([b["detail"].clone(), f["detail"].clone()], details, "each keeps the setting the dialog did not change");
        assert_eq!(params(&app, middle), zig_zag, "a Zig Zag is not the Roughen the dialog showed");
    }

    /// An effect of a fill, looked for by naming the fill and no `index`, is edited like one found in the active row:
    /// in the same fill of an object where that fill has another colour, and not where it has another effect.
    #[test]
    fn edit_of_an_effect_found_in_a_named_row_leaves_another_objects_other_effect_alone() {
        let radius = |app: &VectorcraftApp, node: u64| effects_of(app, node, Some(0))[0].params["radius"].as_f64();
        let mut app = app();
        let [back, recoloured, front] = [10, 80, 140].map(|x| rect(&mut app, x));
        app.run("paint.setFill", json!({"ids": [recoloured], "color": "#336699"})).unwrap();
        app.run("effect.apply", json!({"ids": [back], "effect": "blur.gaussian", "item": 0})).unwrap();
        app.run("effect.apply", json!({"ids": [recoloured], "effect": "blur.gaussian", "item": 0, "params": {"radius": 8}})).unwrap();
        app.run("effect.apply", json!({"ids": [front], "effect": "stylize.feather", "item": 0, "params": {"radius": 3}})).unwrap();
        app.run("select.set", json!({"ids": [front, recoloured, back]})).unwrap();
        let feather = effects_of(&app, front, Some(0));
        assert_eq!(app.run("effect.dialog", json!({"effect": "blur.gaussian", "item": 0})).unwrap(), json!({"pending": "effectExists"}));
        let (ctx, question) = (app.ui_ctx.clone().unwrap(), id(&app));
        app.dialogs().unwrap().with(|h| assert!(h.confirm_by_id(&ctx, question)));
        effect_frame(&mut app);
        set(&mut app, "radius", json!(12));
        ok(&mut app);
        assert_eq!((radius(&app, back), radius(&app, recoloured)), (Some(12.0), Some(12.0)), "the fill in another colour has the Blur too");
        assert_eq!(effects_of(&app, front, Some(0)), feather, "a Feather is not the Gaussian Blur the dialog showed");
    }

    /// A caller that asks for `aligned` itself and names a row gets what it asked for: the row of the first selected
    /// object and the rows equal to it. The same fill in another colour is not that row, and its effect stays.
    #[test]
    fn an_aligned_dialog_for_a_named_row_leaves_an_unequal_row_alone() {
        let mut app = app();
        let [recoloured, first] = [10, 80].map(|x| rect(&mut app, x));
        app.run("paint.setFill", json!({"ids": [recoloured], "color": "#336699"})).unwrap();
        app.run("effect.apply", json!({"ids": [first], "effect": "blur.gaussian", "item": 0})).unwrap();
        app.run("effect.apply", json!({"ids": [recoloured], "effect": "blur.gaussian", "item": 0, "params": {"radius": 8}})).unwrap();
        app.run("select.set", json!({"ids": [first, recoloured]})).unwrap();
        let (edited, other) = (effects_of(&app, first, Some(0)), effects_of(&app, recoloured, Some(0)));
        let asked = app.run("effect.dialog", json!({"effect": "blur.gaussian", "item": 0, "aligned": true})).unwrap();
        assert_eq!(asked, json!({"pending": "effectExists"}));
        let (ctx, question) = (app.ui_ctx.clone().unwrap(), id(&app));
        app.dialogs().unwrap().with(|h| assert!(h.confirm_by_id(&ctx, question)));
        effect_frame(&mut app);
        set(&mut app, "radius", json!(12));
        ok(&mut app);
        assert_ne!(effects_of(&app, first, Some(0)), edited);
        assert_eq!(effects_of(&app, recoloured, Some(0)), other, "a fill in another colour is not the row that was named");
    }

    /// Warp Options, opened from the Effect menu or for a named row, edits the Warp each object has at the index of
    /// the one it found, whatever its style, and not another effect that an object has there.
    #[test]
    fn warp_options_from_the_effect_menu_leaves_another_objects_other_effect_alone() {
        for item in [None, Some(0)] {
            let bend = |app: &VectorcraftApp, node: u64| effects_of(app, node, item)[0].params.get("bend").cloned();
            let mut app = app();
            let [back, middle, front] = [10, 80, 140].map(|x| rect(&mut app, x));
            for (node, effect) in [(back, "warp.arc"), (middle, "stylize.feather"), (front, "warp.flag")] {
                app.run("effect.apply", json!({"ids": [node], "effect": effect, "item": item})).unwrap();
            }
            app.run("select.set", json!({"ids": [front, middle, back]})).unwrap();
            let (feather, before) = (effects_of(&app, middle, item), bend(&app, back));
            let mut p = json!({"effect": "warp.arc"});
            if let Some(item) = item {
                p["item"] = json!(item);
            }
            assert_eq!(app.run("effect.dialog", p).unwrap(), json!({"pending": "effectExists"}), "item {item:?}");
            let (ctx, question) = (app.ui_ctx.clone().unwrap(), id(&app));
            app.dialogs().unwrap().with(|h| assert!(h.confirm_by_id(&ctx, question)));
            effect_frame(&mut app);
            set(&mut app, "bend", json!(25));
            ok(&mut app);
            assert_ne!(bend(&app, back), before, "item {item:?}: the Arc is edited");
            assert_eq!(bend(&app, front), bend(&app, back), "item {item:?}: a Flag is a Warp too");
            assert_eq!(effects_of(&app, middle, item), feather, "item {item:?}: a Feather takes no Bend");
        }
    }

    /// A 3D effect has a dialog of its own, which is handed the same target: Edit from the Effect menu changes the
    /// Extrude the dialog shows and the same Extrude of another object, wherever it is in that object's list, and not
    /// another effect that an object has at the index of the one shown.
    #[test]
    fn edit_of_a_3d_effect_from_the_effect_menu_leaves_another_objects_other_effect_alone() {
        use craft::ui::dialog::StackDialog as _;

        let extrude = vectorcraft_effects::EXTRUDE;
        let angle = |app: &VectorcraftApp, node: u64, index: usize| effects_of(app, node, None)[index].params["rotationX"].as_f64();
        let mut app = app();
        let [back, middle, front] = [10, 80, 140].map(|x| rect(&mut app, x));
        // The Extrude is first in the back object's list and second in the front object's.
        for (node, effect, params) in [
            (back, extrude, json!({"rotationX": 12})),
            (middle, "distort.zigZag", json!({"size": 7})),
            (front, "distort.zigZag", json!({"size": 9})),
            (front, extrude, json!({"rotationX": 12})),
        ] {
            app.run("effect.apply", json!({"ids": [node], "effect": effect, "item": null, "params": params})).unwrap();
        }
        app.run("select.set", json!({"ids": [front, middle, back]})).unwrap();
        let (zig_zags, was) = ([middle, front].map(|node| effects_of(&app, node, None)[0].clone()), angle(&app, front, 1));
        edit_from_the_menu(&mut app, extrude);
        let ctx = app.ui_ctx.clone().unwrap();
        let turned = super::super::three_d::with_fields(&mut app, |d| (d.id(), d.set_json_field(&ctx, "rotationX", json!(25))));
        let (dialog, Ok(())) = turned.expect("Edit opens the 3D dialog") else { panic!("the 3D dialog refused the angle") };
        // The 3D dialog holds its OK until the next frame, which runs it.
        app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, dialog));
        effect_frame(&mut app);
        assert!(app.three_d_dialog.is_none(), "OK was not refused");
        assert_ne!(angle(&app, front, 1), was, "the other object's Extrude is edited");
        assert_eq!(angle(&app, front, 1), angle(&app, back, 0), "to the angle of the Extrude the dialog showed");
        assert_eq!([middle, front].map(|node| effects_of(&app, node, None)[0].clone()), zig_zags, "a Zig Zag is not that Extrude");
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

    /// A Pathfinder effect opens with its own Pathfinder Options (or, saved without them, the
    /// values it evaluates with); OK with nothing changed records no step, a change one step.
    #[test]
    fn a_pathfinder_effect_opens_pathfinder_options_with_its_own_values() {
        let mut app = app();
        rect(&mut app, 10);
        rect(&mut app, 40);
        app.run("select.all", json!({})).unwrap();
        app.run("effect.apply", json!({"effect": "pathfinder.add", "params": {"precision": 0.5}})).unwrap();
        let g = app.session.doc().unwrap().selection.objects[0];
        let open = |app: &mut VectorcraftApp| app.run("effect.dialog", json!({"effect": "pathfinder.add", "index": 0, "item": null})).unwrap();
        open(&mut app);
        let dialog = id(&app);
        let values = fields(&app, dialog);
        assert!(values.contains("removeRedundantPoints") && values.contains("removeUnpainted"));
        assert_eq!(values.number("precision"), Some(0.5));
        let before = steps(&app);
        ok(&mut app);
        assert_eq!(steps(&app), before, "OK with nothing changed records no step");
        open(&mut app);
        set(&mut app, "removeRedundantPoints", json!(true));
        ok(&mut app);
        assert_eq!(steps(&app), before + 1, "one step");
        assert_eq!(app.session.doc().unwrap().doc.node(g).unwrap().appearance.effects[0].params["removeRedundantPoints"], json!(true));
        // Saved without options, it opens with the values it evaluates with.
        app.session
            .edit("t", |d, _| {
                d.node_mut(g).unwrap().appearance.effects[0].params = json!({});
                Ok(())
            })
            .unwrap();
        open(&mut app);
        let dialog = id(&app);
        let values = fields(&app, dialog);
        assert_eq!(
            (values.number("precision"), values.bool("removeRedundantPoints"), values.bool("removeUnpainted")),
            (Some(0.01), Some(false), Some(false))
        );
        // A new Soft Mix takes the panel's options and shows Mixing Rate beside them.
        app.run("object.pathfinder.options", json!({"removeUnpainted": true})).unwrap();
        app.run("effect.dialog", json!({"effect": "pathfinder.softMix"})).unwrap();
        let dialog = id(&app);
        let values = fields(&app, dialog);
        assert!(values.contains("mixingRate") || values.contains("rate"), "Mixing Rate beside the options");
        assert_eq!(values.bool("removeUnpainted"), Some(true));
    }

    /// A Pathfinder effect whose precision Scale Strokes & Effects took past the range opens at
    /// the bound it evaluates at. OK with nothing changed or another option changed keeps the
    /// stored precision, and a precision that differs from the opened one replaces it; typing the
    /// bound itself is the opened value, so the stored one stays.
    #[test]
    fn a_pathfinder_precision_scaled_past_its_range_opens_at_the_bound_and_ok_keeps_it() {
        let mut app = app();
        rect(&mut app, 10);
        rect(&mut app, 40);
        app.run("select.all", json!({})).unwrap();
        app.run("effect.apply", json!({"effect": "pathfinder.add", "params": {"precision": 8}})).unwrap();
        let g = app.session.doc().unwrap().selection.objects[0];
        app.run("object.scale", json!({"sx": 200, "strokes": true})).unwrap();
        let stored = |app: &VectorcraftApp| app.session.doc().unwrap().doc.node(g).unwrap().appearance.effects[0].params.clone();
        assert_eq!(stored(&app)["precision"].as_f64(), Some(16.0));
        let open = |app: &mut VectorcraftApp| {
            app.run("effect.dialog", json!({"effect": "pathfinder.add", "index": 0, "item": null})).unwrap();
            assert_eq!(number(app, "precision"), Some(10.0));
        };
        open(&mut app);
        let before = steps(&app);
        ok(&mut app);
        assert_eq!((steps(&app), stored(&app)["precision"].as_f64()), (before, Some(16.0)), "OK with nothing changed");
        open(&mut app);
        set(&mut app, "removeRedundantPoints", json!(true));
        ok(&mut app);
        assert_eq!((stored(&app)["precision"].as_f64(), &stored(&app)["removeRedundantPoints"]), (Some(16.0), &json!(true)));
        open(&mut app);
        set(&mut app, "precision", json!(2.5));
        ok(&mut app);
        assert_eq!(stored(&app)["precision"].as_f64(), Some(2.5));
        app.run("object.scale", json!({"sx": 800, "strokes": true})).unwrap();
        assert_eq!(stored(&app)["precision"].as_f64(), Some(20.0));
        open(&mut app);
        set(&mut app, "precision", json!(10.0));
        ok(&mut app);
        assert_eq!(stored(&app)["precision"].as_f64(), Some(20.0), "the bound typed is the opened value, which is not sent");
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

    fn standalone_effect_source(app: &mut VectorcraftApp) {
        app.run("effect.dialog", json!({"effect": "distort.roughen"})).unwrap();
        set(app, "size", json!(16.0));
        set(app, "preview", json!(true));
    }

    fn effect_frame(app: &mut VectorcraftApp) {
        let ctx = app.ui_ctx.clone().unwrap();
        super::super::host::pump(app, &ctx);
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
    fn standalone_effect_preview_stays_with_the_opening_drawing() {
        let mut app = app();
        let original = rect(&mut app, 10);
        standalone_effect_source(&mut app);
        effect_frame(&mut app);
        assert_eq!(params(&app, original)["size"], 16.0);
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        rect(&mut app, 80);
        let other = app.session.active().unwrap().doc.clone();
        effect_frame(&mut app);
        assert!(app.session.active().unwrap().doc == other, "effect preview reached the other drawing");
        assert!(!app.session.in_interaction());
        app.run("document.activate", json!({"index": 0})).unwrap();
        effect_frame(&mut app);
        assert_eq!(params(&app, original)["size"], 16.0, "preview resumes on the opening drawing");
    }

    #[test]
    fn standalone_effect_ok_can_be_retried_on_the_opening_drawing() {
        let mut app = app();
        let original = rect(&mut app, 10);
        standalone_effect_source(&mut app);
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        rect(&mut app, 80);
        let before = app.session.active().unwrap().doc.clone();
        let history = steps(&app);
        ok(&mut app);
        assert!(app.session.active().unwrap().doc == before, "effect OK reached the other drawing");
        assert_eq!(steps(&app), history);
        app.run("document.activate", json!({"index": 0})).unwrap();
        let history = steps(&app);
        ok(&mut app);
        assert_eq!(params(&app, original)["size"], 16.0);
        assert_eq!(steps(&app), history + 1);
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

    #[test]
    fn standalone_effect_cancel_preserves_the_other_drawings_edit() {
        let mut app = app();
        rect(&mut app, 10);
        standalone_effect_source(&mut app);
        effect_frame(&mut app);
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        rect(&mut app, 80);
        app.session.begin_interaction("Other drawing's edit").unwrap();
        app.session.preview("paint.setFill", &json!({"color": "#00aa00"})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let (ctx, id) = (app.ui_ctx.clone().unwrap(), id(&app));
        assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id)));
        effect_frame(&mut app);
        assert!(app.session.in_interaction(), "effect Cancel ended the other drawing's edit");
        assert!(app.session.active().unwrap().doc == before);
    }

    #[test]
    fn standalone_effect_cancel_preserves_a_replaced_preview_in_the_same_drawing() {
        let mut app = app();
        rect(&mut app, 10);
        standalone_effect_source(&mut app);
        effect_frame(&mut app);
        app.session.preview("paint.setFill", &json!({"color": "#00aa00"})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let (ctx, id) = (app.ui_ctx.clone().unwrap(), id(&app));
        assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id)));
        effect_frame(&mut app);
        assert!(app.session.in_interaction(), "effect Cancel ended a different preview on the same interaction");
        assert!(app.session.active().unwrap().doc == before);
    }

    #[test]
    fn standalone_effect_replacement_keeps_its_own_preview() {
        let mut app = app();
        let node = rect(&mut app, 10);
        standalone_effect_source(&mut app);
        effect_frame(&mut app);
        app.run("effect.dialog", json!({"effect": "distort.zigZag"})).unwrap();
        set(&mut app, "size", json!(12.0));
        set(&mut app, "preview", json!(true));
        effect_frame(&mut app);
        assert!(app.effect_dialogs.effect.is_some(), "a replaced dialog's Cancel removed the new opening");
        assert_eq!(params(&app, node)["size"], 12.0);
        ok(&mut app);
        assert_eq!(params(&app, node)["size"], 12.0);
    }

    #[test]
    fn a_new_graphics_context_rolls_back_the_old_effect_preview_and_keeps_the_new_opening() {
        let mut app = app();
        let node = rect(&mut app, 10);
        standalone_effect_source(&mut app);
        effect_frame(&mut app);
        assert_eq!(params(&app, node)["size"], 16.0);
        let history = steps(&app);

        app.adopt_context(&crate::testing::ui_context());
        effect_frame(&mut app);
        assert!(!app.session.in_interaction(), "the old context's effect preview is still running");
        assert!(app.effect_dialogs.effect.is_none());
        assert!(app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(node)).unwrap().appearance.effects.is_empty());

        standalone_effect_source(&mut app);
        effect_frame(&mut app);
        assert!(app.effect_dialogs.effect.is_some(), "the old opening's Cancel removed the new opening");
        ok(&mut app);
        assert_eq!(params(&app, node)["size"], 16.0);
        assert_eq!(steps(&app), history + 1);
    }

    #[test]
    fn standalone_effect_ok_cannot_change_the_reloaded_drawing() {
        let mut app = app();
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        let folder = vectorcraft_testkit::TempDir::new("effect-opening-revert");
        let path = folder.join("drawing.vectorcraft");
        let original = rect(&mut app, 10);
        app.run("file.saveAs", json!({"path": path})).unwrap();
        rect(&mut app, 80);
        app.run("select.set", json!({"ids": [original]})).unwrap();
        let source = app.session.active().unwrap();
        let (uid, generation) = (source.uid, source.reverts);
        standalone_effect_source(&mut app);
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let reloaded = app.session.active().unwrap();
        assert_eq!(reloaded.uid, uid);
        assert_ne!(reloaded.reverts, generation);
        app.run("select.set", json!({"ids": [original]})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let history = steps(&app);
        ok(&mut app);
        assert!(app.session.active().unwrap().doc == before, "effect OK reached the reloaded drawing");
        assert_eq!(steps(&app), history);
        standalone_effect_source(&mut app);
        ok(&mut app);
        assert_eq!(params(&app, original)["size"], 16.0, "a fresh opening applies to the restored drawing");
    }

    /// A rectangle with a Roughen (Size 5, Detail 3) as its only effect, selected.
    fn roughened(app: &mut VectorcraftApp) -> u64 {
        let node = rect(app, 10);
        app.run("effect.apply", json!({"ids": [node], "effect": "distort.roughen", "item": null, "params": {"size": 5, "detail": 3}})).unwrap();
        app.run("select.set", json!({"ids": [node]})).unwrap();
        node
    }

    /// What a command from outside the dialog does: removes the first effect of `node` and applies `effect` in its place.
    fn replace_first_effect(app: &mut VectorcraftApp, node: u64, effect: &str, params: Value) {
        app.run("effect.remove", json!({"ids": [node], "index": 0, "item": null})).unwrap();
        app.run("effect.apply", json!({"ids": [node], "effect": effect, "item": null, "params": params})).unwrap();
    }

    /// Whether the open effect dialog refused its OK and asks to be reopened.
    fn asks_to_reopen(app: &VectorcraftApp) -> bool {
        let Some(open) = app.effect_dialogs.effect.as_ref() else { return false };
        let held = app.dialogs().unwrap().with(|h| h.held_state(open.id));
        matches!(held, Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("Reopen this dialog"))
    }

    /// The effect dialog is modal, and the control port still runs commands under it. The dialog of a Roughen, opened
    /// from its Appearance row, does not write into a Zig Zag that took the Roughen's place meanwhile: OK is refused.
    #[test]
    fn ok_leaves_an_effect_of_another_kind_that_replaced_the_dialogs_effect_alone() {
        let mut app = app();
        let node = roughened(&mut app);
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        for (command, params) in [
            ("effect.remove", json!({"ids": [node], "index": 0, "item": null})),
            ("effect.apply", json!({"ids": [node], "effect": "distort.zigZag", "item": null, "params": {"size": 7}})),
        ] {
            let (req, _) = craft::automation::ControlRequest::new("engine.execute", json!({"command": command, "params": params}));
            let craft::automation::Reply::Done(reply) = crate::control::handle(&mut app, &ctx, &req) else { panic!("{command} answers at once") };
            assert_eq!(reply["ok"], true, "{command} runs under the dialog: {reply}");
        }
        let (zig_zag, history) = (effects_of(&app, node, None), steps(&app));
        set(&mut app, "size", json!(20));
        ok(&mut app);
        assert_eq!(effects_of(&app, node, None), zig_zag, "Roughen's dialog changed the Zig Zag that replaced the Roughen");
        assert!(asks_to_reopen(&app), "{}", app.ui.status);
        assert_eq!(steps(&app), history);
    }

    /// The same from the Effect menu (no `index`, the question answered Edit): a Gaussian Blur's dialog does not set the
    /// radius of a Feather that took the blur's place.
    #[test]
    fn ok_from_the_effect_menu_leaves_a_replacement_of_another_kind_alone() {
        let mut app = app();
        let node = rect(&mut app, 10);
        app.run("effect.apply", json!({"ids": [node], "effect": "blur.gaussian", "item": null, "params": {"radius": 4}})).unwrap();
        app.run("select.set", json!({"ids": [node]})).unwrap();
        edit_from_the_menu(&mut app, "blur.gaussian");
        replace_first_effect(&mut app, node, "stylize.feather", json!({"radius": 3}));
        let feather = effects_of(&app, node, None);
        set(&mut app, "radius", json!(12));
        ok(&mut app);
        assert_eq!(effects_of(&app, node, None), feather, "Gaussian Blur's dialog changed the Feather that replaced the blur");
        assert!(asks_to_reopen(&app), "{}", app.ui.status);
    }

    /// Undo while the dialog is open (the control port's `undo`) can put another effect at the dialog's index: the
    /// Roughen was applied after a Zig Zag was removed, and two undos bring the Zig Zag back.
    #[test]
    fn ok_after_undo_leaves_the_effect_undo_brought_back_alone() {
        // With the dialog previewing, Undo cancels the preview first and then takes a step back.
        for previewing in [false, true] {
            let mut app = app();
            let node = rect(&mut app, 10);
            app.run("effect.apply", json!({"ids": [node], "effect": "distort.zigZag", "item": null, "params": {"size": 7}})).unwrap();
            let zig_zag = effects_of(&app, node, None);
            replace_first_effect(&mut app, node, "distort.roughen", json!({"size": 5, "detail": 3}));
            app.run("select.set", json!({"ids": [node]})).unwrap();
            app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
            set(&mut app, "size", json!(20));
            set(&mut app, "preview", json!(previewing));
            effect_frame(&mut app);
            assert_eq!(app.session.in_interaction(), previewing);
            app.run("edit.undo", json!({})).unwrap();
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(effects_of(&app, node, None), zig_zag, "previewing {previewing}: two undos bring the Zig Zag back");
            effect_frame(&mut app);
            ok(&mut app);
            assert_eq!(effects_of(&app, node, None), zig_zag, "previewing {previewing}: Roughen's dialog changed the Zig Zag that Undo brought back");
            assert!(asks_to_reopen(&app), "previewing {previewing}: {}", app.ui.status);
        }
    }

    /// Only what the drawing has at OK counts: a replacement that Undo took back leaves the effect the dialog read, and
    /// OK edits it.
    #[test]
    fn ok_edits_the_effect_after_a_replacement_was_undone() {
        let mut app = app();
        let node = roughened(&mut app);
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        replace_first_effect(&mut app, node, "distort.zigZag", json!({"size": 7}));
        app.run("edit.undo", json!({})).unwrap();
        app.run("edit.undo", json!({})).unwrap();
        set(&mut app, "size", json!(20));
        ok(&mut app);
        assert_eq!(params(&app, node)["size"].as_f64(), Some(20.0), "{}", app.ui.status);
    }

    /// A Roughen replaced by a Roughen with other settings is not the one the dialog shows either: OK does not mix the
    /// row the user changed into settings the dialog never showed.
    #[test]
    fn ok_does_not_mix_the_dialogs_values_into_a_replacement_of_the_same_kind() {
        let mut app = app();
        let node = roughened(&mut app);
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        replace_first_effect(&mut app, node, "distort.roughen", json!({"size": 9, "detail": 12}));
        let replacement = params(&app, node);
        set(&mut app, "size", json!(20));
        ok(&mut app);
        assert_eq!(params(&app, node), replacement, "OK stored a Roughen the dialog never showed");
        assert!(asks_to_reopen(&app), "{}", app.ui.status);
    }

    /// An OK that changes no row sends nothing. Over a replacement it still says so, in place of closing as if the
    /// effect had the values on show.
    #[test]
    fn an_unchanged_ok_does_not_close_quietly_over_a_replacement() {
        let mut app = app();
        let node = roughened(&mut app);
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        replace_first_effect(&mut app, node, "distort.roughen", json!({"size": 9, "detail": 12}));
        ok(&mut app);
        assert!(asks_to_reopen(&app), "OK closed without saying the effect is not the one shown");
    }

    /// While the dialog previews, its own edit of the effect is on show and the effect it read is the confirmed one: OK
    /// is not refused over its own preview. A command run meanwhile runs inside the preview, which OK replaces.
    #[test]
    fn ok_with_preview_on_leaves_a_replacement_of_another_kind_alone() {
        let mut app = app();
        let node = roughened(&mut app);
        let history = steps(&app);
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        set(&mut app, "size", json!(20));
        set(&mut app, "preview", json!(true));
        effect_frame(&mut app);
        assert_eq!(params(&app, node)["size"], 20.0, "the preview shows the dialog's size");
        replace_first_effect(&mut app, node, "distort.zigZag", json!({"size": 7}));
        effect_frame(&mut app);
        ok(&mut app);
        assert!(app.effect_dialogs.effect.is_none(), "OK was refused over the dialog's own preview: {}", app.ui.status);
        let after = effects_of(&app, node, None);
        assert_eq!((after[0].id.as_str(), after[0].params["size"].as_f64(), after.len()), ("distort.roughen", Some(20.0), 1));
        assert_eq!(steps(&app), history + 1);
    }

    /// An effect or an object that is gone refuses OK with the same request to reopen, and a changed selection does not
    /// move the edit: the dialog edits the object it opened on.
    #[test]
    fn what_ok_does_when_the_effect_object_or_selection_is_gone() {
        // The effect removed, in a dialog opened from an Appearance row and in one opened from the Effect menu.
        for from_menu in [false, true] {
            let mut app = app();
            let node = roughened(&mut app);
            if from_menu {
                edit_from_the_menu(&mut app, "distort.roughen");
            } else {
                app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
            }
            app.run("effect.remove", json!({"ids": [node], "index": 0, "item": null})).unwrap();
            set(&mut app, "size", json!(20));
            ok(&mut app);
            assert!(asks_to_reopen(&app), "from the menu {from_menu}: {}", app.ui.status);
            assert!(effects_of(&app, node, None).is_empty());
        }

        // The object deleted.
        let mut app = self::app();
        roughened(&mut app);
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        app.run("edit.clear", json!({})).unwrap();
        let history = steps(&app);
        set(&mut app, "size", json!(20));
        ok(&mut app);
        assert!(asks_to_reopen(&app), "{}", app.ui.status);
        assert_eq!(steps(&app), history);

        // The selection changed to another object that has a Roughen too.
        let mut app = self::app();
        let node = roughened(&mut app);
        let other = rect(&mut app, 80);
        app.run("effect.apply", json!({"ids": [other], "effect": "distort.roughen", "item": null, "params": {"size": 6, "detail": 8}})).unwrap();
        app.run("select.set", json!({"ids": [node]})).unwrap();
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        app.run("select.set", json!({"ids": [other]})).unwrap();
        let untouched = params(&app, other);
        set(&mut app, "size", json!(20));
        ok(&mut app);
        assert_eq!(params(&app, node)["size"].as_f64(), Some(20.0), "the object the dialog opened on is edited");
        assert_eq!(params(&app, other), untouched, "the newly selected object is left alone");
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

    /// The Edit or Add New question is part of the opening: an effect replaced while it is up is not the one the question
    /// was about, and Edit opens no dialog on what took its place. An object deleted meanwhile opens none either.
    #[test]
    fn edit_answered_after_the_effect_was_replaced_opens_no_dialog_on_the_replacement() {
        for delete in [false, true] {
            let mut app = app();
            let node = rect(&mut app, 10);
            app.run("effect.apply", json!({"ids": [node], "effect": "blur.gaussian", "item": null, "params": {"radius": 4}})).unwrap();
            app.run("select.set", json!({"ids": [node]})).unwrap();
            assert_eq!(app.run("effect.dialog", json!({"effect": "blur.gaussian"})).unwrap(), json!({"pending": "effectExists"}));
            if delete {
                app.run("edit.clear", json!({})).unwrap();
            } else {
                replace_first_effect(&mut app, node, "stylize.feather", json!({"radius": 3}));
            }
            let before = app.session.active().unwrap().doc.clone();
            let (ctx, question) = (app.ui_ctx.clone().unwrap(), id(&app));
            app.dialogs().unwrap().with(|h| {
                h.set_json_field(&ctx, question, "choice", json!("proceed")).unwrap();
                assert!(h.confirm_by_id(&ctx, question));
            });
            effect_frame(&mut app);
            assert!(app.effect_dialogs.effect.is_none(), "delete {delete}: Edit opened a dialog on an effect that is gone");
            assert!(app.dialogs().unwrap().with(|h| h.is_empty()), "delete {delete}: a dialog is still open");
            assert!(app.ui.status.contains("Reopen this dialog"), "delete {delete}: {}", app.ui.status);
            assert!(app.session.active().unwrap().doc == before, "delete {delete}: Edit reached what replaced the Gaussian Blur");
        }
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

    /// A dialog opened on an effect that only another dialog's preview shows reads its rows from that preview, which
    /// opening it cancels: the confirmed drawing has a Zig Zag at that place, and OK leaves it alone.
    #[test]
    fn ok_leaves_the_confirmed_effect_alone_after_opening_on_an_effect_of_a_canceled_preview() {
        let mut app = app();
        let node = rect(&mut app, 10);
        app.run("effect.apply", json!({"ids": [node], "effect": "distort.zigZag", "item": null, "params": {"size": 7}})).unwrap();
        app.run("select.set", json!({"ids": [node]})).unwrap();
        let zig_zag = effects_of(&app, node, None);
        // A new Roughen previews after the Zig Zag, and a command inside the preview moves it to the front.
        assert_eq!(app.run("effect.dialog", json!({"effect": "distort.roughen"})).unwrap(), Value::Null);
        set(&mut app, "preview", json!(true));
        effect_frame(&mut app);
        app.run("effect.move", json!({"ids": [node], "from": 1, "to": 0, "fromItem": null})).unwrap();
        assert_eq!(effects_of(&app, node, None)[0].id, "distort.roughen", "the preview shows the Roughen first");
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        assert_eq!(effects_of(&app, node, None), zig_zag, "opening the second dialog cancels the first one's preview");
        set(&mut app, "size", json!(20));
        ok(&mut app);
        assert_eq!(effects_of(&app, node, None), zig_zag, "the dialog of a Roughen that is gone changed the Zig Zag");
        assert!(asks_to_reopen(&app), "{}", app.ui.status);
    }

    /// The place of the first fill in the paint order of `node`.
    fn fill_of(app: &VectorcraftApp, node: u64) -> usize {
        let items = &app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(node)).unwrap().appearance.items;
        items.iter().position(|item| matches!(item, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap()
    }

    /// An edit of a fill's effect finds the equal fill in each other object, and with `itemFallback` the fill at the same
    /// place when there is no equal one. A fill that stops being equal while the dialog is open (its opacity changed)
    /// would send the edit to another fill's Gaussian Blur: OK is refused.
    #[test]
    fn ok_does_not_fall_back_to_another_fill_after_the_matching_fill_changed() {
        let mut app = app();
        let (a, b) = (rect(&mut app, 10), rect(&mut app, 80));
        let fill = fill_of(&app, a);
        app.run("effect.apply", json!({"ids": [a], "effect": "blur.gaussian", "item": fill, "params": {"radius": 4}})).unwrap();
        // The second object has a fill with another blur at that place, and above it a fill equal to the first object's.
        app.run("appearance.duplicateItem", json!({"ids": [b], "index": fill})).unwrap();
        app.run("effect.apply", json!({"ids": [b], "effect": "blur.gaussian", "item": fill, "params": {"radius": 8}})).unwrap();
        app.run("effect.apply", json!({"ids": [b], "effect": "blur.gaussian", "item": fill + 1, "params": {"radius": 4}})).unwrap();
        app.run("select.set", json!({"ids": [b, a]})).unwrap();
        assert_eq!(app.run("effect.dialog", json!({"effect": "blur.gaussian", "item": fill})).unwrap(), json!({"pending": "effectExists"}));
        let (ctx, question) = (app.ui_ctx.clone().unwrap(), id(&app));
        app.dialogs().unwrap().with(|h| assert!(h.confirm_by_id(&ctx, question)));
        effect_frame(&mut app);
        app.run("appearance.setItem", json!({"ids": [b], "index": fill + 1, "opacity": 50})).unwrap();
        let other = effects_of(&app, b, Some(fill));
        set(&mut app, "radius", json!(12));
        ok(&mut app);
        assert_eq!(effects_of(&app, b, Some(fill)), other, "the edit went to the blur of another fill");
        assert!(asks_to_reopen(&app), "{}", app.ui.status);
    }

    /// An edit of an object's own effect does not look at its fills and strokes: a fill added while the dialog is open
    /// leaves the Roughen as the dialog read it, and OK edits it.
    #[test]
    fn ok_edits_an_objects_effect_after_a_fill_was_added_to_the_object() {
        let mut app = app();
        let node = roughened(&mut app);
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        app.run("appearance.addFill", json!({"ids": [node]})).unwrap();
        set(&mut app, "size", json!(20));
        ok(&mut app);
        assert_eq!(params(&app, node)["size"].as_f64(), Some(20.0), "{}", app.ui.status);
    }

    /// Preview turned on after the effect was replaced previews nothing: the canvas does not show the dialog's value on
    /// the effect OK will refuse to edit.
    #[test]
    fn preview_turned_on_after_a_replacement_shows_nothing_on_the_replacement() {
        let mut app = app();
        let node = roughened(&mut app);
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        set(&mut app, "preview", json!(false));
        effect_frame(&mut app);
        replace_first_effect(&mut app, node, "distort.zigZag", json!({"size": 7}));
        let zig_zag = effects_of(&app, node, None);
        set(&mut app, "size", json!(20));
        set(&mut app, "preview", json!(true));
        effect_frame(&mut app);
        assert_eq!(effects_of(&app, node, None), zig_zag, "the preview shows the Roughen's size on the Zig Zag");
        assert!(!app.session.in_interaction());
    }

    /// The 3D dialog sends every one of its rows, so it would overwrite an Extrude that replaced the one it shows: its
    /// OK is refused as the effect dialog's is, and the dialog stays open.
    #[test]
    fn ok_of_the_3d_dialog_leaves_a_3d_effect_that_replaced_its_effect_alone() {
        use craft::ui::dialog::StackDialog as _;

        let extrude = vectorcraft_effects::EXTRUDE;
        let mut app = app();
        let node = rect(&mut app, 10);
        app.run("effect.apply", json!({"ids": [node], "effect": extrude, "item": null, "params": {"rotationX": 12}})).unwrap();
        app.run("select.set", json!({"ids": [node]})).unwrap();
        app.run("effect.dialog", json!({"effect": extrude, "index": 0, "item": null})).unwrap();
        replace_first_effect(&mut app, node, extrude, json!({"rotationX": 40, "rotationY": 30}));
        let (replacement, history) = (effects_of(&app, node, None), steps(&app));
        let ctx = app.ui_ctx.clone().unwrap();
        let turned = super::super::three_d::with_fields(&mut app, |d| (d.id(), d.set_json_field(&ctx, "rotationX", json!(25))));
        let (dialog, Ok(())) = turned.expect("the 3D dialog is open") else { panic!("the 3D dialog refused the angle") };
        // A frame before OK, where the dialog would preview its angle, shows nothing on the replacement.
        effect_frame(&mut app);
        assert_eq!(effects_of(&app, node, None), replacement, "the 3D dialog previews its angle on the Extrude that replaced its own");
        assert!(!app.session.in_interaction(), "the 3D dialog holds a preview on the replacement");
        // The 3D dialog holds its OK until the next frame, which runs it.
        app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, dialog));
        effect_frame(&mut app);
        assert_eq!(effects_of(&app, node, None), replacement, "the 3D dialog overwrote the Extrude that replaced its own");
        assert_eq!(steps(&app), history);
        let held = app.dialogs().unwrap().with(|h| h.held_state(dialog));
        assert!(matches!(&held, Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("Reopen this dialog")), "{held:?}");
    }

    /// The control port's confirm of an edit whose effect was replaced fails with the request to reopen, also after a
    /// frame has run on the changed effects and with no field changed.
    #[test]
    fn a_control_confirm_after_the_effect_was_replaced_replies_the_request_to_reopen() {
        let extrude = vectorcraft_effects::EXTRUDE;
        for (effect, was, replacement) in [
            ("distort.roughen", json!({"size": 5}), json!({"size": 9})),
            (extrude, json!({"rotationX": 12}), json!({"rotationX": 40, "rotationY": 30})),
        ] {
            for frames in [0, 1] {
                let mut app = app();
                let node = rect(&mut app, 10);
                app.run("effect.apply", json!({"ids": [node], "effect": effect, "item": null, "params": was})).unwrap();
                app.run("select.set", json!({"ids": [node]})).unwrap();
                app.run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
                replace_first_effect(&mut app, node, effect, replacement.clone());
                let (replaced, history) = (effects_of(&app, node, None), steps(&app));
                for _ in 0..frames {
                    effect_frame(&mut app);
                }
                let r = crate::testing::control_reply(&mut app, "ui.dialog.confirm", json!({}));
                let at = format!("{effect} after {frames} frames");
                assert!(r["ok"] == false && r["error"].as_str().is_some_and(|e| e.contains("Reopen this dialog")), "{at}: {r}");
                assert_eq!(effects_of(&app, node, None), replaced, "{at}");
                assert_eq!(steps(&app), history, "{at}");
                assert!(!app.dialogs().unwrap().with(|h| h.is_empty()), "{at}: the dialog closed");
            }
        }
    }

    /// A replacement that was undone before OK refuses nothing, also when a frame ran on the replacement and the
    /// confirm comes before the next frame, alone or as a set's `action`. Preview is off: with it on, the replacement
    /// would run inside the preview and undo would change the confirmed drawing.
    #[test]
    fn a_control_confirm_of_the_3d_dialog_after_a_replacement_was_undone_is_taken() {
        use craft::ui::dialog::StackDialog as _;

        let extrude = vectorcraft_effects::EXTRUDE;
        for (method, params) in [("ui.dialog.confirm", json!({})), ("ui.dialog.set", json!({"action": "confirm"}))] {
            let mut app = app();
            let node = rect(&mut app, 10);
            app.run("effect.apply", json!({"ids": [node], "effect": extrude, "item": null, "params": {"rotationX": 12}})).unwrap();
            app.run("select.set", json!({"ids": [node]})).unwrap();
            app.run("effect.dialog", json!({"effect": extrude, "index": 0, "item": null})).unwrap();
            let ctx = app.ui_ctx.clone().unwrap();
            super::super::three_d::with_fields(&mut app, |d| d.set_json_field(&ctx, "preview", json!(false))).unwrap().unwrap();
            effect_frame(&mut app);
            replace_first_effect(&mut app, node, extrude, json!({"rotationX": 40, "rotationY": 30}));
            effect_frame(&mut app);
            app.run("edit.undo", json!({})).unwrap();
            app.run("edit.undo", json!({})).unwrap();
            let r = crate::testing::control_reply(&mut app, method, params);
            assert_eq!(r["ok"], true, "{method}: {r}");
        }
    }
}
