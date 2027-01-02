//! Action Studio: the active document's list of commands recorded as they run, shown by the
//! Action Studio panel ([`vectorcraft_doc::ActionStudio`]). The list lives with the session, is
//! not an undo step, and is not saved with the document. These commands are not journaled: an
//! action or a replay naming entries by id would name another document's list.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{AnchorRef, Document, LiveEntry, Lock, NodeId, SavedSelection, Selection};

use super::relative_point::RelativePoint;
use super::{CommandSpec, Result, Session, bad, cmd, has_doc, switch_or, text_param, u64_req};
use crate::action_art::StudioOrigins;

/// Register the Action Studio commands.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "actionStudio.list",
            "Action Studio List",
            [],
            None,
            "{} the active document's Action Studio list and its settings: the recorded entries and groups in order (each entry: {id, name, command, params, lock: none|history|full, pauseType, hotkey?, ranOnStroke?: id of the preceding hand-drawn stroke entry that the command ran on}; each group: {id, name, lock, collapsed, hotkey?, children}), plus {limit, recordingPaused} → {actionStudio}",
            has_doc,
            list
        ),
        cmd!(
            query "actionStudio.rename",
            "Rename Action Studio Entry",
            [],
            None,
            "{id: an entry's or a group's id, name: string (not empty after spaces at the ends are removed)} rename the entry or group in the Action Studio list. An unknown id or an empty name is an error and changes nothing → {id, name}",
            has_doc,
            rename
        ),
        cmd!(
            query "actionStudio.setLock",
            "Set Action Studio Lock",
            [],
            None,
            "{id: an entry's or a group's id, lock: none|history|full} or {items: [entry or group id…] (at least one), lock} set the lock of the item or of all the listed items at once: none leaves it removable; history keeps it when the list is full, while manual deletion, rearrangement, grouping and editing remain allowed; full also protects it from clearing, manual deletion, moves, grouping and parameter edits. A group's lock goes to all its entries; one of them unlocked on its own can be changed and deleted while the group stays locked. Unlocking applies the history limit, which can remove the item. An unknown id or lock is an error and changes nothing, and so is `id` together with `items` → {id, lock} or {items, lock}",
            has_doc,
            set_lock
        ),
        cmd!(
            query "actionStudio.setPauseType",
            "Pause Recording a Command Type",
            [],
            None,
            "{id: an entry's id, paused?: bool (default true), sameType?: bool (default false)} tick or untick the entry's field that pauses recording commands of its type: while any entry of a type is ticked, new commands of that type are not recorded. With paused false, sameType true unticks every entry of the type at once, so its recording resumes. The history limit does not remove a ticked entry. Unticking applies the history limit, which can remove the entries. An unknown id is an error, and so is sameType true while paused is true → {id, paused}",
            has_doc,
            set_pause_type
        ),
        cmd!(
            query "actionStudio.clearPauseTypes",
            "Resume Recording All Command Types",
            [],
            None,
            "{} untick every entry's pause-recording field, so no command type is paused. Unticking applies the history limit, which can remove those entries → {cleared: true}",
            has_doc,
            clear_pause_types
        ),
        cmd!(
            query "actionStudio.delete",
            "Delete Action Studio Entry",
            [],
            None,
            "{id: an entry's or a group's id} delete the item from the Action Studio list. A locked item stays, and so does a group holding a locked entry; a group left with fewer than two entries is disbanded, unless it is locked. An unknown id is an error → {deleted: whether the item went}",
            has_doc,
            delete
        ),
        cmd!(
            query "actionStudio.clear",
            "Clear Action Studio List",
            [],
            None,
            "{} clear the Action Studio list, keeping only locked entries and groups → {cleared: true}",
            has_doc,
            clear
        ),
        cmd!(
            query "actionStudio.move",
            "Move Action Studio Entry",
            [],
            None,
            "{id: an entry's or a group's id, parent?: a group's id (omitted: the top level), index: the place among that level's entries} move the item in the Action Studio list. Locked items do not move, and nothing moves into a locked group from outside; a group left with fewer than two entries is disbanded, unless it is locked; a group cannot go inside a group. An unknown id is an error → {moved: whether the item moved}",
            has_doc,
            move_item
        ),
        cmd!(
            query "actionStudio.group",
            "Group Action Studio Entries",
            [],
            None,
            "{id: an entry's id, target: an entry's id} drop the entry on the target entry: the pair becomes a group (or the entry joins the target's group). Locked entries neither move nor are grouped onto. An unknown id is an error → {group: the group's id, or null when they could not be grouped}",
            has_doc,
            group
        ),
        cmd!(
            query "actionStudio.setCollapsed",
            "Collapse Action Studio Group",
            [],
            None,
            "{id: a group's id, collapsed?: bool (default true)} collapse or expand the group in the Action Studio list. An unknown id is an error → {id, collapsed}",
            has_doc,
            set_collapsed
        ),
        cmd!(
            query "actionStudio.play",
            "Play Action Studio Entry",
            [],
            None,
            "{id: an entry's or a group's id} play the entry (its one command) or the group (its entries in order) as one batch: one undo step, as the Actions panel plays an action. An unknown id, or one with nothing to play, is an error → the batch's result",
            has_doc,
            play
        ),
        cmd!(
            query "actionStudio.steps",
            "Action Studio Steps",
            [],
            None,
            "{id: an entry's or a group's id} the steps the item plays, in order (what saving it as an action records): [{command, params}], with the item's name → {name, steps}",
            has_doc,
            steps
        ),
        cmd!(
            query "actionStudio.setRecording",
            "Pause Action Studio Recording",
            [],
            None,
            "{paused?: bool (default true)} pause or resume recording commands into the Action Studio list → {recordingPaused}",
            has_doc,
            set_recording
        ),
        cmd!(
            query "actionStudio.setLimit",
            "Set Action Studio History Limit",
            [],
            None,
            "{limit: a count of entries (0..=100000)} set the history limit, removing the oldest removable entries first. Entries protected by locks or ticked pause fields are exempt, even at a limit of 0. A negative, out-of-range or non-numeric limit is an error → {limit}",
            has_doc,
            set_limit
        ),
        cmd!(
            query "actionStudio.setHotkey",
            "Set Action Studio Function Key",
            [],
            None,
            "{id: an entry's or a group's id, hotkey?: a function key in F9..=F12 (empty or omitted clears it)} assign the key that plays the entry or group. An unknown id is an error → {id, hotkey}",
            has_doc,
            set_hotkey
        ),
        cmd!(
            query "actionStudio.setParams",
            "Set Action Studio Entry Params",
            [],
            None,
            "{id: an entry's id, params: an object of params} replace what playing the entry replays with `params`. A group id, an unknown id, missing or non-object params, or a locked entry is an error → {id}",
            has_doc,
            set_params
        ),
    ]
}

fn live<'a>(s: &'a mut Session, _cmd: &str) -> Result<&'a mut vectorcraft_doc::ActionStudio> {
    Ok(std::sync::Arc::make_mut(&mut s.doc_mut()?.action_studio))
}

fn lock_param(p: &Value, cmd: &str) -> Result<Lock> {
    match text_param(p, "lock", cmd)? {
        Some("none") => Ok(Lock::None),
        Some("history") => Ok(Lock::History),
        Some("full") => Ok(Lock::Full),
        _ => Err(bad(cmd, "`lock` must be none, history or full")),
    }
}

fn lock_name(lock: Lock) -> &'static str {
    match lock {
        Lock::None => "none",
        Lock::History => "history",
        Lock::Full => "full",
    }
}

fn list(s: &mut Session, _p: &Value) -> Result<Value> {
    let live = &s.doc()?.action_studio;
    Ok(json!({ "actionStudio": serde_json::to_value(live).unwrap_or(Value::Null) }))
}

fn rename(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "actionStudio.rename";
    let id = u64_req(p, "id", C)?;
    let name = text_param(p, "name", C)?.unwrap_or_default();
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(bad(C, "`name` must not be empty"));
    }
    if !live(s, C)?.rename(id, name.clone()) {
        return Err(bad(C, format!("no Action Studio item {id}")));
    }
    Ok(json!({ "id": id, "name": name }))
}

fn set_lock(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "actionStudio.setLock";
    let several = p.get("items").is_some();
    let ids = if several { item_ids(p, C)? } else { vec![u64_req(p, "id", C)?] };
    let lock = lock_param(p, C)?;
    live(s, C)?.set_locks(&ids, lock).map_err(|id| bad(C, format!("no Action Studio item {id}")))?;
    let lock = lock_name(lock);
    Ok(if several { json!({ "items": ids, "lock": lock }) } else { json!({ "id": ids[0], "lock": lock }) })
}

/// Read Action Studio item IDs. A params description with both `id` and `ids` makes `id`
/// an alias for `ids`, so validation checks both as artwork object IDs. Use `items` here.
fn item_ids(p: &Value, cmd: &str) -> Result<Vec<u64>> {
    if p.get("id").is_some() {
        return Err(bad(cmd, "give `id` or `items`, not both"));
    }
    let ids = p.get("items").and_then(Value::as_array).filter(|ids| !ids.is_empty());
    let ids = ids.ok_or_else(|| bad(cmd, "`items` must be a list of at least one entry or group id"))?;
    ids.iter().map(|id| id.as_u64().ok_or_else(|| bad(cmd, "each of `items` must be a whole number"))).collect()
}

fn set_pause_type(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "actionStudio.setPauseType";
    let id = u64_req(p, "id", C)?;
    let paused = switch_or(p, "paused", true, C)?;
    let same_type = switch_or(p, "sameType", false, C)?;
    if same_type && paused {
        return Err(bad(C, "`sameType` resumes a command type: give `paused` false with it"));
    }
    let live = live(s, C)?;
    let found = if same_type { live.resume_type(id) } else { live.set_pause_type(id, paused) };
    if !found {
        return Err(bad(C, format!("no Action Studio entry {id}")));
    }
    Ok(json!({ "id": id, "paused": paused }))
}

fn clear_pause_types(s: &mut Session, _p: &Value) -> Result<Value> {
    live(s, "actionStudio.clearPauseTypes")?.clear_pause_types();
    Ok(json!({ "cleared": true }))
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "actionStudio.delete";
    let id = u64_req(p, "id", C)?;
    let live = live(s, C)?;
    if live.find_entry(id).is_none() && live.find_group(id).is_none() {
        return Err(bad(C, format!("no Action Studio item {id}")));
    }
    Ok(json!({ "deleted": live.delete(id) }))
}

fn clear(s: &mut Session, _p: &Value) -> Result<Value> {
    live(s, "actionStudio.clear")?.clear();
    Ok(json!({ "cleared": true }))
}

fn move_item(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "actionStudio.move";
    let id = u64_req(p, "id", C)?;
    let parent = match p.get("parent") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().ok_or_else(|| bad(C, "`parent` must be a group id"))?),
    };
    let index = p.get("index").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()).ok_or_else(|| bad(C, "`index` must be a count"))?;
    let live = live(s, C)?;
    if live.find_entry(id).is_none() && live.find_group(id).is_none() {
        return Err(bad(C, format!("no Action Studio item {id}")));
    }
    Ok(json!({ "moved": live.move_to(id, parent, index) }))
}

fn group(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "actionStudio.group";
    let id = u64_req(p, "id", C)?;
    let target = u64_req(p, "target", C)?;
    let live = live(s, C)?;
    if live.find_entry(id).is_none() || live.find_entry(target).is_none() {
        return Err(bad(C, format!("no Action Studio entry {id} or {target}")));
    }
    Ok(json!({ "group": live.group_onto(id, target) }))
}

fn set_collapsed(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "actionStudio.setCollapsed";
    let id = u64_req(p, "id", C)?;
    let collapsed = switch_or(p, "collapsed", true, C)?;
    if !live(s, C)?.set_collapsed(id, collapsed) {
        return Err(bad(C, format!("no Action Studio group {id}")));
    }
    Ok(json!({ "id": id, "collapsed": collapsed }))
}

/// Step-level flags the batch runner reads beside `command`/`params`, kept when a
/// recorded step flattens so playback treats it as the recorded run did.
const STEP_FLAGS: [&str; 3] = ["standalonePaints", crate::cmd::fileio::RESTORED_SELECTION, crate::cmd::fileio::KEEP_NEW_ART_PAINTS];

/// `command` with `params`, drawn by hand while Select Newly Drawn Objects is off, as the list
/// records it with the preference on. The `select: false` of a drawing and the steps that restore
/// the selection after it go, so later entries act on the new art. Restoring steps before the first
/// drawing stay, since they can set up Draw Behind. With no drawing, all restoring steps go.
/// A shape trail becomes the batch it was.
pub(crate) fn selecting_new_art(command: &str, mut params: Value) -> (&str, Value) {
    let command = if command == "shape.drawTrail" { "command.batch" } else { command };
    if command != "command.batch" {
        crate::tooling::select_on_shape_draw(command, &mut params);
    } else if let Some(steps) = params.get_mut("commands").and_then(Value::as_array_mut) {
        let mut before_draw = steps
            .iter()
            .position(|step| {
                let command = step["command"].as_str().unwrap_or_default();
                let draw = if command == "perspective.draw" { step["params"]["command"].as_str().unwrap_or_default() } else { command };
                crate::tooling::draws_selectable_art(draw) || STROKES.contains(&command)
            })
            .unwrap_or_default();
        steps.retain(|step| {
            let keep = before_draw > 0 || step[crate::cmd::fileio::RESTORED_SELECTION] != true;
            before_draw = before_draw.saturating_sub(1);
            keep
        });
        // A step of its own (`standalonePaints`) is a drawing on show or a command run on it. The
        // restoring steps put its selection back, so any `select: false` in it is the command's own.
        for step in steps.iter_mut().filter(|step| step["standalonePaints"] != true) {
            let id = step["command"].as_str().unwrap_or_default().to_string();
            if let Some(params) = step.get_mut("params") {
                crate::tooling::select_on_shape_draw(&id, params);
            }
        }
    }
    (command, params)
}

/// The commands of the tools with a Keep Selected option: the Pencil, the Paintbrush and the Blob Brush.
const STROKES: [&str; 3] = ["path.freehand", "brush.freehand", "path.blob"];

/// Is `command` with `params` a stroke that leaves its art unselected (Keep Selected off)?
pub(crate) fn is_unselected_stroke(command: &str, params: &Value) -> bool {
    STROKES.contains(&command) && params["keepSelected"] == false
}

/// The art a stroke command drew or changed.
pub(crate) fn stroke_art(command: &str, result: &Value) -> Option<NodeId> {
    result.get("id").filter(|_| STROKES.contains(&command)).and_then(Value::as_u64).map(NodeId)
}

/// A recorded hand-drawn stroke with Keep Selected off.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PendingStroke {
    /// The stroke's entry in the list.
    pub(crate) entry: u64,
    /// The object the stroke drew or changed.
    pub(crate) art: NodeId,
}

/// The objects a selection has, as far as the steps of a batch tell.
#[derive(Clone, Default)]
struct StrokeSelection {
    objects: HashSet<NodeId>,
    /// The selected anchors of each object that is not selected whole ([`Selection::anchors`]). Followed in a batch
    /// only.
    anchors: BTreeMap<NodeId, BTreeSet<AnchorRef>>,
    /// The selected segments of those objects ([`Selection::segments`]).
    segments: BTreeMap<NodeId, BTreeSet<AnchorRef>>,
    /// Whether it may have objects that `objects` leaves out.
    unlisted: bool,
    /// Whether an object that a step adds is not its only one: after a `select.all`, after a step that selects what it
    /// makes ([`selects_new_art`]), and after another step that named no object ran while none was selected here.
    others: bool,
}

impl StrokeSelection {
    /// A selection of the objects `ids` name, each as a whole.
    fn of(ids: &[Value]) -> Self {
        Self { objects: ids.iter().filter_map(Value::as_u64).map(NodeId).collect(), ..Self::default() }
    }

    /// Takes `id` out with its selected anchors and segments. Returns whether it was selected.
    fn take(&mut self, id: NodeId) -> bool {
        self.make_whole(id);
        self.objects.remove(&id)
    }

    /// Drops the selected anchors and segments of `id`: if it is selected, it is selected whole.
    fn make_whole(&mut self, id: NodeId) {
        self.anchors.remove(&id);
        self.segments.remove(&id);
    }

    /// Whether anchors or segments of `id` are selected. `select.remove` does not open such a group.
    fn is_partial(&self, id: NodeId) -> bool {
        self.anchors.contains_key(&id) || self.segments.contains_key(&id)
    }

    /// Selects the object `id` by its `anchors`, or takes it out when there are none.
    fn put_anchors(&mut self, id: NodeId, anchors: BTreeSet<AnchorRef>) {
        if anchors.is_empty() {
            self.take(id);
        } else {
            self.objects.insert(id);
            self.anchors.insert(id, anchors);
        }
    }

    /// Whether it may have an object other than `art`.
    fn has_others(&self, art: NodeId) -> bool {
        self.unlisted || self.objects.iter().any(|id| *id != art)
    }
}

/// The selection of the newest recorded stroke before a command ran.
pub(crate) struct StrokeSelectionSnapshot {
    doc_uid: u64,
    entry: u64,
    /// The stroke's art.
    art: NodeId,
    /// The layer and the groups the stroke's art is in, from the outermost, then the art.
    holders: Vec<NodeId>,
    /// Before a batch, for each of `holders` but the art, the objects that take its place in the selection when
    /// `select.remove` names one of them. None for a layer.
    inside: Vec<HashSet<NodeId>>,
    /// The document before a batch, whose paths tell what a pick of anchors or segments leaves selected.
    doc: Option<Arc<Document>>,
    selection: StrokeSelection,
    /// What recalling each saved selection, by its name, selects.
    saved: HashMap<String, StrokeSelection>,
}

/// What the steps of a batch so far left selected, and saved, of the stroke.
struct StrokePick {
    selection: StrokeSelection,
    /// Whether the batch started with the stroke or nothing selected and no step replaced that selection. Playback
    /// starts with the stroke selected, without any other object that was selected when the batch started.
    carried: bool,
    /// Whether a step other than a selection command ran, which may have changed what is in the stroke's groups.
    edited: bool,
    /// Whether a selection command that is not followed here, such as `select.anchorsMany`, ran since the selection was
    /// last replaced. The selected anchors may then be others than those in `selection`.
    unfollowed: bool,
    /// [`StrokeSelectionSnapshot::saved`] now.
    saved: HashMap<String, StrokeSelection>,
}

impl StrokePick {
    /// Follows a step that replaces the selection with `selection`.
    fn replace(&mut self, selection: StrokeSelection) {
        self.selection = selection;
        self.carried = false;
        self.unfollowed = false;
    }
}

impl StrokeSelectionSnapshot {
    /// Capture how the starting selection of `command` includes the pending stroke, if it is the newest entry.
    pub(crate) fn capture(st: &crate::DocState, doc: &Arc<Document>, selection: &Selection, command: &str) -> Option<Self> {
        let stroke = st.pending_stroke.as_ref().filter(|stroke| st.action_studio.is_newest_entry(stroke.entry))?;
        let holders = doc.ancestry(stroke.art)?;
        // Only the steps of a batch change the selection before others run on it.
        let batch = command == "command.batch";
        let (anchors, segments) = if batch { (selection.anchors.clone(), selection.segments.clone()) } else { Default::default() };
        let selection = StrokeSelection { objects: selection.objects.iter().copied().collect(), anchors, segments, ..StrokeSelection::default() };
        let groups = if batch { &holders[..holders.len() - 1] } else { &[] };
        let inside = groups.iter().map(|id| objects_inside(doc, *id)).collect();
        let mut saved = HashMap::new();
        if !doc.saved_selections.is_empty() {
            // Recall leaves out locked and hidden objects, and finds the first selection of a name.
            let locks = doc.locked_artboards();
            let selectable = |id: NodeId| super::select::is_selectable(doc, st.isolation, &locks, id);
            for set in doc.saved_selections.iter() {
                saved.entry(set.name.clone()).or_insert_with(|| StrokeSelection {
                    objects: set.objects.iter().copied().filter(|id| selectable(*id)).collect(),
                    ..StrokeSelection::default()
                });
            }
        }
        let doc = batch.then(|| doc.clone());
        Some(Self { doc_uid: st.uid, entry: stroke.entry, art: stroke.art, holders, inside, doc, selection, saved })
    }

    /// Does `selection` hold the stroke, by itself or in a group?
    fn is_held(&self, selection: &StrokeSelection) -> bool {
        self.holders.iter().any(|id| selection.objects.contains(id))
    }

    /// Return the stroke's entry if the command ran on it and it is still the newest entry.
    pub(crate) fn entry_for(self, st: &crate::DocState, command: &str, params: &Value) -> Option<u64> {
        let with_others = self.is_held(&self.selection) && self.selection.has_others(self.art);
        let drops_target = with_others && merges_only_with_selection(command, params);
        let ran_on = !drops_target && self.targeted_by(command, params);
        (ran_on && self.doc_uid == st.uid && st.action_studio.is_newest_entry(self.entry)).then_some(self.entry)
    }

    /// Did `command` with `params`, or a step of it when it is a batch, run on the stroke? One with
    /// `ids` or a numeric `id` ran on those objects, whatever was selected, and one with
    /// `defaultsOnly` ran on none.
    fn targeted_by(&self, command: &str, params: &Value) -> bool {
        if command == "command.batch" {
            let (selection, saved) = (self.selection.clone(), self.saved.clone());
            let carried = selection.objects.is_empty() || self.is_held(&selection);
            let mut pick = StrokePick { selection, carried, edited: false, unfollowed: false, saved };
            self.batch_runs_on(params, &mut pick)
        } else {
            self.runs_on(params, self.is_held(&self.selection))
        }
    }

    /// Does a command with `params` run on the stroke, which the selection holds when `selected`?
    fn runs_on(&self, params: &Value, selected: bool) -> bool {
        !super::paint::asks_defaults_only(params) && named_ids(params).map_or(selected, |ids| self.holders.iter().any(|id| names(ids, *id)))
    }

    /// Opens the selected groups around `id` in the selection of `pick`: they give way to the objects in them
    /// ([`Selection::expand_to`]), unless some of the anchors or segments of the outermost one are selected. Only the
    /// groups around the stroke are known here, as they were before the batch. Returns the place in
    /// [`Self::holders`] of the one that holds `id`, or `None` for an object in another group or after an edit.
    fn open_around(&self, pick: &mut StrokePick, id: NodeId) -> Option<usize> {
        let selection = &mut pick.selection;
        let around = if pick.edited { None } else { self.inside.iter().position(|inside| inside.contains(&id)) };
        let outermost = around.and_then(|at| self.holders[..=at].iter().position(|holder| selection.objects.contains(holder)));
        if let Some((top, at)) = outermost.zip(around)
            && !selection.is_partial(self.holders[top])
            && (top..at).all(|i| self.inside[i].contains(&self.holders[i + 1]))
        {
            // A group in the one that opened before it opens too.
            for (holder, inside) in self.holders.iter().zip(&self.inside).take(at + 1).skip(top) {
                selection.take(*holder);
                selection.objects.extend(inside);
            }
        }
        around
    }

    /// Takes `id` out of the selection of `pick` as `select.remove` does, after the groups around it opened
    /// ([`Self::open_around`]). An object in a group that is not known here may open that group too, so the selection
    /// may then have objects that are not listed.
    fn remove(&self, pick: &mut StrokePick, id: NodeId) {
        let around = self.open_around(pick, id);
        let selection = &mut pick.selection;
        selection.take(id);
        if let Some(at) = self.holders.iter().position(|holder| *holder == id) {
            // A group that can't open, as around a locked stroke, does not count as the stroke's.
            for holder in &self.holders[..at] {
                selection.unlisted |= selection.objects.remove(holder);
            }
        } else if around.is_none() {
            selection.unlisted |= selection.has_others(self.art);
        }
    }

    /// Follows `select.anchors` or `select.segments` (`command`) of the object `id` in the selection of `pick`. An
    /// object left without a selected anchor is no longer selected, unless a step before it may have left other anchors
    /// selected than those known here or, for one selected whole, may have changed its path.
    fn pick_parts(&self, command: &str, params: &Value, pick: &mut StrokePick, id: NodeId) {
        let toggle = params["mode"] == "toggle";
        if !toggle && params["mode"] != "add" {
            pick.replace(StrokeSelection::default());
        }
        let segments = command == "select.segments";
        let key = if segments { "segments" } else { "anchors" };
        let refs: BTreeSet<AnchorRef> = super::select::checked_refs(params.get(key), command).unwrap_or_default().into_iter().collect();
        // A toggle of the anchors of an object in a selected group opens the group.
        if toggle && !segments {
            self.open_around(pick, id);
        }
        let selection = &mut pick.selection;
        let unsure = pick.unfollowed || (pick.edited && selection.objects.contains(&id) && !selection.is_partial(id));
        if segments {
            self.pick_segments(selection, id, refs.clone(), toggle);
        } else {
            self.pick_anchors(selection, id, &refs, toggle);
        }
        if unsure && !selection.objects.contains(&id) {
            selection.put_anchors(id, refs);
        }
    }

    /// Adds the anchors `refs` of `id` to `selection`, or turns each of them over with `toggle`, as `select.anchors`
    /// does. All the anchors of an object selected whole are selected, when nothing else is selected or, for a toggle,
    /// when the object is in a group. Paths and groups are known here as they were before the batch. An object that a
    /// step made stays selected whole. Where the selection may have objects that are not listed, an addition takes the
    /// object as the only one, so that it stays selected also when `refs` is empty, unless the
    /// selection has others ([`StrokeSelection::others`]).
    fn pick_anchors(&self, selection: &mut StrokeSelection, id: NodeId, refs: &BTreeSet<AnchorRef>, toggle: bool) {
        let own = selection.objects.contains(&id) && !selection.is_partial(id);
        let doc = self.doc.as_deref();
        let node = doc.and_then(|d| d.node(id));
        if own && node.is_none() {
            return;
        }
        let others = selection.objects.len() > 1 || selection.others || (toggle && selection.unlisted);
        let alone = selection.anchors.is_empty() && !others;
        let in_group = || {
            let holder = doc.and_then(|d| d.ancestry(id)).and_then(|holders| holders.len().checked_sub(2).map(|at| holders[at]));
            doc.zip(holder).and_then(|(d, holder)| d.node(holder)).is_some_and(|n| !n.is_layer())
        };
        let whole = own && (alone || (toggle && in_group()));
        let mut anchors = selection.anchors.remove(&id).unwrap_or_default();
        // The ends of the selected segments are not selected anchors.
        if let Some(segments) = selection.segments.remove(&id) {
            let ends = self.segment_ends(id, &segments);
            anchors.retain(|anchor| !ends.contains(anchor));
        }
        if whole && let Some(path) = node.and_then(|n| n.path_data()) {
            anchors.extend(path.anchors().map(|(subpath, anchor, _)| (subpath, anchor)));
        }
        for anchor in refs {
            if !(toggle && anchors.remove(anchor)) {
                anchors.insert(*anchor);
            }
        }
        selection.put_anchors(id, anchors);
    }

    /// Adds the segments `refs` of `id` to `selection`, or turns each of them over with `toggle`, as `select.segments`
    /// does: the ends of the selected segments are in the selected anchors.
    fn pick_segments(&self, selection: &mut StrokeSelection, id: NodeId, refs: BTreeSet<AnchorRef>, toggle: bool) {
        if refs.is_empty() && !toggle {
            return;
        }
        let mut segments = selection.segments.remove(&id).unwrap_or_default();
        let mut anchors = selection.anchors.remove(&id).unwrap_or_default();
        let (gone, added): (BTreeSet<_>, BTreeSet<_>) = refs.into_iter().partition(|segment| toggle && segments.contains(segment));
        segments.retain(|segment| !gone.contains(segment));
        segments.extend(&added);
        let kept = self.segment_ends(id, &segments);
        for end in self.segment_ends(id, &gone).difference(&kept) {
            anchors.remove(end);
        }
        anchors.extend(self.segment_ends(id, &added));
        selection.put_anchors(id, anchors);
        if !segments.is_empty() {
            selection.segments.insert(id, segments);
        }
    }

    /// The anchors at the ends of `segments` of the path `id`, or only their first ones when the path before the batch
    /// does not have them.
    fn segment_ends(&self, id: NodeId, segments: &BTreeSet<AnchorRef>) -> BTreeSet<AnchorRef> {
        let ends = self.doc.as_ref().and_then(|doc| super::select::segment_endpoints(doc, id, segments, "select.segments").ok());
        ends.unwrap_or_else(|| segments.clone())
    }

    /// Does a step of the batch `params` run on the stroke? A step that picks objects runs on none: it only changes
    /// `pick`, what the steps so far left selected, for the steps after it. A `select.all` or `select.none` needs
    /// no stroke selected at playback, and neither do the steps that act on what it leaves selected.
    fn batch_runs_on(&self, params: &Value, pick: &mut StrokePick) -> bool {
        steps_of(params).any(|(command, params)| {
            if command == "command.batch" {
                return self.batch_runs_on(params, pick);
            }
            if self.picks(command, params, pick) {
                return false;
            }
            // A command that selects the objects given to it leaves them selected for the steps after it.
            if crate::command_sets::SELECTS_GIVEN_IDS.contains(&command)
                && let Some(ids) = named_ids(params)
            {
                pick.replace(StrokeSelection::of(ids));
            }
            // A step that merges only with the selection may merge with the other objects that a step before it picked,
            // or that were selected without the stroke when the batch started.
            let merges_with_others = !pick.carried && pick.selection.has_others(self.art) && merges_only_with_selection(command, params);
            let runs_on_stroke = !merges_with_others && self.runs_on(params, self.is_held(&pick.selection));
            if !command.starts_with("select.") {
                pick.edited = true;
                if selects_new_art(command, params) {
                    pick.replace(StrokeSelection::default());
                    pick.selection.others = true;
                }
                // Another command may have selected what it made too.
                pick.selection.unlisted = true;
                pick.selection.others |= pick.selection.objects.is_empty() && named_ids(params).is_none();
            }
            runs_on_stroke
        })
    }

    /// Changes `pick` as the step `command` with `params` changes the selection or a saved one. Returns whether the
    /// step picks objects.
    fn picks(&self, command: &str, params: &Value, pick: &mut StrokePick) -> bool {
        match (command, named_ids(params)) {
            ("select.set", ids) => pick.replace(StrokeSelection::of(ids.unwrap_or_default())),
            ("select.recall", _) => {
                let recalled = params["name"].as_str().and_then(|name| pick.saved.get(name)).cloned();
                pick.replace(recalled.unwrap_or_default());
            }
            ("select.save", _) => {
                if let Some(name) = params["name"].as_str().and_then(SavedSelection::clean_name) {
                    // Only the objects are saved, not their selected anchors.
                    let StrokeSelection { objects, unlisted, others, .. } = &pick.selection;
                    let saved = StrokeSelection { objects: objects.clone(), unlisted: *unlisted, others: *others, ..StrokeSelection::default() };
                    pick.saved.insert(name, saved);
                }
                return false;
            }
            ("select.remove", Some(ids)) => {
                for id in ids.iter().filter_map(Value::as_u64) {
                    self.remove(pick, NodeId(id));
                }
            }
            _ if replaces_selection(command, params) => {
                let all = command == "select.all";
                pick.replace(StrokeSelection { unlisted: all, others: all, ..StrokeSelection::default() });
            }
            ("select.toggle", Some(ids)) => {
                // Each selected one leaves the selection, in the order given.
                for id in ids.iter().filter_map(Value::as_u64).map(NodeId) {
                    if !pick.selection.take(id) {
                        pick.selection.objects.insert(id);
                    }
                }
            }
            ("select.anchors" | "select.segments", Some(ids)) => {
                for id in ids.iter().filter_map(Value::as_u64) {
                    self.pick_parts(command, params, pick, NodeId(id));
                }
            }
            (_, Some(ids)) if command.starts_with("select.") => {
                let named = StrokeSelection::of(ids).objects;
                if command == "select.add" && params["whole"] == true {
                    // The groups inside a named one are selected whole too.
                    let outermost = self.holders.iter().position(|holder| named.contains(holder));
                    let inner = outermost.map_or(&[][..], |at| &self.holders[at..]);
                    for id in named.iter().chain(inner) {
                        pick.selection.make_whole(*id);
                    }
                }
                pick.selection.objects.extend(named);
            }
            _ => {
                pick.unfollowed |= command.starts_with("select.");
                return false;
            }
        }
        true
    }
}

/// The objects of the group `id` that take its place in the selection when it opens ([`Selection::expand_to`]): those
/// that can be edited, without a Shaper Group's original shapes. None for a layer.
fn objects_inside(doc: &Document, id: NodeId) -> HashSet<NodeId> {
    let Some(node) = doc.node(id).filter(|node| !node.is_layer()) else { return HashSet::new() };
    let originals = usize::from(node.extras().shaper.is_some());
    let editable = doc.editable();
    node.children().into_iter().flatten().skip(originals).map(|child| child.id).filter(|id| editable(*id)).collect()
}

/// The objects that the `ids` or the numeric `id` of `params` name. `None` without either.
fn named_ids(params: &Value) -> Option<&[Value]> {
    match (&params["ids"], &params["id"]) {
        (Value::Array(ids), _) => Some(ids),
        (_, id @ Value::Number(_)) => Some(std::slice::from_ref(id)),
        _ => None,
    }
}

/// Whether `ids` name the object `id`.
fn names(ids: &[Value], id: NodeId) -> bool {
    ids.iter().any(|named| named.as_u64() == Some(id.0))
}

/// Merging only with the selection needs the stroke picked alone so playback preserves the merge target.
fn merges_only_with_selection(command: &str, params: &Value) -> bool {
    match command {
        "path.blob" => params["mergeOnlySelection"] == true,
        // A step after one that replaces the selection merges with another one.
        "command.batch" => steps_of(params)
            .take_while(|(command, params)| !replaces_selection(command, params))
            .any(|(command, params)| merges_only_with_selection(command, params)),
        _ => false,
    }
}

/// The steps of the batch `params`, each with its command and params.
fn steps_of(params: &Value) -> impl Iterator<Item = (&str, &Value)> {
    let steps = params["commands"].as_array().map_or(&[][..], Vec::as_slice);
    steps.iter().map(|step| (step["command"].as_str().unwrap_or_default(), &step["params"]))
}

/// Does the step `command` with `params` drop the objects selected before it? A `select.all` of the text being edited
/// (`editing: true`) keeps them.
fn replaces_selection(command: &str, params: &Value) -> bool {
    match command {
        "select.all" => params["editing"] != true,
        _ => matches!(command, "select.none" | "select.set" | "select.recall"),
    }
}

/// Does the step `command` with `params` select the art that it draws, pastes or copies in place of the objects
/// selected before it?
fn selects_new_art(command: &str, params: &Value) -> bool {
    match command {
        "edit.duplicate"
        | "edit.paste"
        | "edit.pasteInBack"
        | "edit.pasteInFront"
        | "edit.pasteInPlace"
        | "edit.pasteOnAllArtboards"
        | "edit.pasteWithoutFormatting" => true,
        "perspective.draw" => params["command"].as_str().is_some_and(|draw| selects_new_art(draw, &params["params"])),
        // Keep Selected is off for a blob that does not name it, and on for the other strokes.
        "path.blob" => params["select"] != false && params["keepSelected"] == true,
        _ if crate::tooling::draws_selectable_art(command) => params["select"] != false && !is_unselected_stroke(command, params),
        // An empty list of ids copies nothing and leaves the selection as it is.
        _ => {
            let transforms = command.starts_with("object.") || command.starts_with("perspective.");
            transforms && params["copy"] == true && named_ids(params).is_none_or(|ids| !ids.is_empty())
        }
    }
}

/// What a recorded `command.batch` carries into the steps it flattens into. Restrictions
/// combine with each nested batch's own as the runner combines them: file access ANDs (an
/// outer `false` confines every step), save-path requirements OR. The artboard is the
/// outermost batch's: an inner batch never ran, its steps ran under the outer one.
#[derive(Clone, Copy)]
struct Carry<'a> {
    /// The entry the steps come from.
    entry: &'a LiveEntry,
    file_access: bool,
    require_save_path: bool,
    artboard: Option<u64>,
}

/// Convert a pure-rotation `object.transform` parameter object into `object.rotate`'s params
/// (dropping the artboard-space matrix translation). Leaves commands with explicit `ids`,
/// `anchors: true` or `keyObjectEach: true` unchanged: `object.rotate` turns the selection as one.
pub(crate) fn rotate_params_from_transform(params: &Value, origin: Option<RelativePoint>) -> Option<Value> {
    let on = |key: &str| params.get(key).and_then(Value::as_bool) == Some(true);
    if params.get("ids").is_some_and(|v| !v.is_null()) || on("anchors") || on(crate::cmd::object::KEY_OBJECT_EACH) {
        return None;
    }
    let coeffs: Vec<f64> = params.get("matrix")?.as_array()?.iter().filter_map(Value::as_f64).collect();
    let [a, b, c, d, e, f] = coeffs[..] else { return None };
    let (angle, _) = crate::cmd::object::rotation_from_matrix(craft_geom::Affine::new([a, b, c, d, e, f]))?;
    let mut out = serde_json::Map::new();
    out.insert("angle".to_string(), serde_json::json!(angle));
    if let Some(origin) = origin.filter(|origin| !origin.is_center()) {
        out.insert("originRel".to_string(), origin.to_param());
    }
    if let Some(src) = params.as_object() {
        for key in crate::cmd::object::ROTATE_TRANSFORM_SWITCHES {
            if let Some(v) = src.get(key) {
                out.insert(key.to_string(), v.clone());
            }
        }
    }
    Some(Value::Object(out))
}

/// Effect commands whose explicit `ids`/`id` target the recorded object at its old artboard
/// position; Action Studio playback strips those targets so the effect applies to the current
/// selection instead.
pub(crate) const EFFECT_TARGET_COMMANDS: [&str; 7] =
    ["effect.apply", "appearance.addEffect", "effect.setParams", "effect.remove", "effect.move", "effect.duplicate", "svgFilter.apply"];

/// Effect commands whose `params` can hold an SVG filter's `origin`.
const EFFECT_ORIGIN_COMMANDS: [&str; 3] = ["effect.apply", "appearance.addEffect", "effect.setParams"];

/// The transforms that act about a point: their `origin`, or the fixed point of a matrix.
const PIVOT_COMMANDS: [&str; 5] = ["object.rotate", "object.scale", "object.reflect", "object.shear", "object.transform"];

/// The origins that the steps of an entry gave, relative to the objects as they were when each step
/// ran: the index of the step (0 for a command alone) and its origin.
pub(crate) type StepOrigins = Vec<(usize, RelativePoint)>;

/// The origin that `command`, which just ran with `params`, gave: a transform's pivot relative to the
/// objects before it, or an SVG filter's origin relative to the objects the filter is on.
pub(crate) fn take_origin(s: &mut Session, command: &str, params: &Value) -> Option<RelativePoint> {
    if PIVOT_COMMANDS.contains(&command) { s.rotate_pivot_rel.take() } else { effect_origin(s, command, params) }
}

/// The SVG filter origin in the `params` of the effect edit `command`, relative to the objects it
/// edits. The box leaves out what effects draw, so this is the same before and after the edit.
fn effect_origin(s: &Session, command: &str, params: &Value) -> Option<RelativePoint> {
    let origin = params.get("params").filter(|_| EFFECT_ORIGIN_COMMANDS.contains(&command))?.get("origin")?.as_array()?;
    let [x, y] = origin.as_slice() else { return None };
    let origin = craft_geom::Point::new(x.as_f64()?, y.as_f64()?);
    let ids: Vec<NodeId> = if let Some(arr) = params.get("ids").and_then(Value::as_array) {
        arr.iter().filter_map(Value::as_u64).map(NodeId).collect()
    } else if let Some(id) = params.get("id").and_then(Value::as_u64) {
        vec![NodeId(id)]
    } else {
        s.active()?.selection.objects.clone()
    };
    RelativePoint::of_outline(s, &ids, origin)
}

/// `command` with `params` as the Action Studio list keeps it: `origin`, the one the command gave
/// ([`take_origin`]), takes the place of its artboard-space origin as `originRel`, so that playing it
/// on another object acts about the same place of that object. A matrix that only rotates becomes an
/// `object.rotate`.
pub(crate) fn recorded_step<'a>(command: &'a str, params: &Value, origin: Option<RelativePoint>) -> (&'a str, Value) {
    if command == "object.transform"
        && let Some(rotated) = rotate_params_from_transform(params, origin)
    {
        return ("object.rotate", rotated);
    }
    let mut params = params.clone();
    if command == "object.transform" {
        // test-lint: allow ignored-type the transform has run with these params, and it refuses an `anchors` of another type
        let whole = params.get("ids").is_none_or(Value::is_null) && params.get("anchors").and_then(Value::as_bool) != Some(true);
        if let Some(origin) = origin.filter(|_| whole)
            && let Some(p) = params.as_object_mut()
        {
            p.insert("originRel".into(), origin.to_param());
        }
    } else if PIVOT_COMMANDS.contains(&command) {
        if let Some(p) = params.as_object_mut()
            && p.remove("origin").is_some()
            && let Some(origin) = origin.filter(|origin| !origin.is_center())
        {
            p.insert("originRel".into(), origin.to_param());
        }
    } else if let Some(origin) = origin
        && let Some(effect) = params.get_mut("params").and_then(Value::as_object_mut)
    {
        effect.remove("origin");
        effect.insert("originRel".into(), origin.to_effect_param());
    }
    (command, params)
}

/// The journal entry `command` with `params` as the Action Studio list keeps it, with `origins`
/// ([`StepOrigins`]) in its steps ([`recorded_step`]).
pub(crate) fn recorded_entry<'a>(command: &'a str, params: &Value, origins: &[(usize, RelativePoint)]) -> (&'a str, Value) {
    if command != "command.batch" {
        return recorded_step(command, params, origins.first().map(|&(_, origin)| origin));
    }
    let mut params = params.clone();
    for &(i, origin) in origins {
        if let Some(step) = params.get_mut("commands").and_then(|steps| steps.get_mut(i)) {
            record_step(step, Some(origin));
        }
    }
    (command, params)
}

/// Turns the step `{command, params}` of a batch into the one [`recorded_step`] gives.
pub(crate) fn record_step(step: &mut Value, origin: Option<RelativePoint>) {
    let Some(command) = step["command"].as_str() else { return };
    let (command, params) = recorded_step(command, &step["params"], origin);
    if !params.is_null() {
        let command = Value::from(command);
        step["command"] = command;
        step["params"] = params;
    }
}

/// Resolve an effect step's `params.originRel` back to `params.origin` relative to the currently
/// selected object's oriented bounding box ([`RelativePoint::for_effect`]). Always drops any stale
/// absolute `origin` / `originRel`.
pub(crate) fn resolve_effect_origin(s: &Session, params: &mut Value) {
    let Some(inner) = params.get_mut("params").and_then(Value::as_object_mut) else { return };
    inner.remove("origin");
    let Some(relative) = inner.remove("originRel") else { return };
    let Some(ids) = s.active().map(|st| &st.selection.objects).filter(|ids| !ids.is_empty()) else { return };
    if let Some(origin) = RelativePoint::for_effect(s, ids, &relative) {
        inner.insert("origin".to_string(), json!([origin.x, origin.y]));
    }
}

/// Resolve an `originRel` offset on a played `object.scale`, `object.reflect`, `object.shear`
/// or `object.transform` step against the current selection's oriented bounding box. Always drops
/// any stale absolute `origin` / `originRel`. A `keyObjectEach` step uses the key object's box when
/// eligible and measures the box in canvas coordinates when `drawn` is true.
pub(crate) fn resolve_transform_origin(s: &Session, command: &str, params: &mut Value) {
    let selected = s.active().map(|st| st.selection.objects.clone()).unwrap_or_default();
    let key = (command == "object.transform").then(|| crate::cmd::object::transforms_each_by(s, params, &selected).ok().flatten()).flatten();
    let drawn = command == "object.transform"
        && params.get(crate::cmd::object::KEY_OBJECT_EACH).and_then(Value::as_bool) == Some(true)
        && super::oncanvas::is_drawn(params);
    let Some(obj) = params.as_object_mut() else { return };
    obj.remove("origin");
    let Some(relative) = obj.remove("originRel").as_ref().and_then(RelativePoint::from_param) else { return };
    if selected.is_empty() {
        return;
    }
    let measured = key.as_ref().map_or(selected.as_slice(), std::slice::from_ref);
    let Some(origin) = relative.in_objects(s, measured, drawn) else { return };
    if command == "object.transform" {
        let Some(coeffs) = obj.get("matrix").and_then(Value::as_array) else { return };
        if coeffs.len() != 6 {
            return;
        }
        let (Some(a), Some(b), Some(c), Some(d)) = (coeffs[0].as_f64(), coeffs[1].as_f64(), coeffs[2].as_f64(), coeffs[3].as_f64()) else {
            return;
        };
        let e = origin.x - (a * origin.x + c * origin.y);
        let f = origin.y - (b * origin.x + d * origin.y);
        if e.is_finite() && f.is_finite() {
            obj.insert("matrix".to_string(), json!([a, b, c, d, e, f]));
        }
    } else if origin.x.is_finite() && origin.y.is_finite() {
        obj.insert("origin".to_string(), json!([origin.x, origin.y]));
    }
}

/// Expand `steps` into flat batch steps: a recorded `command.batch` entry cannot nest
/// inside the playback batch, so its own steps take its place. The recorded params are
/// the journal's; replay takes the replay-only values out, as an action's steps do. `s`
/// resolves the recorded batch's artboard into each step's own parameter, as the batch
/// runner would resolve its outer artboard at playback. A step on the Type tool's selection in
/// type that an earlier entry of `steps`, or an earlier step of its own entry, made names the type
/// this playback makes ([`StudioOrigins`]).
/// Each step carries whether it lost explicit object IDs and now acts on the selection.
fn flattened_steps(s: &Session, steps: &[LiveEntry]) -> Vec<(Value, bool)> {
    fn expand<'a>(s: &Session, step: Value, carry: &Carry<'a>, origins: &mut StudioOrigins<'a>, out: &mut Vec<(Value, bool)>) {
        let Some(command) = step.get("command").and_then(Value::as_str).map(str::to_string) else { return };
        if command != "command.batch" {
            let mut command = command;
            let mut params = step.get("params").filter(|v| !v.is_null()).cloned().unwrap_or_else(|| json!({}));
            let had_object_ids = command.starts_with("object.") && params.get("ids").is_some_and(|v| !v.is_null());
            crate::command_sets::strip_replay_only(&command, &mut params);
            // Before the target goes: type that an earlier step made stays named.
            origins.refer(carry.entry.id, &command, &mut params);
            super::type_selection::leave_out_target(&mut params);
            // Played rotations, scales, reflections and shears act about the target's own pivot
            // rather than the recorded artboard-space origin or baked matrix translation.
            if matches!(command.as_str(), "object.rotate" | "object.scale" | "object.reflect" | "object.shear")
                && let Some(obj) = params.as_object_mut()
            {
                obj.remove("origin");
                obj.remove("ids");
            } else if command == "object.transform"
                && let Some(rotated) = rotate_params_from_transform(&params, None)
            {
                command = "object.rotate".to_string();
                params = rotated;
            } else if command.starts_with("object.") {
                if let Some(obj) = params.as_object_mut() {
                    obj.remove("ids");
                }
            } else if EFFECT_TARGET_COMMANDS.contains(&command.as_str()) {
                // Played effects target the current selection and resolve `originRel` right when
                // the step runs, so earlier steps (move/scale) are reflected in the target bounds.
                if let Some(obj) = params.as_object_mut() {
                    obj.remove("ids");
                    if !(matches!(command.as_str(), "effect.apply" | "appearance.addEffect")
                        && obj.get("effect").is_none()
                        && obj.get("id").is_some_and(Value::is_string))
                    {
                        obj.remove("id");
                    }
                }
                if let Some(inner) = params.get_mut("params").and_then(Value::as_object_mut) {
                    inner.remove("origin");
                }
            }
            if let Some(recorded) = step.get("params") {
                crate::action_art::drop_removed_references(&mut params, recorded);
            }
            let mut flat = json!({ "command": command, "params": params });
            for key in STEP_FLAGS {
                if let Some(v) = step.get(key).filter(|v| !v.is_null()) {
                    flat[key] = v.clone();
                }
            }
            if !(step_bool(&step, "fileAccess", true) && carry.file_access) {
                flat["fileAccess"] = Value::Bool(false);
            }
            if step_bool(&step, "requireSavePath", false) || carry.require_save_path {
                flat["requireSavePath"] = Value::Bool(true);
            }
            if let Some(artboard) = carry.artboard
                && let Some(params) = flat.get_mut("params")
            {
                resolve_artboard(s, &command, params, artboard);
            }
            let stripped_ids = had_object_ids && flat["params"].get("ids").is_none_or(Value::is_null);
            out.push((flat, stripped_ids));
            return;
        }
        let params = step.get("params").filter(|v| !v.is_null()).cloned().unwrap_or_else(|| json!({}));
        let next = Carry {
            entry: carry.entry,
            file_access: carry.file_access && batch_bool(&params, "fileAccess", true),
            require_save_path: carry.require_save_path || batch_bool(&params, "requireSavePath", false),
            artboard: carry.artboard.or_else(|| params.get("artboard").and_then(Value::as_u64)),
        };
        if let Some(inner) = params.get("commands").and_then(Value::as_array) {
            for (at, step) in inner.iter().enumerate() {
                let from = out.len();
                expand(s, step.clone(), &next, origins, out);
                origins.add(carry.entry, Some(at), out, from);
            }
        }
    }
    let mut later_marks = HashSet::new();
    let selecting: Vec<_> = steps
        .iter()
        .rev()
        .map(|entry| {
            let selects = later_marks.remove(&entry.id) && matches!(entry.params["keepSelected"], Value::Null | Value::Bool(false));
            later_marks.extend(entry.ran_on_stroke);
            selects
        })
        .collect();
    let mut out = Vec::new();
    let mut origins = StudioOrigins::default();
    for (entry, selects) in steps.iter().zip(selecting.into_iter().rev()) {
        let mut params = entry.params.clone();
        if selects && let Some(fields) = params.as_object_mut() {
            fields.insert("keepSelected".into(), Value::Bool(true));
            if fields.get("select").and_then(Value::as_bool) == Some(false) {
                fields.remove("select");
            }
        }
        let from = out.len();
        let carry = Carry { entry, file_access: true, require_save_path: false, artboard: None };
        expand(s, json!({ "command": entry.command, "params": params }), &carry, &mut origins, &mut out);
        origins.add(entry, None, &out, from);
    }
    origins.mark(&mut out);
    out
}

/// A step's own `key` switch (`default` when absent or null, as the runner reads it).
fn step_bool(step: &Value, key: &str, default: bool) -> bool {
    step.get(key).filter(|v| !v.is_null()).and_then(Value::as_bool).unwrap_or(default)
}

/// A recorded batch's own `key` switch from its params (`default` when absent or null).
fn batch_bool(params: &Value, key: &str, default: bool) -> bool {
    params.get(key).filter(|v| !v.is_null()).and_then(Value::as_bool).unwrap_or(default)
}

/// Resolve a recorded batch's artboard into a step's own parameter, as the batch runner
/// resolves its outer artboard: the commands that act on the active artboard name it,
/// Fit to Artwork Bounds and Fit to Selected Art name it as `index`, clamped to the
/// document; explicit targets, artboard lists and Artboard-tool picks stay the runner's.
fn resolve_artboard(s: &Session, command: &str, params: &mut Value, artboard: u64) {
    use crate::command_sets::{FIT_ACTIVE_ARTBOARD, ON_ACTIVE_ARTBOARD};
    let key = if ON_ACTIVE_ARTBOARD.contains(&command) {
        "artboard"
    } else if FIT_ACTIVE_ARTBOARD.contains(&command) {
        "index"
    } else {
        return;
    };
    let Some(obj) = params.as_object_mut() else { return };
    if obj.contains_key(key) {
        return;
    }
    if command == "artboard.fitToArt" && obj.contains_key("indices") {
        return;
    }
    if command.starts_with("edit.pasteIn") {
        if obj.contains_key("artboards") {
            return;
        }
        if obj.get("artboard").is_none() && !super::edit::artboard_tool_picks(s).is_empty() {
            return;
        }
    }
    if command == "artboard.fitToArt" && !super::edit::artboard_tool_picks(s).is_empty() {
        return;
    }
    let Some(last) = s.active().and_then(|d| d.doc.artboards.len().checked_sub(1)) else { return };
    obj.insert(key.into(), json!(usize::try_from(artboard).map_or(last, |a| a.min(last))));
}

fn play(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "actionStudio.play";
    if s.batch_stash.is_some() {
        return Err(bad(C, "cannot run actionStudio.play inside command.batch"));
    }
    let id = u64_req(p, "id", C)?;
    let live = &s.doc()?.action_studio;
    let (name, steps) = if let Some(entry) = live.find_entry(id) {
        (entry.name.clone(), live.entries_to_play(id))
    } else if let Some(group) = live.find_group(id) {
        (group.name.clone(), live.entries_to_play(id))
    } else {
        return Err(bad(C, format!("no Action Studio item {id}")));
    };
    let commands: Vec<_> = flattened_steps(s, steps).into_iter().map(|(step, _)| step).collect();
    if commands.is_empty() {
        return Err(bad(C, NOTHING_TO_PLAY));
    }
    let step_commands: Vec<_> = commands.iter().filter_map(|step| step["command"].as_str()).collect();
    let mut reply = s.replay("command.batch", &json!({ "label": name, "commands": commands }))?;
    reply["stepCommands"] = json!(step_commands);
    Ok(reply)
}

/// The commands that are on in every document and, without `ids`, change only what is selected.
const ON_THE_SELECTION: [&str; 6] =
    ["object.transform", "object.setProps", "object.setOverprint", "object.distort", "object.puppetWarp", "object.tag.removeAll"];

/// Why an entry or group whose recorded batches are empty does not play.
const NOTHING_TO_PLAY: &str = "nothing to play";

/// The availability error for the first step playback runs for entry or group `id` in the active document.
/// Later steps use the selection as it changes during playback.
pub fn play_off_reason(s: &Session, id: u64) -> Option<String> {
    let entries = s.active()?.action_studio.entries_to_play(id);
    if entries.is_empty() {
        return None;
    }
    let first = entries.iter().find_map(|entry| flattened_steps(s, std::slice::from_ref(entry)).into_iter().next());
    let Some((step, stripped_ids)) = first else { return Some(NOTHING_TO_PLAY.into()) };
    let command = step["command"].as_str()?;
    let params = &step["params"];
    // Playback takes the targets out of an effect's params, and these commands are on without a selection.
    if EFFECT_TARGET_COMMANDS.contains(&command) {
        return match super::appearance::edit_targets(s, params, command) {
            Ok(targets) => targets.is_empty().then(|| "nothing selected".to_string()),
            Err(why) => Some(why.to_string()),
        };
    }
    let def = super::find_command(command)?;
    let has_ids = ["ids", "id"].iter().any(|key| params.get(*key).is_some_and(|v| !v.is_null()));
    if has_ids || s.names_its_target(command, params, false) {
        return None;
    }
    if super::type_selection::takes_selection(params) {
        return super::type_selection::off_reason(s, command, params);
    }
    if stripped_ids || ON_THE_SELECTION.contains(&command) {
        let selection = match command {
            "object.transform" | "object.move" | "object.rotate" | "object.transformAgain" | "object.nudge" | "object.align" => {
                super::has_selection_or_guides(s)
            }
            _ => super::has_selection(s),
        };
        if let Err(why) = selection {
            return Some(why);
        }
    }
    (def.enabled)(s).err()
}

fn steps(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "actionStudio.steps";
    let id = u64_req(p, "id", C)?;
    let live = &s.doc()?.action_studio;
    let name = if let Some(entry) = live.find_entry(id) {
        entry.name.clone()
    } else if let Some(group) = live.find_group(id) {
        group.name.clone()
    } else {
        return Err(bad(C, format!("no Action Studio item {id}")));
    };
    let steps: Vec<_> = flattened_steps(s, live.entries_to_play(id)).into_iter().map(|(step, _)| step).collect();
    Ok(json!({ "name": name, "steps": steps }))
}

fn set_recording(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "actionStudio.setRecording";
    let paused = switch_or(p, "paused", true, C)?;
    live(s, C)?.recording_paused = paused;
    Ok(json!({ "recordingPaused": paused }))
}

fn set_limit(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "actionStudio.setLimit";
    let limit = p
        .get("limit")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n <= vectorcraft_doc::ActionStudio::MAX_LIMIT)
        .ok_or_else(|| bad(C, format!("`limit` must be a count between 0 and {}", vectorcraft_doc::ActionStudio::MAX_LIMIT)))?;
    live(s, C)?.set_limit(limit);
    Ok(json!({ "limit": limit }))
}

/// Validate and normalize an Action Studio function key (`F9`..=`F12`, rejecting default
/// shortcuts `F1`..=`F8` that are already in use).
fn parse_hotkey(raw: &str, cmd: &str) -> Result<String> {
    let key = raw.trim().to_ascii_uppercase();
    if vectorcraft_doc::ActionStudio::is_allowed_hotkey(&key) {
        return Ok(key);
    }
    if matches!(key.as_str(), "F1" | "F2" | "F3" | "F4" | "F5" | "F6" | "F7" | "F8") {
        return Err(bad(cmd, format!("function key `{key}` is already reserved by a default shortcut")));
    }
    Err(bad(cmd, format!("`hotkey` must be one of {} (got `{raw}`)", vectorcraft_doc::ActionStudio::ALLOWED_HOTKEYS.join(", "))))
}

fn set_hotkey(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "actionStudio.setHotkey";
    let id = u64_req(p, "id", C)?;
    let hotkey = match text_param(p, "hotkey", C)?.map(str::trim).filter(|k| !k.is_empty()) {
        Some(raw) => Some(parse_hotkey(raw, C)?),
        None => None,
    };
    if !live(s, C)?.set_hotkey(id, hotkey.clone()) {
        return Err(bad(C, format!("no Action Studio item {id}")));
    }
    Ok(json!({ "id": id, "hotkey": hotkey }))
}

fn set_params(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "actionStudio.setParams";
    let id = u64_req(p, "id", C)?;
    let Some(params) = p.get("params") else { return Err(bad(C, "`params` is required")) };
    if !params.is_object() {
        return Err(bad(C, "`params` must be an object"));
    }
    if Session::has_pdf_password(params) {
        return Err(bad(C, "PDF passwords cannot be stored in Action Studio"));
    }
    if !live(s, C)?.set_params(id, params.clone()) {
        return Err(bad(C, format!("no unlocked Action Studio entry {id}")));
    }
    Ok(json!({ "id": id }))
}
