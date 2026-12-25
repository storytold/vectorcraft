//! Multi-layer masks in the legacy format (version 7 specification §10): `Mb`, the mask's path
//! painted with `W`, `Md`, the masked objects (in that layer and, past its `LB`, in the layers
//! after it), `MB`. The objects of each layer the mask covers become one clipping group in that
//! layer, its clipping path a copy of the mask's.

use super::types::{Frame, Kind, MAX_NODES};
use super::{Arc, Node, NodeId, NodeKind, Reader};
use vectorcraft_doc::TextKind;

/// The note for a file with a multi-layer mask.
pub(crate) const PER_LAYER: &str = "a mask that covers several layers comes in as a clipping group in each layer it covers";

/// A multi-layer mask being read.
#[derive(Debug)]
pub(super) struct MultiMask {
    /// The mask's clipping path, once `Md` has defined it.
    mask: Option<Node>,
    /// Is the mask the group of the frames of one linked text object, its first frame last?
    linked: bool,
    /// What each copy of the mask adds to the objects read ([`copy_weight`]).
    weight: usize,
    /// How many frames were open when the masked objects started in the frame they go in; 0
    /// outside the layers, until a layer starts.
    depth: usize,
    /// Where the masked objects start among that frame's children.
    start: usize,
    /// Where the clipping paths among them start in that frame's `clips`.
    clips: usize,
}

/// What a copy of `mask` holds: its objects and those of their opacity masks, the points of paths, meshes and type's frames
/// and paths, and type's characters, runs, paragraph styles and tab stops; and for each object, what `held` says is kept
/// beside it. The story of linked type is laid out again through its `areas` frames in every copy: its characters count
/// once for each. So does the opacity mask that its frames share, whose art is read once.
pub(super) fn copy_weight(mask: &Node, areas: usize, held: &dyn Fn(NodeId) -> usize) -> usize {
    let mut weight = 0usize;
    let mut masks: std::collections::HashMap<*const Node, usize> = Default::default();
    mask.walk(&mut |n| {
        let own = match &n.kind {
            NodeKind::Path { path, .. } => path.anchor_count(),
            NodeKind::Mesh(m) => m.points.len(),
            NodeKind::Text(t) => {
                let points = match &t.kind {
                    TextKind::Area { frame: path } | TextKind::OnPath { path, .. } => path.anchor_count(),
                    TextKind::Point => 0,
                };
                let characters: usize = t.runs.iter().map(|r| r.text.chars().count()).sum();
                let styles = t.paras.iter().chain([&t.para]).fold(t.runs.len(), |sum, p| sum.saturating_add(1 + p.tabs.len()));
                points.saturating_add(characters.saturating_mul(areas)).saturating_add(styles)
            }
            _ => 0,
        };
        let masked = n.extras().mask.as_ref().map_or(0, |m| *masks.entry(Arc::as_ptr(&m.art)).or_insert_with(|| copy_weight(&m.art, 1, held)));
        weight = [1, own, held(n.id), masked].into_iter().fold(weight, usize::saturating_add);
    });
    weight
}

/// Where what is read next goes in `f`: its place among the children, and that of the first clipping path from there on
/// among the frame's `clips`.
fn masked_from(f: &Frame) -> (usize, usize) {
    let start = f.children.len();
    (start, f.clips.len() - f.clips.iter().rev().take_while(|i| **i >= start).count())
}

impl Reader<'_> {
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

    /// `Mb`: a multi-layer mask starts.
    fn begin_multi_mask(&mut self) -> Result<(), String> {
        if self.multi_mask.is_some() {
            return Err("a multi-layer mask's operators are out of order".into());
        }
        self.end_path_quietly();
        let (start, clips) = self.frames.last().map_or((0, 0), masked_from);
        self.multi_mask = Some(MultiMask { mask: None, linked: false, weight: 0, depth: self.frames.len(), start, clips });
        Ok(())
    }

    /// `Md`: the clipping path painted last since `Mb`, in the same group or layer, is the mask.
    fn define_multi_mask(&mut self) -> Result<(), String> {
        let depth = self.frames.len();
        let Some(m) = self.multi_mask.as_ref() else { return Err("a multi-layer mask's operators are out of order".into()) };
        if m.mask.is_some() || depth == 0 {
            return Err("a multi-layer mask's operators are out of order".into());
        }
        if m.depth != depth {
            return Err("a group crosses a multi-layer mask".into());
        }
        let (start, clips_start) = (m.start, m.clips);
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
        // The document holds only copies of the mask, each with a thread of its own.
        let thread = self.linked_type_in(&mask);
        if let Some(k) = thread.and_then(|first| self.doc.text_threads.iter().rposition(|t| t.first() == Some(&first))) {
            self.doc.text_threads.remove(k);
        }
        let linked = thread.is_some();
        // The mask's fill paints once, where its path is, under the objects masked after it: it stays a path of its own
        // among them, and the copies of the mask in each layer it covers have no fill.
        if let Some(fill) = self.fill_apart(&mut mask)? {
            let Some(f) = self.frames.last_mut() else { return Err("a multi-layer mask's operators are out of order".into()) };
            f.children.insert(at, fill);
            for i in &mut clips {
                if *i >= at {
                    *i += 1;
                }
            }
        }
        if let Some(f) = self.frames.last_mut() {
            f.clips.append(&mut clips);
        }
        let areas = if linked { mask.children().map_or(1, Vec::len) } else { 1 };
        let weight = self.copy_weight(&mask, areas);
        if let Some(m) = self.multi_mask.as_mut() {
            m.linked = linked;
            m.weight = weight;
            m.mask = Some(mask);
        }
        self.after_object = false;
        Ok(())
    }

    /// `MB`: the masked objects end.
    fn end_multi_mask(&mut self) -> Result<(), String> {
        if !self.multi_mask.as_ref().is_some_and(|m| m.mask.is_some()) {
            return Err("a multi-layer mask's operators are out of order".into());
        }
        self.wrap_masked()?;
        self.multi_mask = None;
        Ok(())
    }

    /// `%AI5_BeginLayer` in a multi-layer mask, before the layer opens: the objects masked so far
    /// in the frame around it are grouped, and the mask goes on in the new layer.
    pub(super) fn multi_mask_layer_starts(&mut self) -> Result<(), String> {
        let Some(m) = self.multi_mask.as_ref() else { return Ok(()) };
        if m.depth != 0 {
            if m.mask.is_none() {
                return Err("a multi-layer mask's operators are out of order".into());
            }
            self.wrap_masked()?;
        }
        Ok(())
    }

    /// A layer opened or closed in a multi-layer mask: the masked objects go on in the frame now
    /// innermost.
    pub(super) fn multi_mask_go_on(&mut self) {
        let depth = self.frames.len();
        let (start, clips) = self.frames.last().map_or((0, 0), masked_from);
        if let Some(m) = self.multi_mask.as_mut() {
            (m.depth, m.start, m.clips) = (depth, start, clips);
        }
    }

    /// `LB` in a multi-layer mask, before the layer closes: its masked objects are grouped.
    fn multi_mask_layer_ends(&mut self) -> Result<(), String> {
        let Some(m) = self.multi_mask.as_ref() else { return Ok(()) };
        if m.mask.is_none() {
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

    /// The masked objects in the innermost frame become a clipping group, a copy of the mask first.
    fn wrap_masked(&mut self) -> Result<(), String> {
        let Some(m) = self.multi_mask.as_ref() else { return Ok(()) };
        if m.depth == 0 {
            return Ok(());
        }
        if m.depth != self.frames.len() {
            return Err("a group crosses a multi-layer mask".into());
        }
        if m.mask.is_none() {
            return Err("a multi-layer mask's operators are out of order".into());
        }
        let (start, clips_start, weight, linked) = (m.start, m.clips, m.weight, m.linked);
        let Some(f) = self.frames.last_mut() else { return Ok(()) };
        if start >= f.children.len() {
            return Ok(());
        }
        // A clipping path painted among the masked objects clips the whole layer or group, as
        // outside a mask: it stays in the frame, outside the masked objects' group.
        let (kept, painted): (Vec<usize>, Vec<usize>) = f.clips.drain(clips_start.min(f.clips.len())..).partition(|i| *i < start);
        f.clips.extend(kept);
        let painted: std::collections::HashSet<usize> = painted.into_iter().map(|i| i - start).collect();
        let (clips, kids): (Vec<_>, Vec<_>) = f.children.split_off(start).into_iter().enumerate().partition(|(i, _)| painted.contains(i));
        let clips: Vec<Node> = clips.into_iter().map(|(_, k)| k).collect();
        // Text of an older format version with no art ([`Self::legacy_text`]) isn't masked: it goes.
        let kids: Vec<Node> = kids.into_iter().map(|(_, k)| k).filter(|k| !self.legacy_left_out.contains(&k.id)).collect();
        if !kids.is_empty() {
            self.nodes = self.nodes.saturating_add(weight).saturating_add(1);
            if self.nodes > MAX_NODES {
                return Err(format!("it has more than {MAX_NODES} objects"));
            }
            // The copy is made once its weight is known to fit.
            let Some(read) = self.multi_mask.as_ref().and_then(|m| m.mask.clone()) else {
                return Err("a multi-layer mask's operators are out of order".into());
            };
            let mut mask = read.clone();
            self.reid(&mut mask);
            self.copy_slots(&read, &mask);
            if linked && let Some(frames) = mask.children() {
                let thread: Vec<NodeId> = frames.iter().rev().map(|n| n.id).collect();
                if let [first, ..] = thread.as_slice() {
                    self.linked_clips.extend(thread.iter().map(|id| (*id, *first)));
                }
                self.doc.text_threads.push(thread);
            }
            let children = std::iter::once(mask).chain(kids).map(Arc::new).collect();
            let group = Node::new(self.doc.alloc_id(), NodeKind::Group { children, clip: true });
            if let Some(f) = self.frames.last_mut() {
                f.children.push(group);
            }
            self.warn(PER_LAYER);
        }
        if let Some(f) = self.frames.last_mut() {
            for c in clips {
                f.clips.push(f.children.len());
                f.children.push(c);
            }
        }
        self.after_object = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::PathData;
    use vectorcraft_doc::OpacityMask;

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
        assert_eq!(copy_weight(&group(vec![masked(1, &shared), masked(2, &shared)]), 1, &|_| 0), 9);
        assert_eq!(copy_weight(&group(vec![masked(1, &mask()), masked(2, &mask())]), 1, &|_| 0), 9);
    }
}
