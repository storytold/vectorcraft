//! Live Action: the list of commands a document's Live Action panel records as they run,
//! with groups, padlocks and a history limit. The working list lives with the session
//! ([`Document::live_action`] holds only its saved form); everything here is plain data and
//! list operations, so the rules are testable without a session.

use serde::{Deserialize, Serialize};

/// A padlock on an entry or a group: how far it is protected from deletion, rearrangement
/// and the history limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Lock {
    /// No padlock: the item can be deleted, rearranged and removed by the history limit.
    #[default]
    None,
    /// History padlock: the history limit cannot remove the item. It can still be
    /// deleted manually, rearranged and grouped.
    History,
    /// Full padlock: also protected when the list is cleared, and its entries are saved
    /// with the document when the persist setting allows.
    Full,
}

impl Lock {
    /// Whether an item with this lock survives the history limit: either padlock
    /// protects it from automatic eviction (and keeps it in the saved form).
    pub fn survives_limit(self) -> bool {
        self != Lock::None
    }
    /// Whether an item with this lock survives manual changes (deletion,
    /// rearrangement, grouping) and clearing the list: only the full padlock.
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

/// The last call to [`LiveAction::record`]: what it recorded (or nothing, when the call
/// recorded nothing), so taking back a provisional journal entry removes exactly that
/// entry instead of searching by command and params. Boxed: [`Document`] budgets the
/// heap an unchanged copy keeps, and this flow state rides along in it.
#[derive(Clone, Debug, PartialEq)]
struct LastRecorded {
    command: String,
    params: serde_json::Value,
    /// The entry's id, when the call recorded one.
    entry: Option<u64>,
    /// The list before the call, when it may have evicted an accepted entry.
    pre_image: Option<Vec<LiveNode>>,
}

/// A document's Live Action list and its settings. (Playback Options are the Actions
/// panel's, shared: the Live Action panel's settings menu opens that same dialog.)
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveAction {
    #[serde(default)]
    pub nodes: Vec<LiveNode>,
    /// What the last [`LiveAction::record`] call recorded, if anything: session flow
    /// state, never saved with the document.
    #[serde(skip)]
    last_recorded: Option<Box<LastRecorded>>,
    #[serde(default = "default_next_id")]
    pub next_id: u64,
    /// History limit: at most this many entries are kept (0 keeps none). The oldest
    /// removable entries go first when the limit is reached.
    #[serde(default = "default_limit")]
    pub limit: usize,
    /// Recording is paused: new commands are not recorded.
    #[serde(default)]
    pub recording_paused: bool,
    /// Whether padlocked entries are saved with the document and appear when it is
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

impl Default for LiveAction {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            last_recorded: None,
            next_id: default_next_id(),
            limit: default_limit(),
            recording_paused: false,
            persist_locked: false,
        }
    }
}

impl LiveAction {
    /// Whether nothing would be saved for this list: no entries, and no setting that
    /// differs from the defaults (a changed limit or persist choice is saved even when
    /// every entry went, so a reopened document keeps it).
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty() && self.limit == default_limit() && !self.persist_locked && !self.recording_paused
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
    /// nothing when recording is paused, the command's type is paused, or the limit is 0.
    /// Reaching the limit removes the oldest removable entries first.
    pub fn record(&mut self, name: String, command: String, params: serde_json::Value) -> Option<u64> {
        if self.recording_paused || self.limit == 0 || self.type_paused(&command) {
            self.last_recorded = None;
            return None;
        }
        // A provisional record taken back later must not have evicted an accepted entry:
        // keep the list from before, when this record may evict one.
        let pre_image = (self.entry_count() >= self.limit).then(|| self.nodes.clone());
        let id = self.next_id;
        self.next_id += 1;
        self.nodes.push(LiveNode::Entry(LiveEntry {
            id,
            name,
            command: command.clone(),
            params: params.clone(),
            lock: Lock::None,
            pause_type: false,
            hotkey: None,
        }));
        self.enforce_limit();
        // The new entry itself can go again when everything older is padlocked.
        let entry = self.find_entry(id).is_some().then_some(id);
        self.last_recorded = Some(Box::new(LastRecorded { command, params, entry, pre_image }));
        entry
    }

    /// Forget a provisional record: the last [`LiveAction::record`] call's entry goes, and a
    /// list it evicted an accepted entry from comes back. Only the call's own command with
    /// its own params qualifies, so a paused recording or a take-back for another entry
    /// changes nothing.
    pub fn take_back_provisional(&mut self, command: &str, params: &serde_json::Value) -> bool {
        let Some(last) = self.last_recorded.take() else { return false };
        if last.command != command || last.params != *params {
            self.last_recorded = Some(last);
            return false;
        }
        if let Some(pre_image) = last.pre_image {
            // Nothing else ran between the record and its take-back, and enforcement only
            // removes older entries (or the provisional one, handled below): with the
            // provisional entry still the last node, the list is the one from before plus
            // it, minus what its own enforcement evicted. Restoring the list from before
            // brings those evicted entries back.
            let provisional_at_end = last.entry.is_some_and(|eid| self.nodes.last().is_some_and(|n| n.id() == eid));
            if provisional_at_end {
                self.nodes = pre_image;
                return true;
            }
            if last.entry.is_none() && self.nodes == pre_image {
                // The provisional entry evicted itself; nothing to remove.
                return true;
            }
        }
        // Best effort: the provisional entry itself, if it is still a top-level node.
        if let Some(eid) = last.entry
            && let Some(index) = self.nodes.iter().position(|n| n.id() == eid)
        {
            self.nodes.remove(index);
            return true;
        }
        last.entry.is_none()
    }

    /// Remove the oldest removable entries until the list fits the limit. Entries and
    /// groups with either padlock stay; an emptied unlocked group goes with its children.
    fn enforce_limit(&mut self) {
        while self.entry_count() > self.limit {
            if !self.remove_oldest_removable() {
                break;
            }
        }
    }

    fn remove_oldest_removable(&mut self) -> bool {
        for (index, node) in self.nodes.iter().enumerate() {
            match node {
                LiveNode::Entry(e) if !e.lock.survives_limit() => {
                    self.nodes.remove(index);
                    return true;
                }
                LiveNode::Group(g) if !g.lock.survives_limit() => {
                    if let Some(child) = g.children.iter().position(|e| !e.lock.survives_limit()) {
                        let LiveNode::Group(mut group) = self.nodes.remove(index) else { return false };
                        group.children.remove(child);
                        self.settle_group(index, group);
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// Put a group back after a child was taken out, disbanding it under two children.
    fn settle_group(&mut self, index: usize, mut group: LiveGroup) {
        match group.children.len() {
            0 => {}
            1 => {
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

    /// Set an entry's or a group's padlock.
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
                group.lock = lock;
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

    /// Set the history limit, removing the oldest removable entries when it shrinks.
    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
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

    /// Forget the last [`LiveAction::record`] call: a later take-back removes nothing.
    /// A journaled command that records nothing (a replay, a password-bearing export, an
    /// unknown command) calls this, so an older entry with the same command and params stays.
    pub fn clear_last_recorded(&mut self) {
        self.last_recorded = None;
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

    /// Assign (or clear, with an empty key) an entry's or a group's function key.
    pub fn set_hotkey(&mut self, id: u64, hotkey: Option<String>) -> bool {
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

    /// Delete an entry or a group. A fully padlocked item stays, and so does a group
    /// that holds a fully padlocked entry. A history padlock does not stop manual
    /// deletion: it only protects against the history limit.
    pub fn delete(&mut self, id: u64) -> bool {
        if let Some(index) = self.nodes.iter().position(|n| n.id() == id) {
            match &self.nodes[index] {
                LiveNode::Entry(e) if e.lock.survives_clear() => return false,
                LiveNode::Group(g) if g.lock.survives_clear() || g.children.iter().any(|e| e.lock.survives_clear()) => return false,
                _ => {}
            }
            self.nodes.remove(index);
            return true;
        }
        let Some(parent) = self.nodes.iter().position(|node| matches!(node, LiveNode::Group(g) if g.children.iter().any(|e| e.id == id))) else {
            return false;
        };
        // A fully padlocked entry stays, and so does an entry in a fully padlocked group.
        if self.find_entry(id).is_some_and(|e| e.lock.survives_clear()) || self.nodes[parent].lock().survives_clear() {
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

    /// Clear the list, keeping only fully padlocked entries and groups.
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

    /// Take a node or an entry out of the list, returning it. Fully padlocked items stay
    /// put, and so does a group holding a fully padlocked entry or an entry in a fully
    /// padlocked group.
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
        if self.find_entry(id).is_some_and(|e| e.lock.survives_clear()) || self.nodes[parent].lock().survives_clear() {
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
    /// two children left disbands. Fully padlocked items do not move, and nothing moves
    /// into a fully padlocked group; a refused move leaves the list unchanged.
    pub fn move_to(&mut self, id: u64, parent: Option<u64>, index: usize) -> bool {
        if parent == Some(id) {
            return false;
        }
        // A reorder inside the group the entry already sits in keeps the group as it is.
        if let Some(group_id) = parent
            && let Some(group) = self.find_group(group_id)
            && let Some(child) = group.children.iter().position(|e| e.id == id)
        {
            if group.lock.survives_clear() || self.find_entry(id).is_some_and(|e| e.lock.survives_clear()) {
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
        // fully padlocked, and a group cannot go inside a group.
        if let Some(group_id) = parent
            && (self.find_group(group_id).is_none_or(|g| g.lock.survives_clear()) || self.find_group(id).is_some())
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
    /// Returns the group's id. Fully padlocked entries neither move nor are grouped onto.
    pub fn group_onto(&mut self, moving_id: u64, target_id: u64) -> Option<u64> {
        if moving_id == target_id || self.find_entry(moving_id).is_none() || self.find_entry(target_id).is_none() {
            return None;
        }
        // A fully padlocked target cannot be wrapped in a new group.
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
        let id = self.next_id;
        self.next_id += 1;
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

    /// The form saved with the document: only padlocked entries (and the groups holding
    /// them) when the persist setting allows, otherwise an empty list. Settings carry over.
    pub fn saved_form(&self) -> LiveAction {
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

    fn recorded(commands: &[&str]) -> LiveAction {
        let mut live = LiveAction::default();
        for command in commands {
            live.record((*command).into(), (*command).into(), serde_json::json!({}));
        }
        live
    }

    fn commands(live: &LiveAction) -> Vec<String> {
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
        let mut live = LiveAction { limit: 3, ..LiveAction::default() };
        for command in ["a", "b", "c", "d"] {
            live.record(command.into(), command.into(), serde_json::json!({}));
        }
        assert_eq!(commands(&live), ["b", "c", "d"]);
    }

    #[test]
    fn the_limit_spares_padlocked_entries() {
        let mut live = LiveAction { limit: 2, ..LiveAction::default() };
        live.record("a".into(), "a".into(), serde_json::json!({}));
        let first = live.nodes[0].id();
        live.set_lock(first, Lock::History);
        for command in ["b", "c"] {
            live.record(command.into(), command.into(), serde_json::json!({}));
        }
        assert_eq!(commands(&live), ["a", "c"]);
    }

    #[test]
    fn padlocked_entries_cannot_be_deleted_or_moved() {
        let mut live = recorded(&["a", "b"]);
        let first = live.nodes[0].id();
        live.set_lock(first, Lock::Full);
        assert!(!live.delete(first));
        assert!(!live.move_to(first, None, 1));
        assert_eq!(commands(&live), ["a", "b"]);
    }

    #[test]
    fn clearing_keeps_only_fully_padlocked_items() {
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
        let mut live = LiveAction { limit: 3, ..LiveAction::default() };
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
    fn history_locked_items_can_be_deleted_moved_and_grouped_manually() {
        let mut live = recorded(&["a", "b", "c"]);
        let (a, b, c) = (live.nodes[0].id(), live.nodes[1].id(), live.nodes[2].id());
        live.set_lock(a, Lock::History);
        // Rearranged and grouped manually; only the history limit is refused it.
        assert!(live.move_to(a, None, 2));
        assert_eq!(commands(&live), ["b", "c", "a"]);
        let group = live.group_onto(c, b).expect("a history-locked target groups");
        assert_eq!(live.steps(group).len(), 2);
        // Deleted manually, alone and as a group holding a history-locked entry.
        assert!(live.delete(a));
        assert!(live.delete(group));
        assert_eq!(commands(&live), Vec::<String>::new());
    }

    #[test]
    fn fully_locked_destinations_refuse_grouping_and_moves_without_changing_the_list() {
        let mut live = recorded(&["a", "b", "c", "d"]);
        let (a, b, c, d) = (live.nodes[0].id(), live.nodes[1].id(), live.nodes[2].id(), live.nodes[3].id());
        live.set_lock(a, Lock::Full);
        let before = live.clone();
        assert_eq!(live.group_onto(b, a), None, "a fully locked entry cannot be grouped onto");
        assert_eq!(live, before);
        let group = live.group_onto(d, c).expect("grouped");
        live.set_lock(group, Lock::Full);
        let before = live.clone();
        assert!(!live.move_to(b, Some(group), 0), "nothing moves into a fully locked group");
        assert_eq!(live.group_onto(b, c), None, "nothing joins a fully locked group");
        assert_eq!(live, before);
    }

    #[test]
    fn take_back_provisional_removes_only_the_last_record_with_its_params() {
        let mut live = recorded(&["a", "b"]);
        live.record("a".into(), "a".into(), serde_json::json!({ "x": 1 }));
        assert!(!live.take_back_provisional("a", &serde_json::json!({})), "params must match the last record");
        assert_eq!(commands(&live), ["a", "b", "a"]);
        assert!(live.take_back_provisional("a", &serde_json::json!({ "x": 1 })), "the last record goes");
        assert_eq!(commands(&live), ["a", "b"]);
        assert!(!live.take_back_provisional("a", &serde_json::json!({ "x": 1 })), "a consumed record cannot go twice");
    }

    #[test]
    fn take_back_provisional_changes_nothing_when_the_last_record_recorded_nothing() {
        let mut live = recorded(&["a", "b"]);
        live.recording_paused = true;
        assert_eq!(live.record("c".into(), "c".into(), serde_json::json!({})), None);
        assert!(!live.take_back_provisional("c", &serde_json::json!({})), "a paused recording leaves no entry to take back");
        assert_eq!(commands(&live), ["a", "b"]);
    }

    #[test]
    fn take_back_provisional_restores_an_entry_evicted_at_the_limit() {
        let mut live = LiveAction { limit: 2, ..LiveAction::default() };
        live.record("a".into(), "a".into(), serde_json::json!({}));
        live.record("b".into(), "b".into(), serde_json::json!({}));
        live.record("c".into(), "c".into(), serde_json::json!({}));
        assert_eq!(commands(&live), ["b", "c"], "the provisional entry evicts a");
        assert!(live.take_back_provisional("c", &serde_json::json!({})));
        assert_eq!(commands(&live), ["a", "b"], "canceling the provisional entry brings the evicted one back");
    }

    #[test]
    fn take_back_provisional_keeps_a_list_whose_provisional_evicted_itself() {
        let mut live = LiveAction { limit: 1, ..LiveAction::default() };
        live.record("a".into(), "a".into(), serde_json::json!({}));
        live.set_lock(1, Lock::Full);
        assert_eq!(live.record("b".into(), "b".into(), serde_json::json!({})), None, "the provisional entry evicts itself");
        assert!(live.take_back_provisional("b", &serde_json::json!({})));
        assert_eq!(commands(&live), ["a"]);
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
        let mut live = LiveAction { limit: 1, ..LiveAction::default() };
        let kept = live.record("a".into(), "a".into(), serde_json::json!({})).expect("recorded");
        live.set_lock(kept, Lock::Full);
        assert_eq!(live.record("b".into(), "b".into(), serde_json::json!({})), None);
        assert_eq!(commands(&live), ["a"]);
    }

    #[test]
    fn saved_form_keeps_only_padlocked_entries_when_persisting() {
        let mut live = recorded(&["a", "b"]);
        let a = live.nodes[0].id();
        live.set_lock(a, Lock::History);
        assert!(live.saved_form().nodes.is_empty(), "persist off saves nothing");
        live.persist_locked = true;
        let saved = live.saved_form();
        assert_eq!(commands(&saved), ["a"]);
    }
}
