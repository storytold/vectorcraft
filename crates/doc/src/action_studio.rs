//! Action Studio: the list of commands a document's Action Studio panel records as they run,
//! with groups, locks and a history limit. The list lives with the session and is not saved
//! with the document; everything here is plain data and list operations, so the rules are
//! testable without a session.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

/// A lock on an entry or a group: how far it is protected from deletion, rearrangement
/// and the history limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Lock {
    /// No lock: the item can be deleted, rearranged and removed by the history limit.
    #[default]
    None,
    /// History lock: the list keeps the item when it is full, while manual deletion,
    /// rearrangement, grouping and editing remain allowed.
    History,
    /// Lock: everything a history lock does, plus protection from clearing and manual
    /// deletion, rearrangement, grouping and parameter edits.
    Full,
}

impl Lock {
    /// Whether an item with this lock survives the history limit: either lock protects it
    /// from automatic eviction.
    pub fn survives_limit(self) -> bool {
        self != Lock::None
    }
    /// Whether an item with this lock survives clearing the list: only the lock.
    pub fn survives_clear(self) -> bool {
        self == Lock::Full
    }
}

/// The ids of the objects a recorded command, or a step of a recorded `command.batch`, made, in the
/// order it made them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MadeArt {
    /// The place of the step in the batch, counting from 0. `None` when the whole command made them.
    pub step: Option<usize>,
    /// Those in art that was there before the command.
    pub roots: Vec<u64>,
    /// Those inside other objects the command made.
    pub inner: Vec<u64>,
    /// The list's next id when an Undo took the objects back. An entry recorded since that has one of
    /// their ids names another object.
    pub undone_at: Option<u64>,
}

impl MadeArt {
    /// Whether an object has an id from `next_id` on.
    fn reaches(&self, next_id: u64) -> bool {
        self.roots.iter().chain(&self.inner).any(|&id| id >= next_id)
    }

    /// Whether these objects are in the document and one has an id from `next_id` on.
    fn is_taken_back_to(&self, next_id: u64) -> bool {
        self.undone_at.is_none() && self.reaches(next_id)
    }

    /// Whether the ids of these objects, which the entry `maker` made, name them in the entry `entry`:
    /// it was recorded after them and before an Undo took them back.
    pub fn is_named_in(&self, maker: u64, entry: u64) -> bool {
        maker <= entry && self.undone_at.is_none_or(|at| entry < at)
    }
}

/// One recorded command in the list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveEntry {
    pub id: u64,
    /// The name shown in the list (the command's name until renamed).
    pub name: String,
    /// The command that was recorded, played back as it was journaled.
    pub command: String,
    pub params: serde_json::Value,
    /// The entry of the preceding hand-drawn stroke that this command ran on, by selection or by id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ran_on_stroke: Option<u64>,
    /// What the command or its steps made, when type is among it: a later step can name that type.
    #[serde(skip)]
    pub made: Vec<MadeArt>,
    #[serde(default)]
    pub lock: Lock,
    /// Pause recording commands of this entry's type while ticked.
    #[serde(default)]
    pub pause_type: bool,
    /// A function key that plays this entry (or its group), if assigned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<String>,
}

impl LiveEntry {
    /// Whether the history limit leaves this entry in the list: either lock keeps it, and so does
    /// a ticked pause field, so a paused command type stays paused until it is resumed.
    pub fn survives_limit(&self) -> bool {
        self.pause_type || self.lock.survives_limit()
    }
}

/// A named group of entries, played and moved as one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveGroup {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub lock: Lock,
    #[serde(default)]
    pub collapsed: bool,
    /// A function key that plays this group, if assigned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<String>,
    pub children: Vec<LiveEntry>,
}

/// One row of the list: an entry, or a group of entries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum LiveNode {
    Entry(LiveEntry),
    Group(LiveGroup),
}

impl LiveNode {
    pub fn id(&self) -> u64 {
        match self {
            LiveNode::Entry(e) => e.id,
            LiveNode::Group(g) => g.id,
        }
    }
    pub fn lock(&self) -> Lock {
        match self {
            LiveNode::Entry(e) => e.lock,
            LiveNode::Group(g) => g.lock,
        }
    }
}

/// One item evicted while enforcing the history limit, saved so taking back a provisional
/// record restores only what that call actually removed instead of cloning the whole list.
#[derive(Clone, Debug, PartialEq)]
pub enum EvictedItem {
    /// A removed top-level entry.
    Top {
        /// The entry's former position in the list.
        index: usize,
        /// The removed entry.
        entry: LiveEntry,
    },
    /// A removed group child.
    Child {
        /// The group's position in the list at removal.
        index: usize,
        /// The parent group's id.
        group_id: u64,
        /// What happened to the group after removal.
        outcome: GroupOutcome,
        /// The entry's former position in the group.
        child_index: usize,
        /// The removed entry.
        entry: LiveEntry,
    },
}

/// What became of a group that lost a child. A `group` here has no children.
#[derive(Clone, Debug, PartialEq)]
pub enum GroupOutcome {
    /// The group is still in the list.
    Kept,
    /// The group disbanded and its last entry took its place in the list.
    Disbanded {
        /// The removed group header.
        group: LiveGroup,
        /// The id of the promoted entry.
        last: u64,
    },
    /// The group had no other entry and went with it.
    Emptied {
        /// The removed group header.
        group: LiveGroup,
    },
}

/// What a [`ActionStudio::record_tracked`] call changed, stored with its journal entry so
/// taking that entry back removes exactly what that call recorded.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordedEntry {
    /// The entry's id, when the call recorded one that survived limit enforcement.
    pub id: Option<u64>,
    /// The accepted entries evicted by this call, in eviction order.
    pub evicted: Vec<EvictedItem>,
}

/// A document's Action Studio list and its settings. (Playback Options are the Actions
/// panel's, shared: the Action Studio panel's settings menu opens that same dialog.)
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionStudio {
    /// Entries and groups in list order. Change them through the list's methods, which keep the counts,
    /// sizes, and revision up to date.
    #[serde(default)]
    pub nodes: Vec<LiveNode>,
    #[serde(default = "default_next_id")]
    pub next_id: u64,
    /// History limit in entries. The oldest removable entries go first, and 0 keeps only
    /// entries protected by locks or by their ticked pause fields.
    #[serde(default = "default_limit")]
    pub limit: usize,
    /// Recording is paused: new commands are not recorded.
    #[serde(default)]
    pub recording_paused: bool,
    /// Running estimated heap size of `nodes`, updated incrementally on mutations.
    #[serde(skip)]
    bytes: usize,
    /// Running count of entries across top-level nodes and group children.
    #[serde(skip)]
    entry_count: usize,
    /// Per-item (entry or group header) estimated size keyed by item id.
    #[serde(skip)]
    sizes: std::collections::HashMap<u64, usize>,
    /// The list's version ([`Self::revision`]).
    #[serde(skip, default = "new_revision")]
    revision: u64,
}

/// A list version that no other list of the process has.
fn new_revision() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl PartialEq for ActionStudio {
    fn eq(&self, other: &Self) -> bool {
        self.nodes == other.nodes && self.next_id == other.next_id && self.limit == other.limit && self.recording_paused == other.recording_paused
    }
}

fn default_next_id() -> u64 {
    1
}

fn default_limit() -> usize {
    100
}

impl Default for ActionStudio {
    fn default() -> Self {
        // Recording starts paused: the user resumes it from the panel when they want a list.
        Self {
            nodes: Vec::new(),
            next_id: default_next_id(),
            limit: default_limit(),
            recording_paused: true,
            bytes: 0,
            entry_count: 0,
            sizes: std::collections::HashMap::new(),
            revision: new_revision(),
        }
    }
}

impl ActionStudio {
    /// Maximum history limit allowed by commands and dialogs.
    pub const MAX_LIMIT: usize = 100_000;

    /// Approximate maximum heap memory retained for recorded entries (matches `Journal::MAX_BYTES`).
    pub const MAX_BYTES: usize = 32 << 20;

    /// Function keys eligible for Action Studio bindings (excluding default shortcuts
    /// `F1`..=`F8`; `F2`..=`F4` are Cut/Copy/Paste outside macOS and `F5`..=`F8` are panels).
    pub const ALLOWED_HOTKEYS: [&'static str; 4] = ["F9", "F10", "F11", "F12"];

    /// Whether `key` is an eligible Action Studio hotkey name.
    pub fn is_allowed_hotkey(key: &str) -> bool {
        Self::ALLOWED_HOTKEYS.contains(&key)
    }

    /// Allocate the next non-zero item id without wrapping or panicking on overflow.
    fn alloc_id(&mut self) -> Option<u64> {
        let id = self.next_id.max(1);
        let next = id.checked_add(1)?;
        self.next_id = next;
        Some(id)
    }

    /// Whether recording a command of this type is paused by any entry's ticked field.
    pub fn type_paused(&self, command: &str) -> bool {
        self.nodes.iter().any(|node| match node {
            LiveNode::Entry(e) => e.pause_type && e.command == command,
            LiveNode::Group(g) => g.children.iter().any(|e| e.pause_type && e.command == command),
        })
    }

    /// How many entries the list holds (group children count individually).
    pub fn entry_count(&self) -> usize {
        self.entry_count
    }

    /// The version of the list as maintained by its methods. Changing `nodes` directly does not give it a new version.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The entry recorded last, wherever it stands in the list or in a group.
    pub fn newest_entry(&self) -> Option<&LiveEntry> {
        self.nodes
            .iter()
            .flat_map(|node| match node {
                LiveNode::Entry(e) => std::slice::from_ref(e),
                LiveNode::Group(g) => g.children.as_slice(),
            })
            .max_by_key(|e| e.id)
    }

    /// Running estimated heap size of all retained entries and group headers.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    fn set_size(&mut self, id: u64, size: usize) {
        if let Some(prev) = self.sizes.insert(id, size) {
            self.bytes = self.bytes.saturating_sub(prev);
        }
        self.bytes = self.bytes.saturating_add(size);
    }

    fn drop_size(&mut self, id: u64) {
        if let Some(prev) = self.sizes.remove(&id) {
            self.bytes = self.bytes.saturating_sub(prev);
        }
    }

    fn rebuild_sizes(&mut self) {
        self.sizes.clear();
        self.bytes = 0;
        self.entry_count = 0;
        for node in &self.nodes {
            match node {
                LiveNode::Entry(e) => {
                    let s = entry_bytes(e);
                    self.sizes.insert(e.id, s);
                    self.bytes = self.bytes.saturating_add(s);
                    self.entry_count += 1;
                }
                LiveNode::Group(g) => {
                    let gs = group_header_bytes(g);
                    self.sizes.insert(g.id, gs);
                    self.bytes = self.bytes.saturating_add(gs);
                    for e in &g.children {
                        let s = entry_bytes(e);
                        self.sizes.insert(e.id, s);
                        self.bytes = self.bytes.saturating_add(s);
                        self.entry_count += 1;
                    }
                }
            }
        }
    }

    /// Estimated heap size of all retained entries (full walk, matching [`Self::bytes`]).
    pub fn estimated_bytes(&self) -> usize {
        self.nodes
            .iter()
            .map(|node| match node {
                LiveNode::Entry(e) => entry_bytes(e),
                LiveNode::Group(g) => group_header_bytes(g) + g.children.iter().map(entry_bytes).sum::<usize>(),
            })
            .sum()
    }

    /// Record a command as a new entry at the end of the list. Returns the entry's id, or
    /// nothing when recording is paused, the command's type is paused, the limit is 0, or
    /// ids are exhausted. Reaching the count or byte limit removes the oldest removable
    /// entries first.
    pub fn record(&mut self, name: String, command: String, params: serde_json::Value) -> Option<u64> {
        self.record_tracked(name, command, params)?.id
    }

    /// Record a command and return take-back info for the journal entry that recorded it,
    /// or `None` when nothing was recorded (paused, type-paused, limit 0, or id overflow).
    pub fn record_tracked(&mut self, name: String, command: String, params: serde_json::Value) -> Option<RecordedEntry> {
        self.record_tracked_with_art(name, command, params, None, Vec::new())
    }

    /// Record a command with the id of the stroke it ran on, if any, and the art it made.
    pub fn record_tracked_with_art(
        &mut self,
        name: String,
        command: String,
        params: serde_json::Value,
        ran_on_stroke: Option<u64>,
        made: Vec<MadeArt>,
    ) -> Option<RecordedEntry> {
        if self.recording_paused || self.limit == 0 || self.type_paused(&command) {
            return None;
        }
        let id = self.alloc_id()?;
        self.revision = new_revision();
        let entry = LiveEntry { id, name, command, params, ran_on_stroke, made, lock: Lock::None, pause_type: false, hotkey: None };
        let size = entry_bytes(&entry);
        self.nodes.push(LiveNode::Entry(entry));
        self.set_size(id, size);
        self.entry_count += 1;
        let mut evicted = Vec::new();
        while self.entry_count > self.limit || self.bytes > Self::MAX_BYTES {
            let Some(item) = self.remove_oldest_removable_tracked() else { break };
            // The provisional entry itself evicted when everything older is locked: nothing to restore.
            let is_self = matches!(&item, EvictedItem::Top { entry, .. } if entry.id == id);
            if !is_self {
                evicted.push(item);
            }
        }
        // The new entry itself can go again when everything older is locked.
        let entry = self.find_entry(id).is_some().then_some(id);
        Some(RecordedEntry { id: entry, evicted })
    }

    /// The entries in list order, with those in groups.
    fn entries(&self) -> impl Iterator<Item = &LiveEntry> {
        self.nodes.iter().flat_map(|node| match node {
            LiveNode::Entry(e) => std::slice::from_ref(e),
            LiveNode::Group(g) => g.children.as_slice(),
        })
    }

    fn entries_mut(&mut self) -> impl Iterator<Item = &mut LiveEntry> {
        self.nodes.iter_mut().flat_map(|node| match node {
            LiveNode::Entry(e) => std::slice::from_mut(e),
            LiveNode::Group(g) => g.children.as_mut_slice(),
        })
    }

    /// Note that the document took back the objects with an id from `next_id` on, and that other
    /// objects can get those ids. The entries recorded until now go on naming the objects taken back.
    /// Returns the entries that made them, for [`Self::note_redone`].
    pub fn note_undone(this: &mut std::sync::Arc<Self>, next_id: u64) -> Vec<u64> {
        let made_them = |e: &&LiveEntry| e.made.iter().any(|made| made.is_taken_back_to(next_id));
        let makers: Vec<u64> = this.entries().filter(made_them).map(|e| e.id).collect();
        if !makers.is_empty() {
            let live = std::sync::Arc::make_mut(this);
            let at = live.next_id;
            for made in live.entries_mut().flat_map(|e| &mut e.made).filter(|made| made.is_taken_back_to(next_id)) {
                made.undone_at = Some(at);
            }
        }
        makers
    }

    /// Note that a Redo brought back the objects that the entries `makers` made ([`Self::note_undone`]),
    /// `next_id` being the document's next id after it.
    pub fn note_redone(this: &mut std::sync::Arc<Self>, makers: &[u64], next_id: u64) {
        if makers.is_empty() {
            return;
        }
        let live = std::sync::Arc::make_mut(this);
        for made in live.entries_mut().filter(|e| makers.contains(&e.id)).flat_map(|e| &mut e.made).filter(|made| !made.reaches(next_id)) {
            made.undone_at = None;
        }
    }

    /// Undo a [`ActionStudio::record_tracked`] call: remove the entry it recorded and
    /// restore the entries it evicted in reverse eviction order. The current limits can
    /// evict only restored entries, oldest first. An entry whose group cannot return comes back at
    /// the top level, and a function key that another item has now is not restored. Returns
    /// `false` when the recorded entry was already gone; the evicted entries are restored then too.
    pub fn undo_tracked(&mut self, recorded: &RecordedEntry) -> bool {
        self.revision = new_revision();
        let mut removed = recorded.id.is_none();
        if let Some(eid) = recorded.id {
            if let Some(index) = self.nodes.iter().position(|n| n.id() == eid) {
                self.nodes.remove(index);
                self.drop_size(eid);
                self.entry_count = self.entry_count.saturating_sub(1);
                removed = true;
            } else if let Some(parent) = self.nodes.iter().position(|n| matches!(n, LiveNode::Group(g) if g.children.iter().any(|e| e.id == eid))) {
                let LiveNode::Group(mut group) = self.nodes.remove(parent) else { return false };
                let before_len = group.children.len();
                group.children.retain(|e| e.id != eid);
                self.entry_count = self.entry_count.saturating_sub(before_len - group.children.len());
                self.drop_size(eid);
                self.settle_group(parent, group);
                removed = true;
            }
        }
        let mut restored = HashSet::with_capacity(recorded.evicted.len());
        for item in recorded.evicted.iter().rev() {
            let (EvictedItem::Top { entry, .. } | EvictedItem::Child { entry, .. }) = item;
            self.restore_evicted(item);
            restored.insert(entry.id);
        }
        self.enforce_limit_on(|id| restored.contains(&id));
        removed
    }

    /// Put one evicted entry back. Everything still in the list keeps its present state. The entry
    /// returns to its group, and to its group's place in the list when that group is gone for good.
    fn restore_evicted(&mut self, item: &EvictedItem) {
        let (EvictedItem::Top { entry, .. } | EvictedItem::Child { entry, .. }) = item;
        let mut entry = entry.clone();
        entry.hotkey = entry.hotkey.filter(|key| !self.hotkey_in_use(key));
        let (id, size) = (entry.id, entry_bytes(&entry));
        match item {
            EvictedItem::Child { index, group_id, outcome, child_index, .. } if self.restore_group(*index, *group_id, outcome) => {
                let Some(group) = self.find_group_mut(*group_id) else { return };
                if group.lock.survives_limit() {
                    // A group's lock covers its entries.
                    entry.lock = group.lock;
                }
                group.children.insert((*child_index).min(group.children.len()), entry);
            }
            EvictedItem::Top { index, .. } | EvictedItem::Child { index, .. } => {
                self.nodes.insert((*index).min(self.nodes.len()), LiveNode::Entry(entry));
            }
        }
        self.set_size(id, size);
        self.entry_count += 1;
    }

    /// Make sure the group an evicted entry belonged to is in the list, putting it back when that
    /// eviction disbanded it. Returns whether the group is there: it stays gone when it was
    /// disbanded or deleted later, or when its last entry is gone, grouped, or fully locked.
    fn restore_group(&mut self, index: usize, group_id: u64, outcome: &GroupOutcome) -> bool {
        if self.find_group(group_id).is_some() {
            return true;
        }
        let (at, last, mut group) = match outcome {
            GroupOutcome::Kept => return false,
            GroupOutcome::Emptied { group } => (index.min(self.nodes.len()), None, group.clone()),
            GroupOutcome::Disbanded { group, last } => {
                let Some(at) = self.nodes.iter().position(|n| matches!(n, LiveNode::Entry(e) if e.id == *last && !e.lock.survives_clear())) else {
                    return false;
                };
                (at, Some(at), group.clone())
            }
        };
        group.hotkey = group.hotkey.filter(|key| !self.hotkey_in_use(key));
        if let Some(last) = last
            && let LiveNode::Entry(entry) = self.nodes.remove(last)
        {
            group.children.push(entry);
        }
        self.set_size(group.id, group_header_bytes(&group));
        self.nodes.insert(at, LiveNode::Group(group));
        true
    }

    /// Whether an entry or a group in the list has this function key.
    fn hotkey_in_use(&self, key: &str) -> bool {
        self.nodes.iter().any(|node| match node {
            LiveNode::Entry(e) => e.hotkey.as_deref() == Some(key),
            LiveNode::Group(g) => g.hotkey.as_deref() == Some(key) || g.children.iter().any(|e| e.hotkey.as_deref() == Some(key)),
        })
    }

    /// Apply the count and byte limits to all removable entries.
    fn enforce_limit(&mut self) {
        self.enforce_limit_on(|_| true);
    }

    /// Evict eligible entries oldest first until both limits are met or no candidates remain.
    fn enforce_limit_on(&mut self, may_go: impl Fn(u64) -> bool) {
        if self.entry_count <= self.limit && self.bytes <= Self::MAX_BYTES {
            return;
        }
        let victims = self.limit_victims(may_go);
        if victims.is_empty() {
            return;
        }
        let mut kept = Vec::with_capacity(self.nodes.len());
        for node in self.nodes.drain(..) {
            match node {
                LiveNode::Entry(e) => {
                    if !victims.contains(&e.id) {
                        kept.push(LiveNode::Entry(e));
                    }
                }
                LiveNode::Group(mut g) => {
                    let before = g.children.len();
                    g.children.retain(|e| !victims.contains(&e.id));
                    match g.children.len() {
                        left if left == before => kept.push(LiveNode::Group(g)),
                        0 => {}
                        1 if !g.children[0].lock.survives_clear() => {
                            kept.push(LiveNode::Entry(g.children.remove(0)));
                        }
                        _ => kept.push(LiveNode::Group(g)),
                    }
                }
            }
        }
        self.nodes = kept;
        self.rebuild_sizes();
    }

    /// Pick the oldest removable entries that pass `may_go` until both limits are met.
    /// Count group headers freed by eviction.
    fn limit_victims(&self, may_go: impl Fn(u64) -> bool) -> HashSet<u64> {
        /// What the removals so far leave of an unlocked group.
        struct Left {
            header: usize,
            children: usize,
            holds_locked: bool,
        }
        let entry_size = |e: &LiveEntry| self.sizes.get(&e.id).copied().unwrap_or_else(|| entry_bytes(e));
        let mut groups: Vec<Left> = Vec::new();
        // Each removable entry's recording age (id), estimated size, and place in `groups`.
        let mut removable: Vec<(u64, usize, Option<usize>)> = Vec::new();
        for node in &self.nodes {
            match node {
                LiveNode::Entry(e) if !e.survives_limit() && may_go(e.id) => removable.push((e.id, entry_size(e), None)),
                LiveNode::Group(g) if !g.lock.survives_limit() => {
                    let at = groups.len();
                    groups.push(Left {
                        header: self.sizes.get(&g.id).copied().unwrap_or_else(|| group_header_bytes(g)),
                        children: g.children.len(),
                        holds_locked: g.children.iter().any(|e| e.lock.survives_clear()),
                    });
                    removable.extend(g.children.iter().filter(|e| !e.survives_limit() && may_go(e.id)).map(|e| (e.id, entry_size(e), Some(at))));
                }
                _ => {}
            }
        }
        removable.sort_unstable_by_key(|&(id, _, _)| id);
        let mut remaining_count = self.entry_count;
        let mut remaining_bytes = self.bytes;
        let mut victims = HashSet::new();
        for (id, size, group) in removable {
            if remaining_count <= self.limit && remaining_bytes <= Self::MAX_BYTES {
                break;
            }
            victims.insert(id);
            remaining_count = remaining_count.saturating_sub(1);
            remaining_bytes = remaining_bytes.saturating_sub(size);
            if let Some(left) = group.and_then(|at| groups.get_mut(at)) {
                left.children -= 1;
                if left.children <= 1 && !left.holds_locked {
                    remaining_bytes = remaining_bytes.saturating_sub(std::mem::take(&mut left.header));
                }
            }
        }
        victims
    }

    fn remove_oldest_removable_tracked(&mut self) -> Option<EvictedItem> {
        // Pick by recording age (smallest id), not list position, so reordering or
        // grouping does not protect an older entry over a newer one.
        let mut oldest: Option<(u64, usize, Option<usize>)> = None;
        for (index, node) in self.nodes.iter().enumerate() {
            match node {
                LiveNode::Entry(e) if !e.survives_limit() => {
                    if oldest.is_none_or(|(id, _, _)| e.id < id) {
                        oldest = Some((e.id, index, None));
                    }
                }
                LiveNode::Group(g) if !g.lock.survives_limit() => {
                    for (child_idx, e) in g.children.iter().enumerate() {
                        if !e.survives_limit() && oldest.is_none_or(|(id, _, _)| e.id < id) {
                            oldest = Some((e.id, index, Some(child_idx)));
                        }
                    }
                }
                _ => {}
            }
        }
        let (_, index, child) = oldest?;
        match child {
            None => match self.nodes.remove(index) {
                LiveNode::Entry(entry) => {
                    self.drop_size(entry.id);
                    self.entry_count = self.entry_count.saturating_sub(1);
                    Some(EvictedItem::Top { index, entry })
                }
                other => {
                    self.nodes.insert(index, other);
                    None
                }
            },
            Some(child_idx) => {
                let LiveNode::Group(mut group) = self.nodes.remove(index) else { return None };
                let group_id = group.id;
                let entry = group.children.remove(child_idx);
                self.drop_size(entry.id);
                self.entry_count = self.entry_count.saturating_sub(1);
                let outcome = self.settle_group(index, group);
                Some(EvictedItem::Child { index, group_id, outcome, child_index: child_idx, entry })
            }
        }
    }

    /// Put a group back after a child was taken out, disbanding it under two children.
    /// Returns what became of it.
    fn settle_group(&mut self, index: usize, mut group: LiveGroup) -> GroupOutcome {
        let index = index.min(self.nodes.len());
        match group.children.len() {
            0 => {
                self.drop_size(group.id);
                GroupOutcome::Emptied { group }
            }
            // A fully locked group or last child stays put: promoting the child to the top level
            // would move a locked entry, so the group keeps it.
            1 if !group.lock.survives_clear() && !group.children[0].lock.survives_clear() => {
                self.drop_size(group.id);
                let only = group.children.remove(0);
                let last = only.id;
                self.nodes.insert(index, LiveNode::Entry(only));
                GroupOutcome::Disbanded { group, last }
            }
            _ => {
                self.nodes.insert(index, LiveNode::Group(group));
                GroupOutcome::Kept
            }
        }
    }

    pub fn find_entry(&self, id: u64) -> Option<&LiveEntry> {
        self.nodes.iter().find_map(|node| match node {
            LiveNode::Entry(e) if e.id == id => Some(e),
            LiveNode::Group(g) => g.children.iter().find(|e| e.id == id),
            _ => None,
        })
    }

    pub(crate) fn find_group_mut(&mut self, id: u64) -> Option<&mut LiveGroup> {
        self.nodes.iter_mut().find_map(|node| match node {
            LiveNode::Group(g) if g.id == id => Some(g),
            _ => None,
        })
    }

    fn find_entry_mut(&mut self, id: u64) -> Option<&mut LiveEntry> {
        self.nodes.iter_mut().find_map(|node| match node {
            LiveNode::Entry(e) if e.id == id => Some(e),
            LiveNode::Group(g) => g.children.iter_mut().find(|e| e.id == id),
            _ => None,
        })
    }

    pub fn find_group(&self, id: u64) -> Option<&LiveGroup> {
        self.nodes.iter().find_map(|node| match node {
            LiveNode::Group(g) if g.id == id => Some(g),
            _ => None,
        })
    }

    /// Rename an entry or a group.
    pub fn rename(&mut self, id: u64, name: String) -> bool {
        self.revision = new_revision();
        if let Some(entry) = self.find_entry_mut(id) {
            entry.name = name;
            let size = entry_bytes(entry);
            self.set_size(id, size);
            return true;
        }
        let updated = match self.nodes.iter_mut().find_map(|node| match node {
            LiveNode::Group(g) if g.id == id => Some(g),
            _ => None,
        }) {
            Some(group) => {
                group.name = name;
                Some(group_header_bytes(group))
            }
            None => None,
        };
        if let Some(size) = updated {
            self.set_size(id, size);
            true
        } else {
            false
        }
    }

    /// Set an entry's or a group's lock. Unlocking applies the history limit, which can remove
    /// what was unlocked.
    pub fn set_lock(&mut self, id: u64, lock: Lock) -> bool {
        self.set_locks(&[id], lock).is_ok()
    }

    /// Set the lock of the entries and groups in `ids`, a group's with all of its entries, then
    /// apply the history limit once if that unlocked any. The error is the first id that is not in
    /// the list; no lock changes then.
    pub fn set_locks(&mut self, ids: &[u64], lock: Lock) -> Result<(), u64> {
        let targets: HashSet<_> = ids.iter().copied().collect();
        let mut missing = targets.clone();
        for node in &self.nodes {
            missing.remove(&node.id());
            if let LiveNode::Group(group) = node {
                for child in &group.children {
                    missing.remove(&child.id);
                }
            }
        }
        if let Some(&id) = ids.iter().find(|id| missing.contains(*id)) {
            return Err(id);
        }
        self.revision = new_revision();
        let mut unlocked = false;
        let mut set = |held: &mut Lock| unlocked |= std::mem::replace(held, lock).survives_limit() && !lock.survives_limit();
        for node in &mut self.nodes {
            match node {
                LiveNode::Entry(entry) if targets.contains(&entry.id) => set(&mut entry.lock),
                LiveNode::Group(group) => {
                    let set_group = targets.contains(&group.id);
                    if set_group {
                        set(&mut group.lock);
                    }
                    for child in &mut group.children {
                        if set_group || targets.contains(&child.id) {
                            set(&mut child.lock);
                        }
                    }
                }
                LiveNode::Entry(_) => {}
            }
        }
        if unlocked {
            self.enforce_limit();
        }
        Ok(())
    }

    /// Tick or untick an entry's pause-this-type field. Unticking applies the history limit, which
    /// can remove the entry.
    pub fn set_pause_type(&mut self, id: u64, paused: bool) -> bool {
        self.revision = new_revision();
        match self.find_entry_mut(id) {
            Some(entry) => {
                let resumed = std::mem::replace(&mut entry.pause_type, paused) && !paused;
                if resumed {
                    self.enforce_limit();
                }
                true
            }
            None => false,
        }
    }

    /// Replace an entry's recorded params (what playing it replays). Groups hold no
    /// params, and a locked entry stays as it is.
    pub fn set_params(&mut self, id: u64, params: serde_json::Value) -> bool {
        self.revision = new_revision();
        if self.find_entry(id).is_none() {
            return false;
        }
        match self.find_entry_mut(id) {
            Some(entry) if !entry.lock.survives_clear() => {
                entry.params = params;
                let size = entry_bytes(entry);
                self.set_size(id, size);
                self.enforce_limit();
                true
            }
            _ => false,
        }
    }

    /// Set the history limit (clamped to [`Self::MAX_LIMIT`]), removing the oldest
    /// removable entries when it shrinks.
    pub fn set_limit(&mut self, limit: usize) {
        self.revision = new_revision();
        self.limit = limit.min(Self::MAX_LIMIT);
        self.enforce_limit();
    }

    /// Collapse or expand a group in the list.
    pub fn set_collapsed(&mut self, id: u64, collapsed: bool) -> bool {
        self.revision = new_revision();
        match self.nodes.iter_mut().find_map(|node| match node {
            LiveNode::Group(g) if g.id == id => Some(g),
            _ => None,
        }) {
            Some(group) => {
                group.collapsed = collapsed;
                true
            }
            None => false,
        }
    }

    /// Untick every entry's pause-this-type field, then apply the history limit to the entries it kept.
    pub fn clear_pause_types(&mut self) {
        self.resume_entries(|_| true);
    }

    /// Untick the pause-this-type field of every entry with the command of entry `id`, then apply the
    /// history limit once, oldest first. `false` when there is no entry `id`.
    pub fn resume_type(&mut self, id: u64) -> bool {
        let Some(command) = self.find_entry(id).map(|e| e.command.clone()) else { return false };
        self.resume_entries(|e| e.command == command);
        true
    }

    /// Untick the pause-this-type field of the entries that `resumes` picks, then apply the history
    /// limit once if any was ticked.
    fn resume_entries(&mut self, resumes: impl Fn(&LiveEntry) -> bool) {
        self.revision = new_revision();
        let mut resumed = false;
        let mut clear = |e: &mut LiveEntry| resumed |= resumes(e) && std::mem::take(&mut e.pause_type);
        for node in &mut self.nodes {
            match node {
                LiveNode::Entry(e) => clear(e),
                LiveNode::Group(g) => g.children.iter_mut().for_each(&mut clear),
            }
        }
        if resumed {
            self.enforce_limit();
        }
    }

    /// Assign (or clear, with `None`) an entry's or a group's function key.
    /// Assigning a key clears it from any other entry or group that held it.
    pub fn set_hotkey(&mut self, id: u64, hotkey: Option<String>) -> bool {
        self.revision = new_revision();
        if self.find_entry(id).is_none() && self.find_group(id).is_none() {
            return false;
        }
        if let Some(ref key) = hotkey {
            for node in &mut self.nodes {
                match node {
                    LiveNode::Entry(e) => {
                        if e.id != id && e.hotkey.as_deref() == Some(key.as_str()) {
                            e.hotkey = None;
                        }
                    }
                    LiveNode::Group(g) => {
                        if g.id != id && g.hotkey.as_deref() == Some(key.as_str()) {
                            g.hotkey = None;
                        }
                        for e in &mut g.children {
                            if e.id != id && e.hotkey.as_deref() == Some(key.as_str()) {
                                e.hotkey = None;
                            }
                        }
                    }
                }
            }
        }
        if let Some(entry) = self.find_entry_mut(id) {
            entry.hotkey = hotkey;
            return true;
        }
        match self.nodes.iter_mut().find_map(|node| match node {
            LiveNode::Group(g) if g.id == id => Some(g),
            _ => None,
        }) {
            Some(group) => {
                group.hotkey = hotkey;
                true
            }
            None => false,
        }
    }

    /// Delete an entry or a group. A locked item stays, and so does a group that
    /// holds a locked entry. An entry of a locked group goes once it is unlocked itself.
    pub fn delete(&mut self, id: u64) -> bool {
        self.revision = new_revision();
        if let Some(index) = self.nodes.iter().position(|n| n.id() == id) {
            match &self.nodes[index] {
                LiveNode::Entry(e) if e.lock.survives_clear() => return false,
                LiveNode::Group(g) if g.lock.survives_clear() || g.children.iter().any(|e| e.lock.survives_clear()) => return false,
                _ => {}
            }
            let removed = self.nodes.remove(index);
            match removed {
                LiveNode::Entry(e) => {
                    self.drop_size(e.id);
                    self.entry_count = self.entry_count.saturating_sub(1);
                }
                LiveNode::Group(g) => {
                    self.drop_size(g.id);
                    self.entry_count = self.entry_count.saturating_sub(g.children.len());
                    for c in g.children {
                        self.drop_size(c.id);
                    }
                }
            }
            return true;
        }
        let Some(parent) = self.nodes.iter().position(|node| matches!(node, LiveNode::Group(g) if g.children.iter().any(|e| e.id == id))) else {
            return false;
        };
        if self.find_entry(id).is_some_and(|e| e.lock.survives_clear()) {
            return false;
        }
        let mut group = match self.nodes.remove(parent) {
            LiveNode::Group(g) => g,
            other => {
                self.nodes.insert(parent, other);
                return false;
            }
        };
        let before_len = group.children.len();
        group.children.retain(|e| e.id != id);
        self.entry_count = self.entry_count.saturating_sub(before_len - group.children.len());
        self.drop_size(id);
        self.settle_group(parent, group);
        true
    }

    /// Clear the list, keeping only locked entries and groups.
    pub fn clear(&mut self) {
        self.revision = new_revision();
        self.nodes.retain(|node| match node {
            LiveNode::Entry(e) => e.lock.survives_clear(),
            LiveNode::Group(g) => g.lock.survives_clear() || g.children.iter().any(|e| e.lock.survives_clear()),
        });
        for node in &mut self.nodes {
            if let LiveNode::Group(g) = node
                && !g.lock.survives_clear()
            {
                g.children.retain(|e| e.lock.survives_clear());
            }
        }
        // A kept group can drop under two children here; that is fine, it stays a group.
        self.rebuild_sizes();
    }

    /// Take a node or an entry out of the list, returning it. Locked items stay put,
    /// and so does a group holding a locked entry.
    fn take(&mut self, id: u64) -> Option<LiveNode> {
        if let Some(index) = self.nodes.iter().position(|n| n.id() == id) {
            let protected = match &self.nodes[index] {
                LiveNode::Entry(e) => e.lock.survives_clear(),
                LiveNode::Group(g) => g.lock.survives_clear() || g.children.iter().any(|e| e.lock.survives_clear()),
            };
            if protected {
                return None;
            }
            return Some(self.nodes.remove(index));
        }
        let parent = self.nodes.iter().position(|node| matches!(node, LiveNode::Group(g) if g.children.iter().any(|e| e.id == id)))?;
        if self.find_entry(id).is_some_and(|e| e.lock.survives_clear()) {
            return None;
        }
        let mut group = match self.nodes.remove(parent) {
            LiveNode::Group(g) => g,
            other => {
                self.nodes.insert(parent, other);
                return None;
            }
        };
        let child = group.children.iter().position(|e| e.id == id)?;
        let entry = group.children.remove(child);
        self.settle_group(parent, group);
        Some(LiveNode::Entry(entry))
    }

    /// The place of the group that goes away when entry `id` is taken out.
    fn position_of_group_with_only(&self, id: u64) -> Option<usize> {
        self.nodes.iter().position(|node| matches!(node, LiveNode::Group(g) if matches!(g.children.as_slice(), [only] if only.id == id)))
    }

    /// Move an entry or a group to a new place: into the named group (or the top level with
    /// no group), at the given index among that level's children. A group with fewer than
    /// two children left disbands, unless it is locked. Locked items do not move, and nothing
    /// moves into a locked group from outside; a refused move leaves the list unchanged.
    pub fn move_to(&mut self, id: u64, parent: Option<u64>, index: usize) -> bool {
        self.revision = new_revision();
        if parent == Some(id) {
            return false;
        }
        // A reorder inside the group the entry already sits in keeps the group as it is.
        if let Some(group_id) = parent
            && let Some(group) = self.find_group(group_id)
            && let Some(child) = group.children.iter().position(|e| e.id == id)
        {
            if self.find_entry(id).is_some_and(|e| e.lock.survives_clear()) {
                return false;
            }
            let Some(at) = self.nodes.iter().position(|n| n.id() == group_id) else { return false };
            let mut group = match self.nodes.remove(at) {
                LiveNode::Group(g) => g,
                other => {
                    self.nodes.insert(at, other);
                    return false;
                }
            };
            let entry = group.children.remove(child);
            let to = index.min(group.children.len());
            group.children.insert(to, entry);
            self.nodes.insert(at, LiveNode::Group(group));
            return true;
        }
        // Refuse before taking anything out: the destination group must exist and not be
        // locked, and a group cannot go inside a group.
        if let Some(group_id) = parent
            && (self.find_group(group_id).is_none_or(|g| g.lock.survives_clear()) || self.find_group(id).is_some())
        {
            return false;
        }
        let emptied = self.position_of_group_with_only(id);
        let Some(node) = self.take(id) else { return false };
        match parent {
            None => {
                // The emptied group is gone, so every place after it is one lower.
                let index = if emptied.is_some_and(|at| at < index) { index - 1 } else { index };
                let at = index.min(self.nodes.len());
                self.nodes.insert(at, node);
            }
            Some(group_id) => {
                let LiveNode::Entry(entry) = node else {
                    self.nodes.push(node);
                    return false;
                };
                let Some(at) = self.nodes.iter().position(|n| n.id() == group_id) else {
                    self.nodes.push(LiveNode::Entry(entry));
                    return false;
                };
                let mut group = match self.nodes.remove(at) {
                    LiveNode::Group(g) => g,
                    other => {
                        self.nodes.insert(at, other);
                        self.nodes.push(LiveNode::Entry(entry));
                        return false;
                    }
                };
                let child_at = index.min(group.children.len());
                group.children.insert(child_at, entry);
                self.nodes.insert(at, LiveNode::Group(group));
            }
        }
        true
    }

    /// Drop an entry onto another entry, grouping the pair (or joining the target's group).
    /// Returns the group's id. Locked entries neither move nor are grouped onto.
    pub fn group_onto(&mut self, moving_id: u64, target_id: u64) -> Option<u64> {
        self.revision = new_revision();
        if moving_id == target_id || self.find_entry(moving_id).is_none() || self.find_entry(target_id).is_none() {
            return None;
        }
        // A fully locked target cannot be wrapped in a new group.
        if self.find_entry(target_id).is_some_and(|e| e.lock.survives_clear()) {
            return None;
        }
        let in_group = self.nodes.iter().any(|node| matches!(node, LiveNode::Group(g) if g.children.iter().any(|e| e.id == target_id)));
        if in_group {
            let parent = self.nodes.iter().find_map(|node| match node {
                LiveNode::Group(g) if g.children.iter().any(|e| e.id == target_id) => Some(g.id),
                _ => None,
            })?;
            return self.move_to(moving_id, Some(parent), usize::MAX).then_some(parent);
        }
        let moving = self.take(moving_id)?;
        let LiveNode::Entry(moving) = moving else {
            self.nodes.push(moving);
            return None;
        };
        let Some(at) = self.nodes.iter().position(|n| n.id() == target_id) else {
            self.nodes.push(LiveNode::Entry(moving));
            return None;
        };
        let target = match self.nodes.remove(at) {
            LiveNode::Entry(e) => e,
            other => {
                self.nodes.insert(at, other);
                self.nodes.push(LiveNode::Entry(moving));
                return None;
            }
        };
        let Some(id) = self.alloc_id() else {
            self.nodes.insert(at, LiveNode::Entry(target));
            self.nodes.push(LiveNode::Entry(moving));
            return None;
        };
        let group = LiveGroup { id, name: "Group".into(), lock: Lock::None, collapsed: false, hotkey: None, children: vec![target, moving] };
        let header = group_header_bytes(&group);
        self.nodes.insert(at, LiveNode::Group(group));
        self.set_size(id, header);
        Some(id)
    }

    /// Is `id` the entry recorded last of those still in the list, wherever it was moved?
    pub fn is_newest_entry(&self, id: u64) -> bool {
        // A newer entry is usually at the end, so the search starts there.
        let newer = self.nodes.iter().rev().any(|node| match node {
            LiveNode::Entry(entry) => entry.id > id,
            LiveNode::Group(group) => group.children.iter().any(|entry| entry.id > id),
        });
        !newer && self.find_entry(id).is_some()
    }

    /// The recorded entries an item plays, in playback order.
    pub fn entries_to_play(&self, id: u64) -> &[LiveEntry] {
        if let Some(entry) = self.find_entry(id) {
            return std::slice::from_ref(entry);
        }
        self.find_group(id).map_or(&[], |group| group.children.as_slice())
    }

    /// The steps an entry or a group plays, in order: one step for an entry, the group's
    /// children for a group.
    pub fn steps(&self, id: u64) -> Vec<(String, serde_json::Value)> {
        self.entries_to_play(id).iter().map(|entry| (entry.command.clone(), entry.params.clone())).collect()
    }
}

fn group_header_bytes(g: &LiveGroup) -> usize {
    std::mem::size_of::<LiveGroup>() + g.name.capacity()
}

fn entry_bytes(e: &LiveEntry) -> usize {
    let ids = |made: &MadeArt| (made.roots.capacity() + made.inner.capacity()) * std::mem::size_of::<u64>();
    let made = e.made.capacity() * std::mem::size_of::<MadeArt>() + e.made.iter().map(ids).sum::<usize>();
    std::mem::size_of::<LiveEntry>() + e.name.capacity() + e.command.capacity() + json_heap_bytes(&e.params) + made
}

fn json_heap_bytes(v: &serde_json::Value) -> usize {
    match v {
        serde_json::Value::String(s) => s.capacity(),
        serde_json::Value::Array(a) => 16 + a.capacity() * std::mem::size_of::<serde_json::Value>() + a.iter().map(json_heap_bytes).sum::<usize>(),
        serde_json::Value::Object(m) => {
            m.iter().map(|(k, v)| 48 + k.capacity() + std::mem::size_of::<serde_json::Value>() + json_heap_bytes(v)).sum()
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorded(commands: &[&str]) -> ActionStudio {
        // Recording starts paused; the helper resumes it, as the panel does.
        let mut live = ActionStudio { recording_paused: false, ..ActionStudio::default() };
        for command in commands {
            live.record((*command).into(), (*command).into(), serde_json::json!({}));
        }
        live
    }

    #[test]
    fn undone_art_stays_named_in_the_entries_recorded_before() {
        let mut live = recorded(&[]);
        for (command, roots, inner) in [("a", vec![4], vec![]), ("b", vec![5], vec![6]), ("c", vec![7], vec![])] {
            let made = vec![MadeArt { roots, inner, ..MadeArt::default() }];
            live.record_tracked_with_art(command.into(), command.into(), serde_json::json!({}), None, made).unwrap();
        }
        let ids: Vec<u64> = live.nodes.iter().map(LiveNode::id).collect();
        live.group_onto(ids[2], ids[1]).unwrap();
        let mut live = std::sync::Arc::new(live);
        let named =
            |live: &ActionStudio, entry: u64| ids.iter().map(|&id| live.find_entry(id).unwrap().made[0].is_named_in(id, entry)).collect::<Vec<_>>();

        // A later Undo, which takes nothing more back, leaves the place of the first one.
        assert_eq!(ActionStudio::note_undone(&mut live, 6), ids[1..]);
        let later = std::sync::Arc::make_mut(&mut live).record("d".into(), "d".into(), serde_json::json!({})).unwrap();
        assert!(ActionStudio::note_undone(&mut live, 6).is_empty());
        assert_eq!((named(&live, ids[2]), named(&live, later)), (vec![true; 3], vec![true, false, false]));
        // An entry does not name art that a later one made.
        assert_eq!(named(&live, ids[0]), [true, false, false]);

        // The Redo of a step brings back only the art with ids below the next one.
        ActionStudio::note_redone(&mut live, &ids[1..], 7);
        assert_eq!(named(&live, later), [true, true, false]);
        ActionStudio::note_redone(&mut live, &ids[1..], 8);
        assert_eq!(named(&live, later), [true; 3]);
        assert_eq!(live.bytes(), live.estimated_bytes());
    }

    /// The commands of the list, those of a group in brackets.
    fn outline(live: &ActionStudio) -> String {
        let node = |node: &LiveNode| match node {
            LiveNode::Entry(e) => e.command.clone(),
            LiveNode::Group(g) => format!("({})", g.children.iter().map(|e| e.command.as_str()).collect::<String>()),
        };
        live.nodes.iter().map(node).collect()
    }

    fn commands(live: &ActionStudio) -> Vec<String> {
        let mut out = Vec::new();
        for node in &live.nodes {
            match node {
                LiveNode::Entry(e) => out.push(e.command.clone()),
                LiveNode::Group(g) => out.extend(g.children.iter().map(|e| e.command.clone())),
            }
        }
        out
    }

    #[test]
    fn recording_appends_entries_in_order() {
        let live = recorded(&["a", "b", "c"]);
        assert_eq!(commands(&live), ["a", "b", "c"]);
        assert_eq!(live.entry_count(), 3);
    }

    /// Every method that changes the list gives it a version of its own. A copy keeps the version, and two copies
    /// that change apart from each other never come to share one.
    #[test]
    fn a_changed_list_has_a_new_revision() {
        type Change = (&'static str, fn(&mut ActionStudio));
        let changes: [Change; _] = [
            ("record", |l| assert_eq!(l.record("d".into(), "d".into(), serde_json::json!({})), Some(4))),
            ("rename", |l| assert!(l.rename(1, "First".into()))),
            ("lock", |l| assert!(l.set_lock(3, Lock::History))),
            ("pause", |l| assert!(l.set_pause_type(1, true))),
            ("resume", ActionStudio::clear_pause_types),
            ("params", |l| assert!(l.set_params(1, serde_json::json!({"x": 1})))),
            ("hotkey", |l| assert!(l.set_hotkey(1, Some("F9".into())))),
            ("group", |l| assert_eq!(l.group_onto(2, 1), Some(5))),
            ("collapse", |l| assert!(l.set_collapsed(5, true))),
            ("move", |l| assert!(l.move_to(4, None, 0))),
            ("limit", |l| l.set_limit(3)),
            ("delete", |l| assert!(l.delete(2))),
            ("clear", ActionStudio::clear),
        ];
        let mut live = recorded(&["a", "b", "c"]);
        for (name, change) in changes {
            let before = live.clone();
            assert_eq!(before.revision(), live.revision());
            change(&mut live);
            assert_ne!(live, before, "{name} changes the list");
            assert_ne!(live.revision(), before.revision(), "{name}");
        }
        let mut live = recorded(&["a"]);
        let mut copy = live.clone();
        live.rename(1, "One".into());
        copy.rename(1, "Two".into());
        assert_ne!(live.revision(), copy.revision());

        let mut live = recorded(&["a"]);
        let kept = live.revision();
        let recorded = live.record_tracked("b".into(), "b".into(), serde_json::json!({})).unwrap();
        let with_b = live.revision();
        assert!(live.undo_tracked(&recorded));
        assert!(live.revision() != kept && live.revision() != with_b, "taking an entry back is a change");
        let version = live.revision();
        live.nodes.clear();
        assert_eq!(live.revision(), version, "editing nodes directly leaves the revision as it was");
    }

    /// The newest entry is the one recorded last, also after it moved up the list or into a group.
    #[test]
    fn the_newest_entry_is_the_one_recorded_last() {
        let newest = |live: &ActionStudio| live.newest_entry().map(|e| e.command.clone());
        let mut live = recorded(&["a", "b", "c"]);
        assert_eq!(newest(&live).as_deref(), Some("c"));
        assert!(live.move_to(3, None, 0));
        assert_eq!(newest(&live).as_deref(), Some("c"), "moved to the top");
        assert!(live.group_onto(3, 1).is_some());
        assert_eq!(newest(&live).as_deref(), Some("c"), "in a group, whose own id is greater");
        assert!(live.delete(3));
        assert_eq!(newest(&live).as_deref(), Some("b"));
        live.clear();
        assert_eq!(newest(&live), None);
    }

    #[test]
    fn a_paused_recording_records_nothing() {
        let mut live = recorded(&["a"]);
        live.recording_paused = true;
        assert_eq!(live.record("b".into(), "b".into(), serde_json::json!({})), None);
        assert_eq!(commands(&live), ["a"]);
    }

    #[test]
    fn a_ticked_type_pauses_recording_that_type_only() {
        let mut live = recorded(&["a"]);
        let id = live.find_entry(1).unwrap().id;
        assert!(live.set_pause_type(id, true));
        assert_eq!(live.record("a".into(), "a".into(), serde_json::json!({})), None);
        assert!(live.record("b".into(), "b".into(), serde_json::json!({})).is_some());
        live.clear_pause_types();
        assert!(live.record("a".into(), "a".into(), serde_json::json!({})).is_some());
    }

    #[test]
    fn the_limit_removes_the_oldest_removable_entries_first() {
        let mut live = ActionStudio { limit: 3, recording_paused: false, ..ActionStudio::default() };
        for command in ["a", "b", "c", "d"] {
            live.record(command.into(), command.into(), serde_json::json!({}));
        }
        assert_eq!(commands(&live), ["b", "c", "d"]);
    }

    #[test]
    fn the_limit_spares_locked_entries() {
        let mut live = ActionStudio { limit: 2, recording_paused: false, ..ActionStudio::default() };
        live.record("a".into(), "a".into(), serde_json::json!({}));
        let first = live.nodes[0].id();
        live.set_lock(first, Lock::History);
        for command in ["b", "c"] {
            live.record(command.into(), command.into(), serde_json::json!({}));
        }
        assert_eq!(commands(&live), ["a", "c"]);
    }

    #[test]
    fn a_paused_type_stays_paused_when_the_limit_is_reached() {
        let mut live = ActionStudio { limit: 2, recording_paused: false, ..ActionStudio::default() };
        live.record("a".into(), "a".into(), serde_json::json!({}));
        let first = live.nodes[0].id();
        live.set_pause_type(first, true);
        for command in ["b", "c", "a"] {
            live.record(command.into(), command.into(), serde_json::json!({}));
        }
        assert_eq!(commands(&live), ["a", "c"], "recording past the limit keeps the entry, and no second \"a\" is recorded");
        live.set_limit(1);
        assert_eq!(commands(&live), ["a"], "a lowered limit keeps it too");
        live.clear_pause_types();
        live.record("a".into(), "a".into(), serde_json::json!({}));
        assert_eq!(live.nodes.len(), 1, "a resumed entry is removable again");
        assert_ne!(live.nodes[0].id(), first, "the new entry took its place");
    }

    #[test]
    fn the_limit_spares_a_paused_child_of_an_unlocked_group() {
        let mut live = recorded(&["a", "b", "c", "d"]);
        let ids: Vec<_> = live.nodes.iter().map(LiveNode::id).collect();
        let group = live.group_onto(ids[1], ids[0]).expect("grouped");
        for &id in &ids[2..] {
            assert_eq!(live.group_onto(id, ids[0]), Some(group));
        }
        assert!(live.set_pause_type(ids[0], true));
        live.set_limit(4);

        assert!(live.record("e".into(), "e".into(), serde_json::json!({})).is_some());
        assert_eq!(commands(&live), ["a", "c", "d", "e"]);
        assert!(live.type_paused("a"));

        live.set_limit(3);
        let children = &live.find_group(group).unwrap().children;
        assert_eq!(children.iter().map(|entry| entry.id).collect::<Vec<_>>(), [ids[0], ids[3]]);
        assert!(children[0].pause_type);
    }

    #[test]
    fn resuming_a_type_applies_the_history_limit() {
        for resume_all in [false, true] {
            let mut live = recorded(&["a"]);
            let first = live.nodes[0].id();
            live.set_pause_type(first, true);
            live.set_limit(0);
            assert_eq!(commands(&live), ["a"], "the paused entry stays");
            if resume_all {
                live.clear_pause_types();
            } else {
                live.set_pause_type(first, false);
            }
            assert_eq!(live.entry_count(), 0, "resume all: {resume_all}");
        }
    }

    #[test]
    fn locked_entries_cannot_be_deleted_or_moved() {
        let mut live = recorded(&["a", "b"]);
        let first = live.nodes[0].id();
        live.set_lock(first, Lock::Full);
        assert!(!live.delete(first));
        assert!(!live.move_to(first, None, 1));
        assert_eq!(commands(&live), ["a", "b"]);
    }

    #[test]
    fn clearing_keeps_only_fully_locked_items() {
        let mut live = recorded(&["a", "b", "c"]);
        let (a, b) = (live.nodes[0].id(), live.nodes[1].id());
        live.set_lock(a, Lock::History);
        live.set_lock(b, Lock::Full);
        live.clear();
        assert_eq!(commands(&live), ["b"]);
    }

    #[test]
    fn grouping_two_entries_and_disbanding_under_two() {
        let mut live = recorded(&["a", "b", "c"]);
        let (a, b) = (live.nodes[0].id(), live.nodes[1].id());
        let group = live.group_onto(b, a).expect("grouped");
        assert_eq!(live.nodes.len(), 2);
        assert_eq!(live.steps(group).len(), 2);
        assert!(live.delete(b));
        // One child left: the group disbanded back to a plain entry.
        assert!(matches!(live.nodes[0], LiveNode::Entry(_)));
        assert_eq!(commands(&live), ["a", "c"]);
    }

    #[test]
    fn moving_an_entry_out_of_a_group_disbands_it_under_two() {
        let mut live = recorded(&["a", "b", "c"]);
        let (a, b) = (live.nodes[0].id(), live.nodes[1].id());
        live.group_onto(b, a);
        assert!(live.move_to(b, None, 2));
        assert_eq!(live.nodes.len(), 3);
        assert_eq!(commands(&live), ["a", "c", "b"]);
    }

    #[test]
    fn a_locked_group_keeps_its_children_under_the_limit_and_from_deletion() {
        let mut live = ActionStudio { limit: 3, recording_paused: false, ..ActionStudio::default() };
        for command in ["a", "b", "c"] {
            live.record(command.into(), command.into(), serde_json::json!({}));
        }
        let (a, b) = (live.nodes[0].id(), live.nodes[1].id());
        let group = live.group_onto(b, a).expect("grouped");
        live.set_lock(group, Lock::Full);
        live.record("d".into(), "d".into(), serde_json::json!({}));
        assert_eq!(commands(&live), ["a", "b", "d"], "the limit takes c, not the locked group's children");
        assert!(!live.delete(a), "a child of a locked group cannot be deleted");
        assert!(!live.move_to(a, None, 2), "a child of a locked group cannot be moved out");
    }

    /// #16541: in a locked group, the entry the user unlocks is free, and only that one.
    #[test]
    fn an_entry_unlocked_in_a_locked_group_can_be_deleted_moved_and_edited() {
        type Change = fn(&mut ActionStudio, u64, u64) -> bool;
        // Each change, and the list it leaves: its commands, those in the group in brackets.
        let changes: [(&str, Change, &str); 4] = [
            ("delete", |live, id, _| live.delete(id), "(b)"),
            ("move out", |live, id, _| live.move_to(id, None, 0), "a(b)"),
            ("reorder", |live, id, group| live.move_to(id, Some(group), 1), "(ba)"),
            ("edit", |live, id, _| live.set_params(id, serde_json::json!({ "x": 1 })), "(ab)"),
        ];
        for unlocked in [Lock::None, Lock::History] {
            for (name, change, left) in changes {
                let mut live = recorded(&["a", "b"]);
                let (a, b) = (live.nodes[0].id(), live.nodes[1].id());
                let group = live.group_onto(b, a).expect("grouped");
                live.set_lock(group, Lock::Full);
                live.set_lock(a, unlocked);
                assert!(!change(&mut live, b, group), "{name}, {unlocked:?}: the other entry stays locked");
                assert!(!live.delete(group), "{name}, {unlocked:?}: the group stays locked");
                assert!(change(&mut live, a, group), "{name}, {unlocked:?}: the unlocked entry is free");
                assert_eq!(outline(&live), left, "{name}, {unlocked:?}");
                let edited = live.find_entry(a).is_some_and(|e| e.params["x"] == 1);
                assert_eq!(edited, name == "edit", "{name}, {unlocked:?}");
            }
        }
    }

    #[test]
    fn a_locked_group_keeps_its_last_unlocked_entry() {
        let mut live = recorded(&["a", "b"]);
        let (a, b) = (live.nodes[0].id(), live.nodes[1].id());
        let group = live.group_onto(b, a).expect("grouped");
        live.set_lock(group, Lock::Full);
        live.set_locks(&[a, b], Lock::None).expect("unlocked");
        assert!(live.delete(a));
        assert_eq!(live.find_group(group).map(|g| (g.lock, g.children.len())), Some((Lock::Full, 1)));
        assert!(live.delete(b), "the last one can go too");
        assert!(live.nodes.is_empty(), "with nothing left in it, the group goes");
    }

    #[test]
    fn the_last_entry_of_a_locked_group_lands_where_it_was_moved() {
        // The list is z(a)bc: places 0 and 1 are before the group, 2 to 4 after it.
        for (index, left) in [(0, "azbc"), (1, "zabc"), (2, "zabc"), (3, "zbac"), (4, "zbca"), (usize::MAX, "zbca")] {
            let mut live = recorded(&["z", "a", "b", "c", "x"]);
            let (a, x) = (live.nodes[1].id(), live.nodes[4].id());
            let group = live.group_onto(x, a).expect("grouped");
            live.set_lock(group, Lock::Full);
            live.set_locks(&[a, x], Lock::None).expect("unlocked");
            assert!(live.delete(x));
            assert_eq!(outline(&live), "z(a)bc");
            assert!(live.move_to(a, None, index));
            assert_eq!(outline(&live), left, "moved to {index}");
        }
    }

    #[test]
    fn a_group_holding_a_fully_locked_entry_cannot_be_moved() {
        let mut live = recorded(&["a", "b", "c"]);
        let (a, b) = (live.nodes[0].id(), live.nodes[1].id());
        let group = live.group_onto(b, a).expect("grouped");
        live.set_lock(b, Lock::Full);
        assert!(!live.move_to(group, None, 2));
        assert_eq!(commands(&live), ["a", "b", "c"]);
    }

    #[test]
    fn history_locked_items_stay_under_limit_but_can_be_edited_manually() {
        let mut live = ActionStudio { limit: 2, recording_paused: false, ..ActionStudio::default() };
        let a = live.record("a".into(), "a".into(), serde_json::json!({})).unwrap();
        let b = live.record("b".into(), "b".into(), serde_json::json!({})).unwrap();
        live.set_lock(a, Lock::History);
        // History lock spares `a` from automatic limit eviction.
        let c = live.record("c".into(), "c".into(), serde_json::json!({})).unwrap();
        assert!(live.find_entry(a).is_some(), "history lock prevents eviction");
        assert!(live.find_entry(b).is_none(), "unlocked older entry evicted");
        // Manual move, grouping and delete remain allowed for history-locked items.
        assert!(live.move_to(a, None, 1));
        assert!(live.group_onto(c, a).is_some());
        assert!(live.delete(a));
    }

    #[test]
    fn locked_destinations_refuse_grouping_and_moves_without_changing_the_list() {
        let mut live = recorded(&["a", "b", "c", "d"]);
        let (a, b, c, d) = (live.nodes[0].id(), live.nodes[1].id(), live.nodes[2].id(), live.nodes[3].id());
        live.set_lock(a, Lock::Full);
        let before = live.clone();
        assert_eq!(live.group_onto(b, a), None, "a locked entry cannot be grouped onto");
        assert_eq!(live, before);
        let group = live.group_onto(d, c).expect("grouped");
        live.set_lock(group, Lock::Full);
        let before = live.clone();
        assert!(!live.move_to(b, Some(group), 0), "nothing moves into a locked group");
        assert_eq!(live.group_onto(b, c), None, "nothing joins a locked group");
        assert_eq!(live, before);
    }

    #[test]
    fn eviction_follows_recording_age_not_list_order() {
        let mut live = ActionStudio { limit: 3, recording_paused: false, ..ActionStudio::default() };
        live.record("a".into(), "a".into(), serde_json::json!({}));
        live.record("b".into(), "b".into(), serde_json::json!({}));
        live.record("c".into(), "c".into(), serde_json::json!({}));
        let a = live.find_entry(1).unwrap().id;
        // Move the oldest entry to the end of the list.
        assert!(live.move_to(a, None, 2));
        assert_eq!(commands(&live), ["b", "c", "a"]);
        // Recording a fourth entry must evict `a` (id 1), not `b` (id 2).
        live.record("d".into(), "d".into(), serde_json::json!({}));
        assert_eq!(commands(&live), ["b", "c", "d"]);
        // Also verify grouping does not protect an older child from eviction.
        let b = live.find_entry(2).unwrap().id;
        let d = live.find_entry(4).unwrap().id;
        assert!(live.group_onto(b, d).is_some());
        live.record("e".into(), "e".into(), serde_json::json!({}));
        assert_eq!(commands(&live), ["c", "d", "e"]);
    }

    #[test]
    fn undo_tracked_restores_evicted_entries_and_handles_multiple_records() {
        let mut live = ActionStudio { limit: 2, recording_paused: false, ..ActionStudio::default() };
        let _r1 = live.record_tracked("a".into(), "a".into(), serde_json::json!({})).unwrap();
        let r2 = live.record_tracked("b".into(), "b".into(), serde_json::json!({})).unwrap();
        let r3 = live.record_tracked("c".into(), "c".into(), serde_json::json!({})).unwrap();
        assert_eq!(commands(&live), ["b", "c"]);
        assert!(live.undo_tracked(&r3));
        assert_eq!(commands(&live), ["a", "b"]);
        assert!(live.undo_tracked(&r2));
        assert_eq!(commands(&live), ["a"]);
    }

    /// A list at a limit of 2 with the group of "a" and "b", and "c" recorded past the limit, which removed
    /// "a" and disbanded the group. Returns the list, the group's id, "b"'s id and the record of "c".
    fn disbanded_by_recording() -> (ActionStudio, u64, u64, RecordedEntry) {
        let mut live = recorded(&["a", "b"]);
        let (a, b) = (live.nodes[0].id(), live.nodes[1].id());
        let group = live.group_onto(b, a).expect("grouped");
        assert!(live.rename(group, "Pair".into()));
        assert!(live.set_hotkey(group, Some("F9".into())));
        live.set_limit(2);
        let c = live.record_tracked("c".into(), "c".into(), serde_json::json!({})).unwrap();
        assert_eq!(commands(&live), ["b", "c"]);
        assert!(live.find_group(group).is_none());
        (live, group, b, c)
    }

    #[test]
    fn undo_tracked_restores_a_disbanded_group_around_the_present_state_of_its_last_entry() {
        let (mut live, group, b, c) = disbanded_by_recording();
        assert!(live.rename(b, "Renamed".into()));
        assert!(live.set_hotkey(b, Some("F10".into())));
        assert!(live.set_pause_type(b, true));
        assert!(live.set_lock(b, Lock::History));
        let edited = live.find_entry(b).cloned().unwrap();
        assert!(live.undo_tracked(&c));
        assert_eq!(live.nodes.len(), 1);
        let restored = live.find_group(group).expect("the group is back");
        assert_eq!((restored.name.as_str(), restored.hotkey.as_deref()), ("Pair", Some("F9")));
        assert_eq!(commands(&live), ["a", "b"]);
        assert_eq!(live.find_entry(b), Some(&edited));
        assert_eq!((live.entry_count(), live.bytes()), (2, live.estimated_bytes()));
    }

    #[test]
    fn undo_tracked_leaves_a_fully_locked_last_entry_at_the_top_level() {
        for (limit, expected) in [(2, &["a", "b"][..]), (1, &["b"][..])] {
            let (mut live, group, b, c) = disbanded_by_recording();
            assert!(live.set_lock(b, Lock::Full));
            let locked = live.find_entry(b).cloned().unwrap();
            live.limit = limit;

            assert!(live.undo_tracked(&c));
            assert_eq!(commands(&live).as_slice(), expected);
            assert_eq!(live.nodes.len(), expected.len(), "every entry is at the top level");
            assert!(live.find_group(group).is_none());
            assert_eq!(live.find_entry(b), Some(&locked));
        }
    }

    #[test]
    fn undo_tracked_leaves_a_function_key_with_its_present_holder() {
        let (mut live, group, b, c) = disbanded_by_recording();
        assert!(live.set_hotkey(b, Some("F9".into())));
        assert!(live.undo_tracked(&c));
        assert_eq!(live.find_group(group).expect("the group is back").hotkey, None);
        assert_eq!(live.find_entry(b).unwrap().hotkey.as_deref(), Some("F9"));
    }

    #[test]
    fn undo_tracked_restores_an_entry_without_its_reassigned_function_key() {
        let mut live = recorded(&["a", "b"]);
        let (a, b) = (live.nodes[0].id(), live.nodes[1].id());
        assert!(live.set_hotkey(a, Some("F9".into())));
        live.set_limit(2);
        let c = live.record_tracked("c".into(), "c".into(), serde_json::json!({})).unwrap();
        assert_eq!(commands(&live), ["b", "c"]);
        assert!(live.set_hotkey(b, Some("F9".into())));
        assert!(live.undo_tracked(&c));
        assert_eq!(commands(&live), ["a", "b"]);
        assert_eq!(live.find_entry(a).unwrap().hotkey, None);
        assert_eq!(live.find_entry(b).unwrap().hotkey.as_deref(), Some("F9"));
    }

    #[test]
    fn undo_tracked_restores_a_group_that_lost_its_only_child() {
        let mut live = recorded(&["a", "b"]);
        let (a, b) = (live.nodes[0].id(), live.nodes[1].id());
        let group = live.group_onto(b, a).expect("grouped");
        assert!(live.rename(group, "Single child".into()));
        assert!(live.set_lock(a, Lock::Full));
        assert!(live.delete(b));
        assert!(live.set_lock(a, Lock::None));
        live.set_limit(1);
        let before = live.nodes.clone();

        let c = live.record_tracked("c".into(), "c".into(), serde_json::json!({})).unwrap();
        assert!(matches!(c.evicted.as_slice(), [EvictedItem::Child { outcome: GroupOutcome::Emptied { .. }, .. }]));
        assert_eq!(commands(&live), ["c"]);
        assert!(live.undo_tracked(&c));
        assert_eq!(live.nodes, before);
        assert_eq!((live.entry_count(), live.bytes()), (1, live.estimated_bytes()));
    }

    #[test]
    fn undo_tracked_restores_an_entry_whose_last_sibling_was_deleted() {
        let (mut live, group, b, c) = disbanded_by_recording();
        assert!(live.delete(b));
        assert!(live.undo_tracked(&c));
        assert_eq!(commands(&live), ["a"]);
        assert!(live.find_group(group).is_none());
    }

    #[test]
    fn undo_tracked_gives_an_entry_the_lock_its_group_has_now() {
        let mut live = recorded(&["a", "b", "c"]);
        let ids: Vec<_> = live.nodes.iter().map(LiveNode::id).collect();
        let group = live.group_onto(ids[1], ids[0]).expect("grouped");
        assert_eq!(live.group_onto(ids[2], ids[0]), Some(group));
        live.set_limit(3);
        let d = live.record_tracked("d".into(), "d".into(), serde_json::json!({})).unwrap();
        assert!(live.set_lock(group, Lock::Full));
        assert!(live.undo_tracked(&d));
        assert_eq!(commands(&live), ["a", "b", "c"]);
        assert_eq!(live.find_entry(ids[0]).unwrap().lock, Lock::Full);
    }

    #[test]
    fn undo_tracked_does_not_copy_a_last_sibling_that_is_in_another_group() {
        let mut live = recorded(&["a", "b", "x"]);
        let ids: Vec<_> = live.nodes.iter().map(LiveNode::id).collect();
        live.group_onto(ids[1], ids[0]).expect("grouped");
        live.set_limit(3);
        let c = live.record_tracked("c".into(), "c".into(), serde_json::json!({})).unwrap();
        let other = live.group_onto(ids[1], ids[2]).expect("grouped");
        assert!(live.undo_tracked(&c));
        assert_eq!(commands(&live), ["a", "x", "b"]);
        assert_eq!(live.find_group(other).map(|g| g.children.len()), Some(2));
        assert_eq!((live.entry_count(), live.bytes()), (3, live.estimated_bytes()));
    }

    #[test]
    fn undo_tracked_restores_a_child_whose_group_was_disbanded_later() {
        let mut live = recorded(&["a", "b", "c"]);
        let ids: Vec<_> = live.nodes.iter().map(LiveNode::id).collect();
        let group = live.group_onto(ids[1], ids[0]).expect("grouped");
        assert_eq!(live.group_onto(ids[2], ids[0]), Some(group));
        live.set_limit(3);
        let d = live.record_tracked("d".into(), "d".into(), serde_json::json!({})).unwrap();
        assert_eq!(live.find_group(group).map(|g| g.children.len()), Some(2));
        assert!(live.move_to(ids[2], None, usize::MAX));
        assert!(live.find_group(group).is_none());
        assert!(live.undo_tracked(&d));
        assert_eq!(commands(&live), ["a", "b", "c"]);
    }

    #[test]
    fn undo_tracked_restores_a_group_that_lost_both_entries() {
        let mut live = recorded(&["a", "b"]);
        let (a, b) = (live.nodes[0].id(), live.nodes[1].id());
        live.group_onto(b, a).expect("grouped");
        // Two quarters of the byte limit and an entry of more than three quarters: both have to go.
        let data = |bytes: usize| serde_json::json!({ "data": "x".repeat(bytes) });
        for id in [a, b] {
            assert!(live.set_params(id, data(ActionStudio::MAX_BYTES / 4)));
        }
        let grouped = live.nodes.clone();
        let c = live.record_tracked("c".into(), "c".into(), data(ActionStudio::MAX_BYTES / 5 * 4)).unwrap();
        assert_eq!(commands(&live), ["c"]);
        assert!(live.undo_tracked(&c));
        assert_eq!(live.nodes, grouped);
    }

    #[test]
    fn undo_tracked_applies_a_limit_that_was_lowered_since() {
        let mut live = recorded(&["a"]);
        live.set_limit(1);
        let b = live.record_tracked("b".into(), "b".into(), serde_json::json!({})).unwrap();
        live.set_limit(0);
        assert!(live.nodes.is_empty());
        assert!(!live.undo_tracked(&b), "the entry was gone already");
        assert_eq!(live.entry_count(), 0);
    }

    #[test]
    fn undo_tracked_evicts_only_restored_entries() {
        let mut live = recorded(&["a", "b"]);
        let a = live.nodes[0].id();
        live.set_limit(2);
        assert!(live.set_lock(a, Lock::History));
        let c = live.record_tracked("c".into(), "c".into(), serde_json::json!({})).unwrap();
        assert_eq!(commands(&live), ["a", "c"]);
        live.set_limit(1);
        assert!(live.set_lock(a, Lock::None));
        assert_eq!(commands(&live), ["a"]);
        assert!(!live.undo_tracked(&c));
        assert_eq!(commands(&live), ["a"]);
    }

    #[test]
    fn unlocking_and_resuming_nothing_leaves_an_over_limit_list_unchanged() {
        let mut live = recorded(&["a"]);
        let a = live.nodes[0].id();
        let before = live.nodes.clone();
        live.limit = 0;

        assert_eq!(live.set_locks(&[], Lock::None), Ok(()));
        assert_eq!(live.set_locks(&[a], Lock::None), Ok(()));
        assert!(live.set_pause_type(a, false));
        live.clear_pause_types();
        assert_eq!(live.nodes, before);
    }

    #[test]
    fn unlocking_applies_the_history_limit() {
        for unlock_group in [false, true] {
            let mut live = recorded(&["a", "b"]);
            let (a, b) = (live.nodes[0].id(), live.nodes[1].id());
            let targets = if unlock_group { vec![live.group_onto(b, a).expect("grouped")] } else { vec![a, b] };
            for &id in &targets {
                assert!(live.set_lock(id, Lock::Full));
            }
            live.set_limit(0);
            for &id in &targets {
                assert!(live.set_lock(id, Lock::History));
            }
            assert_eq!(live.entry_count(), 2, "either lock keeps the entries");
            for &id in &targets {
                assert!(live.set_lock(id, Lock::None));
            }
            assert_eq!(live.entry_count(), 0, "unlocked group: {unlock_group}");
        }
    }

    #[test]
    fn the_byte_limit_counts_the_group_that_a_removal_disbands() {
        let mut live = recorded(&["a", "b", "c"]);
        let ids: Vec<_> = live.nodes.iter().map(LiveNode::id).collect();
        let group = live.group_onto(ids[1], ids[0]).expect("grouped");
        assert!(live.rename(group, "n".repeat(4096)));
        // Fill the list to 2048 bytes past the limit: "a" alone frees less than that, "a" and its group's name free more.
        let empty = serde_json::json!({ "data": "" });
        assert!(live.set_params(ids[2], empty));
        let fill = ActionStudio::MAX_BYTES - live.bytes() + 2048;
        assert!(live.set_params(ids[2], serde_json::json!({ "data": "x".repeat(fill) })));
        assert_eq!(commands(&live), ["b", "c"]);
        assert!(live.bytes() <= ActionStudio::MAX_BYTES);
    }

    #[test]
    fn resuming_a_type_removes_its_oldest_entries_before_a_newer_one_of_another_type() {
        let mut live = recorded(&["a", "a", "a", "b", "c"]);
        let ids: Vec<_> = live.nodes.iter().map(LiveNode::id).collect();
        let group = live.group_onto(ids[1], ids[0]).expect("grouped");
        assert_eq!(live.group_onto(ids[2], ids[0]), Some(group));
        for id in [ids[0], ids[1], ids[2], ids[4]] {
            assert!(live.set_pause_type(id, true));
        }
        assert!(live.set_params(ids[3], serde_json::json!({ "data": "" })));
        let fill = ActionStudio::MAX_BYTES - live.bytes() - 1024;
        assert!(live.set_params(ids[3], serde_json::json!({ "data": "x".repeat(fill) })));
        assert_eq!(live.entry_count(), 5, "the list is within the limit");
        // The name goes past the limit by more than one small entry. The group ends with its second removal.
        assert!(live.rename(group, "n".repeat(8192)));
        assert!(live.bytes() > ActionStudio::MAX_BYTES);

        assert!(live.resume_type(ids[1]));
        assert_eq!(live.nodes.iter().map(LiveNode::id).collect::<Vec<_>>(), [ids[2], ids[3], ids[4]]);
        assert!(live.bytes() <= ActionStudio::MAX_BYTES);
        assert_eq!([live.type_paused("a"), live.type_paused("c")], [false, true]);
        assert!(!live.resume_type(group), "a group has no command type");
    }

    #[test]
    fn the_byte_limit_does_not_count_a_group_that_a_locked_entry_keeps() {
        let mut live = recorded(&["a", "b", "c", "d"]);
        let ids: Vec<_> = live.nodes.iter().map(LiveNode::id).collect();
        let group = live.group_onto(ids[1], ids[0]).expect("grouped");
        assert!(live.rename(group, "n".repeat(4096)));
        assert!(live.set_lock(ids[1], Lock::Full));
        assert!(live.set_params(ids[2], serde_json::json!({ "data": "y".repeat(4096) })));
        assert!(live.set_params(ids[3], serde_json::json!({ "data": "" })));
        // 2048 bytes past the limit: "a" frees less than that, and the group stays with "b", so "c" goes too.
        let fill = ActionStudio::MAX_BYTES - live.bytes() + 2048;
        assert!(live.set_params(ids[3], serde_json::json!({ "data": "x".repeat(fill) })));
        assert_eq!(commands(&live), ["b", "d"]);
        assert_eq!(live.find_group(group).map(|g| g.children.len()), Some(1));
        assert!(live.bytes() <= ActionStudio::MAX_BYTES);
    }

    #[test]
    fn undo_tracked_keeps_a_list_whose_provisional_evicted_itself() {
        let mut live = ActionStudio { limit: 1, recording_paused: false, ..ActionStudio::default() };
        live.record("a".into(), "a".into(), serde_json::json!({}));
        live.set_lock(1, Lock::Full);
        let r = live.record_tracked("b".into(), "b".into(), serde_json::json!({})).unwrap();
        assert_eq!(r.id, None, "the provisional entry evicted itself");
        assert!(live.undo_tracked(&r));
        assert_eq!(commands(&live), ["a"]);
    }

    #[test]
    fn set_hotkey_replaces_conflicting_assignment() {
        let mut live = recorded(&["a", "b"]);
        let (a, b) = (live.nodes[0].id(), live.nodes[1].id());
        assert!(live.set_hotkey(a, Some("F5".into())));
        assert!(live.set_hotkey(b, Some("F5".into())));
        assert_eq!(live.find_entry(a).unwrap().hotkey, None);
        assert_eq!(live.find_entry(b).unwrap().hotkey.as_deref(), Some("F5"));
        assert!(!live.set_hotkey(999, Some("F6".into())));
        assert_eq!(live.find_entry(b).unwrap().hotkey.as_deref(), Some("F5"));
    }

    #[test]
    fn overflow_next_id_does_not_panic() {
        let mut live = ActionStudio { next_id: u64::MAX, recording_paused: false, ..ActionStudio::default() };
        assert_eq!(live.record("a".into(), "a".into(), serde_json::json!({})), None);
        assert!(live.nodes.is_empty());
    }

    #[test]
    fn reordering_inside_a_two_entry_group_keeps_the_group() {
        let mut live = recorded(&["a", "b", "c"]);
        let (a, b) = (live.nodes[0].id(), live.nodes[1].id());
        let group = live.group_onto(b, a).expect("grouped");
        assert!(live.move_to(a, Some(group), 1));
        assert_eq!(live.find_group(group).map(|g| g.children.len()), Some(2));
        assert_eq!(live.steps(group).iter().map(|(c, _)| c.as_str()).collect::<Vec<_>>(), ["b", "a"]);
    }

    #[test]
    fn a_refused_move_leaves_the_list_unchanged() {
        let mut live = recorded(&["a", "b", "c"]);
        let (a, b) = (live.nodes[0].id(), live.nodes[1].id());
        let group = live.group_onto(b, a).expect("grouped");
        let before = live.clone();
        assert!(!live.move_to(group, Some(group), 0), "a group cannot go inside a group");
        assert!(!live.move_to(a, Some(999), 0), "an unknown destination refuses");
        assert_eq!(live, before);
    }

    #[test]
    fn recording_reports_no_id_when_the_new_entry_is_evicted_at_once() {
        let mut live = ActionStudio { limit: 1, recording_paused: false, ..ActionStudio::default() };
        let kept = live.record("a".into(), "a".into(), serde_json::json!({})).expect("recorded");
        live.set_lock(kept, Lock::Full);
        assert_eq!(live.record("b".into(), "b".into(), serde_json::json!({})), None);
        assert_eq!(commands(&live), ["a"]);
    }

    #[test]
    fn locking_a_group_locks_its_children_and_unlocking_unlocks_them() {
        let mut live = recorded(&["a", "b", "c"]);
        let (a, b) = (live.nodes[0].id(), live.nodes[1].id());
        let group = live.group_onto(b, a).expect("grouped");
        assert!(live.set_lock(group, Lock::Full));
        assert!(live.find_group(group).is_some_and(|g| g.lock == Lock::Full));
        assert!(live.find_group(group).is_some_and(|g| !g.children.is_empty() && g.children.iter().all(|e| e.lock == Lock::Full)));
        assert!(live.set_lock(group, Lock::None));
        assert!(live.find_group(group).is_some_and(|g| !g.children.is_empty() && g.children.iter().all(|e| e.lock == Lock::None)));
    }

    #[test]
    fn running_byte_total_matches_full_count_after_mutations() {
        let mut live = ActionStudio { limit: 5, recording_paused: false, ..ActionStudio::default() };
        let r1 = live.record_tracked("a".into(), "cmd.a".into(), serde_json::json!({ "text": "hello" })).unwrap();
        assert_eq!(live.bytes(), live.estimated_bytes());
        let id1 = r1.id.unwrap();
        let id2 = live.record("b".into(), "cmd.b".into(), serde_json::json!({ "nums": [1, 2, 3, 4] })).unwrap();
        assert_eq!(live.bytes(), live.estimated_bytes());
        let id3 = live.record("c".into(), "cmd.c".into(), serde_json::json!({})).unwrap();
        assert_eq!(live.bytes(), live.estimated_bytes());
        let g = live.group_onto(id2, id1).unwrap();
        assert_eq!(live.bytes(), live.estimated_bytes(), "after grouping");
        assert!(live.rename(g, "Renamed Group With Longer Name".into()));
        assert_eq!(live.bytes(), live.estimated_bytes(), "after group rename");
        assert!(live.rename(id3, "Renamed Entry".into()));
        assert_eq!(live.bytes(), live.estimated_bytes(), "after entry rename");
        assert!(live.set_params(id3, serde_json::json!({ "payload": "z".repeat(4096) })));
        assert_eq!(live.bytes(), live.estimated_bytes(), "after set_params");
        assert!(live.move_to(id3, Some(g), 0));
        assert_eq!(live.bytes(), live.estimated_bytes(), "after move into group");
        assert!(live.delete(id3));
        assert_eq!(live.bytes(), live.estimated_bytes(), "after delete from group");
        let _ = live.record("d".into(), "cmd.d".into(), serde_json::json!({ "k": "v" })).unwrap();
        let _ = live.record("e".into(), "cmd.e".into(), serde_json::json!({ "k": "v" })).unwrap();
        let _ = live.record("f".into(), "cmd.f".into(), serde_json::json!({ "k": "v" })).unwrap();
        let _ = live.record("g".into(), "cmd.g".into(), serde_json::json!({ "k": "v" })).unwrap();
        let last = live.record_tracked("h".into(), "cmd.h".into(), serde_json::json!({ "k": "v" })).unwrap();
        assert_eq!(live.bytes(), live.estimated_bytes(), "after eviction");
        assert!(live.undo_tracked(&last));
        assert_eq!(live.bytes(), live.estimated_bytes(), "after undo_tracked");
        live.clear();
        assert_eq!(live.bytes(), live.estimated_bytes(), "after clear");
    }

    #[test]
    fn large_entries_evict_oldest_unlocked_by_byte_budget() {
        let mut live = ActionStudio { limit: 100, recording_paused: false, ..ActionStudio::default() };
        let big = serde_json::json!({ "data": "x".repeat(12 << 20) });
        let first = live.record("first".into(), "first".into(), big.clone()).unwrap();
        let locked = live.record("locked".into(), "locked".into(), big.clone()).unwrap();
        live.set_lock(locked, Lock::History);
        let third = live.record("third".into(), "third".into(), big).unwrap();
        assert!(live.find_entry(first).is_none(), "oldest unlocked large entry is evicted");
        assert!(live.find_entry(locked).is_some(), "locked large entry stays");
        assert!(live.find_entry(third).is_some(), "newest large entry stays");
        assert!(live.estimated_bytes() <= ActionStudio::MAX_BYTES);
    }

    #[test]
    fn moving_the_last_unlocked_child_out_keeps_a_locked_single_in_its_group() {
        let mut live = recorded(&["a", "b"]);
        let (a, b) = (live.nodes[0].id(), live.nodes[1].id());
        let group = live.group_onto(b, a).expect("grouped");
        live.set_lock(b, Lock::Full);
        assert!(live.move_to(a, None, 0));
        assert!(live.find_group(group).is_some(), "the locked single stays grouped");
        assert_eq!(live.find_group(group).map(|g| g.children.len()), Some(1));
    }

    #[test]
    fn lowering_a_large_limit_removes_oldest_entries_in_one_pass() {
        let mut live = ActionStudio { limit: 1000, recording_paused: false, ..ActionStudio::default() };
        for i in 0..500 {
            live.record(format!("e{i}"), format!("cmd.{i}"), serde_json::json!({}));
        }
        assert_eq!(live.entry_count(), 500);
        live.set_limit(10);
        assert_eq!(live.entry_count(), 10);
        assert_eq!(live.bytes(), live.estimated_bytes());
        assert_eq!(commands(&live), (490..500).map(|i| format!("cmd.{i}")).collect::<Vec<_>>());
    }
}
