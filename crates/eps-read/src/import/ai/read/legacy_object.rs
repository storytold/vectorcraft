//! Text of an older format version that was never updated (`/ArtLegacyText`): a dictionary with the
//! old text in `/Data` and, between `X=` and `X+`, the art that stands for it, its text objects
//! (`/AI11Text`) included. The art takes the object's place; `/Data` isn't read.

use super::document::slot_of;
use super::ops::{draws, section_marker};
use super::types::{Frame, Kind};
use super::{Arc, BlendMode, HashMap, HashSet, Knockout, Node, NodeId, NodeKind, Reader};

/// The dictionary's type.
pub(super) const LEGACY_TEXT: &str = "ArtLegacyText";

/// The note for such text whose dictionary holds no art.
pub(crate) const LEGACY_TEXT_LEFT_OUT: &str = "text of an older format version that the file keeps no art for was left out";

/// What such text is, in the list of what was left out of art that doesn't show.
const LEGACY_TEXT_KIND: &str = "text of an older format version";

/// The note for the opacity mask of such text whose art stays as several objects.
pub(crate) const LEGACY_MASK_LEFT_OUT: &str =
    "the opacity mask of text of an older format version that clips the art around it was left out: the text came in without it";

/// What such a mask is, in the list of what was left out of art that doesn't show.
const LEGACY_MASK_KIND: &str = "opacity masks of text of an older format version";

#[cfg(test)]
thread_local! {
    /// The lines [`legacy_data_end`] has looked at on this thread: its work.
    static DATA_LINES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The objects [`last_kept`] has looked at on this thread.
    static KEPT_LOOKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// [`DATA_LINES`] of this thread.
#[cfg(test)]
pub(crate) fn legacy_data_lines() -> usize {
    DATA_LINES.get()
}

/// [`KEPT_LOOKS`] of this thread.
#[cfg(test)]
pub(crate) fn kept_looks() -> usize {
    KEPT_LOOKS.get()
}

/// Is `f` such text's dictionary, or its art?
pub(super) fn is_legacy_text(f: &Frame) -> bool {
    match &f.kind {
        Kind::LegacyText => true,
        Kind::Obj(o) => o.ty == LEGACY_TEXT,
        _ => false,
    }
}

/// Where the ASCII85 data in comment lines after `/Data ,` stops: just past its `~>`, on one line or
/// split across two. Data with no `~>` stops where its comment lines do, or at the `%_` line with the
/// dictionary's art, its end or another `/Data`. The encoder wraps data at a fixed width, so only
/// the last data line can be short enough to read as one of those, with `%~` starting the next line.
/// The comment with a marker of `section`, the section being scanned, ends the data as well, as in
/// [`super::ops::data_end`].
pub(super) fn legacy_data_end(rest: &[u8], section: Option<(&str, &str)>) -> usize {
    let mut at = 0;
    for line in rest.split(|b| matches!(b, b'\r' | b'\n')) {
        #[cfg(test)]
        DATA_LINES.set(DATA_LINES.get() + 1);
        // The first line is what is left of the key's line.
        if at > 0 && !line.is_empty() {
            if section_marker(line, section) {
                return at;
            }
            let after = rest.get(at + line.len()..).unwrap_or_default().trim_ascii_start();
            let art =
                line.strip_prefix(b"%_").is_some_and(|tokens| matches!(tokens.trim_ascii(), b"X=" | b";" | b"/Data ,")) && !after.starts_with(b"%~");
            if art || !line.starts_with(b"%") {
                return at;
            }
        }
        // The `~>` may be split: `~` ends this line and the next starts with `%>`.
        let window = rest.get(at..(at + line.len() + 4).min(rest.len())).unwrap_or_default();
        if let Some(stop) = crate::import::lex::ascii85_end(window).filter(|e| e.start < line.len()) {
            return at + stop.end;
        }
        at += line.len() + 1;
    }
    rest.len()
}

/// The index of the last of `children` that isn't art left out ([`Reader::legacy_left_out`]).
pub(super) fn last_kept(children: &[Node], left_out: &HashSet<NodeId>) -> Option<usize> {
    children.iter().rposition(|n| {
        #[cfg(test)]
        KEPT_LOOKS.set(KEPT_LOOKS.get() + 1);
        !left_out.contains(&n.id)
    })
}

/// After objects at place `at` of `frame` left it: when that puts objects left out (`left_out`) side by
/// side there, one of them stays, so that looking past those left out ([`last_kept`]) stays a short step.
pub(super) fn join_left_out(frame: &mut Frame, at: usize, left_out: &HashSet<NodeId>) {
    let Some(before) = at.checked_sub(1) else { return };
    let is_left_out = |frame: &Frame, i: usize| frame.children.get(i).is_some_and(|n| left_out.contains(&n.id));
    while is_left_out(frame, before) && is_left_out(frame, at) {
        frame.children.remove(at);
        frame.wraps.remove(at, at);
        for clip in frame.clips.iter_mut().rev().take_while(|i| **i > at) {
            *clip -= 1;
        }
    }
}

/// The index of the one object among `children` from `start` on, those left out not counted;
/// `None` when there are more, or none.
pub(super) fn only_kept(children: &[Node], start: usize, left_out: &HashSet<NodeId>) -> Option<usize> {
    let at = last_kept(children, left_out).filter(|at| *at >= start)?;
    last_kept(children.get(..at)?, left_out).is_none_or(|before| before < start).then_some(at)
}

impl Reader<'_> {
    /// `X=` in the dictionary: its art starts, read until its `X+` ([`Self::end_legacy_text`]). It goes
    /// on from the paint and the transparency before the dictionary, as the writer leaves out what
    /// doesn't change.
    pub(super) fn open_legacy_text(&mut self, hidden: bool) -> Result<(), String> {
        self.end_path_quietly();
        if let Some(f) = self.frames.last() {
            let (before, gs) = (&f.gs, &mut self.gs);
            gs.take_paint(before);
            (gs.opacity, gs.blend, gs.isolate) = (before.opacity, before.blend, before.isolate);
            (gs.knockout, gs.knockout_shape, gs.set_in) = (before.knockout, before.knockout_shape, before.set_in);
            // The frame says whether the object shows ([`Self::shown`]).
            gs.hidden = before.hidden;
            (self.pending_unread_fill, self.pending_unread_stroke) = (f.pending_unread_fill, f.pending_unread_stroke);
        }
        self.open(Kind::LegacyText, hidden)?;
        self.gs.hidden = false;
        Ok(())
    }

    /// How many such texts is the art being read in the art of?
    pub(super) fn legacy_texts(&self) -> usize {
        self.frames.iter().filter(|f| matches!(f.kind, Kind::LegacyText)).count()
    }

    /// The clipping path or clipping text object `id` was painted with a transparency set in `set_in` such texts
    /// ([`GState::set_in`](super::types::GState::set_in)). One carried over from before the innermost of those that it is
    /// in is kept: what is written after a text that it was carried into takes its place ([`Self::legacy_text`]).
    pub(super) fn note_carried_look(&mut self, id: NodeId, set_in: usize) {
        if set_in < self.legacy_texts() {
            self.carried_looks.insert(id, set_in);
        }
    }

    /// `X+`: the art ends, and stays with its dictionary until that closes. What follows on the
    /// lines the dictionary is on goes on from the art's paint; art on `%_` lines leaves the paint of
    /// the plain lines after it alone.
    pub(super) fn end_legacy_text(&mut self) -> Result<(), String> {
        self.multi_mask_container_ends()?;
        self.end_path_quietly();
        let f = self.close("X+", |k| matches!(k, Kind::LegacyText))?;
        let container = self.frames.len().checked_sub(2).and_then(|i| self.frames.get(i));
        let goes_on = container.is_some_and(|c| c.hidden == f.hidden);
        let (gs, unread) = (std::mem::take(&mut self.gs), (self.pending_unread_fill, self.pending_unread_stroke));
        let Some(dict) = self.frames.last_mut() else { return Err("art ends outside its dictionary".into()) };
        if goes_on {
            dict.gs.take_paint(&gs);
            (dict.pending_unread_fill, dict.pending_unread_stroke) = unread;
        }
        let at = dict.children.len();
        dict.clips.extend(f.clips.into_iter().map(|c| at + c));
        dict.children.extend(f.children);
        Ok(())
    }

    /// The dictionary closed: its art `children`, with the clipping paths at `clips` among them, takes
    /// its place, hidden and locked as the object is. One group, text object or compound path with no
    /// transparency of its own is the object itself.
    /// Other art, and none, goes into a group, so that the name, the opacity mask and the transparency
    /// written after the dictionary are those of the whole and not of what is before it. The group of
    /// an object with no art goes when the container around it closes ([`Self::pop_frame`]). Clipping
    /// paths stay where they clip what is around the object. A lone clipping path is the object
    /// itself too. When more than one node stays in place, a name, mask or transparency after the
    /// object is not kept.
    pub(super) fn legacy_text(&mut self, children: Vec<Node>, clips: Vec<usize>, wraps: bool) -> Result<(), String> {
        let hidden = self.obj_hidden;
        let left_out = !children.iter().any(|n| holds_art(n) || self.unread.last_is(n.id));
        if left_out {
            self.legacy_text_left_out(hidden);
        }
        // A text object is an empty group until its type is put in it.
        let itself = matches!(children.as_slice(), [n] if matches!(n.kind, NodeKind::Group { .. } | NodeKind::Compound { .. }) && !has_own_state(n));
        let mut art = children;
        if !itself && clips.is_empty() {
            self.nodes += 1;
            self.node_room.check(self.nodes)?;
            let id = self.doc.alloc_id();
            if matches!(art.as_slice(), [n] if slot_of(n.name.as_deref()).is_some()) {
                self.legacy_slot_groups.insert(id);
            }
            self.mark_whole(&art, id);
            let group = Node::new(id, NodeKind::Group { children: art.into_iter().map(Arc::new).collect(), clip: false });
            if hidden {
                self.hidden_ids.insert(id);
            }
            art = vec![group];
        }
        if left_out {
            // Its members' ids too, which XML ids can name.
            for n in &art {
                n.walk(&mut |c| {
                    self.legacy_left_out.insert(c.id);
                });
            }
        }
        // Which of its objects leave the document is known once the outermost such text ends.
        if !self.frames.iter().any(is_legacy_text) {
            for (uid, id) in std::mem::take(&mut self.legacy_xml_ids) {
                if !self.legacy_left_out.contains(&id) {
                    super::remember_xml_id(&mut self.xml_ids, &mut self.xml_id_bytes, uid, id);
                }
            }
        }
        for n in &mut art {
            // The state around the object is not the one its art was read with.
            self.own_states.insert(n.id, n.visible);
            n.visible &= !self.gs.hidden;
            n.locked |= self.gs.locked;
        }
        let around = self.legacy_texts();
        // What follows is looked for by these ids ([`Self::transparency`], [`Self::art_dictionary`]).
        self.legacy_clip = match art.as_slice() {
            // One with a transparency of its own keeps it, unless it is type that is a whole compound path: another compound
            // path takes the one written after it too. A path's knockout group setting draws nothing.
            [n] if !clips.is_empty() && matches!(n.kind, NodeKind::Path { .. } | NodeKind::Text(_)) => {
                let look = (n.opacity, n.blend, n.knockout_shape);
                let inherited = self.carried_looks.get(&n.id).is_some_and(|set_in| *set_in <= around);
                let takes_it = inherited || look == (1.0, BlendMode::Normal, false) || self.type_compounds.contains(&n.id);
                takes_it.then_some(n.id)
            }
            _ => None,
        };
        self.legacy_apart = art.last().filter(|_| art.len() > 1).map(|n| (n.id, art.iter().any(|n| shows(n, &self.hidden_ids))));
        let Some(parent) = self.frames.last_mut() else { return Err("it has art outside its layers".into()) };
        // One left out right before takes no place of its own, so looking past those left out
        // ([`last_kept`]) stays a short step.
        if left_out && parent.children.last().is_some_and(|n| self.legacy_left_out.contains(&n.id)) {
            parent.children.pop();
        }
        // A group that just ended before one left out can still be a plug-in group's drawn art.
        if !left_out {
            self.look_ended = art.last().filter(|_| art.len() == 1).map(|n| n.id);
            if wraps && !hidden && !self.gs.hidden {
                parent.wraps.note(parent.children.len());
                // Which of several objects wraps isn't known.
                if art.len() > 1 {
                    parent.wraps.unplace(parent.children.len());
                }
            }
        }
        let at = parent.children.len();
        self.group_ended = clips.is_empty() && matches!(art.as_slice(), [n] if matches!(n.kind, NodeKind::Group { .. }));
        parent.clips.extend(clips.into_iter().map(|c| at + c));
        let after = art.len() == 1;
        parent.children.append(&mut art);
        self.set_after_object(after);
        self.mesh_ended = false;
        self.layer_state = None;
        (self.mesh_undo, self.container_undo) = (None, None);
        Ok(())
    }

    /// An enabled opacity mask written after such text: when the text's art stayed as several
    /// objects, none of them is the mask's, so it is left out with a note → whether it was. In art
    /// that is used only when it is whole, it is unread, as other art left out there.
    pub(super) fn legacy_mask_left_out(&mut self) -> bool {
        let last = self.frames.last().and_then(|f| f.children.last()).map(|n| n.id);
        let Some((_, shown)) = self.legacy_apart.filter(|(id, _)| last == Some(*id)) else { return false };
        let hidden = !shown;
        self.skipped += 1;
        if self.definition_art_left_out(LEGACY_MASK_KIND, hidden) {
            return true;
        }
        if hidden || !self.containers_show() {
            self.hidden_unread.insert(LEGACY_MASK_KIND.into());
        } else {
            self.warn(LEGACY_MASK_LEFT_OUT);
        }
        true
    }

    /// Close the frame and remove objects left out. Until here, trailing state is theirs.
    pub(super) fn pop_frame(&mut self) -> Option<Frame> {
        let mut f = self.frames.pop()?;
        if self.legacy_left_out.is_empty() && self.unread_mask_owners.is_empty() {
            return Some(f);
        }
        let mut gone = Vec::new();
        let mut index = 0;
        f.children.retain(|n| {
            let unread_mask = self.discard_unread_mask_owner(n);
            f.mask_owner_left_out |= unread_mask;
            let keep = !self.legacy_left_out.contains(&n.id) && !unread_mask;
            if !keep {
                gone.push(index);
            }
            index += 1;
            keep
        });
        for clip in &mut f.clips {
            let at = *clip;
            *clip = at - gone.partition_point(|i| *i < at);
        }
        Some(f)
    }

    /// Drop an owner marked for removal and clear the hidden ids for its art.
    pub(super) fn discard_unread_mask_owner(&mut self, owner: &Node) -> bool {
        if self.unread_mask_owners.remove(&owner.id).is_none() {
            return false;
        }
        vectorcraft_doc::swatches::walk_with_masks(owner, &mut |n| {
            self.hidden_ids.remove(&n.id);
        });
        true
    }

    /// A clipping text paints nothing, so its own transparency stays. Keep the other state of
    /// the object that the group stood for, with its name separate from the slot's story.
    pub(super) fn legacy_clipping_slot(&mut self, group: &Node, mut slot: Node) -> Node {
        if let Some(own) = self.own_states.get(&group.id).copied() {
            self.own_states.insert(slot.id, own && slot.visible);
        }
        slot.visible &= group.visible;
        slot.locked |= group.locked;
        if self.hidden_ids.remove(&group.id) {
            self.hidden_ids.insert(slot.id);
        }
        if let Some(name) = &group.name {
            self.slot_names.insert(slot.id, name.clone());
        }
        if let Some(mask) = &group.extras().mask {
            slot.extras_mut().mask = Some(mask.clone());
        }
        if let Some(wrap) = group.extras().wrap {
            slot.extras_mut().wrap = Some(wrap);
        }
        self.legacy_slot_ids.insert(group.id, slot.id);
        // The group's unread mark, if any, is last in reading order.
        self.unread.move_last(group.id, slot.id);
        slot
    }

    /// What isn't read in `children` is their group's, `group`, as it is in a group of the file: the
    /// marks of unread objects are kept in reading order, those of `children` last.
    fn mark_whole(&mut self, children: &[Node], group: NodeId) {
        if self.unread.is_empty() {
            return;
        }
        let ids: HashSet<NodeId> = children.iter().map(|n| n.id).collect();
        let mut kinds: Vec<String> = Vec::new();
        while let Some(unread) = self.unread.pop_of(&ids) {
            for kind in unread {
                if !kinds.contains(&kind) {
                    kinds.push(kind);
                }
            }
        }
        if !kinds.is_empty() {
            self.unread.push(group, kinds);
        }
    }

    /// Note such text with no art to show for it. In art that is used only when it is whole (a
    /// symbol's, a pattern's, an opacity mask's) it is unread; elsewhere the other art stays.
    fn legacy_text_left_out(&mut self, hidden: bool) {
        self.skip();
        self.miss_object(hidden);
        if self.definition_art_left_out(LEGACY_TEXT_KIND, hidden) {
            return;
        }
        if hidden || self.gs.hidden || !self.containers_show() {
            self.hidden_unread.insert(LEGACY_TEXT_KIND.into());
        } else {
            self.warn(LEGACY_TEXT_LEFT_OUT);
        }
    }

    /// Do the layers and the groups the art being read is in show ([`Self::shown`])? Art in a hidden
    /// group can set itself to show, and stays hidden with the group.
    pub(super) fn containers_show(&self) -> bool {
        let group = |f: &Frame| matches!(f.kind, Kind::Group | Kind::Wrap | Kind::Compound | Kind::Clip);
        self.shown() && !self.frames.iter().any(|f| group(f) && f.gs.hidden)
    }

    /// Does the page draw what the layers and groups being read hold? They show ([`Self::containers_show`]), and it draws no
    /// template layer, and no layer that doesn't print but one in a group.
    pub(super) fn containers_on_page(&self) -> bool {
        let mut non_printing = false;
        self.containers_show()
            && self.frames.iter().all(|f| match &f.kind {
                Kind::Layer(a) => !a.template && (a.printable || non_printing),
                Kind::Group | Kind::Wrap | Kind::Clip => {
                    non_printing = true;
                    true
                }
                _ => true,
            })
    }

    /// The index of the frame of the object being read that is directly in the innermost layer; art
    /// that stands for such text is where the text is.
    pub(super) fn top_object(&self) -> Option<usize> {
        let layer = self.frames.iter().rposition(|f| matches!(f.kind, Kind::Layer(_)))?;
        self.frames.iter().enumerate().skip(layer + 1).find(|(_, f)| !is_legacy_text(f)).map(|(i, _)| i)
    }

    /// Where what the object of [`Self::top_object`] holds starts in the data.
    pub(super) fn top_start(&self) -> Option<usize> {
        self.top_object().and_then(|top| self.frames.get(top)).map(|f| f.start)
    }
}

/// Make the XML ids in `xml_ids` that name a group [`Reader::legacy_clipping_slot`] replaced name its
/// text object: `slots` gives each group's.
pub(super) fn name_legacy_slots(xml_ids: &mut HashMap<String, Option<NodeId>>, slots: &HashMap<NodeId, NodeId>) {
    if slots.is_empty() {
        return;
    }
    for id in xml_ids.values_mut().flatten() {
        if let Some(slot) = slots.get(id) {
            *id = *slot;
        }
    }
}

/// Is `n` art: anything but a group holding none? A text object's slot is an empty group.
pub(super) fn holds_art(n: &Node) -> bool {
    !matches!(n.kind, NodeKind::Group { .. }) || slot_of(n.name.as_deref()).is_some() || n.children().into_iter().flatten().any(|c| holds_art(c))
}

/// Does `n` show, or anything in it: something that [`draws`], or a text object, whose slot is an
/// empty group? What is on `%_` lines (`hidden`) doesn't.
fn shows(n: &Node, hidden: &HashSet<NodeId>) -> bool {
    n.visible
        && !hidden.contains(&n.id)
        && match &n.kind {
            NodeKind::Group { children, .. } => slot_of(n.name.as_deref()).is_some() || children.iter().any(|c| shows(c, hidden)),
            _ => draws(n, hidden),
        }
}

/// Does `n` have transparency, an explicit knockout setting or an opacity mask that the state
/// written after the dictionary would replace?
fn has_own_state(n: &Node) -> bool {
    n.opacity < 1.0 || n.blend != BlendMode::Normal || n.isolate || n.knockout != Knockout::Neutral || n.knockout_shape || n.extras().mask.is_some()
}
