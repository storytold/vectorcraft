//! Multi-layer masks in the legacy format (version 7 specification §10): `Mb`, the mask's path
//! painted with `W`, `Md`, the masked objects (in that layer and, past its `LB`, in the layers
//! after it), `MB`. The objects of each layer the mask covers become one clipping group in that
//! layer, its clipping path a copy of the mask's.

use super::containers::TypePaint;
use super::document::holds_wrap_object;
use super::types::{Frame, GState, Kind};
use super::{Arc, Node, NodeId, NodeKind, Reader};
use crate::import::ai::brush::{held, held_extras};
use std::collections::HashSet;
use vectorcraft_color::Paint;
use vectorcraft_doc::Appearance;

/// The note for a file with a multi-layer mask.
pub(crate) const PER_LAYER: &str = "a mask that covers several layers comes in as a clipping group in each layer it covers";

/// A multi-layer mask being read.
#[derive(Debug)]
pub(super) struct MultiMask {
    /// Has `Md` defined the mask?
    defined: bool,
    /// The mask's clipping path, once `Md` has defined it. None stays for type that doesn't clip
    /// ([`Self::unclipped`]): the objects are then not masked.
    mask: Option<Node>,
    /// An id taken when type that doesn't clip was read as the mask ([`Reader::note_unclipped_multi_mask`]): when no
    /// clipping path at `Md` has a later one, that type is the mask.
    unclipped: Option<NodeId>,
    /// Was such type read in a group that clipping type goes out of only when it is alone there
    /// ([`Reader::take_out_clips`]), or in a group or wraparound text that it stays in? It is the mask when there is no
    /// clipping path at `Md`.
    unclipped_in_group: bool,
    /// Does the mask hold linked type ([`Reader::linked_stories`]), each copy of which has a thread of its own?
    linked: bool,
    /// What each copy of the mask adds to the objects read ([`copy_weight`]).
    weight: usize,
    /// The strokes of a mask that is type, alone or with paths, which each layer has a copy of over its masked objects.
    strokes: Vec<Node>,
    /// How many frames were open when the masked objects started in the frame they go in; 0
    /// outside the layers, until a layer starts.
    depth: usize,
    /// Where the masked objects start among that frame's children.
    start: usize,
    /// Where the clipping paths among them start in that frame's `clips`.
    clips: usize,
}

/// How many stops the gradient `paint` has; 0 for other paints.
fn gradient_stops(paint: &Paint) -> usize {
    if let Paint::Gradient(g) = paint { g.gradient.stops.len() } else { 0 }
}

/// How many gradient stops the fills and strokes of `a` have.
fn painted_stops(a: &Appearance) -> usize {
    a.items.iter().map(|i| gradient_stops(i.paint())).sum()
}

/// What the fill of clipping path `n`, made a path of its own, adds to the objects read ([`Reader::fill_apart`]): what a copy
/// of `n` holds ([`copy_weight`]), without the gradient stops in the fills and strokes of `n` and its subpaths. Those don't
/// count where `n` itself is read either, and the writer of the editing data counts a clipping path's fill without them.
/// The stops in the art of its opacity mask count. The object tags of `n` itself don't, for the fill doesn't take them; those
/// of its subpaths, which the fill's subpaths keep, do. `beside`: as in [`copy_weight`].
pub(super) fn fill_weight(n: &Node, beside: &dyn Fn(NodeId) -> usize) -> usize {
    let mut own = held_extras(n);
    n.walk(&mut |p| own = own.saturating_add(painted_stops(&p.appearance)));
    copy_weight(n, 1, beside).saturating_sub(own)
}

/// What a copy of `art` holds: its objects and those of their opacity masks, what each holds of its own ([`held`]: the points
/// of paths and of type's frames and paths, a gradient mesh's points and so on), and, beside the bytes of type's text that
/// [`held`] counts, its characters, paragraph styles and tab stops. The stops of gradients in fills and strokes, type's and
/// its frames' included, count too: a copy unlinks its paints from their swatches ([`Reader::reid`]), which copies them. The
/// story of linked type is laid out again through its `areas` frames in every copy: its characters count once for each. So
/// does the opacity mask that its frames share, whose art is read once. For each object, what `beside` says the reader keeps
/// beside it and copies with it counts too.
pub(super) fn copy_weight(art: &Node, areas: usize, beside: &dyn Fn(NodeId) -> usize) -> usize {
    let mut weight = 0usize;
    let mut masks: std::collections::HashMap<*const Node, usize> = Default::default();
    art.walk(&mut |n| {
        let story = match &n.kind {
            NodeKind::Text(t) => {
                let characters: usize = t.runs.iter().map(|r| r.text.chars().count()).sum();
                let paints = t.runs.iter().flat_map(|r| [&r.style.fill, &r.style.stroke]).map(gradient_stops).sum::<usize>();
                let paints = paints.saturating_add(t.type_path_paint.as_deref().map_or(0, painted_stops));
                let start = paints.saturating_add(characters.saturating_mul(areas));
                t.paras.iter().chain([&t.para]).fold(start, |sum, p| sum.saturating_add(1 + p.tabs.len()))
            }
            _ => 0,
        }
        .saturating_add(painted_stops(&n.appearance));
        let masked = n.extras().mask.as_ref().map_or(0, |m| *masks.entry(Arc::as_ptr(&m.art)).or_insert_with(|| copy_weight(&m.art, 1, beside)));
        weight = [1, held(n), story, beside(n.id), masked].into_iter().fold(weight, usize::saturating_add);
    });
    weight
}

/// What a copy of `art` holds ([`copy_weight`]), with the look that `looks` has for each object in it, which can come in in
/// the object's place ([`Reader::masked_looks`]).
pub(super) fn weight_with_looks(art: &Node, looks: &std::collections::BTreeMap<NodeId, Node>) -> usize {
    copy_weight(art, 1, &|id| looks.get(&id).map_or(0, |look| copy_weight(look, 1, &|_| 0)))
}

/// Where what is read next goes in `f`: its place among the children, and that of the first clipping path from there on
/// among the frame's `clips`.
fn masked_from(f: &Frame) -> (usize, usize) {
    let start = f.children.len();
    (start, f.clips.len() - f.clips.iter().rev().take_while(|i| **i >= start).count())
}

/// Can `f`, right in the frame of a multi-layer mask, hold type that is the mask? Wraparound text and a compound path can.
fn holds_mask(f: &Frame) -> bool {
    matches!(f.kind, Kind::Compound | Kind::Wrap)
}

impl Reader<'_> {
    /// Count what a dictionary puts on every frame of the linked type just read ([`Reader::each_linked_frame`]) toward the
    /// objects read: `weight` for each frame after the first. The frames share an opacity mask's art, but whatever walks
    /// the document reads it for each of them, and moving it or giving it new ids makes a copy for each, so it weighs what
    /// a copy holds ([`Self::copy_weight`]), the looks kept for its objects and its type included. An error past the limit of
    /// objects.
    pub(super) fn count_linked_frames(&mut self, weight: impl FnOnce(&Self) -> usize) -> Result<(), String> {
        let others = self.other_linked_frames().len();
        if others == 0 {
            return Ok(());
        }
        let weight = weight(self);
        self.count_copies(weight.saturating_mul(others))
    }

    /// Count copies that hold `weight` ([`copy_weight`]) toward the objects read. An error past the limit of objects, where
    /// the count stays just past it: a definition's reader hands its count on, and the next object's 1 can't overflow it.
    pub(super) fn count_copies(&mut self, weight: usize) -> Result<(), String> {
        self.nodes = self.nodes.saturating_add(weight).min(self.node_room.most.saturating_add(1));
        self.node_room.check(self.nodes)
    }

    /// A multi-layer mask's operator `w`: `Mb` (or `Mv`) starts the mask, `Md` (or `ME`) defines
    /// it, `MB` ends it, and `Mi` changes nothing here.
    pub(super) fn multi_mask_op(&mut self, w: &str) -> Result<(), String> {
        match w {
            "Mb" | "Mv" => self.begin_multi_mask(),
            "Md" | "ME" => self.define_multi_mask(),
            "MB" => self.end_multi_mask(),
            _ => Ok(()),
        }
    }

    /// `LB`: the layer ends, and a multi-layer mask goes on in the frame around it.
    pub(super) fn end_layer_in_mask(&mut self) -> Result<(), String> {
        // Before the mask's clipping group takes the layer's last object.
        self.last_object_before_layer_state();
        self.multi_mask_layer_ends()?;
        self.end_layer()?;
        self.multi_mask_go_on();
        Ok(())
    }

    /// Is what is read the art of a multi-layer mask, between its `Mb` and `Md`?
    pub(super) fn defines_multi_mask(&self) -> bool {
        self.multi_mask.as_ref().is_some_and(|m| m.mask.is_none())
    }

    /// `Mb`: a multi-layer mask starts.
    fn begin_multi_mask(&mut self) -> Result<(), String> {
        if self.multi_mask.is_some() {
            return Err("a multi-layer mask's operators are out of order".into());
        }
        self.end_path_quietly();
        let (start, clips) = self.frames.last().map_or((0, 0), masked_from);
        let depth = self.frames.len();
        self.multi_mask = Some(MultiMask {
            defined: false,
            mask: None,
            unclipped: None,
            unclipped_in_group: false,
            linked: false,
            weight: 0,
            strokes: Vec::new(),
            depth,
            start,
            clips,
        });
        Ok(())
    }

    /// Between `Mb` and `Md`, the frame that the multi-layer mask is in and those open in it. None in an opacity mask's art
    /// there, which holds no part of the mask.
    fn frames_in_multi_mask(&self) -> Option<(&Frame, &[Frame])> {
        let m = self.multi_mask.as_ref().filter(|m| !m.defined)?;
        let (own, inner) = self.frames.get(m.depth.checked_sub(1)?..)?.split_first()?;
        (!inner.iter().any(|f| matches!(f.kind, Kind::Mask))).then_some((own, inner))
    }

    /// Type used as a mask that doesn't clip was read, before its objects are added, or a compound path with such type ended.
    /// Between `Mb` and `Md`, in the mask's own frame, or in wraparound text or a compound path there, it is the multi-layer
    /// mask unless a clipping path follows. Type stays inside hidden wraparound text, and area type (`area`) inside text
    /// after wrap objects ([`Reader::end_wraparound`]). There, or in another group in that text or compound path, it is the
    /// mask only when there is no clipping path.
    pub(super) fn note_unclipped_multi_mask(&mut self, area: bool) {
        let in_clip = self.in_clipping_group();
        let Some((own, inner)) = self.frames_in_multi_mask() else { return };
        let (mut around, mut stays) = (own, false);
        for f in inner {
            stays |= matches!(f.kind, Kind::Wrap) && (f.gs.hidden || (area && around.wraps.any()));
            around = f;
        }
        let is_mask = !stays && inner.iter().all(holds_mask);
        let goes_out = in_clip && !stays && inner.iter().all(|f| matches!(f.kind, Kind::Group | Kind::Wrap));
        let in_group = goes_out || inner.first().is_some_and(holds_mask);
        let id = is_mask.then(|| self.doc.alloc_id());
        let Some(m) = self.multi_mask.as_mut() else { return };
        if id.is_some() {
            m.unclipped = id;
        } else {
            m.unclipped_in_group |= in_group;
        }
    }

    /// Wraparound text ended that type used as a mask stays in ([`Reader::end_wraparound`]). Between `Mb` and `Md`, that type
    /// is the multi-layer mask only when there is no clipping path, as for [`Self::note_unclipped_multi_mask`].
    pub(super) fn note_mask_left_in_wraparound(&mut self) {
        let in_mask = self.frames_in_multi_mask().is_some_and(|(_, inner)| inner.first().is_none_or(holds_mask));
        if let Some(m) = self.multi_mask.as_mut() {
            m.unclipped_in_group |= in_mask;
        }
    }

    /// Wraparound text with the objects `kids` ended: the type masks among those at `out` go out of it, and copies of the
    /// paths with later ids ([`Reader::end_wraparound`]). Type noted as the multi-layer mask after all of them
    /// ([`Self::note_unclipped_multi_mask`]) stays after the copies.
    pub(super) fn keep_unclipped_after<'k>(&mut self, kids: &[Node], mut out: impl Iterator<Item = &'k usize>) {
        let Some(m) = self.multi_mask.as_mut() else { return };
        let Some(id) = m.unclipped else { return };
        if !out.any(|i| kids.get(*i).is_some_and(|n| n.id > id)) {
            m.unclipped = Some(self.doc.alloc_id());
        }
    }

    /// `Md`: the clipping path painted last since `Mb`, in the same group or layer, is the mask. Type that doesn't clip
    /// painted after it is a mask that masks nothing.
    fn define_multi_mask(&mut self) -> Result<(), String> {
        let depth = self.frames.len();
        let Some(m) = self.multi_mask.as_mut() else { return Err("a multi-layer mask's operators are out of order".into()) };
        if m.defined || depth == 0 {
            return Err("a multi-layer mask's operators are out of order".into());
        }
        if m.depth != depth {
            return Err("a group crosses a multi-layer mask".into());
        }
        let clips = self.frames.last().map_or(&[][..], |f| f.clips.get(m.clips..).unwrap_or_default());
        let follows = |id: NodeId| self.frames.last().is_some_and(|f| clips.iter().any(|i| f.children.get(*i).is_some_and(|n| n.id > id)));
        if m.unclipped.map_or(m.unclipped_in_group && clips.is_empty(), |id| !follows(id)) {
            m.defined = true;
            self.set_after_object(false);
            return Ok(());
        }
        let (start, clips_start) = (m.start, m.clips);
        self.take_mask_wraparound_looks(start, clips_start)?;
        let Some(f) = self.frames.last_mut() else { return Err("a multi-layer mask's operators are out of order".into()) };
        // The clipping paths since `Mb`. Those before it aren't read again for each mask.
        let mut clips: Vec<usize> = f.clips.drain(clips_start.min(f.clips.len())..).collect();
        let Some(at) = clips.iter().copied().filter(|i| *i >= start && *i < f.children.len()).max() else {
            return Err("a multi-layer mask needs one clipping path".into());
        };
        // Type in linked areas is one mask: its frames, one after another, go into it together.
        let thread = f.children.get(at).and_then(|n| self.linked_clips.get(&n.id)).copied();
        let same = |n: &Node| thread.is_some() && self.linked_clips.get(&n.id).copied() == thread;
        let before = f.children.get(start..at).map_or(0, |c| c.iter().rev().take_while(|n| same(n)).count());
        let mut frames: Vec<Node> = f.children.drain(at - before..=at).collect();
        f.wraps.remove(at - before, at);
        let taken = frames.len();
        clips.retain(|i| !(at - before..=at).contains(i));
        for i in &mut clips {
            if *i > at {
                *i -= taken;
            }
        }
        let at = at - before;
        let mut mask = match (frames.pop(), frames.is_empty()) {
            (Some(n), true) => n,
            (Some(n), false) => {
                frames.push(n);
                self.linked_type_group(frames)
            }
            (None, _) => return Err("a multi-layer mask needs one clipping path".into()),
        };
        // The document holds only copies of the mask, each with threads of its own. The mask's are among the last ones read.
        let stories = self.linked_stories(&mask, None);
        self.take_threads(&stories);
        // The mask's fill paints once, where its path is, under the objects masked after it: it stays a path of its own
        // among them, and the copies of the mask in each layer it covers have no fill. So do the fills of a mask that is
        // type, alone or with paths, which paints nothing itself. The frames of its area type are under all the masked
        // objects, which start after them.
        let paint = self.mask_type_paint(&mut mask)?;
        let mut fills: Vec<Node> = self.fill_apart(&mut mask)?.into_iter().collect();
        fills.extend(paint.under);
        let behind = paint.behind.len();
        let Some(f) = self.frames.last_mut() else { return Err("a multi-layer mask's operators are out of order".into()) };
        for i in &mut clips {
            *i += if *i >= at { behind + fills.len() } else { behind };
        }
        f.wraps.insert(at, fills.len());
        f.wraps.insert(start, behind);
        f.children.splice(at..at, fills);
        f.children.splice(start..start, paint.behind);
        f.clips.append(&mut clips);
        // The document holds only copies of the strokes too.
        let stroked: Vec<Vec<NodeId>> = paint.over.iter().flat_map(|n| self.linked_stories(n, None)).collect();
        self.take_threads(&stroked);
        let weight = paint.over.iter().fold(self.mask_weight(&mask), |sum, n| sum.saturating_add(self.mask_weight(n)));
        if let Some(m) = self.multi_mask.as_mut() {
            m.linked = !stories.is_empty();
            m.start = start + behind;
            m.weight = weight;
            m.strokes = paint.over;
            m.mask = Some(mask);
            m.defined = true;
        }
        self.set_after_object(false);
        Ok(())
    }

    /// Take the threads of `stories`, which are among the last ones read, out of the document.
    fn take_threads(&mut self, stories: &[Vec<NodeId>]) {
        let mut firsts: HashSet<NodeId> = stories.iter().filter_map(|story| story.first().copied()).collect();
        let mut later = vec![];
        while !firsts.is_empty()
            && let Some(thread) = self.doc.text_threads.pop()
        {
            if !thread.first().is_some_and(|first| firsts.remove(first)) {
                later.push(thread);
            }
        }
        self.doc.text_threads.extend(later.into_iter().rev());
    }

    /// Thread the frames of each of `stories`, linked text objects in a copy of a multi-layer mask or of its strokes.
    fn thread_stories(&mut self, stories: Vec<Vec<NodeId>>) {
        for story in stories {
            if let [first, ..] = story.as_slice() {
                self.linked_clips.extend(story.iter().map(|id| (*id, *first)));
            }
            self.doc.text_threads.push(story);
        }
    }

    /// The frames of each linked text object in `mask`, a clipping path or the strokes of one, in the order its story flows
    /// through them, by the place of its group ([`Self::linked_type_group`]). For a `copy` of `mask`, that copy's frames.
    fn linked_stories(&self, mask: &Node, copy: Option<&Node>) -> Vec<Vec<NodeId>> {
        if self.linked_clips.is_empty() {
            return vec![];
        }
        let mut read = vec![];
        mask.walk(&mut |n| read.push(self.linked_clips.get(&n.id).copied()));
        let mut firsts = read.into_iter();
        let mut stories: Vec<(NodeId, Vec<NodeId>)> = vec![];
        copy.unwrap_or(mask).walk(&mut |n| {
            let Some(first) = firsts.next().flatten() else { return };
            match stories.last_mut() {
                Some((of, frames)) if *of == first => frames.push(n.id),
                _ => stories.push((first, vec![n.id])),
            }
        });
        // A group holds its first frame last.
        stories.iter_mut().for_each(|(_, frames)| frames.reverse());
        stories.into_iter().map(|(_, frames)| frames).collect()
    }

    /// What a copy of the multi-layer mask `mask` holds ([`copy_weight`]), the characters of each linked story in it once for
    /// each of the story's own frames.
    fn mask_weight(&self, mask: &Node) -> usize {
        let mut weight = self.copy_weight(mask, 1);
        mask.walk(&mut |n| {
            if self.linked_type_in(n).is_some() {
                let areas = n.children().map_or(1, Vec::len);
                let more = self.copy_weight(n, areas).saturating_sub(self.copy_weight(n, 1));
                weight = weight.saturating_add(more);
            }
        });
        weight
    }

    /// What the multi-layer mask `mask` paints where it is type, alone or with paths, as objects apart from it. Nothing for
    /// any other mask. An error past the limit of objects.
    fn mask_type_paint(&mut self, mask: &mut Node) -> Result<TypePaint, String> {
        let mut paint = self.type_paint_of(mask)?;
        if matches!(mask.kind, NodeKind::Text(_)) || self.linked_type_in(mask).is_some() {
            let gs = GState { hidden: !mask.visible, locked: mask.locked, lock_origin: self.lock_origins.origin(mask.id), ..self.gs.clone() };
            let hidden = self.hidden_ids.contains(&mask.id);
            let own = self.own_states.get(&mask.id).copied();
            self.take_type_paint(Some(mask), None, &mut paint, &gs, hidden)?;
            if let Some(own) = own {
                self.own_states.extend(paint.behind.iter().chain(&paint.under).chain(&paint.over).map(|n| (n.id, own)));
            }
        }
        Ok(paint)
    }

    /// `MB`: the masked objects end.
    fn end_multi_mask(&mut self) -> Result<(), String> {
        if !self.multi_mask.as_ref().is_some_and(|m| m.defined) {
            return Err("a multi-layer mask's operators are out of order".into());
        }
        self.wrap_masked()?;
        self.multi_mask = None;
        Ok(())
    }

    /// Did the multi-layer mask start outside the opacity mask whose art is being read? The layers in
    /// that art are then none of those it covers.
    fn multi_mask_around_opacity_mask(&self) -> bool {
        let opacity_mask = self.frames.iter().rposition(|f| matches!(f.kind, Kind::Mask));
        matches!((&self.multi_mask, opacity_mask), (Some(m), Some(at)) if m.depth <= at)
    }

    /// `%AI5_BeginLayer` in a multi-layer mask, before the layer opens: the objects masked so far
    /// in the frame around it are grouped, and the mask goes on in the new layer.
    pub(super) fn multi_mask_layer_starts(&mut self) -> Result<(), String> {
        if self.multi_mask_around_opacity_mask() {
            return Ok(());
        }
        let Some(m) = self.multi_mask.as_ref() else { return Ok(()) };
        if m.depth != 0 {
            if !m.defined {
                return Err("a multi-layer mask's operators are out of order".into());
            }
            self.wrap_masked()?;
        }
        Ok(())
    }

    /// A layer opened or closed in a multi-layer mask: the masked objects go on in the frame now
    /// innermost.
    pub(super) fn multi_mask_go_on(&mut self) {
        if self.multi_mask_around_opacity_mask() {
            return;
        }
        let depth = self.frames.len();
        let (start, clips) = self.frames.last().map_or((0, 0), masked_from);
        if let Some(m) = self.multi_mask.as_mut() {
            (m.depth, m.start, m.clips) = (depth, start, clips);
        }
    }

    /// `LB` in a multi-layer mask, before the layer closes: its masked objects are grouped.
    fn multi_mask_layer_ends(&mut self) -> Result<(), String> {
        if self.multi_mask_around_opacity_mask() {
            return Ok(());
        }
        let Some(m) = self.multi_mask.as_ref() else { return Ok(()) };
        if !m.defined {
            return Err("a multi-layer mask's operators are out of order".into());
        }
        if !matches!(self.frames.last(), Some(Frame { kind: Kind::Layer(_), .. })) {
            return Err("a group crosses a multi-layer mask".into());
        }
        self.wrap_masked()
    }

    /// A group, compound path or clipping group closing: it must have opened inside the mask.
    pub(super) fn multi_mask_container_ends(&self) -> Result<(), String> {
        match &self.multi_mask {
            Some(m) if m.depth == self.frames.len() => Err("a group crosses a multi-layer mask".into()),
            _ => Ok(()),
        }
    }

    /// Apply wraparound looks to type and groups that the mask can move. Earlier pairs get their looks when the frame ends.
    fn take_mask_wraparound_looks(&mut self, start: usize, clips_start: usize) -> Result<(), String> {
        if self.wrapped_masks.is_empty() {
            return Ok(());
        }
        let Some(f) = self.frames.last_mut() else { return Ok(()) };
        if start >= f.children.len() {
            return Ok(());
        }
        let clips_start = clips_start.min(f.clips.len());
        let mut children = f.children.split_off(start);
        let ids: Vec<_> = children.iter().map(|n| n.id).collect();
        let mut clips: Vec<_> = f.clips[clips_start..].iter().filter_map(|i| i.checked_sub(start)).collect();
        let result = self.take_wraparound_looks(&mut children, &mut clips);
        if let Some(f) = self.frames.last_mut() {
            let mut kept = 0;
            let mut removed = Vec::new();
            for (i, id) in ids.into_iter().enumerate() {
                if children.get(kept).is_some_and(|n| n.id == id) {
                    kept += 1;
                } else {
                    removed.push(start + i);
                }
            }
            if kept == children.len() {
                f.wraps.remove_many(&removed);
            } else {
                f.wraps.unplace(start);
            }
            f.children.append(&mut children);
            for (index, local) in f.clips[clips_start..].iter_mut().filter(|i| **i >= start).zip(clips) {
                *index = start + local;
            }
        }
        result
    }

    /// The masked objects in the innermost frame become a clipping group, a copy of the mask first. They stay as they are
    /// when the mask is type that doesn't clip.
    fn wrap_masked(&mut self) -> Result<(), String> {
        let Some(m) = self.multi_mask.as_ref() else { return Ok(()) };
        if m.depth == 0 {
            return Ok(());
        }
        if m.depth != self.frames.len() {
            return Err("a group crosses a multi-layer mask".into());
        }
        if !m.defined {
            return Err("a multi-layer mask's operators are out of order".into());
        }
        let (start, clips_start, weight, linked) = (m.start, m.clips, m.weight, m.linked);
        let masks = m.mask.is_some();
        if self.frames.last().is_none_or(|f| start >= f.children.len()) {
            return Ok(());
        }
        if !masks {
            self.set_after_object(false);
            return Ok(());
        }
        self.take_mask_wraparound_looks(start, clips_start)?;
        let Some(f) = self.frames.last_mut() else { return Ok(()) };
        f.wraps.unplace(start);
        // A clipping path painted among the masked objects clips the whole layer or group, as
        // outside a mask: it stays in the frame, outside the masked objects' group.
        let (kept, painted): (Vec<usize>, Vec<usize>) = f.clips.drain(clips_start.min(f.clips.len())..).partition(|i| *i < start);
        f.clips.extend(kept);
        let painted: std::collections::HashSet<usize> = painted.into_iter().map(|i| i - start).collect();
        let (clips, kids): (Vec<_>, Vec<_>) = f.children.split_off(start).into_iter().enumerate().partition(|(i, _)| painted.contains(i));
        let clips: Vec<Node> = clips.into_iter().map(|(_, k)| k).collect();
        // Objects left out do not become part of the clipping group.
        let mut mask_owner_left_out = false;
        let kids: Vec<Node> = kids
            .into_iter()
            .map(|(_, k)| k)
            .filter(|k| {
                let unread_mask = self.discard_unread_mask_owner(k);
                mask_owner_left_out |= unread_mask;
                !unread_mask && !self.legacy_left_out.contains(&k.id)
            })
            .collect();
        if !kids.is_empty() {
            self.count_copies(weight.saturating_add(1))?;
            // The copy is made once its weight is known to fit.
            let Some(read) = self.multi_mask.as_ref().and_then(|m| m.mask.clone()) else {
                return Err("a multi-layer mask's operators are out of order".into());
            };
            let mut mask = self.mask_copy(read.clone());
            // While the copy has the objects of `read`, one for one: a look can take an object's place in it.
            let stories = if linked { self.linked_stories(&read, Some(&mask)) } else { vec![] };
            // In a group of its own with the masked objects.
            self.copy_slots(&read, &mut mask, false, self.nesting() + 2);
            self.thread_stories(stories);
            // Area type below the mask's copy flows around it.
            let wraps = holds_wrap_object(&mask);
            let children = std::iter::once(mask).chain(kids).map(Arc::new).collect();
            let group = self.joined(NodeKind::Group { children, clip: true });
            let strokes = self.multi_mask.as_ref().map(|m| m.strokes.clone()).unwrap_or_default();
            let mut copies: Vec<Node> = strokes.iter().map(|n| self.mask_copy(n.clone())).collect();
            let stroked = strokes.iter().zip(&copies).flat_map(|(read, copy)| self.linked_stories(read, Some(copy))).collect();
            self.thread_stories(stroked);
            for (read, copy) in strokes.iter().zip(&mut copies) {
                // Beside that group.
                self.copy_slots(read, copy, false, self.nesting() + 1);
            }
            if let Some(f) = self.frames.last_mut() {
                if wraps {
                    f.wraps.note(f.children.len());
                }
                f.children.push(group);
                f.children.extend(copies);
            }
            self.warn(PER_LAYER);
        }
        if let Some(f) = self.frames.last_mut() {
            f.mask_owner_left_out |= mask_owner_left_out;
            for c in clips {
                f.clips.push(f.children.len());
                f.children.push(c);
            }
        }
        self.set_after_object(false);
        Ok(())
    }

    /// `mask` with ids of its own, and the states its objects have of their own
    /// ([`Reader::own_states`], [`Reader::joined_hidden`]) kept for those ids.
    fn mask_copy(&mut self, mut mask: Node) -> Node {
        let mut before = vec![];
        mask.walk(&mut |n| before.push(n.id));
        self.reid(&mut mask);
        let mut before = before.into_iter();
        mask.walk(&mut |n| {
            let Some(id) = before.next() else { return };
            if let Some(own) = self.own_states.get(&id).copied() {
                self.own_states.insert(n.id, own);
            }
            if self.joined_hidden.contains(&id) {
                self.joined_hidden.insert(n.id);
            }
        });
        mask
    }
}

#[cfg(test)]
mod tests {
    use super::super::types::MAX_NODES;
    use super::*;
    use craft_geom::PathData;
    use vectorcraft_color::{Color, Gradient, GradientPaint};
    use vectorcraft_doc::live::{GradientMesh, MeshPoint};
    use vectorcraft_doc::{OpacityMask, TextObject};

    /// [`super::copy_weight`] of art with nothing kept beside it.
    fn copy_weight(art: &Node, areas: usize) -> usize {
        super::copy_weight(art, areas, &|_| 0)
    }

    /// A gradient mesh of six points.
    fn mesh(id: u64) -> Node {
        let point = MeshPoint::new(kurbo::Point::ZERO, Color::BLACK, 1.0, [kurbo::Vec2::ZERO; 4]);
        Node::new(NodeId(id), NodeKind::Mesh(GradientMesh { rows: 1, cols: 2, points: vec![point; 6] }))
    }

    /// Opacity mask art that the objects of a mask share counts for each of them, as art of their own does: each copy of
    /// the mask holds it once for each.
    #[test]
    fn shared_opacity_mask_art_counts_for_each_object() {
        let leaf = |id| Node::path(NodeId(id), PathData::default(), Default::default());
        let group =
            |children: Vec<Node>| Node::new(NodeId(9), NodeKind::Group { children: children.into_iter().map(Arc::new).collect(), clip: false });
        let masked = |id, mask: &OpacityMask| {
            let mut n = leaf(id);
            n.extras_mut().mask = Some(Box::new(mask.clone()));
            n
        };
        let mask = || OpacityMask::new(group(vec![leaf(3), leaf(4)]), true);
        let shared = mask();
        assert_eq!(copy_weight(&group(vec![masked(1, &shared), masked(2, &shared)]), 1), 9);
        assert_eq!(copy_weight(&group(vec![masked(1, &mask()), masked(2, &mask())]), 1), 9);
    }

    /// The names copied with text in opacity-mask art contribute to its copy weight.
    #[test]
    fn names_in_the_text_of_an_opacity_mask_count_toward_its_copy_weight() {
        let mask = |postscript: &str, name: &str| {
            let style = vectorcraft_doc::CharStyle { font_postscript: Some(postscript.into()), ..Default::default() };
            let text = TextObject::point(kurbo::Point::ZERO, "A", style);
            let mut n = Node::new(NodeId(2), NodeKind::Text(Box::new(text)));
            n.name = Some(name.into());
            let mut masked = Node::path(NodeId(1), PathData::default(), Default::default());
            masked.extras_mut().mask = Some(Box::new(OpacityMask::new(n, true)));
            masked
        };
        let plain = copy_weight(&mask("Font", "Text"), 1);
        assert!(copy_weight(&mask(&"FamilyFace".repeat(20), "Text"), 1) > plain);
        assert!(copy_weight(&mask("Font", &"Text in a mask ".repeat(20)), 1) > plain);
    }

    /// A gradient mesh counts with its points, in the art and in its opacity masks' art.
    #[test]
    fn a_gradient_mesh_counts_with_its_points() {
        let plain = copy_weight(&mesh(1), 1);
        assert!(plain > 6, "the mesh and its six points: {plain}");
        let mut masked = mesh(1);
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mesh(2), true)));
        assert_eq!(copy_weight(&masked, 1), 2 * plain);
    }

    /// A gradient of 100 stops.
    fn gradient() -> Paint {
        let mut g = GradientPaint::new(Gradient::default());
        g.gradient.stops = vec![g.gradient.stops[0].clone(); 100];
        Paint::Gradient(Box::new(g))
    }

    /// Each stop of a gradient counts, in a path's fill, a run of type and the paint of type's frame.
    #[test]
    fn gradient_stops_count_where_they_paint() {
        let filled = |paint| Appearance::basic(paint, Paint::None, 1.0);
        let path = |paint| Node::path(NodeId(1), PathData::default(), filled(paint));
        // A path without points counts as the one object it is.
        assert_eq!(copy_weight(&path(Paint::None), 1), 1);
        assert_eq!(copy_weight(&path(gradient()), 1), 101);
        let text = |run: Paint, frame: Paint| {
            let mut t = TextObject::point(kurbo::Point::ZERO, "a", Default::default());
            t.runs[0].style.fill = run;
            t.type_path_paint = Some(Box::new(filled(frame)));
            Node::new(NodeId(1), NodeKind::Text(Box::new(t)))
        };
        let plain = copy_weight(&text(Paint::None, Paint::None), 1);
        assert_eq!(copy_weight(&text(gradient(), Paint::None), 1), plain + 100);
        assert_eq!(copy_weight(&text(Paint::None, gradient()), 1), plain + 100);
    }

    /// The fill of a clipping path read as a path of its own counts with what its opacity mask's art holds, and past the
    /// limit of objects it isn't made.
    #[test]
    fn a_clipping_paths_fill_counts_with_its_opacity_mask() {
        let clip = || {
            let mut n = Node::path(NodeId(1), PathData::default(), Appearance::default_art());
            n.extras_mut().mask = Some(Box::new(OpacityMask::new(mesh(2), true)));
            n
        };
        let mut r = Reader::new(&[]);
        let Ok(Some(fill)) = r.fill_apart(&mut clip()) else { panic!("a fill of its own") };
        assert!(fill.extras().mask.is_some());
        assert!(r.nodes > copy_weight(&mesh(2), 1), "the path beside its mask's mesh: {}", r.nodes);
        let next = r.doc.peek_next_id();
        r.nodes = MAX_NODES + 1 - r.nodes;
        assert_eq!(r.fill_apart(&mut clip()).err(), Some(format!("it has more than {MAX_NODES} objects")));
        assert_eq!(r.doc.peek_next_id(), next, "no copy was made");
    }

    /// A clipping path's fill counts without the gradient stops of its own paint and of its subpaths', and with those in its
    /// opacity mask's art.
    #[test]
    fn a_clipping_paths_fill_counts_without_its_own_gradient_stops() {
        let path = |paint: Paint| Node::path(NodeId(1), PathData::default(), Appearance::basic(paint.clone(), paint, 1.0));
        let counted = |paint: Paint, mask: Paint| {
            let mut n = path(paint.clone());
            n.kind = NodeKind::Compound { children: vec![Arc::new(path(paint))], rule: Default::default() };
            n.extras_mut().mask = Some(Box::new(OpacityMask::new(path(mask), true)));
            let mut r = Reader::new(&[]);
            assert!(matches!(r.fill_apart(&mut n), Ok(Some(_))));
            r.nodes
        };
        let solid = || Paint::solid(Color::BLACK);
        let plain = counted(solid(), solid());
        assert_eq!(counted(gradient(), solid()), plain);
        assert_eq!(counted(solid(), gradient()), plain + 200);
    }

    /// A clipping path's fill counts without the object tags of the clipping path itself, which it doesn't take, and with
    /// those of its subpaths, which its own subpaths keep.
    #[test]
    fn a_clipping_paths_fill_counts_only_the_object_tags_it_keeps() {
        let path = || Node::path(NodeId(1), PathData::default(), Appearance::default_art());
        // 6,400 bytes, which count as 100.
        let tag = |n: &mut Node| n.edit_attrs(|a| a.data.push(("part".into(), "x".repeat(6396))));
        let tags = |n: &Node| n.extras().attrs.as_ref().map_or(0, |a| a.data.len());
        let read = |mut n: Node| {
            let mut r = Reader::new(&[]);
            let Ok(Some(fill)) = r.fill_apart(&mut n) else { panic!("a fill of its own") };
            (r.nodes, tags(&fill), fill.children().map_or(0, |c| c.iter().map(|k| tags(k)).sum::<usize>()))
        };
        let compound = |on_path: bool, on_subpath: bool| {
            let (mut n, mut subpath) = (path(), path());
            if on_subpath {
                tag(&mut subpath);
            }
            n.kind = NodeKind::Compound { children: vec![Arc::new(subpath)], rule: Default::default() };
            if on_path {
                tag(&mut n);
            }
            read(n)
        };
        let mut tagged = path();
        tag(&mut tagged);
        assert_eq!((read(path()), read(tagged)), ((1, 0, 0), (1, 0, 0)));
        assert_eq!(compound(false, false), (2, 0, 0));
        assert_eq!(compound(true, false), (2, 0, 0));
        assert_eq!(compound(true, true), (102, 0, 1));
    }

    /// A mask of linked type that paints nothing has no paint of its own, and drops the drawn looks kept for it and its frames.
    #[test]
    fn a_mask_of_unpainted_linked_type_drops_the_looks_kept_for_it() {
        let mut reader = Reader::new(&[]);
        let leaf = |id| Node::path(NodeId(id), PathData::default(), Default::default());
        let frames = [2, 3].map(|id| Arc::new(leaf(id)));
        let mut mask = Node::new(NodeId(1), NodeKind::Group { children: Vec::from(frames), clip: false });
        reader.linked_clips.extend([2, 3].map(|id| (NodeId(id), NodeId(3))));
        reader.masked_looks.extend([1, 2, 3, 4].map(|id| (NodeId(id), leaf(10 + id))));
        let paint = reader.mask_type_paint(&mut mask).unwrap();
        assert_eq!([paint.behind, paint.under, paint.over].map(|parts| parts.len()), [0; 3]);
        assert_eq!(reader.masked_looks.keys().copied().collect::<Vec<_>>(), [NodeId(4)]);
    }

    /// A count of copies past the limit of objects stays just past it, so that the objects after it are refused too.
    #[test]
    fn copies_past_the_limit_of_objects_refuse_what_follows() {
        let mut r = Reader::new(&[]);
        let refused = Err(format!("it has more than {MAX_NODES} objects"));
        assert_eq!(r.count_copies(MAX_NODES), Ok(()));
        for weight in [1, usize::MAX, 1] {
            assert_eq!(r.count_copies(weight), refused);
            assert_eq!(r.nodes, MAX_NODES + 1);
        }
        assert_eq!(r.add(Node::path(NodeId(1), PathData::default(), Default::default()), false), refused);
    }
}
