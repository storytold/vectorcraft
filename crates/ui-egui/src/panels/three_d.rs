//! Window › 3D and Materials: edits the selection's 3D effect in place. The object types (Plane,
//! Extrude, Revolve, Inflate) apply a 3D effect to a selection without one (`effect.apply`) or
//! change the applied one (`effect.setParams` with `threeDType`). Below them are the 3D effect
//! dialogs' own Object, Rotation and Lighting rows ([`crate::dialogs::revolve::params`]) and the
//! panel's Materials page ([`materials`]); each change runs `effect.setParams` as one undo step,
//! and a drag previews and commits once, when the gesture ends. While the Materials page is open,
//! the artboard shows a handle on each mapped graphic ([`handles`]), which drags it over its face.
//! A press of a color swatch opens the Color Picker, whose OK sets that color ([`answer_color`]).
//! At the bottom, Export 3D Object adds the selected objects that have a 3D effect to Asset Export
//! as 3D assets (`assets.add3D`) and shows that panel with their assets selected.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};

use craft::behavior::EditEvents;
use craft::behavior::{CancelReason, EditEvent, GestureId, keyed};
use craft::theme::Srgba;
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowCollection as _, ShowContainer as _, Trigger, clicked};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::Row;
use craft::ui::menu::Menu;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamRows};
use craft::ui::runtime::requests::ColorRequest;
use craft::ui::tabs::{Tab, TabKind, TabStrip};
use egui::Ui;
use serde_json::{Map, Value, json};
use vectorcraft_doc::{Effect, MaterialPreset, Node, NodeId};
use vectorcraft_effects::{
    BEVEL_NAME, BEVEL_PROFILE, CLASSIC_EXTRUDE, CLASSIC_REVOLVE, EXTRUDE, INFLATE, THREE_D_TYPES, default_params, exports_three_d, is_three_d,
    merged_params,
};
use vectorcraft_engine::action_art::changes_document;

use super::{Live, live_run};
use crate::VectorcraftApp;
use crate::dialogs::form;
use crate::dialogs::revolve::{self, Place};
use crate::dialogs::three_d as host;
use crate::dialogs::three_d_classic::{SHADING_CUSTOM, parse_shading_color};
use crate::dialogs::three_d_materials as materials;
use crate::tab_picks::picked_tab;

pub(crate) mod handles;
pub(crate) use handles::FrameKey;
mod material_library;
#[cfg(not(target_arch = "wasm32"))]
mod material_source;
pub(crate) mod raster;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn poll_material_source(app: &mut VectorcraftApp) {
    material_source::poll(app);
}

/// The panel's id (`window.panel`).
pub const ID: &str = "threeD";

/// The name of the undo step a change makes, as the effect dialogs' commits name it.
const LABEL: &str = "Effect Options";

/// The field that holds the page the panel shows.
const PAGE: &str = "__page";
/// The field that holds the selected light.
const LIGHT: &str = "__light";
/// The field that holds Bevel Shape's Edit Bevels… request.
const EDIT_BEVELS: &str = "__editBevels";
/// The setting that holds the single light's color.
const LIGHT_COLOR: &str = "lightColor";
/// The preference Trace Strokes as Single Lines sets, beside Expand as Wireframes.
const SINGLE_LINES: &str = "wireframesTraceStrokesAsLines";

/// One converted 3D effect: (document uid, object id, appearance item, effect index).
type RememberedSlot = (u64, u64, Option<usize>, usize);

/// Remembered per-type settings for one 3D effect slot, tagged with the document's revert
/// generation so closing, reverting, removing, or moving the effect invalidates it while Undo and
/// Redo of type switches keep it.
struct RememberedEntry {
    reverts: u64,
    by_type: HashMap<String, Map<String, Value>>,
}

/// The panel's view state and the edit in progress, kept on the app between passes.
#[derive(Default)]
pub(crate) struct Model {
    /// The page the rows show (`rotation`, `materials`, `lighting`); empty until one is picked.
    pub(crate) page: String,
    library: material_library::Model,
    /// The selected light of the Lighting page.
    light: usize,
    /// What the gesture in progress goes to, taken when it began.
    plan: Option<Plan>,
    /// The gesture whose preview is open.
    gesture: Option<GestureId>,
    /// The settings changed during the gesture, sent again with each preview.
    pending: Map<String, Value>,
    /// The graphics frame the handles last built, with what it was built for.
    frames: Option<(FrameKey, Arc<Option<vectorcraft_effects::GraphicFrame>>)>,
    /// The mapped graphic the Materials page edits.
    graphic: usize,
    /// The graphic selected among the Materials page's thumbnails, with the document (its uid and
    /// revert generation) it belongs to.
    picked: Option<((u64, u64), String)>,
    /// Whether a graphic handle on the canvas is being dragged: the handles end that drag when
    /// they go away, and leave a drag of one of the panel's controls running.
    grabbing: bool,
    /// The settings as they were when the gesture began.
    before: Value,
    /// [`crate::state::UiState::status_sets`] when the gesture began: a live warning shown after it is the gesture's own.
    began_sets: u64,
    /// Each 3D type's last settings for each converted object, keyed by [`RememberedSlot`]
    /// and then by type (`plane`, `extrude`, …): switching types drops the settings the new
    /// type doesn't take, so switching back seeds them again (#14013). Entries are invalidated
    /// whenever the document closes or reverts, or the 3D effect at the slot is removed or
    /// moved ([`prune_remembered`]).
    remembered: HashMap<RememberedSlot, RememberedEntry>,
    /// How much of the session's journal [`forget_replaced`] has read, and the journal's
    /// [`vectorcraft_engine::Journal::rewrites`] then.
    journal_read: (usize, u64),
}

/// Whether a drag of one of the panel's controls is previewing a change: the canvas then draws
/// rendered 3D effects at Low quality ([`vectorcraft_render::RenderOptions::three_d_draft`]). The
/// drag's release, a cancel and a return to the starting value end it. A drag of a graphic's
/// handle on the canvas draws at the quality each effect holds.
pub(crate) fn drafting(app: &VectorcraftApp) -> bool {
    !app.three_d.pending.is_empty()
        && !app.three_d.grabbing
        && app.session.active().is_some_and(|st| st.interaction.as_ref().is_some_and(|it| !Arc::ptr_eq(&st.doc, &it.doc)))
}

/// The selection's 3D effect: the appearance item whose effects hold it (`None`: the object's
/// own effects), its index there, and its id and parameters.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Target {
    pub item: Option<usize>,
    pub index: usize,
    pub effect: String,
    pub params: Value,
}

/// The Appearance subjects, in selection order, each once. A compound's stack stands for its members.
/// The Layers target circle keeps the targeted member's own stack.
fn subjects(app: &VectorcraftApp) -> impl Iterator<Item = &Node> {
    let mut seen = HashSet::new();
    let selected = app.session.active().map_or(&[][..], |st| st.selection.objects.as_slice());
    selected.iter().filter_map(move |id| app.session.appearance_subject(*id)).filter(move |n| seen.insert(n.id))
}

/// The ids of the [`subjects`].
fn subject_ids(app: &VectorcraftApp) -> Vec<u64> {
    subjects(app).map(|n| n.id.0).collect()
}

/// The 3D effect of the first selected object ([`subjects`]): its own effects first, then its fills' and
/// strokes'. `None` without a selection or without a 3D effect.
pub(crate) fn target(app: &VectorcraftApp) -> Option<Target> {
    find(subjects(app).next()?)
}

fn find(n: &Node) -> Option<Target> {
    let in_list = |fx: &[Effect], item: Option<usize>| {
        fx.iter().position(|e| is_three_d(&e.id)).map(|index| Target { item, index, effect: fx[index].id.clone(), params: fx[index].params.clone() })
    };
    in_list(&n.appearance.effects, None).or_else(|| n.appearance.items.iter().enumerate().find_map(|(k, item)| in_list(item.effects(), Some(k))))
}

/// The panel's object type of effect `id` (`plane`, `extrude`, `revolve` or `inflate`).
pub(crate) fn type_of(id: &str) -> Option<&'static str> {
    THREE_D_TYPES.iter().find(|(_, effect)| *effect == id).map(|(kind, _)| *kind)
}

/// The object type of every selected object's 3D effect; `None` when the types differ or an object has no 3D effect of
/// one of the four types.
fn shared_type(app: &VectorcraftApp) -> Option<&'static str> {
    let mut types = subjects(app).map(|n| find(n).and_then(|t| type_of(&t.effect)));
    let first = types.next()??;
    types.all(|kind| kind == Some(first)).then_some(first)
}

/// Picks object type `kind` for each selected object ([`subjects`]): changes its 3D effect into that type, or
/// applies that type's effect to it when it has none, all as one undo step. An object whose 3D
/// effect already has that type is left as it is (`effect.setParams` records nothing for it).
pub(crate) fn set_type(app: &mut VectorcraftApp, kind: &str) -> Result<(), String> {
    let Some(&(_, effect)) = THREE_D_TYPES.iter().find(|(k, _)| *k == kind) else {
        let key = "threeDType";
        return Err(format!("`{key}` must be one of {}", THREE_D_TYPES.map(|(k, _)| k).join(", ")));
    };
    prune_remembered(app);
    // Only the settings the new type takes seed the switch, and only those the outgoing type
    // could not keep: the conversion carries the settings both types take (rotation, lights,
    // graphics, …), so seeding them would bring back older values (#14013). A custom bevel's
    // name and points go with `bevel`, as `effect.setParams` checks them.
    let takes = default_params(effect).and_then(|v| v.as_object().cloned()).unwrap_or_default();
    let takes_bevel = takes.contains_key("bevel");
    // The active document and each selected object's 3D effect, with its object id.
    let (uid, reverts) = app.session.active().map_or((0, 0), |st| (st.uid, st.reverts));
    let found: Vec<(u64, Option<Target>)> = subjects(app).map(|n| (n.id.0, find(n))).collect();
    // What each converted object leaves behind, and the seed each one takes: stored only once
    // the switch succeeds, so a refused switch leaves the cache as it was.
    let mut outgoing: Vec<(RememberedSlot, String, Map<String, Value>)> = Vec::new();
    let mut seeds: HashMap<RememberedSlot, Map<String, Value>> = HashMap::new();
    for (id, t) in &found {
        let Some(t) = t else { continue };
        let Some(from) = type_of(&t.effect) else { continue };
        if from == kind {
            continue;
        }
        let slot = (uid, *id, t.item, t.index);
        if let Some(merged) = merged_params(&t.effect, &t.params).as_object().cloned() {
            outgoing.push((slot, from.into(), merged));
        }
        let source_takes = default_params(&t.effect).and_then(|v| v.as_object().cloned()).unwrap_or_default();
        let source_bevel = source_takes.contains_key("bevel");
        let seed: Map<String, Value> = app
            .three_d
            .remembered
            .get(&slot)
            .and_then(|entry| entry.by_type.get(kind))
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|(k, _)| {
                if k == "lights" || k == LIGHT_COLOR {
                    return false;
                }
                if k == BEVEL_NAME || k == BEVEL_PROFILE {
                    return takes_bevel && !source_bevel;
                }
                takes.contains_key(k.as_str()) && !source_takes.contains_key(k.as_str())
            })
            .collect();
        if !seed.is_empty() {
            seeds.insert(slot, seed);
        }
    }
    let steps: Vec<(&str, Value)> = found
        .iter()
        .map(|(id, t)| match t {
            Some(t) if type_of(&t.effect).is_some_and(|from| from != kind) => {
                let mut step = json!({"ids": [id], "index": t.index, "item": t.item, "threeDType": kind});
                if let Some(seed) = seeds.get(&(uid, *id, t.item, t.index)) {
                    step["params"] = Value::Object(seed.clone());
                }
                ("effect.setParams", step)
            }
            Some(t) => ("effect.setParams", json!({"ids": [id], "index": t.index, "item": t.item, "threeDType": kind})),
            None => ("effect.apply", json!({"ids": [id], "effect": effect, "item": null})),
        })
        .collect();
    let result = match steps.as_slice() {
        // Without a selection, `effect.apply` says why nothing changed.
        [] => app.run("effect.apply", json!({"effect": effect, "item": null})).map(|_| ()),
        [(id, p)] => app.run(id, p.clone()).map(|_| ()),
        _ => {
            app.run("edit.undoGroup.begin", json!({"label": LABEL}))?;
            for (id, p) in &steps {
                if let Err(e) = app.run(id, p.clone()) {
                    app.run("edit.undoGroup.end", json!({"cancel": true})).ok();
                    return Err(e);
                }
            }
            app.run("edit.undoGroup.end", json!({})).map(|_| ())
        }
    };
    if result.is_ok() {
        for (slot, from, merged) in outgoing {
            let entry = app.three_d.remembered.entry(slot).or_insert_with(|| RememberedEntry { reverts, by_type: HashMap::new() });
            entry.reverts = reverts;
            entry.by_type.insert(from, merged);
        }
    }
    prune_remembered(app);
    result
}

/// The 3D object type at `(id, item, index)` in `doc`, or `None` when the object, item, or 3D
/// effect is no longer there.
fn slot_effect_type(doc: &vectorcraft_doc::Document, id: u64, item: Option<usize>, index: usize) -> Option<&'static str> {
    let n = doc.node(NodeId(id))?;
    let fx = match item {
        None => n.appearance.effects.get(index)?,
        Some(k) => n.appearance.items.get(k)?.effects().get(index)?,
    };
    type_of(&fx.id)
}

/// Whether `command` with `p` can leave another effect than before at `index` of the list of `item`
/// (`None`: the object's own effects) of an object it edits.
fn replaces_effect(command: &str, p: &Value, item: Option<usize>, index: usize) -> bool {
    let lowest = |keys: [&str; 2]| {
        let positions = keys.iter().filter_map(|key| p.get(*key)).flat_map(|at| at.as_array().map_or(std::slice::from_ref(at), Vec::as_slice));
        positions.filter_map(Value::as_u64).min().unwrap_or(0)
    };
    // Aligned rows are those of the first target: another target can hold the effect elsewhere.
    let aligned = p["aligned"] == true;
    let in_list = aligned || p.get("item").is_none_or(|row| row.as_u64() == item.map(|item| item as u64));
    let from = |first: u64| aligned || index as u64 >= first;
    match command {
        "effect.remove" => in_list && from(lowest(["index", "indices"])),
        // The copy lands after the effect.
        "effect.duplicate" => in_list && from(lowest(["index", "indices"]) + 1),
        "effect.move" => from(lowest(["from", "to"])),
        "appearance.removeItem" | "appearance.moveItem" | "appearance.duplicateItem" => item.is_some(),
        "graphicStyle.apply" => p["add"] != true,
        "appearance.copyFrom" => p["append"] != true && p["defaultsOnly"] != true,
        "appearance.clear" | "appearance.reduceToBasic" | "appearance.transfer" | "effect.expandAppearance" | "graphicStyle.redefine" => true,
        _ => false,
    }
}

/// Whether `command` with `p` edits object `id` of `doc`. `selected` holds the objects it edits when it
/// names none; `None` when they are unknown, and any object can be one of them.
fn edits_object(doc: &vectorcraft_doc::Document, command: &str, p: &Value, id: u64, selected: Option<&[NodeId]>) -> bool {
    let keys: &[&str] = match command {
        "appearance.transfer" => &["source", "target"],
        // Reversed, the copy goes onto the object it names as its source.
        "appearance.copyFrom" if p["reverse"] == true => &["source"],
        _ => &["id", "ids"],
    };
    let mut named: Vec<u64> = keys
        .iter()
        .filter_map(|key| p.get(*key))
        .flat_map(|ids| ids.as_array().map_or(std::slice::from_ref(ids), Vec::as_slice))
        .filter_map(Value::as_u64)
        .collect();
    if command == "appearance.copyFrom" {
        // The copy goes onto the compound that a named member is in. A member deleted since then can have
        // been in any of them.
        for named_id in named.clone() {
            match doc.node(NodeId(named_id)) {
                Some(n) => named.push(doc.appearance_owner(n).id.0),
                None if named_id < doc.peek_next_id() => return true,
                None => {}
            }
        }
    }
    let names_none = keys.iter().all(|key| p.get(*key).is_none_or(Value::is_null));
    if command == "graphicStyle.redefine" {
        // The objects linked to the style follow it, and the one that gives the look keeps its own.
        let from_selection = names_none && p.get("from").is_none();
        let gives_look = named.contains(&id) || (from_selection && selected.is_some_and(|ids| ids.contains(&NodeId(id))));
        return !gives_look && doc.node(NodeId(id)).is_some_and(|n| n.extras().graphic_style.is_some());
    }
    if p["target"] == "contents" || (names_none && selected.is_none()) {
        return true;
    }
    let edited = |id: NodeId| if names_none { selected.is_some_and(|ids| ids.contains(&id)) } else { named.contains(&id.0) };
    // A copied appearance goes onto the objects inside a group.
    let inside = || doc.ancestry(NodeId(id)).is_some_and(|up| up.into_iter().any(edited));
    edited(NodeId(id)) || (command == "appearance.copyFrom" && inside())
}

/// Whether a journaled command, or a step of a journaled batch, can make another document the active one.
fn switches_document((command, p): &(String, Value)) -> bool {
    let mut steps = p["commands"].as_array().into_iter().flatten().filter_map(|step| step["command"].as_str());
    changes_document(command) || steps.any(changes_document)
}

/// Drops the remembered settings of 3D effects that a command journaled since the last call can have
/// replaced: the slot can hold a 3D effect again, as after a batch that removes one and applies another.
fn forget_replaced(app: &mut VectorcraftApp) {
    let journal = &app.session.journal;
    let (read, rewrites) = std::mem::replace(&mut app.three_d.journal_read, (journal.len(), journal.rewrites()));
    if app.three_d.remembered.is_empty() {
        return;
    }
    // Entries that were taken out renumber the ones after them, so entries below `read` can be unread.
    let entries = journal.since(read.min(journal.changed_since(rewrites)));
    let selected: Vec<NodeId> = subjects(app).map(|n| n.id).collect();
    // The commands of a script are read together: an earlier one can have acted on another selection.
    let selected = (entries.len() == 1).then_some(selected.as_slice());
    // The commands acted on the active document, unless one of them can have made another one active.
    let here = app.session.active().map(|st| st.uid).filter(|_| !entries.iter().any(switches_document));
    let docs = app.session.documents();
    let eyedropper = &app.session.prefs.eyedropper;
    let remembered = &mut app.three_d.remembered;
    let mut forget = |command: &str, p: &Value, selected: Option<&[NodeId]>| {
        if command == "appearance.copyFrom" && !eyedropper.copies_effects(p) {
            return;
        }
        remembered.retain(|&(uid, id, item, index), _| {
            let doc = docs.iter().find(|st| st.uid == uid && here.is_none_or(|here| here == uid)).map(|st| &st.doc);
            doc.is_none_or(|doc| !(replaces_effect(command, p, item, index) && edits_object(doc, command, p, id, selected)))
        });
    };
    for (id, params) in entries {
        // A discarded preview left the effects as they were.
        if !vectorcraft_engine::Session::action_records(id, params) {
            continue;
        }
        if id != "command.batch" {
            forget(id, params, selected);
            continue;
        }
        // An earlier step of a batch can have selected other objects.
        for step in params["commands"].as_array().into_iter().flatten() {
            if let Some(command) = step["command"].as_str() {
                forget(command, &step["params"], None);
            }
        }
    }
}

/// Drops remembered 3D settings whose document closed or reverted, whose effect was replaced
/// ([`forget_replaced`]), or whose slot no longer holds a 3D effect (removed or shifted to another
/// slot). Undo/Redo of type switches keeps the entry because a 3D effect remains at the slot.
fn prune_remembered(app: &mut VectorcraftApp) {
    forget_replaced(app);
    if app.three_d.remembered.is_empty() {
        return;
    }
    let docs = app.session.documents();
    app.three_d.remembered.retain(|&(uid, id, item, index), entry| {
        docs.iter().find(|d| d.uid == uid).is_some_and(|st| st.reverts == entry.reverts && slot_effect_type(&st.doc, id, item, index).is_some())
    });
}

/// Commits the gesture in progress, when the panel has one.
fn finish(app: &mut VectorcraftApp) {
    let m = &mut app.three_d;
    let previewed = !m.pending.is_empty();
    m.pending.clear();
    m.plan = None;
    m.gesture = None;
    m.before = Value::Null;
    if previewed {
        app.session.commit_interaction().ok();
        app.sync_views();
    }
}

/// Commits the gesture in progress when its control went away while it ran
/// (`FrameOutput::removed_gestures`), as a `Cancel` with [`CancelReason::Removed`] does: the panel
/// closed or showed another page during a drag.
pub(crate) fn end_removed(app: &mut VectorcraftApp, removed: &[GestureId]) {
    if app.three_d.gesture.is_some_and(|id| removed.contains(&id)) {
        finish(app);
    }
}

/// Rolls back what the gesture in progress previewed.
fn rollback(app: &mut VectorcraftApp) {
    let m = &mut app.three_d;
    let previewed = !m.pending.is_empty();
    m.pending.clear();
    m.plan = None;
    m.gesture = None;
    m.before = Value::Null;
    if previewed {
        app.session.cancel_interaction().ok();
        restored(app);
    }
}

/// After a preview was rolled back: clears the warning the gesture's preview put in the status bar
/// while the status line still holds it, shows the restored selection's own rendered warning, and
/// redraws. A warning shown before the gesture began is kept.
fn restored(app: &mut VectorcraftApp) {
    if let Some((cmd, sets, text)) = app.ui.live_warning.take() {
        if sets <= app.three_d.began_sets {
            app.ui.live_warning = Some((cmd, sets, text));
        } else if app.ui.status_sets == sets && app.ui.status == text {
            app.ui.status.clear();
            show_rendered_warning(app);
        }
    }
    app.sync_views();
}

/// The subject ids at the start of a gesture and the 3D effects it edits.
/// Each effect records whether its lights match the first effect's lights for light list edits.
#[derive(Clone, Debug)]
struct Plan {
    selection: Vec<u64>,
    targets: Vec<(u64, Target, bool)>,
}

fn plan(app: &VectorcraftApp) -> Plan {
    plan_of(app, &subject_ids(app))
}

/// Plans an edit of `ids` and records the current subject ids. Skips missing objects.
fn plan_of(app: &VectorcraftApp, ids: &[u64]) -> Plan {
    let Some(st) = app.session.active() else { return Plan { selection: vec![], targets: vec![] } };
    let selection = subject_ids(app);
    let found: Vec<(u64, Target)> = ids.iter().filter_map(|id| Some((*id, find(st.doc.node(NodeId(*id))?)?))).collect();
    let lights = |t: &Target| vectorcraft_effects::merged_params(&t.effect, &t.params).get("lights").cloned();
    let first = found.first().map(|(_, t)| lights(t));
    let targets = found
        .into_iter()
        .map(|(id, t)| {
            let same = first.as_ref() == Some(&lights(&t));
            (id, t, same)
        })
        .collect();
    Plan { selection, targets }
}

/// Commits the settings `changed` to the 3D effects of the objects `ids` as one undo step.
/// An active edit is left in progress and returns an error; ids no longer in the document are left out.
pub(crate) fn send_to(app: &mut VectorcraftApp, changed: Map<String, Value>, ids: &[u64]) -> Result<(), String> {
    if app.session.in_interaction() {
        return Err(tl!("Finish the active edit first.").to_owned());
    }
    let steps = settings_steps(&plan_of(app, ids), &changed);
    run_steps(app, &steps)
}

/// Runs the `effect.setParams` commands `steps` as one undo step; nothing without any.
fn run_steps(app: &mut VectorcraftApp, steps: &[Value]) -> Result<(), String> {
    match steps {
        [] => Ok(()),
        [step] => app.run("effect.setParams", step["params"].clone()).map(|_| ()),
        _ => app.run("command.batch", json!({"label": LABEL, "commands": steps})).map(|_| ()),
    }
}

/// Sends the settings `changed` to the 3D effect of each selected object (only the settings its
/// effect takes; objects without a 3D effect are left as they are): previews them while the
/// gesture runs (`Live::Dragging`) and commits them as one undo step when it ends. Settings
/// changed earlier in the same gesture are sent again with them, to the objects the gesture
/// started with, since each preview starts again from the document as it was before the gesture.
/// When the subjects change, commits the preview before starting a new gesture.
pub(crate) fn send(app: &mut VectorcraftApp, changed: Map<String, Value>, phase: Live) {
    let dragging = matches!(phase, Live::Dragging);
    if changed.is_empty() {
        // A gesture that ended without a change in its last pass is committed now.
        if !dragging {
            finish(app);
        }
        return;
    }
    if selection_moved(app) {
        finish(app);
    }
    let held = app.three_d.plan.take().unwrap_or_else(|| plan(app));
    let mut pending = std::mem::take(&mut app.three_d.pending);
    pending.extend(changed);
    let steps = settings_steps(&held, &pending);
    match steps.as_slice() {
        [] => {}
        [step] => live_run(app, LABEL, "effect.setParams", step["params"].clone(), phase),
        _ => live_run(app, LABEL, "command.batch", json!({"label": LABEL, "commands": steps}), phase),
    }
    if dragging {
        app.three_d.pending = pending;
        app.three_d.plan = Some(held);
    }
}

/// A color row of the panel that a Color Picker answers, as it was when the picker opened.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ColorRow {
    /// The setting `key` of the selected objects' 3D effects; for the light's color, of those with a single light.
    Setting { targets: Vec<(u64, Target)>, key: String },
    /// Light `index` of the light lists of the selected objects' 3D effects that [`share_light_color`] with the first.
    Light { targets: Vec<(u64, Target)>, index: usize },
    /// The base color of a document material.
    Material(Box<MaterialPreset>),
}

impl ColorRow {
    /// Reports an active edit, a change to the opening 3D effect target or material surface, or a light that cannot take a color.
    pub(crate) fn problem(&self, app: &VectorcraftApp) -> Option<&'static str> {
        if app.session.in_interaction() {
            return Some(tl!("Finish the active edit first."));
        }
        let doc = app.session.active().map(|st| &st.doc)?;
        let targets = match self {
            Self::Setting { targets, .. } | Self::Light { targets, .. } => targets,
            Self::Material(opened) => {
                let kept = doc.material(&opened.name).is_some_and(|preset| preset.surface == opened.surface);
                return (!kept).then_some(tl!("The material changed while the Color Picker was open. Open it again to continue."));
            }
        };
        let kept = targets.iter().all(|(id, opened)| doc.node(NodeId(*id)).and_then(find).is_some_and(|now| now == *opened));
        if !kept {
            return Some(tl!("The 3D effect changed while the Color Picker was open. Open it again to continue."));
        }
        if let Self::Light { index, .. } = self
            && targets.iter().any(|(_, target)| light_list(&target.params).get(*index).and_then(Value::as_object).is_none())
        {
            return Some(tl!("This light can't take a color."));
        }
        None
    }
}

/// The explicit lights in `params`. Returns an empty slice when the editor uses the single light, including for oversized lists.
fn light_list(params: &Value) -> &[Value] {
    params.get("lights").and_then(Value::as_array).filter(|list| list.len() <= vectorcraft_three_d::MAX_LIGHTS).map_or(&[], Vec::as_slice)
}

/// Whether a color picked for light `index` of the 3D effect `first` also goes to `other`.
/// Both effects must take a light color and have either a single light or lists that differ only in color.
/// A setting a light leaves out counts as its default. A color of another light that is not `#rrggbb` counts as a
/// difference, since `effect.setParams` refuses a list with one.
fn share_light_color(first: &Target, other: &Target, index: usize) -> bool {
    if vectorcraft_effects::default_params(&first.effect).is_none_or(|defaults| defaults.get(LIGHT_COLOR).is_none()) {
        return false;
    }
    let Some(defaults) = vectorcraft_effects::default_params(&other.effect).filter(|defaults| defaults.get(LIGHT_COLOR).is_some()) else {
        return false;
    };
    let colorless = |t: &Target| -> Vec<Value> {
        let mut lights = light_list(&t.params).to_vec();
        for (i, light) in lights.iter_mut().enumerate() {
            let Some(light) = light.as_object_mut() else { continue };
            if i == index || light.get("color").and_then(Value::as_str).and_then(revolve::parse_rgb_hex).is_some() {
                light.remove("color");
            }
            for (key, field) in revolve::LIGHT_KEYS {
                if key != "color"
                    && !light.contains_key(key)
                    && let Some(default) = defaults.get(field)
                {
                    light.insert(key.into(), default.clone());
                }
            }
            // 20 and 20.0 are the same setting.
            for value in light.values_mut() {
                if let Some(number) = value.as_f64() {
                    *value = json!(number);
                }
            }
        }
        lights
    };
    colorless(first) == colorless(other)
}

/// The color that light `index` of `t` is drawn in: white when it has none of its own or one that can't be read.
fn light_color(t: &Target, index: usize) -> Srgba {
    let lights = light_list(&t.params);
    let stored = if lights.is_empty() {
        vectorcraft_effects::merged_params(&t.effect, &t.params).get(LIGHT_COLOR).cloned()
    } else {
        lights.get(index).and_then(|light| light.get("color")).cloned()
    };
    stored.as_ref().and_then(Value::as_str).and_then(revolve::parse_rgb_hex).unwrap_or(Srgba::rgb(1.0, 1.0, 1.0))
}

/// Opens the Color Picker on the first selected 3D effect's color for this row.
/// OK gives every target the color shown in the picker, even when confirmed without a color edit.
fn pick_color(app: &mut VectorcraftApp, mut request: ColorRequest) {
    // The settings as the pass's own edits left them.
    finish(app);
    let mut targets: Vec<(u64, Target)> = subjects(app).filter_map(|n| Some((n.id.0, find(n)?))).collect();
    let Some(first) = targets.first().map(|(_, t)| t.clone()) else { return };
    let row = if let Some(index) = revolve::LIGHT_PICKS.iter().position(|key| request.key == *key) {
        request.title = Some(tl!("Color").into());
        request.key = LIGHT_COLOR.into();
        request.color = Some(light_color(&first, index));
        targets.retain(|(_, t)| share_light_color(&first, t, index));
        if light_list(&first.params).is_empty() {
            ColorRow::Setting { targets, key: request.key.clone() }
        } else {
            ColorRow::Light { targets, index }
        }
    } else {
        let settings = vectorcraft_effects::merged_params(&first.effect, &first.params);
        let stored = settings.get(&request.key).and_then(Value::as_str);
        request.color = if request.key == SHADING_CUSTOM {
            targets.retain(|(_, t)| vectorcraft_effects::default_params(&t.effect).is_some_and(|takes| takes.get(SHADING_CUSTOM).is_some()));
            Some(parse_shading_color(stored))
        } else {
            stored.and_then(Srgba::from_hex)
        };
        ColorRow::Setting { targets, key: request.key.clone() }
    };
    crate::dialogs::color_picker::open_for_panel(app, request, row);
}

/// Writes `color`, the Color Picker's answer, to the panel's color row `row` as one undo step; a color the row already
/// has changes nothing. An error, and no change, when the row has a [`ColorRow::problem`].
pub(crate) fn answer_color(app: &mut VectorcraftApp, row: &ColorRow, color: Srgba) -> Result<(), String> {
    if let Some(problem) = row.problem(app) {
        return Err(problem.to_owned());
    }
    let hex = color.with_alpha(1.0).to_hex();
    let same = |stored: &str| stored.eq_ignore_ascii_case(&hex);
    match row {
        ColorRow::Setting { targets, key } => {
            // Objects with different colors all take the picked one, also when the first already has it.
            let has =
                |t: &Target| vectorcraft_effects::merged_params(&t.effect, &t.params).get(key).is_none_or(|stored| stored.as_str().is_some_and(same));
            if targets.iter().all(|(_, t)| has(t)) {
                return Ok(());
            }
            let ids: Vec<u64> = targets.iter().map(|(id, _)| *id).collect();
            send_to(app, Map::from_iter([(key.clone(), json!(hex))]), &ids)
        }
        ColorRow::Light { targets, index } => {
            // Each object keeps its own list, with the picked color in this light.
            let mut steps = Vec::new();
            for (id, t) in targets {
                let mut lights = light_list(&t.params).to_vec();
                let Some(light) = lights.get_mut(*index).and_then(Value::as_object_mut) else {
                    return Err(tl!("This light can't take a color.").to_owned());
                };
                // A light with no color of its own is white. A stored value that is not a color is replaced.
                if light.get("color").map_or_else(|| same("#ffffff"), |stored| stored.as_str().is_some_and(same)) {
                    continue;
                }
                light.insert("color".into(), json!(hex));
                let params = json!({"ids": [id], "index": t.index, "item": t.item, "params": {"lights": lights}});
                steps.push(json!({"command": "effect.setParams", "params": params}));
            }
            run_steps(app, &steps)
        }
        ColorRow::Material(opened) => material_library::set_base_color(app, opened, color),
    }
}

fn settings_steps(held: &Plan, pending: &Map<String, Value>) -> Vec<Value> {
    held.targets
        .iter()
        .filter_map(|(id, t, same_lights)| {
            let takes = vectorcraft_effects::default_params(&t.effect).unwrap_or(Value::Null);
            // A custom bevel's name and points go with `bevel` to the effects that take one.
            let custom_bevel = |k: &str| (k == BEVEL_NAME || k == BEVEL_PROFILE) && takes.get("bevel").is_some();
            let mut params: Map<String, Value> = pending
                .iter()
                .filter(|(k, _)| (takes.get(k.as_str()).is_some() || custom_bevel(k)) && (k.as_str() != "lights" || *same_lights))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            if takes.get(vectorcraft_effects::MATERIAL).is_some() {
                let merged = vectorcraft_effects::merged_params(&t.effect, &t.params);
                let mut material = merged[vectorcraft_effects::MATERIAL].as_object().cloned().unwrap_or_default();
                let mut edited = false;
                for (field, key, _) in materials::MATERIAL_KEYS {
                    if let Some(value) = pending.get(field) {
                        material.insert(key.into(), value.clone());
                        edited = true;
                    }
                }
                if edited {
                    params.insert(vectorcraft_effects::MATERIAL.into(), Value::Object(material));
                }
            }
            // The edited render fields go into each target's own render settings.
            if let Some(Value::Object(edited)) = params.get(vectorcraft_effects::RENDER) {
                let mut render = render_of(t);
                render.extend(edited.iter().map(|(k, v)| (k.clone(), v.clone())));
                params.insert(vectorcraft_effects::RENDER.into(), Value::Object(render));
            }
            (!params.is_empty())
                .then(|| json!({"command": "effect.setParams", "params": {"ids": [id], "index": t.index, "item": t.item, "params": params}}))
        })
        .collect()
}

/// Applies the edits of one pass of the panel's rows: `Begin` takes the plan and the settings as
/// they were (`input`, the values the rows were shown with), `Update` previews, `Commit` and a
/// one-step `Set` commit. A cancel rolls back, except the ones that keep what was previewed: the
/// document moved under the gesture, or the panel was removed (the gesture commits as one step).
pub(crate) fn apply(app: &mut VectorcraftApp, params: &[Param], input: &DialogFields, events: &EditEvents<DialogFields>) {
    let settings = |fields: &DialogFields| {
        let mut settings = form::json_of(params, fields);
        for (field, _, _) in materials::MATERIAL_KEYS {
            if let Some(value) = fields.number(field) {
                // The Properties fields stand for `material`: an object that only writes out a
                // default it left out is not a change.
                settings.remove(vectorcraft_effects::MATERIAL);
                settings.insert(field.into(), json!(value));
            }
        }
        Value::Object(settings)
    };
    // The one-step changes of a pass (several key presses in one frame) are one undo step, to where the last left them.
    let mut set = None;
    for event in events {
        match event {
            EditEvent::Begin { id, .. } => {
                // A gesture still running (its selection changed under it) ends with what it previewed.
                finish(app);
                app.three_d.gesture = Some(*id);
                app.three_d.began_sets = app.ui.status_sets;
                app.three_d.before = settings(input);
                app.three_d.plan = Some(plan(app));
            }
            EditEvent::Update { value, .. } => {
                let changed = changed_settings(&app.three_d.before, &settings(value));
                if changed.is_empty() && !app.three_d.pending.is_empty() && !selection_moved(app) {
                    // Back where it began: the document returns to its state before the preview, and the
                    // gesture goes on.
                    app.three_d.pending.clear();
                    app.session.cancel_interaction().ok();
                    restored(app);
                } else {
                    let changed = returned(app, changed);
                    send(app, changed, Live::Dragging);
                }
            }
            EditEvent::Commit { after, .. } => {
                let changed = changed_settings(&app.three_d.before, &settings(after));
                if changed.is_empty() && !selection_moved(app) {
                    // Back where it began: the preview is rolled back and no undo step is recorded.
                    rollback(app);
                } else {
                    let changed = returned(app, changed);
                    send(app, changed, Live::Released);
                }
            }
            EditEvent::Set { after, .. } => set = Some(after),
            EditEvent::Cancel { reason, .. } => {
                if matches!(reason, CancelReason::Removed) || reason.document_moved() {
                    send(app, Map::new(), Live::Released);
                } else {
                    rollback(app);
                }
            }
            _ => {}
        }
    }
    if let Some(after) = set {
        send(app, changed_settings(&settings(input), &settings(after)), Live::Released);
    }
}

/// Effect › 3D and Materials › Materials… reveals the panel on its Materials page.
pub(crate) fn open_materials(app: &mut VectorcraftApp) -> Result<Value, String> {
    if app.ui.screen_mode >= 3 {
        return Err("panels can't be shown in Presentation Mode".into());
    }
    let result = crate::panel_docking::reveal_tool_panel(app, ID)?;
    app.three_d.page = "materials".into();
    Ok(result)
}

/// Select a material imported through File Open and show its panel.
pub(crate) fn opened_material(app: &mut VectorcraftApp, name: &str) -> Result<Value, String> {
    material_library::select_imported(app, name);
    open_materials(app)
}

/// The 3D and Materials panel.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    drop_stale_pick(app);
    let target = target(app);
    let selected = app.session.active().is_some_and(|st| !st.selection.objects.is_empty());
    let current = target.as_ref().and_then(|t| type_of(&t.effect));
    let labels = [tl!("Plane"), tl!("Extrude"), tl!("Revolve"), tl!("Inflate")];
    let tabs: Vec<(&'static str, &'static str)> = THREE_D_TYPES.iter().map(|(kind, _)| *kind).zip(labels).collect();
    let source = keyed(&tabs[..], |tab: &(&'static str, &'static str)| tab.0).with_text(|tab| Cow::Borrowed(tab.1));
    let mut strip = TabStrip::new(tl!("Object type")).kind(TabKind::Text).enabled(selected);
    if let Some(kind) = current {
        strip = strip.shown(kind);
    }
    let out = strip.show_items(ui, &source, &mut |key, _| Tab::new(tabs.iter().find(|tab| tab.0 == *key).map_or("", |tab| tab.1)));
    // The strip shows the first object's type: a pick of it applies to the others while their types differ.
    if let Some(kind) = picked_tab(out, shared_type(app).as_ref())
        && let Err(e) = set_type(app, kind)
    {
        app.status(e);
    }
    // Shown while any selected object's 3D effect takes render settings, whichever is first.
    let renders = selected_renders_shown(app);
    if !renders.is_empty() {
        render_settings(app, ui, &renders);
    }
    let Some(t) = target else {
        // The selection changed during a gesture: it ends with what it previewed.
        finish(app);
        Text::new(tl!("Select objects, then pick an object type to give them a 3D effect.")).shade(Shade::Faint).show(ui);
        // The Graphics stay at hand, so art can be added before the 3D object is picked.
        let data = Arc::new(RwLock::new(host::data(app, None, &Map::new())));
        let params = [materials::row(data)];
        let mut fields = DialogFields::new();
        fields.set(materials::PICKED, picked_graphic(app));
        let out = ParamRows::new(tl!("Graphics"), &params, Bind::given(fields)).show(ui);
        if let Some(values) = &out.values {
            pick_graphic(app, values.text(materials::PICKED));
        }
        if let Some(action) = out.values.as_ref().and_then(action_of) {
            run_action(app, action);
        }
        // The setting stays at hand too. The button needs a 3D object, which can be selected after another one.
        let any = can_export_3d_shown(app);
        quick_actions(app, ui, any);
        material_library::show(app, ui);
        export_button(app, ui);
        return;
    };
    let (params, fields) = rows(app, &t);
    let rows = ParamRows::new(tl!("3D and Materials"), &params, Bind::given(fields.clone()));
    let out = crate::panels::color::printed_rows(rows, crate::panels::color::cmyk_document(app)).show(ui);
    apply(app, &params, &fields, &out.events);
    let mut edit_bevels = false;
    let mut action = None;
    if let Some(values) = &out.values {
        if let Some(page) = values.text(PAGE) {
            app.three_d.page = page.to_string();
        }
        if let Some(light) = values.int(LIGHT) {
            app.three_d.light = usize::try_from(light).unwrap_or(0);
        }
        if let Some(graphic) = values.int(materials::SELECTED) {
            app.three_d.graphic = usize::try_from(graphic).unwrap_or(0);
        }
        pick_graphic(app, values.text(materials::PICKED));
        edit_bevels = values.contains(EDIT_BEVELS);
        action = action_of(values);
    }
    // Bevel Shape's Edit Bevels…: the bevels file opens as a document of its own.
    if edit_bevels {
        finish(app);
        if let Err(e) = app.run("threeD.bevels.edit", json!({})) {
            app.status(e);
        }
        return;
    }
    if quick_actions_shown(&t.effect, &app.three_d.page) {
        let any = can_export_3d_shown(app);
        quick_actions(app, ui, any);
    }
    if let Some(action) = action {
        run_action(app, action);
    }
    if let Some(request) = out.pick_color {
        pick_color(app, request);
    }
    if app.three_d.page == "materials" {
        material_library::show(app, ui);
    }
    export_button(app, ui);
}

/// The panel's rows for the applied effect `t` and the values they show: the effect's settings over the panel's view
/// state, the settings another selected effect has with another value marked mixed.
fn rows(app: &VectorcraftApp, t: &Target) -> (Vec<Param>, DialogFields) {
    let merged = vectorcraft_effects::merged_params(&t.effect, &t.params).as_object().cloned().unwrap_or_default();
    let data = host::data(app, Some(&t.effect), &merged);
    let mut json = merged;
    // The light rows read the settings a light leaves out from the effect's defaults.
    json.insert("__effect".into(), json!(t.effect));
    json.insert(PAGE.into(), json!(app.three_d.page));
    json.insert(LIGHT.into(), json!(app.three_d.light));
    json.insert(materials::SELECTED.into(), json!(app.three_d.graphic));
    json.insert(materials::PICKED.into(), json!(picked_graphic(app)));
    // The rows depend on the values (the page, which settings the selected effects disagree on) and the values' types
    // on the rows, so the first pass over the bare values only fixes the rows.
    let mut bare = form::fields_of(&[], &json);
    mark_mixed(app, &mut bare);
    let params = revolve::params(&data, &bare, Place::Panel);
    let mut fields = form::fields_of(&params, &json);
    mark_mixed(app, &mut fields);
    (params, fields)
}

/// The graphic selected among the thumbnails, or an empty name: none is selected in another document,
/// after a revert, or once its symbol is gone.
fn picked_graphic(app: &VectorcraftApp) -> String {
    let Some((of, name)) = &app.three_d.picked else { return String::new() };
    let here = app.session.active().is_some_and(|st| (st.uid, st.reverts) == *of && st.doc.symbols.iter().any(|symbol| symbol.name == *name));
    if here { name.clone() } else { String::new() }
}

/// Forgets the selected graphic once [`picked_graphic`] gives none, so a graphic added later under
/// the name of a deleted one starts unselected. Runs around commands and once per frame, with the
/// panel closed too.
pub(crate) fn drop_stale_pick(app: &mut VectorcraftApp) {
    if app.three_d.picked.is_some() && picked_graphic(app).is_empty() {
        app.three_d.picked = None;
    }
    prune_remembered(app);
}

/// Keeps `name` as the graphic selected among the active document's thumbnails; none for an empty name.
fn pick_graphic(app: &mut VectorcraftApp, name: Option<&str>) {
    let name = name.filter(|name| !name.is_empty());
    app.three_d.picked = app.session.active().zip(name).map(|(st, name)| ((st.uid, st.reverts), name.to_string()));
}

/// What the Materials row asked for in `fields`, if anything.
fn action_of(fields: &DialogFields) -> Option<materials::Action> {
    match fields.get(materials::ACTION)? {
        FieldValue::Json(v) => materials::Action::from_value(v),
        _ => None,
    }
}

/// The Export 3D Object button, available while a selected object has a 3D effect that
/// `assets.add3D` exports ([`can_export_3d_shown`]). An error goes to the status bar.
fn export_button(app: &mut VectorcraftApp, ui: &mut Ui) {
    let any = can_export_3d_shown(app);
    if clicked(&Button::new(tl!("Export 3D Object")).enabled(any).show(ui)) {
        finish(app);
        if let Err(e) = export_3d_object(app) {
            app.status(e);
        }
    }
}

/// Does a selected object have a 3D effect that `assets.add3D` exports
/// ([`vectorcraft_effects::exports_three_d`])? A member of a compound path or compound shape can
/// count as the compound ([`vectorcraft_engine::DocState::three_d_subject`]).
pub(crate) fn can_export_3d(app: &VectorcraftApp) -> bool {
    let Some(st) = app.session.active() else { return false };
    st.selection.objects.iter().any(|id| st.three_d_subject(*id).is_some_and(exports_three_d))
}

/// [`can_export_3d`], worked out once per (document uid, revision)
/// ([`crate::caches::CanvasCache::three_d_exportable`]): the panel reads it every frame, and Select
/// All can select hundreds of thousands of objects.
pub(crate) fn can_export_3d_shown(app: &mut VectorcraftApp) -> bool {
    let Some(st) = app.session.active() else { return false };
    let key = (st.uid, st.revision);
    if let Some((k, any)) = app.canvas.three_d_exportable
        && k == key
    {
        return any;
    }
    let any = can_export_3d(app);
    app.canvas.three_d_exportable = Some((key, any));
    any
}

/// Export 3D Object: adds the selected objects that have a 3D effect to Asset Export as 3D assets
/// (`assets.add3D` on the selection, one undo step, none when each is an asset already), selects
/// their assets there and shows the Asset Export panel. The command leaves out the selected
/// objects without a 3D effect and those inside another selected 3D object.
pub(crate) fn export_3d_object(app: &mut VectorcraftApp) -> Result<(), String> {
    use super::asset_export;
    asset_export::add_3d(app, None)?;
    if !crate::panel_docking::visible(app, asset_export::ID) {
        app.run("window.panel", json!({"panel": asset_export::ID}))?;
    }
    Ok(())
}

/// Does 3D effect `id` take render settings (`render`)? Extrude & Bevel, Revolve, Inflate and Rotate
/// do; the 3D (Classic) effects have a Wireframe surface of their own.
fn takes_render(id: &str) -> bool {
    vectorcraft_effects::default_params(id).is_some_and(|d| d.get(vectorcraft_effects::RENDER).is_some())
}

/// Is target `t`'s 3D effect drawn as a wireframe (`render.mode` is `wireframe`)?
#[cfg(test)]
pub(crate) fn wireframe_on(t: &Target) -> bool {
    let p = vectorcraft_effects::merged_params(&t.effect, &t.params);
    p.get(vectorcraft_effects::RENDER).and_then(|r| r.get("mode")).and_then(Value::as_str) == Some("wireframe")
}

/// Target `t`'s 3D effect's render settings (`render`), empty when it has none.
fn render_of(t: &Target) -> Map<String, Value> {
    let p = vectorcraft_effects::merged_params(&t.effect, &t.params);
    p.get(vectorcraft_effects::RENDER).and_then(Value::as_object).cloned().unwrap_or_default()
}

/// Render setting `key` in `render`, or the value it takes when it is left out.
fn render_value(render: &Map<String, Value>, key: &str) -> Value {
    render.get(key).cloned().unwrap_or_else(|| match key {
        "mode" => json!("shaded"),
        "quality" => json!("medium"),
        "background" => json!("transparent"),
        "colorModel" => json!("document"),
        _ => Value::Null,
    })
}

/// The render settings of several 3D effects.
pub(crate) type Renders = Arc<Vec<Map<String, Value>>>;

/// The render settings of each of the [`subjects`] whose 3D effect takes them.
fn selected_renders(app: &VectorcraftApp) -> Vec<Map<String, Value>> {
    subjects(app).filter_map(find).filter(|t| takes_render(&t.effect)).map(|t| render_of(&t)).collect()
}

/// [`selected_renders`], worked out once per (document uid, revision)
/// ([`crate::caches::CanvasCache::three_d_renders`]), as [`can_export_3d_shown`] is.
fn selected_renders_shown(app: &mut VectorcraftApp) -> Renders {
    let Some(key) = app.session.active().map(|st| (st.uid, st.revision)) else { return Arc::default() };
    if let Some((k, renders)) = &app.canvas.three_d_renders
        && *k == key
    {
        return renders.clone();
    }
    let renders = Arc::new(selected_renders(app));
    app.canvas.three_d_renders = Some((key, renders.clone()));
    renders
}

/// Checks that the stacks edited by `material.clear` have 3D effects that support materials.
/// Skips selected layers unless targeted. Caches the result by document uid and revision.
fn can_clear_material_shown(app: &mut VectorcraftApp) -> bool {
    let Some(st) = app.session.active() else { return false };
    let key = (st.uid, st.revision);
    if let Some((k, any)) = app.canvas.three_d_clearable
        && k == key
    {
        return any;
    }
    let target = st.selection.target;
    let mut supported =
        app.session.appearance_selection().filter(|n| !n.is_layer() || target == Some(n.id)).filter_map(find).map(|t| type_of(&t.effect).is_some());
    let any = supported.next() == Some(true) && supported.all(|supports| supports);
    app.canvas.three_d_clearable = Some((key, any));
    any
}

/// The value render setting `key` has in every one of `renders`; `None` when they hold it
/// differently, or with none.
fn shared_render(renders: &[Map<String, Value>], key: &str) -> Option<Value> {
    let mut values = renders.iter().map(|r| render_value(r, key));
    let first = values.next()?;
    values.all(|v| v == first).then_some(first)
}

/// The Render Settings menu at the top of the panel: Wireframe, checked while every selected
/// object's 3D effect draws the edges of its faces; Rendered, checked while every one draws an
/// image of the lit solid; the rendered image's Low, Medium and High quality, checked while every
/// one renders at it; and Raster Settings… ([`raster`]). A setting the selected objects hold
/// differently shows no check. Choosing Wireframe or Rendered turns that mode on, or off when it
/// is checked, and choosing a quality renders at it ([`set_render`]), for every selected object's
/// 3D effect.
fn render_settings(app: &mut VectorcraftApp, ui: &mut Ui, renders: &[Map<String, Value>]) {
    let (mode, quality) = (shared_render(renders, "mode"), shared_render(renders, "quality"));
    let is = |v: &Option<Value>, s: &str| v.as_ref().and_then(Value::as_str) == Some(s);
    let (wireframe, rendered) = (is(&mode, "wireframe"), is(&mode, "rendered"));
    let opener = Button::new(tl!("Render Settings")).show(ui);
    let entries = [
        Entry::new(0usize, tl!("Wireframe")).checked(wireframe),
        Entry::new(1, tl!("Rendered")).checked(rendered),
        Entry::new(2, tl!("Low Quality")).checked(rendered && is(&quality, "low")),
        Entry::new(3, tl!("Medium Quality")).checked(rendered && is(&quality, "medium")),
        Entry::new(4, tl!("High Quality")).checked(rendered && is(&quality, "high")),
        Entry::new(5, tl!("Raster Settings…")),
    ];
    let picked = Menu::new(tl!("Render Settings")).values().opened_by(&opener, Trigger::Press).pick(ui, &entries).picked;
    match picked {
        Some(0) => set_render(app, if wireframe { "shaded" } else { "wireframe" }, None),
        Some(1) => set_render(app, if rendered { "shaded" } else { "rendered" }, None),
        Some(k @ 2..=4) => set_render(app, "rendered", vectorcraft_effects::RENDER_QUALITIES.get(k - 2).copied()),
        Some(5) => {
            finish(app);
            if let Err(e) = raster::open(app) {
                app.status(e);
            }
        }
        _ => {}
    }
}

/// Render Settings › Wireframe: sets `render.mode` of each selected object's 3D effect to
/// `wireframe` (`on`) or `shaded` ([`set_render`]).
#[cfg(test)]
pub(crate) fn set_wireframe(app: &mut VectorcraftApp, on: bool) {
    set_render(app, if on { "wireframe" } else { "shaded" }, None);
}

/// Sets `render.mode` and, when given, `render.quality` of each selected object's 3D effect, as one
/// undo step (`effect.setParams`); each object keeps its other render settings. Objects whose
/// effect does not take render settings are left as they are.
pub(crate) fn set_render(app: &mut VectorcraftApp, mode: &str, quality: Option<&str>) {
    finish(app);
    let mut render = Map::new();
    render.insert("mode".into(), json!(mode));
    if let Some(quality) = quality {
        render.insert("quality".into(), json!(quality));
    }
    let mut changed = Map::new();
    changed.insert(vectorcraft_effects::RENDER.into(), Value::Object(render));
    send(app, changed, Live::Released);
    if mode == "rendered" {
        show_rendered_warning(app);
    }
}

/// Shows the first rendered fallback warning for selected objects whose effects take render settings.
pub(crate) fn show_rendered_warning(app: &mut VectorcraftApp) {
    let ids = subject_ids(app);
    show_rendered_warning_of(app, &ids);
}

/// Shows the first rendered fallback warning for the objects `ids` whose effects take render settings.
pub(crate) fn show_rendered_warning_of(app: &mut VectorcraftApp, ids: &[u64]) {
    if let Some(message) = rendered_warning_of(app, ids) {
        app.ui.status = message;
    }
}

/// The first rendered fallback warning for the objects `ids` whose effects take render settings.
pub(crate) fn rendered_warning_of(app: &VectorcraftApp, ids: &[u64]) -> Option<String> {
    rendered_warnings(app, ids).next()
}

/// The rendered fallback warnings for the objects `ids` whose effects take render settings, in
/// their order, each checked only when it is asked for.
pub(crate) fn rendered_warnings<'a>(app: &'a VectorcraftApp, ids: &'a [u64]) -> impl Iterator<Item = String> + 'a {
    let st = app.session.active();
    ids.iter()
        .filter_map(move |id| Some((st?, st?.doc.node(NodeId(*id))?)))
        .filter(|(_, n)| {
            find(n).is_some_and(|t| vectorcraft_effects::default_params(&t.effect).is_some_and(|p| p.get(vectorcraft_effects::RENDER).is_some()))
        })
        .filter_map(|(st, n)| vectorcraft_effects::rendered_warning(&st.doc, n))
}

/// Runs what a click in the Materials page's Graphics asked for: maps the graphic onto the selected
/// objects, its row then selected, keeps art as a new graphic, or asks to delete one. An error goes to
/// the status bar.
fn run_action(app: &mut VectorcraftApp, action: materials::Action) {
    finish(app);
    let result = match &action {
        materials::Action::Map(name) => app.run("threeD.mapGraphic", json!({"symbol": name})),
        materials::Action::Add(Some(ids)) => app.run("threeD.addGraphic", json!({"ids": ids})),
        materials::Action::Add(None) => app.run("threeD.addGraphic", json!({})),
        // The Symbols panel's question, which also asks what becomes of the symbol's instances.
        materials::Action::Delete(name) => return crate::dialogs::symbol_delete::ask(app, name, false),
    };
    match result {
        Ok(_) => {
            if let materials::Action::Map(_) = action
                && let Some(t) = target(app)
            {
                let count = vectorcraft_effects::mapped_graphics(&vectorcraft_effects::merged_params(&t.effect, &t.params)).len();
                set_selected_graphic(app, count.saturating_sub(1));
            }
        }
        Err(e) => app.status(e),
    }
}

/// Makes the mapped graphic at `index` the one the Materials page edits.
fn set_selected_graphic(app: &mut VectorcraftApp, index: usize) {
    app.three_d.graphic = index;
}

/// Does the panel show its Quick Actions? On the Object page of the effects that have one, and on
/// the first page of the others (Revolve, Rotate), never on Lighting.
fn quick_actions_shown(effect: &str, page: &str) -> bool {
    let object_tab = [EXTRUDE, INFLATE, CLASSIC_EXTRUDE, CLASSIC_REVOLVE].contains(&effect);
    page != "lighting" && (!object_tab || page != "rotation")
}

/// Quick Actions: Expand as Wireframes, dimmed unless `enabled`, and the preference that tells how it traces strokes,
/// which can be set at any time.
fn quick_actions(app: &mut VectorcraftApp, ui: &mut Ui, enabled: bool) {
    Text::new(tl!("Quick Actions")).show(ui);
    let tip = tl!("Replace the selected 3D objects with the edges of their faces, as stroked paths.");
    let single = app.session.prefs.wireframes_trace_strokes_as_lines;
    let (mut expand, mut picked) = (false, None);
    Row::new().wrap(true).show(ui, |ui, _| {
        expand = clicked(&Button::new(tl!("Expand as Wireframes")).tooltip(tip).enabled(enabled).show(ui));
        picked = Checkbox::new(Bind::given(single))
            .label(tl!("Trace Strokes as Single Lines"))
            .tooltip(crate::prefs_dialog::moved::description(SINGLE_LINES))
            .id_salt("wireframesSingleLines")
            .show(ui)
            .value()
            .copied();
    });
    if let Some(on) = picked.filter(|on| *on != single)
        && let Err(e) = crate::prefs_dialog::moved::set(app, SINGLE_LINES, on)
    {
        app.status(e);
    }
    if expand {
        finish(app);
        if let Err(e) = expand_as_wireframes(app) {
            app.status(e);
        }
    }
}

/// Quick Actions › Expand as Wireframes: each selected object with a 3D effect becomes a group of
/// the edges of its faces (`effect.expandAsWireframes`), one undo step.
pub(crate) fn expand_as_wireframes(app: &mut VectorcraftApp) -> Result<(), String> {
    app.run("effect.expandAsWireframes", json!({})).map(|_| ())
}

/// Marks in `fields` (the first selected object's 3D effect) each setting that the 3D effect of
/// another selected object has with another value, including each material property separately.
/// An edit of a mixed setting applies to every effect. The panel checks the color of the single light
/// or the selected light in a list against the effects its Color Picker writes to ([`share_light_color`]).
/// It marks a differing color under `lightColor` for the single light or the selected light's key in
/// [`revolve::LIGHT_PICKS`].
pub(crate) fn mark_mixed(app: &VectorcraftApp, fields: &mut DialogFields) {
    let targets: Vec<Target> = subjects(app).filter_map(find).collect();
    let effects: Vec<_> = targets.iter().map(|t| vectorcraft_effects::merged_params(&t.effect, &t.params)).collect();
    for (field, key, default) in materials::MATERIAL_KEYS {
        let mut values =
            effects.iter().filter_map(|p| p.get(vectorcraft_effects::MATERIAL)).map(|m| m.get(key).and_then(Value::as_f64).unwrap_or(default));
        if let Some(first) = values.next() {
            fields.set(field, first);
            if values.any(|v| v != first) {
                fields.set_mixed(field);
            }
        }
    }
    let Some(first) = effects.first() else { return };
    // The form writes whole numbers as integers; unchanged effects may keep a float. As in
    // effect.setParams, these are the same setting when their numeric values match.
    let differs = |key: &str, a: &Value, b: &Value| {
        if key == SHADING_CUSTOM {
            parse_shading_color(a.as_str()) != parse_shading_color(b.as_str())
        } else {
            a != b && !((a.is_f64() || b.is_f64()) && a.as_f64().is_some_and(|number| b.as_f64() == Some(number)))
        }
    };
    for other in effects.iter().skip(1) {
        let differing: Vec<&String> = other
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(key, value)| {
                !["lights", LIGHT_COLOR].contains(&key.as_str()) && first.get(key.as_str()).is_some_and(|v| differs(key, v, value))
            })
            .map(|(key, _)| key)
            .collect();
        for key in differing {
            fields.set_mixed(key.as_str());
        }
    }
    let Some(first) = targets.first() else { return };
    let count = light_list(&first.params).len();
    let index = app.three_d.light.min(count.saturating_sub(1));
    let key = if count == 0 { LIGHT_COLOR } else { revolve::LIGHT_PICKS[index] };
    let shown = light_color(first, index);
    if targets.iter().skip(1).any(|t| light_color(t, index) != shown && share_light_color(first, t, index)) {
        fields.set_mixed(key);
    }
}

/// Checks whether the panel edits different subjects than it did at the start of the gesture.
fn selection_moved(app: &VectorcraftApp) -> bool {
    app.three_d.plan.as_ref().is_some_and(|p| p.selection != subject_ids(app))
}

/// Drops previewed settings that returned to their starting values. Keeps the preview for commit
/// when the subjects change. Returns `changed`.
fn returned(app: &mut VectorcraftApp, changed: Map<String, Value>) -> Map<String, Value> {
    if !selection_moved(app) {
        app.three_d.pending.retain(|key, _| changed.contains_key(key));
    }
    changed
}

/// The settings whose values differ between `before` and `after`, with their values in `after`.
/// A change to a custom bevel (`bevel` `"custom"`, its name or its points) sends all three, so an
/// effect of a mixed selection that had none takes the whole bevel.
pub(crate) fn changed_settings(before: &Value, after: &Value) -> Map<String, Value> {
    let Some(after) = after.as_object() else { return Map::new() };
    let mut changed: Map<String, Value> =
        after.iter().filter(|(k, v)| before.get(k.as_str()) != Some(*v)).map(|(k, v)| (k.clone(), v.clone())).collect();
    let custom = ["bevel", BEVEL_NAME, BEVEL_PROFILE];
    if after.get("bevel").and_then(Value::as_str) == Some("custom") && custom.iter().any(|k| changed.contains_key(*k)) {
        for k in custom {
            if let Some(v) = after.get(k) {
                changed.insert(k.into(), v.clone());
            }
        }
    }
    changed
}

#[cfg(test)]
#[path = "tests_three_d.rs"]
mod tests;
