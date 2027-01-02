//! The art the Shape Builder, Live Paint and Fill Area read their inputs from, as it was when a tool
//! asked for them, so that another thread can read a lot of it while the window goes on.

use std::collections::{HashMap, HashSet};

use super::clipped::clip_inputs;
use super::lookup::{drawn_outlines, is_live_paint, shape_builder_shapes_with, shapes_for};
use super::map::{builder_roots, whole_roots};
use super::{Arc, Document, Node, NodeId, NodeKind, PathData, ToolContext, po};
use crate::select::outside_inputs;

/// Art with more segments than this is read, and its map built, on another thread
/// ([`super::cache::RegionCache::ready`]); smaller art on the calling thread.
pub(super) const BACKGROUND_SEGMENTS: usize = 128;

/// What a map is built from.
#[derive(Default, PartialEq)]
pub(super) struct Inputs {
    /// The inputs, back → front, as the clipping masks around them show them.
    pub(super) shapes: Vec<po::Shape>,
    /// Their outlines as they are drawn (Shape Builder only).
    pub(super) outlines: Vec<PathData>,
    /// The indices of the clip groups that are one input (Shape Builder only).
    pub(super) clip_inputs: Vec<usize>,
    /// The object each input came from.
    pub(super) leaves: Vec<NodeId>,
}

impl Inputs {
    /// The segments of all the shapes.
    pub(super) fn segments(&self) -> usize {
        self.shapes.iter().flat_map(|s| &s.path.subpaths).map(|sp| sp.segment_count()).sum()
    }
}

/// How much art there is to read, told without cutting any of it to a clipping mask.
#[derive(Default)]
struct Weight {
    /// The segments of the paths and of the clipping paths in and around them.
    segments: usize,
    /// A clipping path is type, a group or a path with an effect, whose outline takes work to find.
    live_masks: bool,
}

/// Does clipping path `mask` clip by the outline it is stored with?
fn is_plain_mask(mask: &Node) -> bool {
    let plain = mask.appearance.effects.is_empty() && mask.appearance.items.iter().all(|i| i.effects().is_empty());
    plain
        && match &mask.kind {
            NodeKind::Path { .. } => true,
            NodeKind::Compound { children, .. } => children.iter().all(|c| is_plain_mask(c)),
            _ => false,
        }
}

impl Weight {
    fn of(doc: &Document, roots: &[NodeId], with_locked: bool) -> Self {
        let mut weight = Self::default();
        let mut around = HashSet::new();
        for id in roots {
            if let Some(n) = doc.node(*id) {
                weight.add(n, with_locked);
            }
            for a in doc.ancestry(*id).into_iter().flatten().filter(|a| a != id) {
                if around.insert(a)
                    && let Some(mask) = doc.node(a).and_then(Node::clipping_path)
                {
                    weight.add_mask(mask);
                }
            }
        }
        weight
    }

    fn add(&mut self, n: &Node, with_locked: bool) {
        if !n.visible || n.locked && !with_locked {
            return;
        }
        if let NodeKind::Path { path, .. } = &n.kind {
            self.segments += path.subpaths.iter().map(|sp| sp.segment_count()).sum::<usize>();
            return;
        }
        let mask = n.clipping_path();
        if let Some(mask) = mask {
            self.add_mask(mask);
        }
        n.children().into_iter().flatten().filter(|c| mask.is_none_or(|m| m.id != c.id)).for_each(|c| self.add(c, with_locked));
    }

    fn add_mask(&mut self, mask: &Node) {
        mask.walk(&mut |n| {
            if let NodeKind::Path { path, .. } = &n.kind {
                self.segments += path.subpaths.iter().map(|sp| sp.segment_count()).sum::<usize>();
            }
        });
        self.live_masks |= !is_plain_mask(mask);
    }

    fn is_heavy(&self) -> bool {
        self.segments > BACKGROUND_SEGMENTS || self.live_masks
    }
}

/// Is there so much art in `roots`, objects or layers of `doc`, that another thread should read it?
pub(super) fn is_heavy(doc: &Document, roots: &[NodeId]) -> bool {
    Weight::of(doc, roots, false).is_heavy()
}

/// The art of a selection to read: a copy of the document, which shares its objects, and the selected
/// objects.
pub(super) struct ArtSource {
    pub(super) doc: Document,
    /// The selected objects, back → front.
    roots: Vec<NodeId>,
    /// Live Paint faces rather than Shape Builder inputs.
    live: bool,
    pub(super) open_filled_as_closed: bool,
    pub(super) live_blends: bool,
    /// Another thread should read it.
    pub(super) heavy: bool,
    /// What the outlines of the clipping paths, and for the Shape Builder which art is on a locked
    /// artboard, depend on outside the document ([`outside_inputs`]); None when neither depends on it.
    outside: Option<(u64, u64)>,
}

impl ArtSource {
    /// The selection of `cx`.
    #[cfg(test)]
    pub(super) fn new(cx: &ToolContext, live: bool, open_filled_as_closed: bool) -> Self {
        Self::new_with(cx, live, open_filled_as_closed, false)
    }

    pub(super) fn new_with(cx: &ToolContext, live: bool, open_filled_as_closed: bool, live_blends: bool) -> Self {
        let roots = if live { whole_roots } else { builder_roots }(cx.doc, &cx.selection.objects);
        Self::of(cx.doc, roots, live, open_filled_as_closed, live_blends)
    }

    fn of(doc: &Document, roots: Vec<NodeId>, live: bool, open_filled_as_closed: bool, live_blends: bool) -> Self {
        let weight = Weight::of(doc, &roots, live);
        // Live Paint faces do not depend on the artboards.
        let locks = !live && doc.artboards.iter().any(|a| a.locked);
        let outside = (weight.live_masks || locks).then(outside_inputs);
        Self { doc: doc.clone(), roots, live, open_filled_as_closed, live_blends, heavy: weight.is_heavy(), outside }
    }

    /// Does what this reads depend on the fonts, the plug-ins and the placed files too?
    pub(super) fn reads_outside(&self) -> bool {
        self.outside.is_some()
    }

    /// Reads the inputs, cut to where the clipping masks around them show them.
    pub(super) fn read(&self) -> Inputs {
        #[cfg(test)]
        READS.with(|n| n.set(n.get() + 1));
        let doc = &self.doc;
        let (shapes, leaves) = if self.live {
            shapes_for(doc, &self.roots)
        } else {
            shape_builder_shapes_with(doc, &self.roots, self.open_filled_as_closed, self.live_blends)
        };
        let (outlines, clips) = if self.live { (vec![], vec![]) } else { (drawn_outlines(doc, &leaves), clip_inputs(doc, &leaves)) };
        Inputs { shapes, outlines, clip_inputs: clips, leaves: leaves.iter().map(|n| n.id).collect() }
    }

    /// Would reading `other` give the inputs that reading this gives? Compares the objects without
    /// reading them: what the two documents share is the same. False when the selected objects, or
    /// what the groups and layers around them do to them, changed in any way.
    pub(super) fn same_art(&self, other: &Self) -> bool {
        let rules = |s: &Self| (s.live, s.open_filled_as_closed, s.live_blends, s.outside, s.doc.setup.dont_fill_open_paths);
        if rules(self) != rules(other) || self.roots != other.roots {
            return false;
        }
        let (a, b) = (&self.doc, &other.doc);
        let shared = a.layers.len() == b.layers.len() && a.layers.iter().zip(&b.layers).all(|(a, b)| Arc::ptr_eq(a, b));
        // Which objects are on a locked artboard depends on the art around them too.
        if a.artboards.iter().chain(&b.artboards).any(|x| x.locked) {
            // So does which of them are new there, which changes in place with the selection. A symbol
            // instance is on the artboards that the art of its symbol reaches.
            return shared && a.artboards == b.artboards && a.new_art.get() == b.new_art.get() && a.same_symbol_art(b);
        }
        let mut around = HashMap::new();
        shared || self.roots.iter().all(|id| same_place(a, b, *id, &mut around))
    }
}

/// Is object `id` the same in `a` and `b`, inside groups and layers that do the same to it? `around`
/// keeps the answers for those.
fn same_place(a: &Document, b: &Document, id: NodeId, around: &mut HashMap<NodeId, bool>) -> bool {
    let (Some(line), Some(other)) = (a.ancestry(id), b.ancestry(id)) else { return false };
    line == other
        && line.iter().all(|at| {
            let Some((m, n)) = a.node(*at).zip(b.node(*at)) else { return false };
            if *at == id { m == n } else { *around.entry(*at).or_insert_with(|| same_around(m, n)) }
        })
}

/// Do groups or layers `a` and `b` do the same to an object in them, whatever else they hold?
fn same_around(a: &Node, b: &Node) -> bool {
    let holds = |n: &Node| matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
    if std::ptr::eq(a, b) || !holds(a) || !holds(b) {
        return a == b;
    }
    let own = |n: &Node| {
        let mut n = n.clone();
        if let Some(children) = n.children_mut() {
            children.clear();
        }
        n
    };
    let does = |n: &Node| (n.clips(), is_live_paint(n), vectorcraft_doc::open_fills::joins_members(None, n));
    does(a) == does(b) && a.clipping_path() == b.clipping_path() && own(a) == own(b)
}

/// The inputs a tool has read, for a command over the same art ([`crate::Tool::shape_builder_art`]).
#[derive(Clone)]
pub struct ReadArt {
    pub(super) source: Arc<ArtSource>,
    pub(super) inputs: Arc<Inputs>,
}

impl ReadArt {
    /// The objects of `doc` that the Shape Builder's inputs for `roots` (back → front) come from, when
    /// `doc` has the art these were read from. None otherwise: the command then reads it.
    pub fn leaves_in<'a>(&self, doc: &'a Document, roots: &[NodeId], open_filled_as_closed: bool) -> Option<Vec<&'a Node>> {
        self.leaves_in_with(doc, roots, open_filled_as_closed, false)
    }

    pub fn leaves_in_with<'a>(&self, doc: &'a Document, roots: &[NodeId], open_filled_as_closed: bool, live_blends: bool) -> Option<Vec<&'a Node>> {
        let now = ArtSource::of(doc, roots.to_vec(), false, open_filled_as_closed, live_blends);
        self.source.same_art(&now).then(|| self.inputs.leaves.iter().map(|id| doc.node(*id)).collect())?
    }
}

/// The settings of the calling thread that finding the outline of a clipping path uses, for the
/// thread that reads the art.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct ReadSettings {
    trim: bool,
    fonts: vectorcraft_text::FontWait,
}

#[cfg(not(target_arch = "wasm32"))]
impl ReadSettings {
    /// Those of this thread.
    pub(super) fn here() -> Self {
        Self { trim: vectorcraft_effects::stroke::trims_inner_lobes(), fonts: vectorcraft_text::FontWait::current() }
    }

    /// Runs `f`, which reads `doc`, with them on this thread, and with the composite fonts of `doc`:
    /// the session may have those of another document by then.
    pub(super) fn run<R>(self, doc: &Document, f: impl FnOnce() -> R) -> R {
        let _lent = vectorcraft_text::FontDb::global().lend_composite_fonts(&doc.composite_fonts);
        let _limit = vectorcraft_doc::canvas::CoordLimit::set(doc.coord_limit());
        self.fonts.run(|| vectorcraft_effects::stroke::with_trim_inner_lobes(self.trim, f))
    }
}

#[cfg(test)]
thread_local! {
    /// How many times this thread has read art ([`ArtSource::read`], and Fill Area's finders).
    pub(super) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
