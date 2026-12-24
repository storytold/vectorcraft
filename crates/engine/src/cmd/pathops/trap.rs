//! Where Pathfinder panel › Trap takes its shapes from and puts its traps. A group that clips its
//! members, or draws them with opacity, blending, an opacity mask or raster effects, does the same
//! to the traps between them, so those go inside it.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use vectorcraft_doc::{Document, Effect, Knockout, Node, NodeId, NodeKind};
use vectorcraft_render::effects;
use vectorcraft_render::effects::trap::{TrapPiece, TrapSource, trap_appearance};

use super::{
    Clip, EngineError, Result, UNITE_RUN_PRECISION, add_clip_paint, changes_members_look, clip_region, clipped, leaves, node_path,
    offsets_stay_outside, operated_leaves, shape_node, style_of, takes_offsets,
};

/// An object on the way from a top-level layer down to a selected shape, the shape included.
struct Step {
    id: NodeId,
    /// The opacity it draws its members with; 1 for a shape, whose own opacity its traps don't take.
    opacity: f64,
    /// Whether it [`changes_members_look`].
    look: bool,
    /// Whether traps [`stay_outside`].
    closed: bool,
    /// Whether it is neither a group nor a layer (a blend, an envelope…): traps of the objects in it
    /// stay beside them.
    fixed: bool,
    /// Its clipping path, for a clip group or clipping layer.
    clip: Option<Arc<Node>>,
    /// Whether it names separated clipping paint ([`Node::clip_paint_bounds`]).
    clip_paint: bool,
}

impl Step {
    fn of(n: &Node) -> Self {
        let (group, shape) = (matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }), n.is_compound_shape());
        Step {
            id: n.id,
            opacity: if group && !shape { f64::from(n.opacity) } else { 1.0 },
            look: group && changes_members_look(n),
            closed: group && stay_outside(n),
            fixed: !group,
            clip: n.children().filter(|_| n.clips()).and_then(|c| c.first()).cloned(),
            clip_paint: n.clip_paint_bounds().is_some(),
        }
    }
}

/// Do traps stay out of group or layer `n`: one that [`offsets_stay_outside`] of, a locked one, or
/// one that would draw a trap wrongly? A knockout group shows no color under a trap, its own fills
/// and strokes paint the traps too (those of a clip group paint its clipping path only), and an
/// effect that reshapes its members one by one reshapes the traps. A Transform effect moves them
/// with the members.
fn stay_outside(n: &Node) -> bool {
    let reshapes = |e: &Effect| e.visible && e.id != "distort.transform" && (effects::is_geometry(&e.id) || effects::is_three_d(&e.id));
    offsets_stay_outside(n)
        || n.locked
        || n.knockout == Knockout::On
        || (!n.clips() && n.appearance.items.iter().any(effects::paints))
        || n.appearance.effects.iter().any(reshapes)
}

/// An object that gives shapes to trap, or that lies among those that do.
struct Object {
    /// Its [`Step`]s, from its top-level layer to the object itself.
    place: Vec<usize>,
    /// Which of those is the selected object.
    root: usize,
}

/// The shapes of the selected objects, back to front, with their places in the document.
#[derive(Default)]
pub(super) struct TrapArt {
    steps: Vec<Step>,
    objects: Vec<Object>,
    /// Each shape with its place in `objects`.
    shapes: Vec<(Node, usize)>,
    /// The topmost of `objects` in each step, and in the document (`None`).
    topmost: HashMap<Option<usize>, usize>,
}

/// How many steps `a` and `b` share from the top.
fn shared(a: &[usize], b: &[usize]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

impl TrapArt {
    /// The shown shapes of `roots`, objects in paint order. The clipping path of a clip group is not
    /// among them, nor are the source shapes of a Shaper Group, which are not drawn.
    pub(super) fn of(d: &Document, roots: &[NodeId]) -> Result<Self> {
        let mut art = TrapArt::default();
        let mut known: HashMap<NodeId, usize> = HashMap::new();
        for id in roots {
            let n = d.node(*id).ok_or(EngineError::NoNode(*id))?;
            let up: Vec<&Node> = d.ancestry(*id).unwrap_or_default().into_iter().filter(|a| a != id).filter_map(|a| d.node(a)).collect();
            let mut place: Vec<usize> = up.iter().map(|a| *known.entry(a.id).or_insert_with(|| art.step(a))).collect();
            let clips_parent = |p: &&Node| p.clips() && p.children().and_then(|c| c.first()).is_some_and(|c| c.id == *id);
            if !up.last().is_some_and(clips_parent) {
                let root = place.len();
                art.add(d, n, &mut place, root);
            }
        }
        Ok(art)
    }

    fn step(&mut self, n: &Node) -> usize {
        self.steps.push(Step::of(n));
        self.steps.len() - 1
    }

    /// Adds `n`, which is in the last step of `place`.
    fn add(&mut self, d: &Document, n: &Node, place: &mut Vec<usize>, root: usize) {
        place.push(self.step(n));
        let hook = |c: &Node| effects::outline_object(Some(d), c);
        let mut shapes = vec![];
        if !n.visible {
            // Hidden art does not print.
        } else if let Some(lv) = operated_leaves(d, n) {
            shapes = lv;
            // The clipping path of a clipping layer is one of the shapes its effect combines.
            if let Some(step) = self.steps.last_mut() {
                step.clip = None;
            }
        } else if let Some(area) = effects::compound_shape_art(Some(d), n, Some(&hook)) {
            shapes.push(area);
        } else if let NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } = &n.kind {
            for (_, c) in children.iter().enumerate().filter(|(i, c)| takes_offsets(n, *i, c, true)) {
                self.add(d, c, place, root);
            }
            place.pop();
            return;
        } else {
            leaves(n, &mut shapes);
        }
        let object = self.objects.len();
        self.topmost.extend(place.iter().map(|s| Some(*s)).chain([None]).map(|s| (s, object)));
        self.shapes.extend(shapes.into_iter().map(|s| (s, object)));
        self.objects.push(Object { place: place.clone(), root });
        place.pop();
    }

    fn step_at(&self, place: &[usize], i: usize) -> Option<&Step> {
        place.get(i).and_then(|s| self.steps.get(*s))
    }

    /// How many of the steps of `common`, which hold each of some shapes, traps between those shapes
    /// can go inside. The first, a top-level layer, always holds them: nothing goes beside one.
    fn open(&self, common: &[usize]) -> usize {
        let is = |i: usize, what: fn(&Step) -> bool| self.step_at(common, i).is_some_and(what);
        let from = (0..common.len()).rev().find(|i| is(*i, |s| s.fixed)).map_or(0, |i| i + 1);
        (from.max(1)..common.len()).find(|i| is(*i, |s| s.closed)).unwrap_or(common.len())
    }

    /// The shapes as [`TrapSource`]s, each with its place in `objects`. A clip group shows only what
    /// is inside its clipping path; one that holds every shape clips the traps as well, and leaves
    /// the shapes whole. Shapes that don't show at all are left out.
    pub(super) fn sources(&self) -> Result<(Vec<TrapSource>, Vec<usize>)> {
        let mut places = self.shapes.iter().filter_map(|(_, o)| self.objects.get(*o)).map(|o| o.place.as_slice());
        let first = places.next().unwrap_or_default();
        let common = places.fold(first, |a, b| a.get(..shared(a, b)).unwrap_or_default());
        let open = self.open(common);
        let mut regions: HashMap<usize, Arc<Clip>> = HashMap::new();
        let (mut sources, mut of) = (vec![], vec![]);
        for (shape, object) in &self.shapes {
            let Some((mut path, mut rule)) = node_path(shape) else { continue };
            let mut clip: Option<Arc<Clip>> = None;
            for s in self.objects.get(*object).and_then(|o| o.place.get(open..)).into_iter().flatten() {
                let Some(first) = self.steps.get(*s).and_then(|s| s.clip.as_ref()) else { continue };
                let region = match regions.get(s) {
                    Some(region) => region.clone(),
                    None => Arc::new(clip_region(first, clip.as_deref(), UNITE_RUN_PRECISION)?),
                };
                regions.insert(*s, region.clone());
                clip = Some(region);
            }
            if let Some(clip) = clip {
                (path, rule) = clipped(path, rule, &clip, false, UNITE_RUN_PRECISION)?;
            }
            if !path.is_empty() {
                sources.push(TrapSource { path, rule, fill: style_of(shape).appearance.fill_paint() });
                of.push(*object);
            }
        }
        Ok((sources, of))
    }

    /// The object that a trap from object `from` into object `into` goes above, and the steps around
    /// it: above the topmost selected object in the innermost group that holds both and changes how it
    /// draws them, or above the topmost selected object of all. That one can be in a layer that
    /// changes how it draws its members and doesn't hold `into`, and a group can't go beside a
    /// top-level layer: the trap, which lies in the area of `into`, then goes in the layer of `into`.
    fn anchor(&self, from: &Object, into: &Object) -> Option<(NodeId, &[usize])> {
        let common = from.place.get(..shared(&from.place, &into.place))?;
        let inside = (0..self.open(common)).rev().find(|i| self.step_at(common, *i).is_some_and(|s| s.look || s.fixed));
        let topmost = |step: Option<usize>| self.objects.get(*self.topmost.get(&step)?);
        let mut top = topmost(inside.and_then(|i| common.get(i)).copied())?;
        if top.place.first() != into.place.first() && self.step_at(&top.place, 0).is_some_and(|s| s.look) {
            top = topmost(into.place.first().copied())?;
        }
        // Not inside another group that changes how it draws its members.
        let beside = |i: &usize| *i >= top.root || self.step_at(&top.place, *i).is_some_and(|s| s.look || s.closed || s.fixed);
        let at = (inside.map_or(1, |i| i + 1)..top.place.len()).find(beside)?;
        Some((self.step_at(&top.place, at)?.id, top.place.get(..at)?))
    }

    /// Adds `pieces`, the traps between shapes that `of` gives the objects of, as one group for each
    /// place they go. A trap has the opacity of the groups around the shape it spreads from that it
    /// is not inside. Gives the groups in paint order.
    pub(super) fn put(&self, d: &mut Document, pieces: Vec<TrapPiece>, of: &[usize]) -> Result<Vec<NodeId>> {
        let object = |source: usize| of.get(source).and_then(|o| self.objects.get(*o));
        // By how deep the objects they go above lie: none of one depth is inside another.
        let mut above: BTreeMap<Reverse<usize>, BTreeMap<NodeId, Vec<Arc<Node>>>> = BTreeMap::new();
        let mut paint_holders = BTreeSet::new();
        for piece in pieces {
            let (Some(from), Some(into)) = (object(piece.from), object(piece.into)) else { continue };
            let Some((anchor, around)) = self.anchor(from, into) else { continue };
            let outside = from.place.get(shared(&from.place, around)..).unwrap_or_default();
            let opacity: f64 = outside.iter().filter_map(|s| self.steps.get(*s)).map(|s| s.opacity).product();
            paint_holders.extend(around.iter().filter_map(|s| self.steps.get(*s)).filter(|s| s.clip_paint).map(|s| s.id));
            let mut n = shape_node(d, piece.path, None);
            n.appearance = trap_appearance(piece.paint).into();
            n.opacity = opacity as f32;
            above.entry(Reverse(around.len())).or_default().entry(anchor).or_default().push(Arc::new(n));
        }
        let mut new_above: HashMap<NodeId, NodeId> = HashMap::new();
        for (_, groups) in above {
            let mut items = vec![];
            for (anchor, traps) in groups {
                let group = Node::group(d.alloc_id(), traps);
                new_above.insert(anchor, group.id);
                items.push((anchor, vec![group]));
            }
            d.insert_beside(items, false)?;
        }
        for holder in paint_holders {
            add_clip_paint(d, holder, &new_above);
        }
        Ok(d.paint_order(new_above.into_values()))
    }
}
