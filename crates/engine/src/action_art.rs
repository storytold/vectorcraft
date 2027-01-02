//! The art an action's steps make, and the later steps that name it.
//!
//! A recorded step names objects by their ids. When earlier steps made all its main ids, it can
//! link those ids and any operands they made. Playback fills in the ids of the current run.
//!
//! The step that made the art holds [`MADE_ART`] and the step that names it holds [`PICKED_ART`], both
//! among its params, next to the recorded ids. A build that reads neither plays the recorded ids.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use serde_json::{Map, Value, json};
use vectorcraft_doc::{Document, LiveEntry, MadeArt, Node, NodeId, NodeKind};
pub use vectorcraft_script::actions::{MADE_ART, MAX_ART_MARK_BYTES, MAX_ART_MARKS, MAX_STEP_MARKS, share_marks};
use vectorcraft_script::actions::{add_mark, valid_marks};

use crate::cmd::fileio::can_switch_document;
use crate::cmd::type_selection::{SELECTED_TEXT, TYPE_SELECTION, picked_as_selection};
use crate::journal::Journal;
use crate::{DocState, Session};

/// The art made by earlier steps that a step names: an object that maps the JSON pointer of each
/// recorded id in the step's params to `<mark>:<n>/<count>`, object `n` (from 0) of the `count`
/// objects that the step with that mark made, or to `<mark>:in:<n>/<count>` for the objects inside
/// those.
pub const PICKED_ART: &str = "pickedArt";
/// The commands that paint or fade the gradient mesh points their `meshPoints` param lists, and note them for a replay.
pub const PAINTS_MESH_POINTS: [&str; 6] =
    ["library.use", "paint.lastColor", "paint.sampleColor", "paint.setFill", "swatch.library.add", "transparency.set"];

/// The params that hold one object id, and those that hold a list of them.
const ID_KEYS: [&str; 2] = ["id", "member"];
const ID_LIST_KEYS: [&str; 4] = ["ids", "range", "slices", crate::cmd::select::RESTORED_NEW_ART];
/// The params that hold a list of objects with an `id` each: the points, handles and paths a step acts on.
const ITEM_LIST_KEYS: [&str; 5] = ["items", "handles", "with", "points", "meshPoints"];
/// The param that lists neighbors of the edited paths by `id`: art that earlier steps need not have made.
const NEIGHBOR_LIST_KEY: &str = "follow";
const OPERAND_KEYS: [&str; 7] = ["target", "group", "layer", "path", "parent", "source", "boundary"];
/// The operands that are an object holding one id, and that id's key: the paths a drawing tool
/// continues, joins or redraws, the type a paste goes into, and the shapes a connector binds to.
const OPERAND_OBJECT_KEYS: [(&str, &str); 8] = [
    ("connect", "id"),
    ("extend", "id"),
    ("redraw", "id"),
    ("joinStart", "id"),
    ("joinEnd", "id"),
    ("into", "id"),
    ("start", "object"),
    ("end", "object"),
];

/// The most bytes one entry of [`PICKED_ART`] adds to an action set file, with the mark it needs on
/// the step that made the art, and the most that the step's other lines for it add.
const REFERENCE_BYTES: usize = 300;

/// The objects a step made that are still in the document, in the order they were made: those in art
/// that was there before, with the user slices, and those inside them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct NewArt {
    roots: Vec<u64>,
    inner: Vec<u64>,
}

impl NewArt {
    /// The objects and user slices of `doc` with an id from `base` on that `skip` does not hold.
    fn since(doc: &Document, base: u64, skip: &HashSet<u64>) -> Self {
        fn collect(nodes: &[Arc<Node>], inside: bool, is_new: &impl Fn(u64) -> bool, out: &mut NewArt) {
            for node in nodes {
                let new = is_new(node.id.0);
                if new {
                    if inside { &mut out.inner } else { &mut out.roots }.push(node.id.0);
                }
                if let Some(children) = node.children() {
                    collect(children, new, is_new, out);
                }
            }
        }
        let mut out = Self::default();
        if doc.peek_next_id() > base {
            let is_new = |id: u64| id >= base && !skip.contains(&id);
            collect(&doc.layers, false, &is_new, &mut out);
            out.roots.extend(doc.slices.iter().map(|slice| slice.id.0).filter(|&id| is_new(id)));
            out.roots.sort_unstable();
            out.inner.sort_unstable();
        }
        out
    }

    /// The objects made in `st`'s document since `before`, the next object ids then, that `skip` does
    /// not hold: none in a document that was not open or that a Revert replaced since.
    fn made_in(st: &DocState, before: &[NextId], skip: &HashSet<u64>) -> Self {
        next_in(before, document_of(st)).map_or_else(Self::default, |base| Self::since(&st.doc, base, skip))
    }

    fn is_empty(&self) -> bool {
        self.roots.is_empty() && self.inner.is_empty()
    }

    fn ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.roots.iter().chain(&self.inner).copied()
    }
}

/// An open document as the art of a step names it: its [`DocState::uid`] and how many Reverts
/// replaced it ([`DocState::reverts`]), after which an id can be another object's.
pub(crate) type DocumentKey = (u64, u64);
/// The next object id of an open document.
pub(crate) type NextId = (DocumentKey, u64);

/// The key of the document open in `st`, which changes when a Revert replaces the document in its tab.
pub(crate) fn document_of(st: &DocState) -> DocumentKey {
    (st.uid, st.reverts)
}

fn next_in(ids: &[NextId], doc: DocumentKey) -> Option<u64> {
    ids.iter().find(|(key, _)| *key == doc).map(|&(_, id)| id)
}

/// Whether `command` moves in the undo history. The art it brings back was made by earlier steps.
fn moves_history(command: &str) -> bool {
    matches!(command, "edit.undo" | "edit.redo") || command.starts_with("history.")
}

/// Whether the journaled step `(command, params)`, or a step of it when it is a `command.batch`, moves in the
/// undo history: that can raise the next object id by restoring old art.
fn restores_art(command: &str, params: &Value) -> bool {
    moves_history(command) || batch_commands(command, params).iter().any(|step| moves_history(step["command"].as_str().unwrap_or_default()))
}

/// Whether another document can be the active one after `command`.
pub(crate) fn changes_document(command: &str) -> bool {
    can_switch_document(command) || command == "file.recovery.restore"
}

/// What a journal entry did to the art while an action records: the document active after it, the
/// objects it made there, and for a `command.batch` those that its steps made.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EntryArt {
    doc: DocumentKey,
    art: NewArt,
    steps: Vec<BatchStepArt>,
}

impl EntryArt {
    /// Roughly the heap it takes, which the journal counts with the entry.
    pub(crate) fn heap_bytes(&self) -> usize {
        let ids = |art: &NewArt| (art.roots.capacity() + art.inner.capacity()) * std::mem::size_of::<u64>();
        let steps = self.steps.iter().map(|step| step.mark.capacity() + ids(&step.art)).sum::<usize>();
        ids(&self.art) + self.steps.capacity() * std::mem::size_of::<BatchStepArt>() + steps
    }

    /// The art of the steps still in a `command.batch` that was rewritten to `params` without some of
    /// its steps. What the batch made as a whole is left out: its objects are those of its steps.
    pub(crate) fn of_kept_steps(&self, params: &Value) -> Self {
        let marks: HashSet<&str> = batch_commands("command.batch", params).iter().flat_map(|step| marks_of(&step["params"])).collect();
        let steps = self.steps.iter().filter(|step| marks.contains(step.mark.as_str())).cloned().collect();
        Self { doc: self.doc, art: NewArt::default(), steps }
    }
}

/// The objects that a step of a `command.batch` made while an action records, and the document they
/// are in. The step's [`MADE_ART`] holds `mark`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BatchStepArt {
    mark: String,
    doc: DocumentKey,
    art: NewArt,
}

impl Session {
    /// Forgets the art of an earlier batch's steps, as a journaled batch starts.
    pub(crate) fn begin_step_art(&mut self) {
        if self.depth <= 1 {
            self.step_art.clear();
        }
    }

    /// Marks step `at` of the batch that runs now, which journals as `(command, params)`, when it made
    /// art while an action records ([`Session::note_entry_art`]).
    pub(crate) fn note_step_art(&mut self, step: &StepArt, at: usize, command: &str, params: &mut Value) {
        if self.depth > 1 || !self.journal.notes_art() || moves_history(command) {
            return;
        }
        let Some(st) = self.active() else { return };
        let (doc, art) = (document_of(st), NewArt::made_in(st, &step.before, &HashSet::new()));
        if !art.is_empty()
            && has_room_for_mark(command, params)
            && let Some(mark) = self.journal.mark((self.journal.len(), at), command, params)
        {
            add_mark(params, mark.clone());
            self.step_art.push(BatchStepArt { mark, doc, art });
        }
    }

    /// The next object id of each open document, for [`Session::note_entry_art`] and
    /// [`Session::made_with_type`]: none while no action and no Action Studio list records, and none
    /// for a command that another one runs.
    pub(crate) fn next_art_ids(&self) -> Vec<NextId> {
        let notes = self.depth == 0 && (self.journal.notes_art() || self.action_studio_recording());
        if notes { next_ids(&self.docs) } else { Vec::new() }
    }

    /// What `command` with `params`, about to go in the active document's Action Studio list, made there,
    /// `before` being the next object ids from before it ran: nothing when no type is among it. `steps` is
    /// what the steps of a `command.batch` made, when they are known one by one ([`links_own_steps`]).
    pub(crate) fn made_with_type(&self, command: &str, params: &Value, before: &[NextId], steps: Vec<MadeArt>) -> Vec<MadeArt> {
        if restores_art(command, params) {
            return Vec::new();
        }
        if steps.is_empty() { self.type_made_since(before, None).into_iter().collect() } else { steps }
    }

    /// What step `at` of the batch that runs now, prepared as `step`, made in the active document:
    /// `None` when no type is among it.
    pub(crate) fn step_made_type(&self, step: &StepArt, at: usize) -> Option<MadeArt> {
        self.type_made_since(&step.before, Some(at))
    }

    fn type_made_since(&self, before: &[NextId], step: Option<usize>) -> Option<MadeArt> {
        let st = self.active()?;
        let art = NewArt::made_in(st, before, &HashSet::new());
        let is_type = |id: u64| st.doc.node(NodeId(id)).is_some_and(|node| matches!(node.kind, NodeKind::Text(_)));
        if art.ids().any(is_type) { Some(MadeArt { step, roots: art.roots, inner: art.inner, undone_at: None }) } else { None }
    }

    /// Notes what the journal entry just pushed made in the active document, `before` being the next
    /// object ids ([`next_ids`]) from before its command ran and `from` the journal's length then: art
    /// that an entry since made belongs to that entry.
    pub(crate) fn note_entry_art(&mut self, before: &[NextId], from: usize) {
        if !self.journal.notes_art() {
            return;
        }
        let Some(slot) = self.journal.len().checked_sub(1) else { return };
        let (Some((command, params)), Some(st)) = (self.journal.get(slot), self.active()) else { return };
        let commands = batch_commands(command, params);
        let marks: HashSet<&str> = commands.iter().flat_map(|step| marks_of(&step["params"])).collect();
        let steps = self.step_art.iter().filter(|step| marks.contains(step.mark.as_str())).cloned().collect();
        let art = if restores_art(command, params) {
            NewArt::default()
        } else {
            let skip = (from..slot).filter_map(|n| self.journal.art(n)).flat_map(|entry| entry.art.ids()).collect();
            NewArt::made_in(st, before, &skip)
        };
        let entry = EntryArt { doc: document_of(st), art, steps };
        self.journal.set_art(slot, entry);
    }

    /// The most bytes that [`Session::journal_for_action`] adds to an action set file for the art that
    /// the step `(command, params)` names.
    pub fn action_reference_bytes(command: &str, params: &Value) -> usize {
        let count = |command, params| id_places(command, params).len() + operand_places(command, params).count();
        let own = count(command, params);
        let inner = batch_commands(command, params).iter().map(|step| count(step["command"].as_str().unwrap_or_default(), &step["params"]));
        (own + inner.sum::<usize>()) * REFERENCE_BYTES
    }

    /// Holds the art made by the steps played so far of an action that plays in several batches. The
    /// next `command.batch` plays on from it and adds its own ([`Session::take_action_art`]).
    pub fn set_action_art(&mut self, art: ActionArt) {
        self.action_art = Some(art);
    }

    /// Takes the art [`Session::set_action_art`] gave, with the art the batch since then made.
    pub fn take_action_art(&mut self) -> Option<ActionArt> {
        self.action_art.take()
    }

    /// Starts a batch with any art saved by the preceding batch.
    pub(crate) fn begin_action_batch(&mut self) -> (ActionArt, bool) {
        let earlier = self.action_art.take();
        let paced = earlier.is_some();
        let mut art = earlier.unwrap_or_default();
        art.begin_batch(&self.docs);
        (art, paced)
    }

    /// Saves art and history counts when the action will carry them to another batch.
    pub(crate) fn end_action_batch(&mut self, mut art: ActionArt, paced: bool) {
        self.action_art = paced.then(|| {
            art.history_restores = self.docs.iter().map(|st| (document_of(st), st.history_restores)).collect();
            art.played = true;
            art
        });
    }
}

/// The next object id of each of `docs`.
pub(crate) fn next_ids(docs: &[DocState]) -> Vec<NextId> {
    docs.iter().map(|st| (document_of(st), st.doc.peek_next_id())).collect()
}

/// The marks in the [`MADE_ART`] of a step with `params`.
fn marks_of(params: &Value) -> impl Iterator<Item = &str> {
    params.get(MADE_ART).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str)
}

/// Whether the recorded step `(command, params)` still plays with one more mark. A batch shares its marks with
/// its steps, which have marks of their own. Without a mark, later steps keep the recorded ids of its art.
fn has_room_for_mark(command: &str, params: &Value) -> bool {
    let most = if command == "command.batch" { MAX_ART_MARKS } else { MAX_STEP_MARKS };
    let own = marks_of(params).count() + 1;
    let inner = batch_commands(command, params).iter().map(|step| marks_of(&step["params"]).count()).max();
    own <= most && own + inner.unwrap_or(0) <= MAX_STEP_MARKS
}

fn batch_commands<'a>(command: &str, params: &'a Value) -> &'a [Value] {
    if command != "command.batch" {
        return &[];
    }
    params.get("commands").and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn batch_step_params_mut(params: &mut Value) -> impl Iterator<Item = &mut Value> {
    params.get_mut("commands").and_then(Value::as_array_mut).into_iter().flatten().filter_map(|step| step.get_mut("params"))
}

fn mark_name(mark: &str) -> &str {
    mark.strip_prefix('+').unwrap_or(mark)
}

/// Gives the copy of a step, with `params`, marks of its own: the steps that name the art of the
/// original go on naming it. In the copy of a `command.batch`, the steps that name art made in the
/// batch name the art of the copy. It is an error when the system gives no random numbers.
pub fn rename_marks(params: &mut Value) -> Result<(), String> {
    let key = getrandom::u64().map_err(|e| format!("no random numbers ({e})"))?;
    let name = |mark: &str| (mark_name(mark).to_owned(), mark_of(key, &mark_name(mark)));
    let mut renamed: HashMap<String, String> = marks_of(params).map(name).collect();
    for step in batch_step_params_mut(params) {
        renamed.extend(marks_of(step).map(name));
    }
    rename_step_marks(params, &renamed);
    for step in batch_step_params_mut(params) {
        rename_step_marks(step, &renamed);
    }
    Ok(())
}

/// The mark for `what`: 16 hex digits, other ones with another `key`.
pub(crate) fn mark_of(key: u64, what: &impl Hash) -> String {
    let mut hasher = DefaultHasher::new();
    (key, what).hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn rename_step_marks(params: &mut Value, renamed: &HashMap<String, String>) {
    for value in params.get_mut(MADE_ART).and_then(Value::as_array_mut).into_iter().flatten() {
        let Some(mark) = value.as_str() else { continue };
        if let Some(name) = renamed.get(mark_name(mark)) {
            let prefix = if mark.starts_with('+') { "+" } else { "" };
            *value = Value::String(format!("{prefix}{name}"));
        }
    }
    for value in params.get_mut(PICKED_ART).and_then(Value::as_object_mut).into_iter().flat_map(Map::values_mut) {
        let Some((mark, place)) = value.as_str().and_then(|reference| reference.split_once(':')) else { continue };
        if let Some(name) = renamed.get(mark) {
            *value = Value::String(format!("{name}:{place}"));
        }
    }
}

/// Whether the step's ids can name art in the current document.
fn names_document_art(command: &str, params: &Value) -> bool {
    !command.starts_with("history.") && params.get("sourceDocument").is_none()
}

/// Whether a replay of the command leaves out what it finds at `place` when that is not among its targets: the
/// gradient mesh points a paint or an opacity goes to.
fn leaves_out_unmade(command: &str, place: &str) -> bool {
    PAINTS_MESH_POINTS.contains(&command) && place.starts_with("/meshPoints/")
}

fn single_id(params: &Value, key: &str) -> Option<(String, u64)> {
    params.get(key).and_then(Value::as_u64).map(|id| (format!("/{key}"), id))
}

/// The JSON pointers and values of the step's main ids.
fn id_places(command: &str, params: &Value) -> Vec<(String, u64)> {
    if !names_document_art(command, params) {
        return Vec::new();
    }
    let list = |key: &str| {
        let ids = params.get(key).and_then(Value::as_array).into_iter().flatten().enumerate();
        ids.filter_map(|(i, id)| Some((format!("/{key}/{i}"), id.as_u64()?))).collect::<Vec<_>>()
    };
    let items = |key: &str| {
        let items = params.get(key).and_then(Value::as_array).into_iter().flatten().enumerate();
        items.filter_map(|(i, item)| Some((format!("/{key}/{i}/id"), item.get("id")?.as_u64()?))).collect::<Vec<_>>()
    };
    // The type that a step on the Type tool's selection changed, in the commands that name it in an object of its own.
    let selected = params.get(SELECTED_TEXT);
    let frames = selected.and_then(|text| text.get("ids")).and_then(Value::as_array).into_iter().flatten().enumerate();
    let frames = frames.filter_map(|(i, id)| Some((format!("/{SELECTED_TEXT}/ids/{i}"), id.as_u64()?)));
    let frame = selected.and_then(|text| Some((format!("/{SELECTED_TEXT}/id"), text.get("id")?.as_u64()?)));
    let single = ID_KEYS.into_iter().filter_map(|key| single_id(params, key)).chain(frame).chain(frames);
    single.chain(ID_LIST_KEYS.into_iter().flat_map(list)).chain(ITEM_LIST_KEYS.into_iter().flat_map(items)).collect()
}

/// Whether the command uses a numeric operand as an id of artwork or a layer.
fn art_operand(command: &str, key: &str) -> bool {
    match (key, command) {
        // Other paths name files or describe geometry.
        // symbol.instance.setAppearance, symbol.instance.selectPart and symbol.replace use child indices.
        ("path", _) => matches!(command, "text.createInPath" | "type.fitTextToPath" | "object.objectsOnPath.attach"),
        // Action Studio uses entry and group ids from its own list.
        ("target", "actionStudio.group") | ("parent", "actionStudio.move") => false,
        _ => true,
    }
}

/// The JSON pointers and values of the step's single object and layer operands, of the neighbors it lists, and of the
/// paths whose edges those lie on.
fn operand_places<'a>(command: &'a str, params: &'a Value) -> impl Iterator<Item = (String, u64)> + 'a {
    let plain = OPERAND_KEYS
        .into_iter()
        .filter(move |key| names_document_art(command, params) && art_operand(command, key))
        .filter_map(|key| single_id(params, key));
    let objects = OPERAND_OBJECT_KEYS
        .into_iter()
        .filter(move |_| names_document_art(command, params))
        .filter_map(move |(key, id)| Some((format!("/{key}/{id}"), params.get(key)?.get(id)?.as_u64()?)));
    let neighbors = params.get(NEIGHBOR_LIST_KEY).filter(|_| names_document_art(command, params));
    let neighbors = neighbors.and_then(Value::as_array).into_iter().flatten().enumerate();
    let neighbors = neighbors.filter_map(|(i, item)| Some((format!("/{NEIGHBOR_LIST_KEY}/{i}/id"), item.get("id")?.as_u64()?)));
    plain.chain(objects).chain(neighbors).chain(edge_places(command, params))
}

/// The JSON pointers and values of the paths whose edges the step's neighbors lie on: the third entry of each list in
/// `onEdges`.
fn edge_places<'a>(command: &'a str, params: &'a Value) -> impl Iterator<Item = (String, u64)> + 'a {
    let keys = ["with", NEIGHBOR_LIST_KEY].into_iter().filter(move |_| names_document_art(command, params));
    keys.flat_map(move |key| {
        let items = params.get(key).and_then(Value::as_array).into_iter().flatten().enumerate();
        items.flat_map(move |(i, item)| {
            let entries = item.get("onEdges").and_then(Value::as_array).into_iter().flatten().enumerate();
            entries.filter_map(move |(j, entry)| Some((format!("/{key}/{i}/onEdges/{j}/2"), entry.get(2)?.as_u64()?)))
        })
    })
}

/// Marks each of `steps`, the entries of `journal` that an action records with their numbers, that
/// made art a later one names, and gives the later one its references. The steps of a `command.batch`
/// count as steps of their own.
pub(crate) fn link(journal: &Journal, steps: &mut [(usize, (String, Value))]) {
    let mut origins = Origins::default();
    let mut doc = None;
    let mut entry_marks: Vec<Option<String>> = vec![None; steps.len()];
    for (at, (n, step)) in steps.iter_mut().enumerate() {
        let art = journal.art(*n);
        doc = art.map(|entry| entry.doc).or(doc);
        let Some(doc) = doc else { continue };
        origins.link_step(doc, step, art);
        if let Some(entry) = art.filter(|entry| !entry.art.is_empty())
            && has_room_for_mark(&step.0, &step.1)
            && let Some(mark) = journal.mark((*n, 0), &step.0, &step.1)
        {
            origins.add(entry.doc, &entry.art, &mark);
            entry_marks[at] = Some(mark);
        }
        // The art of a batch's step has the step's mark.
        for made in art.into_iter().flat_map(|entry| &entry.steps) {
            origins.add(made.doc, &made.art, &made.mark);
        }
    }
    for ((n, (_, params)), mark) in steps.iter_mut().zip(entry_marks) {
        if let Some(mark) = mark.filter(|mark| origins.named.contains(mark)) {
            add_mark(params, mark);
        }
        if let Some(entry) = journal.art(*n) {
            let unused = entry.steps.iter().map(|made| made.mark.as_str()).filter(|mark| !origins.named.contains(*mark)).collect();
            remove_unused_marks(params, &unused);
        }
    }
}

/// Removes unused recording marks from the steps of a batch.
fn remove_unused_marks(params: &mut Value, unused: &HashSet<&str>) {
    if unused.is_empty() {
        return;
    }
    for fields in batch_step_params_mut(params).filter_map(Value::as_object_mut) {
        let Some(marks) = fields.get_mut(MADE_ART).and_then(Value::as_array_mut) else { continue };
        marks.retain(|mark| !mark.as_str().is_some_and(|mark| unused.contains(mark)));
        if marks.is_empty() {
            fields.remove(MADE_ART);
        }
    }
}

/// Where the art of the recorded steps so far comes from: the reference ([`PICKED_ART`]) to each
/// object by its document and id, and the marks that a step names.
#[derive(Default)]
struct Origins {
    references: HashMap<(DocumentKey, u64), (String, String)>,
    named: HashSet<String>,
}

impl Origins {
    /// Adds the objects of `art`, made in `doc` by the step with `mark`.
    fn add(&mut self, doc: DocumentKey, art: &NewArt, mark: &str) {
        for (kind, ids) in [("", &art.roots), ("in:", &art.inner)] {
            let places = ids.iter().enumerate().map(|(n, id)| ((doc, *id), (mark.to_owned(), format!("{kind}{n}/{}", ids.len()))));
            self.references.extend(places);
        }
    }

    /// Gives the journaled step `(command, params)`, or each step of a `command.batch`, its references
    /// to the art of the steps before it in `doc`. The steps of a batch that can change the active
    /// document and those of a batch with `discard: true` get none. `art` is what the entry made.
    fn link_step(&mut self, doc: DocumentKey, (command, params): &mut (String, Value), art: Option<&EntryArt>) {
        if command != "command.batch" {
            return self.refer(doc, command, params);
        }
        if params["discard"] == true {
            return;
        }
        let Some(steps) = params.get_mut("commands").and_then(Value::as_array_mut) else { return };
        if steps.iter().any(|step| changes_document(step["command"].as_str().unwrap_or_default())) {
            return;
        }
        let made: HashMap<&str, &BatchStepArt> = art.into_iter().flat_map(|entry| &entry.steps).map(|made| (made.mark.as_str(), made)).collect();
        for step in steps {
            let command = step["command"].as_str().unwrap_or_default().to_owned();
            if let Some(params) = step.get_mut("params") {
                self.refer(doc, &command, params);
                for made in marks_of(params).filter_map(|mark| made.get(mark)) {
                    self.add(made.doc, &made.art, &made.mark);
                }
            }
        }
    }

    /// Links the step ([`link_to_origins`]) to the art that earlier steps made in `doc`.
    fn refer(&mut self, doc: DocumentKey, command: &str, params: &mut Value) {
        if !self.references.is_empty() {
            link_to_origins(command, params, &mut self.named, |id| self.references.get(&(doc, id)));
        }
    }
}

/// Gives the step its references ([`PICKED_ART`]) when all its main ids have origins, and adds their
/// marks to `named`. Each operand links on its own. `origin` gives the mark of the step that made an
/// object and the object's place in what it made. Keeps any references already recorded on the step.
fn link_to_origins<'a>(command: &str, params: &mut Value, named: &mut HashSet<String>, origin: impl Fn(u64) -> Option<&'a (String, String)>) {
    if params.get(PICKED_ART).is_some() {
        return;
    }
    let find = |(pointer, id): (String, u64)| Some((pointer, origin(id)?));
    let picked: Option<Vec<_>> = id_places(command, params).into_iter().map(&find).collect();
    let Some(picked) = picked else { return };
    let mut references = Map::new();
    for (pointer, (mark, place)) in picked.into_iter().chain(operand_places(command, params).filter_map(&find)) {
        references.insert(pointer, Value::String(format!("{mark}:{place}")));
        named.insert(mark.clone());
    }
    if !references.is_empty() {
        params[PICKED_ART] = Value::Object(references);
    }
}

/// Whether a later step of the batch `steps` can name type that an earlier one made as the Type tool's
/// selection. A batch that can change the active document links none of its steps.
pub(crate) fn links_own_steps(steps: &[Value]) -> bool {
    steps.iter().any(|step| step["params"][TYPE_SELECTION] == true)
        && !steps.iter().any(|step| changes_document(step["command"].as_str().unwrap_or_default()))
}

/// The type that the entries of an Action Studio item and their steps make, for the later steps of the
/// item that name it.
#[derive(Default)]
pub(crate) struct StudioOrigins<'a> {
    /// The makers of the objects with each id: after an Undo, a later object can have the same one.
    makers: HashMap<u64, Vec<StudioMaker<'a>>>,
    /// The mark of each maker, and the places of its steps.
    marks: Vec<(String, std::ops::Range<usize>)>,
    /// The marks that a step names.
    named: HashSet<String>,
}

/// What made an object: the entry, all that it made at once, and the mark and place of the object.
struct StudioMaker<'a> {
    entry: u64,
    made: &'a MadeArt,
    reference: (String, String),
}

impl<'a> StudioOrigins<'a> {
    /// Gives the `params` of a step of the entry `entry` its references to the type of earlier steps,
    /// when it names that type as the Type tool's selection.
    pub(crate) fn refer(&mut self, entry: u64, command: &str, params: &mut Value) {
        if params[TYPE_SELECTION] == true && !self.makers.is_empty() {
            let maker = |id| self.makers.get(&id)?.iter().rev().find(|maker| maker.made.is_named_in(maker.entry, entry));
            link_to_origins(command, params, &mut self.named, |id| maker(id).map(|maker| &maker.reference));
        }
    }

    /// Adds what `entry` made, or its step `step` when it is a `command.batch`. The steps of `steps`
    /// from `from` on made it.
    pub(crate) fn add(&mut self, entry: &'a LiveEntry, step: Option<usize>, steps: &[(Value, bool)], from: usize) {
        let own = &steps[from..];
        let fits = |(step, _): &(Value, bool)| has_room_for_mark(step["command"].as_str().unwrap_or_default(), &step["params"]);
        let Some(made) = entry.made.iter().find(|made| made.step == step) else { return };
        if own.is_empty() || !own.iter().all(fits) {
            return;
        }
        let mark = mark_of(entry.id, &("Action Studio", step));
        for (kind, ids) in [("", &made.roots), ("in:", &made.inner)] {
            for (n, id) in ids.iter().enumerate() {
                let reference = (mark.clone(), format!("{kind}{n}/{}", ids.len()));
                self.makers.entry(*id).or_default().push(StudioMaker { entry: entry.id, made, reference });
            }
        }
        self.marks.push((mark, from..steps.len()));
    }

    /// Marks the steps whose type a later step names.
    pub(crate) fn mark(self, steps: &mut [(Value, bool)]) {
        for (mark, places) in self.marks.into_iter().filter(|(mark, _)| self.named.contains(mark)) {
            let shared = json!({ (MADE_ART): [mark] });
            for (at, (step, _)) in steps[places].iter_mut().enumerate() {
                share_marks(&shared, &mut step["params"], at);
            }
        }
    }
}

/// Drops the references of `params` whose ids were taken out of them. `recorded` is the params before.
pub(crate) fn drop_removed_references(params: &mut Value, recorded: &Value) {
    let Some(mut picked) = params.get(PICKED_ART).and_then(Value::as_object).cloned() else { return };
    picked.retain(|place, _| params.pointer(place).is_some() || recorded.pointer(place).is_none());
    let Some(fields) = params.as_object_mut() else { return };
    if picked.is_empty() {
        fields.remove(PICKED_ART);
    } else {
        fields.insert(PICKED_ART.into(), Value::Object(picked));
    }
}

/// `params` of a step without its marks and references, which the command it runs does not read; none
/// when it has neither.
pub(crate) fn without_references(params: &Value) -> Option<Value> {
    let fields = params.as_object().filter(|fields| fields.contains_key(MADE_ART) || fields.contains_key(PICKED_ART))?;
    let mut fields = fields.clone();
    fields.remove(MADE_ART);
    fields.remove(PICKED_ART);
    Some(Value::Object(fields))
}

/// The art a marked step made in this run.
#[derive(Clone, Debug)]
struct Made {
    /// The document it is in.
    doc: DocumentKey,
    /// The next object ids ([`next_ids`]) before the step, and the document's after it.
    before: Vec<NextId>,
    next: u64,
    art: NewArt,
}

/// The art the marked steps of a playing action have made so far.
#[derive(Clone, Debug, Default)]
pub struct ActionArt {
    made: HashMap<String, Made>,
    /// The history restore count of each document at the end of the preceding batch.
    history_restores: HashMap<DocumentKey, u64>,
    /// The marks of the steps that ran in the batch that plays now.
    in_batch: HashSet<String>,
    /// A batch of the action has played.
    played: bool,
}

/// The marks and references of the step about to run ([`ActionArt::prepare`]).
#[derive(Default)]
pub(crate) struct StepArt {
    marks: Option<Value>,
    picked: Option<Value>,
    /// The next object ids ([`next_ids`]) before the step.
    before: Vec<NextId>,
}

impl StepArt {
    /// Copies the original request with only its referenced ids replaced by the current ids.
    pub(crate) fn resolved_request(&self, requested: &Value, prepared: &Value) -> Option<Value> {
        let picked = self.picked.as_ref()?.as_object().filter(|picked| !picked.is_empty())?;
        let mut requested = requested.clone();
        for place in picked.keys() {
            if let (Some(old), Some(new)) = (requested.pointer_mut(place), prepared.pointer(place)) {
                old.clone_from(new);
            }
        }
        Some(requested)
    }
}

impl ActionArt {
    /// Whether a batch of the action has played, so that the next one continues it.
    pub(crate) fn has_played(&self) -> bool {
        self.played
    }

    /// Clones the params of a step of the next batch and resolves its art references as that batch would.
    /// Returns `None` if preparation fails.
    pub fn step_params(&self, s: &Session, command: &str, params: &Value) -> Option<Value> {
        let mut params = params.clone();
        if self.restored(&s.docs).is_empty() {
            self.prepare(s, command, &mut params).ok()?;
        } else {
            let mut art = self.clone();
            art.begin_batch(&s.docs);
            art.prepare(s, command, &mut params).ok()?;
        }
        Some(params)
    }

    /// The documents whose history changed since the preceding batch.
    fn restored(&self, docs: &[DocState]) -> HashSet<DocumentKey> {
        let changed = |st: &DocState| self.history_restores.get(&document_of(st)).is_some_and(|before| *before != st.history_restores);
        docs.iter().filter(|st| changed(st)).map(document_of).collect()
    }

    /// Drops art from documents whose history changed between batches.
    fn begin_batch(&mut self, docs: &[DocState]) {
        self.in_batch.clear();
        let restored = self.restored(docs);
        if !restored.is_empty() {
            self.made.retain(|_, made| !restored.contains(&made.doc));
        }
    }

    /// Takes the marks and references out of the `params` of a step of `command` about to run in `s` and
    /// puts the ids of this run in place of the recorded ones. An error says why the art the step names
    /// is not there, and then the step does not run.
    pub(crate) fn prepare(&self, s: &Session, command: &str, params: &mut Value) -> Result<StepArt, String> {
        let Some(fields) = params.as_object_mut() else { return Ok(StepArt::default()) };
        let (marks, picked) = (fields.remove(MADE_ART), fields.remove(PICKED_ART));
        if let Some(marks) = &marks
            && valid_marks(marks, MAX_STEP_MARKS).is_none()
        {
            return Err(format!(
                "`{MADE_ART}` must be a list of strings of at most {MAX_ART_MARK_BYTES} bytes, at most {MAX_ART_MARKS} for a batch and {MAX_STEP_MARKS} for a step"
            ));
        }
        if let Some(picked) = &picked {
            let picked = picked.as_object().ok_or_else(|| format!("`{PICKED_ART}` must be an object"))?;
            let places: HashSet<String> =
                id_places(command, params).into_iter().chain(operand_places(command, params)).map(|(place, _)| place).collect();
            for (place, reference) in picked {
                let id = match self.id_of(s.active().map(document_of), reference) {
                    // No object has the id 0, so the command leaves the entry out.
                    Err(_) if leaves_out_unmade(command, place) && reference.as_str().and_then(parse_reference).is_some() => 0,
                    id => id?,
                };
                let recorded = params.pointer_mut(place).filter(|_| places.contains(place));
                *recorded.ok_or_else(|| format!("`{PICKED_ART}` names `{place}`, which holds no object id"))? = json!(id);
            }
        }
        Ok(StepArt { marks, picked, before: next_ids(&s.docs) })
    }

    /// The object that `reference` ([`PICKED_ART`]) names, which must be in the document `doc`.
    fn id_of(&self, doc: Option<DocumentKey>, reference: &Value) -> Result<u64, String> {
        let Some((mark, inside, n, count)) = reference.as_str().and_then(parse_reference) else {
            return Err(format!("`{PICKED_ART}` holds {reference}, which is not a reference to a step's art"));
        };
        let made = self
            .made
            .get(mark)
            .ok_or("it acts on art made by a step that did not run before it: that step is turned off, deleted or after this one")?;
        if doc != Some(made.doc) {
            return Err("it acts on art an earlier step made in another document, or before this one was reverted".into());
        }
        let ids = if inside { &made.art.inner } else { &made.art.roots };
        // With another number of objects, the same place can be other art.
        match ids.get(n) {
            Some(id) if ids.len() == count => Ok(*id),
            _ => Err(format!("it acts on art of an earlier step that made another number of objects ({}, and {count} when recorded)", ids.len())),
        }
    }

    /// Notes the art that the step prepared as `step` made, after it ran in `s`.
    pub(crate) fn ran(&mut self, s: &Session, command: &str, step: &StepArt) {
        let marks = step.marks.iter().filter_map(Value::as_array).flatten().filter_map(Value::as_str);
        let marks: Vec<(&str, bool)> = marks.map(|mark| mark.strip_prefix('+').map_or((mark, false), |key| (key, true))).collect();
        // After an Undo, a step that makes objects gives them the ids of the ones undone.
        if !moves_history(command) {
            let next = next_ids(&s.docs);
            self.made.retain(|key, made| {
                let ids = next_in(&step.before, made.doc).zip(next_in(&next, made.doc));
                let reused = ids.is_some_and(|(before, after)| before < made.next && after > before);
                !reused || marks.iter().any(|(mark, _)| mark == key)
            });
        }
        let Some(st) = s.active() else { return };
        for (key, goes_on) in marks {
            self.in_batch.insert(key.to_owned());
            let began = self.made.remove(key).filter(|_| goes_on);
            let before = began.map_or_else(|| step.before.clone(), |made| made.before);
            // As recorded: the objects the steps made in the document active after them.
            let art = NewArt::made_in(st, &before, &HashSet::new());
            self.made.insert(key.to_owned(), Made { doc: document_of(st), before, next: st.doc.peek_next_id(), art });
        }
    }

    /// Gives `params`, a step's journal entry in the batch that plays now, its marks again, and its
    /// references when the steps that made the art are in the same batch: a replay of the entry finds
    /// no other steps, and the ids in it are those of this run. When an earlier batch made the type that
    /// a step of `command` took as the Type tool's selection, the entry says so with [`TYPE_SELECTION`]
    /// in place of the references: an action that records the playback then names the type only when
    /// it records the step that made it too.
    pub(crate) fn keep_references(&self, command: &str, params: &mut Value, step: &StepArt) {
        let Some(params) = params.as_object_mut() else { return };
        let here = |reference: &Value| reference.as_str().and_then(parse_reference).is_some_and(|(mark, ..)| self.in_batch.contains(mark));
        if let Some(marks) = &step.marks {
            params.insert(MADE_ART.into(), marks.clone());
        }
        let Some(picked) = step.picked.as_ref().and_then(Value::as_object) else { return };
        if picked.values().all(here) {
            params.insert(PICKED_ART.into(), Value::Object(picked.clone()));
        } else if picked_as_selection(command, picked) {
            params.insert(TYPE_SELECTION.into(), Value::Bool(true));
        }
    }
}

/// The mark, whether it is an object inside the art, its place and the count of a reference
/// ([`PICKED_ART`]).
fn parse_reference(reference: &str) -> Option<(&str, bool, usize, usize)> {
    let (mark, place) = reference.split_once(':')?;
    let (inside, place) = place.strip_prefix("in:").map_or((false, place), |place| (true, place));
    let (n, count) = place.split_once('/')?;
    Some((mark, inside, n.parse().ok()?, count.parse().ok()?))
}
