//! Action Studio: the list of commands a document's Action Studio panel records as they run,
//! with groups, locks and a history limit. The working list lives with the session
//! ([`Document::action_studio`] holds only its saved form); everything here is plain data and
//! list operations, so the rules are testable without a session.

use serde::{Deserialize, Serialize};

/// A lock on an entry or a group: how far it is protected from deletion, rearrangement
/// and the history limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Lock {
    /// No lock: the item can be deleted, rearranged and removed by the history limit.
    #[default]
    None,
    /// History lock: the list keeps the item when it is full, and it cannot be
    /// deleted, rearranged or grouped manually.
    History,
    /// Lock: everything a history lock does, plus protection when the list
    /// is cleared; its entries are saved with the document when the persist setting
    /// allows.
    Full,
}

impl Lock {
    /// Whether an item with this lock survives the history limit and manual changes
    /// (deletion, rearrangement, grouping): either lock protects it from automatic
    /// eviction (and keeps it in the saved form) and from manual changes.
    pub fn survives_limit(self) -> bool {
        self != Lock::None
    }
    /// Whether an item with this lock survives clearing the list: only the lock.
    pub fn survives_clear(self) -> bool {
        self == Lock::Full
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
    #[serde(default)]
    pub lock: Lock,
    /// Pause recording commands of this entry's type while ticked.
    #[serde(default)]
    pub pause_type: bool,
    /// A function key that plays this entry (or its group), if assigned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<String>,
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

/// What a [`ActionStudio::record_tracked`] call changed, stored with its journal entry so
/// taking that entry back removes exactly what that call recorded.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordedEntry {
    /// The entry's id, when the call recorded one that survived limit enforcement.
    pub id: Option<u64>,
    /// The list before the call, when it may have evicted an accepted entry.
    pub pre_image: Option<Vec<LiveNode>>,
}

/// A document's Action Studio list and its settings. (Playback Options are the Actions
/// panel's, shared: the Action Studio panel's settings menu opens that same dialog.)
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionStudio {
    #[serde(default)]
    pub nodes: Vec<LiveNode>,
    #[serde(default = "default_next_id")]
    pub next_id: u64,
    /// History limit: at most this many entries are kept (0 keeps none). The oldest
    /// removable entries go first when the limit is reached.
    #[serde(default = "default_limit")]
    pub limit: usize,
    /// Recording is paused: new commands are not recorded.
    #[serde(default)]
    pub recording_paused: bool,
    /// Whether locked entries are saved with the document and appear when it is
    /// reopened, rather than being cleared when the file is closed.
    #[serde(default)]
    pub persist_locked: bool,
}

fn default_next_id() -> u64 {
    1
}

fn default_limit() -> usize {
    100
}

impl Default for ActionStudio {
    fn default() -> Self {
        // Recording starts paused: the user resumes it from the panel when they want a
        // list. (`is_empty` treats this as the default, so a fresh document saves nothing.)
        Self { nodes: Vec::new(), next_id: default_next_id(), limit: default_limit(), recording_paused: true, persist_locked: false }
    }
}

impl ActionStudio {
    /// Maximum history limit allowed by commands, dialogs, and loaded documents.
    pub const MAX_LIMIT: usize = 100_000;

    /// Allocate the next non-zero item id without wrapping or panicking on overflow.
    fn alloc_id(&mut self) -> Option<u64> {
        let id = self.next_id.max(1);
        let next = id.checked_add(1)?;
        self.next_id = next;
        Some(id)
    }

    /// Repair invariants on a list loaded from a document: clamp the history limit,
    /// ensure unique non-zero ids, advance `next_id` past every existing id, and drop
    /// duplicate function-key assignments (keeping the first).
    pub fn normalize(&mut self) {
        self.limit = self.limit.min(Self::MAX_LIMIT);
        let mut seen_ids = std::collections::HashSet::new();
        let mut max_id = 0u64;
        for node in &self.nodes {
            match node {
                LiveNode::Entry(e) => {
                    max_id = max_id.max(e.id);
                    if e.id != 0 {
                        seen_ids.insert(e.id);
                    }
                }
                LiveNode::Group(g) => {
                    max_id = max_id.max(g.id);
                    if g.id != 0 {
                        seen_ids.insert(g.id);
                    }
                    for e in &g.children {
                        max_id = max_id.max(e.id);
                        if e.id != 0 {
                            seen_ids.insert(e.id);
                        }
                    }
                }
            }
        }
        self.next_id = self.next_id.max(max_id.saturating_add(1)).max(1);
        let mut used_ids = std::collections::HashSet::new();
        let mut used_hotkeys = std::collections::HashSet::new();
        let mut next_id = self.next_id;
        let mut assign_id = |id: &mut u64| {
            if *id == 0 || !used_ids.insert(*id) {
                while next_id == 0 || seen_ids.contains(&next_id) || used_ids.contains(&next_id) {
                    let Some(n) = next_id.checked_add(1) else { return };
                    next_id = n;
                }
                *id = next_id;
                used_ids.insert(next_id);
                next_id = next_id.saturating_add(1);
            }
        };
        let mut dedup_hotkey = |hotkey: &mut Option<String>| {
            if let Some(k) = hotkey.as_ref()
                && !used_hotkeys.insert(k.clone())
            {
                *hotkey = None;
            }
        };
        for node in &mut self.nodes {
            match node {
                LiveNode::Entry(e) => {
                    assign_id(&mut e.id);
                    dedup_hotkey(&mut e.hotkey);
                }
                LiveNode::Group(g) => {
                    assign_id(&mut g.id);
                    dedup_hotkey(&mut g.hotkey);
                    for e in &mut g.children {
                        assign_id(&mut e.id);
                        dedup_hotkey(&mut e.hotkey);
                    }
                }
            }
        }
        self.next_id = next_id;
    }
    /// Whether nothing would be saved for this list: no entries, and no setting that
    /// differs from the defaults (a changed limit or persist choice is saved even when
    /// every entry went, so a reopened document keeps it). Paused recording is the
    /// default, so a fresh document saves nothing.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty() && self.limit == default_limit() && !self.persist_locked && self.recording_paused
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
        self.nodes
            .iter()
            .map(|node| match node {
                LiveNode::Entry(_) => 1,
                LiveNode::Group(g) => g.children.len(),
            })
            .sum()
    }

    /// Record a command as a new entry at the end of the list. Returns the entry's id, or
    /// nothing when recording is paused, the command's type is paused, the limit is 0, or
    /// ids are exhausted. Reaching the limit removes the oldest removable entries first.
    pub fn record(&mut self, name: String, command: String, params: serde_json::Value) -> Option<u64> {
        self.record_tracked(name, command, params)?.id
    }

    /// Record a command and return take-back info for the journal entry that recorded it,
    /// or `None` when nothing was recorded (paused, type-paused, limit 0, or id overflow).
    pub fn record_tracked(&mut self, name: String, command: String, params: serde_json::Value) -> Option<RecordedEntry> {
        if self.recording_paused || self.limit == 0 || self.type_paused(&command) {
            return None;
        }
        // A provisional record taken back later must not have evicted an accepted entry:
        // keep the list from before, when this record may evict one.
        let pre_image = (self.entry_count() >= self.limit).then(|| self.nodes.clone());
        let id = self.alloc_id()?;
        self.nodes.push(LiveNode::Entry(LiveEntry { id, name, command, params, lock: Lock::None, pause_type: false, hotkey: None }));
        self.enforce_limit();
        // The new entry itself can go again when everything older is locked.
        let entry = self.find_entry(id).is_some().then_some(id);
        Some(RecordedEntry { id: entry, pre_image })
    }

    /// Undo a [`ActionStudio::record_tracked`] call: remove the entry it recorded and
    /// restore the list before it when limit enforcement evicted accepted entries.
    pub fn undo_tracked(&mut self, recorded: &RecordedEntry) -> bool {
        if let Some(pre_image) = &recorded.pre_image {
            let provisional_at_end = recorded.id.is_some_and(|eid| self.nodes.last().is_some_and(|n| n.id() == eid));
            if provisional_at_end {
                self.nodes = pre_image.clone();
                return true;
            }
            if recorded.id.is_none() && self.nodes == *pre_image {
                // The provisional entry evicted itself; nothing to remove.
                return true;
            }
        }
        let Some(eid) = recorded.id else { return true };
        if let Some(index) = self.nodes.iter().position(|n| n.id() == eid) {
            self.nodes.remove(index);
            return true;
        }
        if let Some(parent) = self.nodes.iter().position(|n| matches!(n, LiveNode::Group(g) if g.children.iter().any(|e| e.id == eid))) {
            let LiveNode::Group(mut group) = self.nodes.remove(parent) else { return false };
            group.children.retain(|e| e.id != eid);
            self.settle_group(parent, group);
            return true;
        }
        false
    }

    /// Remove the oldest removable entries until the list fits the limit. Entries and
    /// groups with either lock stay; an emptied unlocked group goes with its children.
    fn enforce_limit(&mut self) {
        while self.entry_count() > self.limit {
            if !self.remove_oldest_removable() {
                break;
            }
        }
    }

    fn remove_oldest_removable(&mut self) -> bool {
        // Pick by recording age (smallest id), not list position, so reordering or
        // grouping does not protect an older entry over a newer one.
        let mut oldest: Option<(u64, usize, Option<usize>)> = None;
        for (index, node) in self.nodes.iter().enumerate() {
            match node {
                LiveNode::Entry(e) if !e.lock.survives_limit() => {
                    if oldest.is_none_or(|(id, _, _)| e.id < id) {
                        oldest = Some((e.id, index, None));
                    }
                }
                LiveNode::Group(g) if !g.lock.survives_limit() => {
                    for (child_idx, e) in g.children.iter().enumerate() {
                        if !e.lock.survives_limit() && oldest.is_none_or(|(id, _, _)| e.id < id) {
                            oldest = Some((e.id, index, Some(child_idx)));
                        }
                    }
                }
                _ => {}
            }
        }
        let Some((_, index, child)) = oldest else { return false };
        match child {
            None => {
                self.nodes.remove(index);
            }
            Some(child_idx) => {
                let LiveNode::Group(mut group) = self.nodes.remove(index) else { return false };
                group.children.remove(child_idx);
                self.settle_group(index, group);
            }
        }
        true
    }

    /// Put a group back after a child was taken out, disbanding it under two children.
    fn settle_group(&mut self, index: usize, mut group: LiveGroup) {
        match group.children.len() {
            0 => {}
            1 => {
                // A locked last child stays put: promoting it to the top level
                // would move a locked entry, so the group keeps it.
                if group.children[0].lock.survives_limit() {
                    self.nodes.insert(index.min(self.nodes.len()), LiveNode::Group(group));
                    return;
                }
                let only = group.children.remove(0);
                self.nodes.insert(index.min(self.nodes.len()), LiveNode::Entry(only));
            }
            _ => self.nodes.insert(index.min(self.nodes.len()), LiveNode::Group(group)),
        }
    }

    pub fn find_entry(&self, id: u64) -> Option<&LiveEntry> {
        self.nodes.iter().find_map(|node| match node {
            LiveNode::Entry(e) if e.id == id => Some(e),
            LiveNode::Group(g) => g.children.iter().find(|e| e.id == id),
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
        if let Some(entry) = self.find_entry_mut(id) {
            entry.name = name;
            return true;
        }
        match self.nodes.iter_mut().find_map(|node| match node {
            LiveNode::Group(g) if g.id == id => Some(g),
            _ => None,
        }) {
            Some(group) => {
                group.name = name;
                true
            }
            None => false,
        }
    }

    /// Set an entry's or a group's lock.
    pub fn set_lock(&mut self, id: u64, lock: Lock) -> bool {
        if let Some(entry) = self.find_entry_mut(id) {
            entry.lock = lock;
            return true;
        }
        match self.nodes.iter_mut().find_map(|node| match node {
            LiveNode::Group(g) if g.id == id => Some(g),
            _ => None,
        }) {
            Some(group) => {
                // A group's lock covers its entries: locking or unlocking the group
                // locks or unlocks every child with it.
                group.lock = lock;
                for child in &mut group.children {
                    child.lock = lock;
                }
                true
            }
            None => false,
        }
    }

    /// Tick or untick an entry's pause-this-type field.
    pub fn set_pause_type(&mut self, id: u64, paused: bool) -> bool {
        match self.find_entry_mut(id) {
            Some(entry) => {
                entry.pause_type = paused;
                true
            }
            None => false,
        }
    }

    /// Replace an entry's recorded params (what playing it replays). Groups hold no
    /// params, and a locked entry stays as it is, as does one in a locked group.
    pub fn set_params(&mut self, id: u64, params: serde_json::Value) -> bool {
        if self.find_entry(id).is_none() {
            return false;
        }
        let parent_locked = self.nodes.iter().any(|node| match node {
            LiveNode::Group(g) if g.children.iter().any(|e| e.id == id) => g.lock.survives_limit(),
            _ => false,
        });
        if parent_locked {
            return false;
        }
        match self.find_entry_mut(id) {
            Some(entry) if !entry.lock.survives_limit() => {
                entry.params = params;
                true
            }
            _ => false,
        }
    }

    /// Set the history limit (clamped to [`Self::MAX_LIMIT`]), removing the oldest
    /// removable entries when it shrinks.
    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit.min(Self::MAX_LIMIT);
        self.enforce_limit();
    }

    /// Collapse or expand a group in the list.
    pub fn set_collapsed(&mut self, id: u64, collapsed: bool) -> bool {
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

    /// Untick every entry's pause-this-type field.
    pub fn clear_pause_types(&mut self) {
        for node in &mut self.nodes {
            match node {
                LiveNode::Entry(e) => e.pause_type = false,
                LiveNode::Group(g) => g.children.iter_mut().for_each(|e| e.pause_type = false),
            }
        }
    }

    /// Assign (or clear, with `None`) an entry's or a group's function key.
    /// Assigning a key clears it from any other entry or group that held it.
    pub fn set_hotkey(&mut self, id: u64, hotkey: Option<String>) -> bool {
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
    /// holds a locked entry.
    pub fn delete(&mut self, id: u64) -> bool {
        if let Some(index) = self.nodes.iter().position(|n| n.id() == id) {
            match &self.nodes[index] {
                LiveNode::Entry(e) if e.lock.survives_limit() => return false,
                LiveNode::Group(g) if g.lock.survives_limit() || g.children.iter().any(|e| e.lock.survives_limit()) => return false,
                _ => {}
            }
            self.nodes.remove(index);
            return true;
        }
        let Some(parent) = self.nodes.iter().position(|node| matches!(node, LiveNode::Group(g) if g.children.iter().any(|e| e.id == id))) else {
            return false;
        };
        // A locked entry stays, and so does an entry in a locked group.
        if self.find_entry(id).is_some_and(|e| e.lock.survives_limit()) || self.nodes[parent].lock().survives_limit() {
            return false;
        }
        let mut group = match self.nodes.remove(parent) {
            LiveNode::Group(g) => g,
            other => {
                self.nodes.insert(parent, other);
                return false;
            }
        };
        group.children.retain(|e| e.id != id);
        self.settle_group(parent, group);
        true
    }

    /// Clear the list, keeping only locked entries and groups.
    pub fn clear(&mut self) {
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
    }

    /// Take a node or an entry out of the list, returning it. Locked items stay put,
    /// and so does a group holding a locked entry or an entry in a locked group.
    fn take(&mut self, id: u64) -> Option<LiveNode> {
        if let Some(index) = self.nodes.iter().position(|n| n.id() == id) {
            let protected = match &self.nodes[index] {
                LiveNode::Entry(e) => e.lock.survives_limit(),
                LiveNode::Group(g) => g.lock.survives_limit() || g.children.iter().any(|e| e.lock.survives_limit()),
            };
            if protected {
                return None;
            }
            return Some(self.nodes.remove(index));
        }
        let parent = self.nodes.iter().position(|node| matches!(node, LiveNode::Group(g) if g.children.iter().any(|e| e.id == id)))?;
        if self.find_entry(id).is_some_and(|e| e.lock.survives_limit()) || self.nodes[parent].lock().survives_limit() {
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

    /// Move an entry or a group to a new place: into the named group (or the top level with
    /// no group), at the given index among that level's children. A group with fewer than
    /// two children left disbands. Locked items do not move, and nothing moves into a
    /// locked group; a refused move leaves the list unchanged.
    pub fn move_to(&mut self, id: u64, parent: Option<u64>, index: usize) -> bool {
        if parent == Some(id) {
            return false;
        }
        // A reorder inside the group the entry already sits in keeps the group as it is.
        if let Some(group_id) = parent
            && let Some(group) = self.find_group(group_id)
            && let Some(child) = group.children.iter().position(|e| e.id == id)
        {
            if group.lock.survives_limit() || self.find_entry(id).is_some_and(|e| e.lock.survives_limit()) {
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
            && (self.find_group(group_id).is_none_or(|g| g.lock.survives_limit()) || self.find_group(id).is_some())
        {
            return false;
        }
        let Some(node) = self.take(id) else { return false };
        match parent {
            None => {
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
        if moving_id == target_id || self.find_entry(moving_id).is_none() || self.find_entry(target_id).is_none() {
            return None;
        }
        // A locked target cannot be wrapped in a new group.
        if self.find_entry(target_id).is_some_and(|e| e.lock.survives_limit()) {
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
        self.nodes.insert(at, LiveNode::Group(group));
        Some(id)
    }

    /// The steps an entry or a group plays, in order: one step for an entry, the group's
    /// children for a group.
    pub fn steps(&self, id: u64) -> Vec<(String, serde_json::Value)> {
        if let Some(entry) = self.find_entry(id) {
            return vec![(entry.command.clone(), entry.params.clone())];
        }
        match self.find_group(id) {
            Some(group) => group.children.iter().map(|e| (e.command.clone(), e.params.clone())).collect(),
            None => Vec::new(),
        }
    }

    /// The form saved with the document: only locked entries (and the groups holding
    /// them) when the persist setting allows, otherwise an empty list. Settings carry over.
    pub fn saved_form(&self) -> ActionStudio {
        let mut saved = self.clone();
        if !self.persist_locked {
            saved.nodes.clear();
            return saved;
        }
        saved.nodes.retain(|node| match node {
            LiveNode::Entry(e) => e.lock.survives_limit(),
            LiveNode::Group(g) => g.lock.survives_limit() || g.children.iter().any(|e| e.lock.survives_limit()),
        });
        for node in &mut saved.nodes {
            if let LiveNode::Group(g) = node
                && !g.lock.survives_limit()
            {
                g.children.retain(|e| e.lock.survives_limit());
            }
        }
        saved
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
    fn history_locked_items_cannot_be_deleted_moved_or_grouped_manually() {
        let mut live = recorded(&["a", "b", "c", "d"]);
        let (a, b, c, d) = (live.nodes[0].id(), live.nodes[1].id(), live.nodes[2].id(), live.nodes[3].id());
        live.set_lock(a, Lock::History);
        let before = live.clone();
        // Neither rearranged, grouped nor deleted: a refused change leaves the list.
        assert!(!live.move_to(a, None, 2));
        assert_eq!(live.group_onto(b, a), None);
        assert!(!live.delete(a));
        assert_eq!(live, before);
        let group = live.group_onto(d, c).expect("unlocked entries still group");
        live.set_lock(group, Lock::History);
        assert!(!live.move_to(b, Some(group), 0), "nothing moves into a history-locked group");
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
    fn normalize_repairs_ids_limits_and_duplicate_hotkeys() {
        let mut live = ActionStudio {
            nodes: vec![
                LiveNode::Entry(LiveEntry {
                    id: 0,
                    name: "Zero".into(),
                    command: "a".into(),
                    params: serde_json::json!({}),
                    lock: Lock::None,
                    pause_type: false,
                    hotkey: Some("F5".into()),
                }),
                LiveNode::Entry(LiveEntry {
                    id: 5,
                    name: "First".into(),
                    command: "b".into(),
                    params: serde_json::json!({}),
                    lock: Lock::None,
                    pause_type: false,
                    hotkey: Some("F5".into()),
                }),
                LiveNode::Entry(LiveEntry {
                    id: 5,
                    name: "Dup".into(),
                    command: "c".into(),
                    params: serde_json::json!({}),
                    lock: Lock::None,
                    pause_type: false,
                    hotkey: Some("F6".into()),
                }),
            ],
            next_id: 1,
            limit: ActionStudio::MAX_LIMIT + 50,
            recording_paused: false,
            persist_locked: false,
        };
        live.normalize();
        assert_eq!(live.limit, ActionStudio::MAX_LIMIT);
        let ids: Vec<u64> = live.nodes.iter().map(LiveNode::id).collect();
        assert!(ids.iter().all(|&id| id > 0));
        let unique: std::collections::HashSet<u64> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len(), "all ids must be unique: {ids:?}");
        assert!(live.next_id > *ids.iter().max().unwrap());
        let hotkeys: Vec<Option<&str>> = live
            .nodes
            .iter()
            .map(|n| match n {
                LiveNode::Entry(e) => e.hotkey.as_deref(),
                LiveNode::Group(g) => g.hotkey.as_deref(),
            })
            .collect();
        assert_eq!(hotkeys, [Some("F5"), None, Some("F6")]);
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
    fn saved_form_keeps_only_locked_entries_when_persisting() {
        let mut live = recorded(&["a", "b"]);
        let a = live.nodes[0].id();
        live.set_lock(a, Lock::History);
        assert!(live.saved_form().nodes.is_empty(), "persist off saves nothing");
        live.persist_locked = true;
        let saved = live.saved_form();
        assert_eq!(commands(&saved), ["a"]);
    }

    #[test]
    fn locking_a_group_locks_its_children_and_unlocking_unlocks_them() {
        let mut live = recorded(&["a", "b", "c"]);
        let (a, b) = (live.nodes[0].id(), live.nodes[1].id());
        let group = live.group_onto(b, a).expect("grouped");
        assert!(live.set_lock(group, Lock::Full));
        assert!(live.find_group(group).is_some_and(|g| g.lock == Lock::Full));
        assert!(live.find_group(group).is_some_and(|g| g.children.iter().all(|e| e.lock == Lock::Full)));
        assert!(live.set_lock(group, Lock::None));
        assert!(live.find_group(group).is_some_and(|g| g.children.iter().all(|e| e.lock == Lock::None)));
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
}
