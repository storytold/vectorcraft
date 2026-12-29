//! General › Repeat › Start New Repeaters From the Last Settings: `object.repeater.make` starts from
//! the settings of the Repeater made, changed or released last in the session.

use std::sync::{Arc, Weak};

use serde_json::Value;
use vectorcraft_doc::repeater::RepeaterGrid;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, RepeatKind};

use super::super::{Result, Session, given};
use super::stores::{copied, packet_geometry};
use crate::DocState;

/// The Repeater made, changed or released last ([`crate::Prefs::repeater_last_settings`]).
/// During a preview, and for a command run directly inside an open interaction other than a
/// batch's own, the interaction keeps its own last Repeater until it is committed or canceled.
#[derive(Clone, Debug)]
pub(crate) struct LastRepeater {
    /// The document's uid, its revert count, and the Repeater's id. The binding ends when the
    /// document is closed or reverted, or when an Undo frees the id for reuse.
    node: Option<(u64, u64, NodeId)>,
    /// Its settings in Copy Repeater Geometry form, captured by [`of`] and kept current by
    /// [`refresh`] while it is still bound to a Repeater in the document being read. Shared, so
    /// the copies that rollbacks keep cost no copy of the settings.
    geometry: Arc<RepeaterGrid>,
    /// The node `geometry` was read from. [`follow`] does not copy the settings again while the
    /// document still holds this node.
    settings_node: Weak<Node>,
    /// The last snapshot checked in which the bound id was absent or was not a Repeater.
    missing_in: Weak<Document>,
}

impl PartialEq for LastRepeater {
    fn eq(&self, other: &Self) -> bool {
        self.node == other.node && self.geometry == other.geometry
    }
}

/// The settings of a Repeater node, as Copy Repeater Geometry copies them.
fn settings(node: &Node) -> Option<RepeaterGrid> {
    match &node.kind {
        NodeKind::Repeat(spec) => match &spec.kind {
            RepeatKind::Repeater(grid) => Some(copied(grid.as_ref().clone())),
            _ => None,
        },
        _ => None,
    }
}

/// The Repeater `id` in the document `st` shows, with its settings now.
fn shown(st: &DocState, id: NodeId) -> Option<LastRepeater> {
    let node = st.doc.node_arc(id)?;
    Some(LastRepeater {
        node: Some((st.uid, st.reverts, id)),
        geometry: Arc::new(settings(node)?),
        settings_node: Arc::downgrade(node),
        missing_in: Weak::new(),
    })
}

/// The last Repeater of `ids` in the active document, with its settings now.
pub(crate) fn of(s: &Session, ids: &[NodeId]) -> Option<LastRepeater> {
    let st = s.active()?;
    ids.iter().rev().find_map(|id| shown(st, *id))
}

/// Remember `last`, the Repeater a command made, changed or released. A preview, or a command run
/// directly inside an open interaction, keeps it on the interaction
/// ([`crate::Interaction::repeater_last`]) until the interaction is committed; a cancel drops it.
/// A step of a batch that is not a preview remembers it in the session, and a failed batch puts
/// that back.
pub(crate) fn remember(s: &mut Session, last: Option<LastRepeater>) {
    let Some(last) = last else { return };
    let tentative = s.previewing || s.batch_stash.is_none();
    if tentative && let Some(it) = s.active_mut().and_then(|st| st.interaction.as_mut()) {
        it.repeater_last = Some(last);
    } else {
        s.repeater_last = Some(last);
    }
}

/// Take `last`'s settings from `doc` while its id is a Repeater there. When it is not, and `doc`
/// can give the id to a new object, unbind `last` from it; otherwise keep the settings.
fn follow(last: &mut LastRepeater, doc: &Arc<Document>) {
    let Some((_, _, id)) = last.node else { return };
    if std::ptr::eq(last.missing_in.as_ptr(), Arc::as_ptr(doc)) {
        return;
    }
    if let Some(node) = doc.node_arc(id) {
        if std::ptr::eq(Weak::as_ptr(&last.settings_node), Arc::as_ptr(node)) {
            return;
        }
        if let Some(now) = settings(node) {
            last.geometry = Arc::new(now);
            last.settings_node = Arc::downgrade(node);
            return;
        }
    }
    if id.0 >= doc.peek_next_id() {
        last.node = None;
    } else {
        last.missing_in = Arc::downgrade(doc);
    }
}

/// Update the session's remembered settings from the current history row of the document holding
/// the Repeater. In a batch that is not a preview, read that document as the earlier steps left it.
/// For the active interaction's remembered Repeater, read the document the interaction shows,
/// including its preview. An interaction with none of its own takes the session's once it shows
/// that Repeater changed, so a later deletion in the interaction keeps the changed settings and a
/// cancel drops them. This runs before each command and before a document is closed or
/// reverted, so a later deletion, close or revert keeps the latest settings. A close, a revert,
/// or an Undo that frees the id for reuse ends the binding.
pub(crate) fn refresh(s: &mut Session) {
    if let Some(last) = &mut s.repeater_last
        && let Some((uid, reverts, _)) = last.node
    {
        if let Some(st) = s.docs.iter().find(|st| st.uid == uid && st.reverts == reverts) {
            let doc = if s.batch_stash.is_some() && !s.previewing { &st.doc } else { st.history_document() };
            follow(last, doc);
        } else {
            last.node = None;
        }
    }
    let tentative = s.previewing || s.batch_stash.is_none();
    let session = s.repeater_last.as_ref().filter(|_| tentative).and_then(|last| Some((last.node?, last.settings_node.clone())));
    let Some(st) = s.active_mut() else { return };
    if let Some(last) = st.interaction.as_mut().and_then(|it| it.repeater_last.as_mut()) {
        follow(last, &st.doc);
    } else if st.interaction.is_some()
        && let Some(((uid, reverts, id), settings_node)) = session
        && (st.uid, st.reverts) == (uid, reverts)
        && st.doc.node_arc(id).is_some_and(|node| !std::ptr::eq(settings_node.as_ptr(), Arc::as_ptr(node)))
    {
        let changed = shown(st, id);
        if let Some(it) = &mut st.interaction {
            it.repeater_last = changed;
        }
    }
}

/// The settings `object.repeater.make` starts from (`None`: the defaults). Given `data` wins.
/// With [`crate::Prefs::repeater_last_settings`] on, the make starts from the session's remembered
/// Repeater. The interaction's remembered Repeater takes precedence when available during a
/// preview or a command run directly in the interaction. The make reads its current settings from
/// the document as it stands during the command, or uses the stored settings if the Repeater is
/// unavailable. It leaves out the Resize Changes Copy Count option, which starts as
/// [`crate::Prefs::repeater_resize_changes_count`] says. When the preference supplies settings,
/// `make` records them in the journal as `data`. Saved steps and makes called by a running filter plug-in use defaults without `data`.
pub(super) fn start(s: &Session, p: &Value, command: &str) -> Result<Option<RepeaterGrid>> {
    if let Some(packet) = given(p, "data") {
        let mut geometry = copied(packet_geometry(packet, command)?);
        super::apply_backdrop_numbers(p, &mut geometry.backdrop, command)?;
        if geometry.backdrop.scale_min > geometry.backdrop.scale_max {
            return Err(super::bad(command, "scaleMin must be at most scaleMax"));
        }
        if !geometry.backdrop.valid() {
            return Err(super::bad(command, "invalid Repeater backdrop values"));
        }
        return Ok(Some(geometry));
    }
    let Some(last) = preferred(s) else { return Ok(None) };
    let mut geometry = live_node(s, last).and_then(|node| settings(node)).unwrap_or_else(|| last.geometry.as_ref().clone());
    geometry.resize_changes_count = None;
    Ok(Some(geometry))
}

/// The Repeater whose settings the preference supplies to a make, or, with no command running, to
/// the next one. `None` when the make starts from the defaults.
fn preferred(s: &Session) -> Option<&LastRepeater> {
    if !s.prefs.repeater_last_settings || !s.notes_preferences() {
        return None;
    }
    let tentative = if s.previewing || s.batch_stash.is_none() {
        s.active().and_then(|st| st.interaction.as_ref()).and_then(|it| it.repeater_last.as_ref())
    } else {
        None
    };
    tentative.or(s.repeater_last.as_ref())
}

/// `last`'s node while its document still holds it as a Repeater.
fn live_node<'a>(s: &'a Session, last: &LastRepeater) -> Option<&'a Arc<Node>> {
    let (uid, reverts, id) = last.node?;
    let doc = &s.docs.iter().find(|st| st.uid == uid && st.reverts == reverts)?.doc;
    if std::ptr::eq(last.missing_in.as_ptr(), Arc::as_ptr(doc)) {
        return None;
    }
    doc.node_arc(id).filter(|node| matches!(&node.kind, NodeKind::Repeat(spec) if matches!(spec.kind, RepeatKind::Repeater(_))))
}

/// Which settings [`crate::Prefs::repeater_last_settings`] supplies to the next make without
/// `data`, and which object [`crate::Prefs::repeater_create_mode`] has it fill: equal keys mean the
/// same settings, or the defaults both times, and the same mode. A frontend that keeps
/// the result of [`crate::cmd::can_make_repeater`] checks again when the key changes.
#[derive(Clone, Debug, Default)]
pub struct RepeaterStartKey {
    node: Weak<Node>,
    /// The stored settings while the document no longer holds the Repeater.
    geometry: Weak<RepeaterGrid>,
    create_mode: String,
}

impl PartialEq for RepeaterStartKey {
    fn eq(&self, other: &Self) -> bool {
        self.node.ptr_eq(&other.node) && self.geometry.ptr_eq(&other.geometry) && self.create_mode == other.create_mode
    }
}

/// The [`RepeaterStartKey`] of the next make in `s`.
pub fn repeater_start_key(s: &Session) -> RepeaterStartKey {
    let mut key = RepeaterStartKey { create_mode: s.prefs.repeater_create_mode.clone(), ..Default::default() };
    if let Some(last) = preferred(s) {
        match live_node(s, last) {
            Some(node) => key.node = Arc::downgrade(node),
            None => key.geometry = Arc::downgrade(&last.geometry),
        }
    }
    key
}
