//! Where Pathfinder panel › Trap takes its shapes from and puts its traps. A group that clips its
//! members, or draws them with opacity, blending, an opacity mask or raster effects, does the same
//! to the traps between them, so those go inside it.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use craft_geom::{FillRule, PathData};
use vectorcraft_color::Paint;
use vectorcraft_doc::{Document, Effect, Knockout, Node, NodeId, NodeKind};
use vectorcraft_render::effects;
use vectorcraft_render::effects::trap::{Cover, TrapFailure, TrapOptions, TrapPiece, TrapSource, can_trap, trap_appearance, try_traps_between};

use super::{
    Clip, EngineError, Operands, Result, UNITE_RUN_PRECISION, add_clip_paint, changes_members_look, clip_region, clipped, has_points,
    holds_uncombined, last_operation, leaves, node_path, offsets_stay_outside, operated_leaves, placed_style_of, shape_node, takes_offsets,
    too_complex,
};

/// An object on the way from a top-level layer down to a selected shape, the shape included.
struct Step {
    id: NodeId,
    /// The opacity it draws its members with; 1 for an object that gives shapes of its own, which have its
    /// opacity ([`TrapSource::opacity`]).
    opacity: f64,
    /// Whether it [`changes_members_look`].
    look: bool,
    /// How it shows the art below it.
    cover: Cover,
    /// Whether it is at 0% opacity.
    clear: bool,
    /// Whether traps [`stay_outside`].
    closed: bool,
    /// Whether it is neither a group nor a layer (a blend, an envelope…): traps of the objects in it
    /// stay beside them.
    fixed: bool,
    /// Its clipping path, for a clip group or clipping layer.
    clip: Option<Arc<Node>>,
    /// Whether it names separated clipping paint ([`Node::clip_paint_bounds`]).
    clip_paint: bool,
    /// Whether a live Pathfinder effect of it, or of an object around it, combines its members.
    combined: bool,
    /// Whether it is a group or layer with visible geometry effects, which show its members elsewhere or
    /// in another shape.
    shifts: bool,
}

impl Step {
    fn of(n: &Node) -> Self {
        let (group, shape) = (matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }), n.is_compound_shape());
        Step {
            id: n.id,
            opacity: if group && !shape { f64::from(n.opacity) } else { 1.0 },
            look: group && changes_members_look(n),
            cover: Cover::of(n),
            clear: n.opacity <= 0.0,
            closed: group && stay_outside(n),
            fixed: !group,
            clip: n.clipping_path().cloned(),
            clip_paint: n.clip_paint_bounds().is_some(),
            combined: false,
            shifts: group && n.visible && effects::has_geometry(&n.appearance.effects),
        }
    }
}

/// Do traps stay out of group or layer `n`: one that [`offsets_stay_outside`] of, a locked one, or
/// one that would draw a trap wrongly? A knockout group shows no color under a trap, its own fills
/// and strokes paint the traps too (those of a clip group paint its clipping path only), and an
/// effect that reshapes its members one by one reshapes the traps. A Transform effect moves them
/// with the members.
pub(super) fn stay_outside(n: &Node) -> bool {
    let reshapes = |e: &Effect| e.visible && e.id != "distort.transform" && (effects::is_geometry(&e.id) || effects::is_three_d(&e.id));
    offsets_stay_outside(n)
        || n.locked
        || n.knockout == Knockout::On
        || (!n.clips() && n.appearance.items.iter().any(effects::draws))
        || n.appearance.effects.iter().any(reshapes)
}

/// Shape `n` of `d` as Trap takes it ([`TrapSource::of`]), but for its outline. A gradient is fixed to its
/// place on the whole shape, so it stays there where a clipping path cuts the shape.
fn trap_source(d: &Document, n: &Node, rule: FillRule) -> TrapSource {
    TrapSource::of(PathData::default(), rule, n, &placed_style_of(d, n).appearance, Some(d))
}

/// An object that gives shapes to trap, or that lies among those that do.
struct Object {
    /// Its [`Step`]s, from its top-level layer to the object itself.
    place: Vec<usize>,
    /// Which of those is the selected object, or the group around a selected one that is not drawn.
    root: usize,
}

/// A shape to make traps from.
struct Shape {
    node: Node,
    /// The place in [`TrapArt::objects`] of the object it is of.
    object: usize,
    /// The step, one that [`Step::shifts`], whose geometry effects `node` has, with those of the groups
    /// inside it. `None` for the shape as it is without them.
    moved: Option<usize>,
    /// With `moved`: the region where the clip groups from that step inward show it.
    clip: Option<Arc<Clip>>,
}

/// The shapes of the selected objects, back to front, with their places in the document.
#[derive(Default)]
pub(super) struct TrapArt {
    steps: Vec<Step>,
    objects: Vec<Object>,
    /// Those in a group that [`Step::shifts`] are there again as its effects show them
    /// ([`TrapArt::add_moved`]).
    shapes: Vec<Shape>,
    /// The topmost of `objects` in each step, and in the document (`None`).
    topmost: HashMap<Option<usize>, usize>,
}

/// The shapes to make some of the traps from.
pub(super) struct Scope {
    /// The group or layer that the traps go inside ([`TrapArt::frame`]), if any.
    frame: Option<usize>,
    pub(super) sources: Vec<TrapSource>,
    /// The place of each source in [`TrapArt::shapes`].
    shapes: Vec<usize>,
}

/// The regions [`TrapArt::cut`] has found, each by its clip group and the outermost one that cuts it.
type Regions = HashMap<(usize, usize), Arc<Clip>>;

/// How many steps `a` and `b` share from the top.
fn shared(a: &[usize], b: &[usize]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

impl TrapArt {
    /// The shown shapes of `roots`, objects in paint order. The clipping path of a clip group is not
    /// among them, nor are the source shapes of a Shaper Group, which are not drawn: not even when a
    /// root is one of them or lies inside one. The group around it then counts as the selected object
    /// that traps go above. An error for shapes that are too complex to combine. The regions of the clip groups
    /// that cut the shapes are checked in [`Self::scopes`].
    pub(super) fn of(d: &Document, roots: &[NodeId]) -> Result<Self> {
        let mut art = TrapArt::default();
        let mut known: HashMap<NodeId, usize> = HashMap::new();
        for id in roots {
            let n = d.node(*id).ok_or(EngineError::NoNode(*id))?;
            let up: Vec<&Node> = d.ancestry(*id).unwrap_or_default().into_iter().filter(|a| a != id).filter_map(|a| d.node(a)).collect();
            let mut place: Vec<usize> = vec![];
            for a in &up {
                let around = place.last().copied();
                place.push(*known.entry(a.id).or_insert_with(|| art.holder(d, a, around)));
            }
            let undrawn = place.iter().zip(&up).zip(up.iter().skip(1).copied().chain([n])).position(|((step, holder), member)| {
                let sources = holder.children().filter(|_| holder.extras().shaper.is_some()).and_then(|c| c.first());
                let clip = art.steps.get(*step).and_then(|s| s.clip.as_ref());
                sources.into_iter().chain(clip).any(|c| c.id == member.id)
            });
            match undrawn {
                Some(holder) => {
                    place.truncate(holder + 1);
                    art.object_at(&place, holder, vec![]);
                }
                None => {
                    let root = place.len();
                    art.add(d, n, &mut place, root)?;
                }
            }
        }
        art.add_moved(d)?;
        Ok(art)
    }

    /// Adds the shapes in each group that [`Step::shifts`] once more, as its geometry effects show them:
    /// each of its copies too, after the last shape in the group. The top-level layer always holds the
    /// traps, so its effects move them, and its shapes stay as they are.
    fn add_moved(&mut self, d: &Document) -> Result<()> {
        // The first and the last shape in each such step, the innermost step first.
        let mut held: BTreeMap<(Reverse<usize>, usize), (usize, usize)> = BTreeMap::new();
        for i in 0..self.shapes.len() {
            let place = self.place(i);
            for depth in (0..place.len()).filter(|depth| self.shifts_at(place, *depth)) {
                let Some(step) = place.get(depth) else { continue };
                held.entry((Reverse(depth), *step)).or_insert((i, i)).1 = i;
            }
        }
        let mut moved: BTreeMap<usize, Vec<Shape>> = BTreeMap::new();
        let frames: BTreeSet<Option<usize>> = (0..self.shapes.len()).flat_map(|i| [self.frame(i, i), self.frame(i.saturating_sub(1), i)]).collect();
        for ((Reverse(depth), step), (first, last)) in held {
            let place = self.place(first).get(..=depth).unwrap_or_default();
            // A scope takes the shapes of the outermost shifting step inside its frame.
            let outer = (1..depth).rfind(|&at| self.shifts_at(place, at)).unwrap_or(0);
            let used =
                (outer == 0 && frames.contains(&None)) || place.get(outer..depth).unwrap_or_default().iter().any(|&s| frames.contains(&Some(s)));
            if !used {
                continue;
            }
            let Some(n) = self.steps.get(step).and_then(|s| d.node(s.id)) else { continue };
            let inside = self.shapes.get(first..=last).unwrap_or_default();
            let around = (first..=last).flat_map(|i| self.place(i).get(depth..).unwrap_or_default());
            if around.copied().collect::<BTreeSet<usize>>().into_iter().any(|s| self.clips_uncombined(d, s)) {
                return Err(too_complex(effects::trap::TRAP_LABEL));
            }
            // The pieces of letters that a Pathfinder effect combines have the id of the type.
            let own = |s: &Shape| Some((self.steps.get(*self.objects.get(s.object)?.place.last()?)?.id, s.object));
            let mut objects: HashMap<NodeId, usize> = inside.iter().filter_map(own).collect();
            objects.extend(inside.iter().map(|s| (s.node.id, s.object)));
            let mut operands = Operands::of_trap(d);
            operands.take(n, None)?;
            // The area of a compound shape or a Pathfinder effect can be missing the art left out.
            if operands.symbols_left_out && inside.iter().any(|s| self.is_combined(d, s)) {
                return Err(super::operands::symbols_past_limit());
            }
            let shown = operands.leaves.into_iter().filter(|(leaf, _)| has_points(leaf));
            let made = shown.filter_map(|(node, clip)| {
                // The art of a symbol instance, blend or envelope has none: Trap does not take those.
                let object = *objects.get(&node.id)?;
                Some(Shape { node, object, moved: Some(step), clip })
            });
            moved.entry(last).or_default().extend(made);
        }
        if !moved.is_empty() {
            for (i, shape) in std::mem::take(&mut self.shapes).into_iter().enumerate() {
                self.shapes.push(shape);
                self.shapes.extend(moved.remove(&i).unwrap_or_default());
            }
        }
        Ok(())
    }

    /// Is `shape` of a compound shape, or of an object that a live Pathfinder effect combines?
    fn is_combined(&self, d: &Document, shape: &Shape) -> bool {
        let Some(own) = self.objects.get(shape.object).and_then(|o| o.place.last()).and_then(|s| self.steps.get(*s)) else { return false };
        own.combined || d.node(own.id).is_some_and(|n| n.is_compound_shape() || super::last_operation(n).is_some())
    }

    /// Does a live Pathfinder effect of `step`, or of an object around it, combine its members?
    fn combines(&self, step: Option<usize>) -> bool {
        step.and_then(|s| self.steps.get(s)).is_some_and(|s| s.combined)
    }

    /// The step of `n`, which holds a selected object and is directly in step `around`.
    fn holder(&mut self, d: &Document, n: &Node, around: Option<usize>) -> usize {
        let combined = self.combines(around) || operated_leaves(d, n).is_some();
        let step = self.step(n, combined);
        // The shapes of the selected object do not have the opacity of a blend or an envelope around it.
        if let Some(step) = self.steps.get_mut(step) {
            step.opacity = f64::from(n.opacity);
        }
        step
    }

    /// The step of `n`. `combined` is whether a live Pathfinder effect combines its members: a
    /// clipping path among them is then one of the shapes the effect combines, and clips nothing.
    fn step(&mut self, n: &Node, combined: bool) -> usize {
        let mut step = Step::of(n);
        if combined {
            (step.combined, step.clip) = (true, None);
        }
        self.steps.push(step);
        self.steps.len() - 1
    }

    /// Adds an object with `shapes` at `place`, whose selected object is at `root` in it.
    fn object_at(&mut self, place: &[usize], root: usize, shapes: Vec<Node>) {
        let object = self.objects.len();
        self.topmost.extend(place.iter().map(|s| Some(*s)).chain([None]).map(|s| (s, object)));
        self.shapes.extend(shapes.into_iter().map(|node| Shape { node, object, moved: None, clip: None }));
        self.objects.push(Object { place: place.to_vec(), root });
    }

    /// Adds `n`, which is in the last step of `place`. An error when `n` gives shapes that are too complex to
    /// combine ([`holds_uncombined`]); objects that give none, such as the source shapes of a Shaper Group, are not
    /// looked at.
    fn add(&mut self, d: &Document, n: &Node, place: &mut Vec<usize>, root: usize) -> Result<()> {
        let gives_its_members =
            matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && !n.is_compound_shape() && last_operation(n).is_none();
        if !gives_its_members && holds_uncombined(d, n, false) {
            return Err(too_complex(effects::trap::TRAP_LABEL));
        }
        let combined = self.combines(place.last().copied());
        place.push(self.step(n, combined));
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
            let before = self.objects.len();
            // The source shapes of a Shaper Group are not drawn even where a clipping path is.
            let shown = |i: usize, c: &Node| {
                if combined { c.visible && !(i == 0 && n.extras().shaper.is_some()) } else { takes_offsets(n, i, c, true) }
            };
            for (_, c) in children.iter().enumerate().filter(|(i, c)| shown(*i, c)) {
                self.add(d, c, place, root)?;
            }
            if self.objects.len() > before {
                place.pop();
                return Ok(());
            }
            // A group with nothing to trap can still be the topmost selected object.
        } else if combined && matches!(n.kind, NodeKind::Path { clipping: true, guide: false, .. }) {
            shapes.push(n.clone());
        } else {
            leaves(n, &mut shapes);
        }
        self.object_at(place, root, shapes);
        place.pop();
        Ok(())
    }

    fn step_at(&self, place: &[usize], i: usize) -> Option<&Step> {
        place.get(i).and_then(|s| self.steps.get(*s))
    }

    /// The steps around both the shapes at `a` and `b`, places of objects. The copies of one path are of the
    /// same object, which does not hold them as a group does.
    fn common<'a>(&self, a: &'a [usize], b: &[usize]) -> &'a [usize] {
        let own = a == b && self.step_at(a, a.len().saturating_sub(1)).is_some_and(|s| s.fixed);
        a.get(..shared(a, b) - usize::from(own)).unwrap_or_default()
    }

    /// How many of the steps of `common`, which hold each of some shapes, traps between those shapes
    /// can go inside. The first, a top-level layer, always holds them: nothing goes beside one.
    fn open(&self, common: &[usize]) -> usize {
        let is = |i: usize, what: fn(&Step) -> bool| self.step_at(common, i).is_some_and(what);
        let from = (0..common.len()).rev().find(|i| is(*i, |s| s.fixed)).map_or(0, |i| i + 1);
        (from.max(1)..common.len()).find(|i| is(*i, |s| s.closed)).unwrap_or(common.len())
    }

    fn clips(&self, step: usize) -> bool {
        self.steps.get(step).is_some_and(|s| s.clip.is_some())
    }

    /// Does `step` clip its members by a path that is too complex to combine, or that clips by only some of
    /// its own members ([`holds_uncombined`])?
    fn clips_uncombined(&self, d: &Document, step: usize) -> bool {
        let clip = self.steps.get(step).and_then(|s| s.clip.as_ref());
        clip.is_some_and(|first| effects::clips_partly(first) || holds_uncombined(d, first, true))
    }

    /// Does the step at `i` in `place` shift its members, and is it not the top-level layer?
    fn shifts_at(&self, place: &[usize], i: usize) -> bool {
        i > 0 && self.step_at(place, i).is_some_and(|s| s.shifts)
    }

    /// The object that the shape at `shape` in `shapes` is of.
    fn object(&self, shape: usize) -> Option<&Object> {
        self.shapes.get(shape).and_then(|s| self.objects.get(s.object))
    }

    fn place(&self, shape: usize) -> &[usize] {
        self.object(shape).map(|o| o.place.as_slice()).unwrap_or_default()
    }

    /// The innermost group or layer that traps between the shapes at `a` and `b` in `shapes` can go
    /// inside and that clips them or shows them elsewhere ([`Self::shifts_at`]).
    fn frame(&self, a: usize, b: usize) -> Option<usize> {
        let common = self.common(self.place(a), self.place(b));
        let changes = |(i, s): &(usize, &usize)| self.clips(**s) || self.shifts_at(common, *i);
        common.get(..self.open(common))?.iter().enumerate().rev().find(changes).map(|(_, s)| *s)
    }

    /// How the objects around the shape at `shape` in `shapes` show the art below them, without those that also
    /// hold the traps between the shapes at `a` and `b`, which change these with the shapes, and without those
    /// that also hold the shape at `below`.
    fn cover_around(&self, shape: usize, (a, b): (usize, usize), below: Option<usize>) -> Cover {
        let common = self.common(self.place(a), self.place(b));
        let inside = common.get(..self.open(common)).unwrap_or_default();
        let place = self.place(shape);
        // Two shapes of one object keep the cover of that object.
        let both = below.map_or(0, |below| shared(place, self.place(below)).min(place.len().saturating_sub(1)));
        let steps = place.iter().skip(shared(inside, place).max(both)).filter_map(|s| self.steps.get(*s));
        steps.map(|s| s.cover).max().unwrap_or_default()
    }

    /// The shapes to make the traps from: one [`Scope`] for each [`Self::frame`] of a pair of them.
    /// A clip group shows only what is inside its clipping path, but it clips the traps inside it as
    /// well, so those are made from the whole shapes in it, whatever else is selected. A Transform
    /// effect of a group moves the traps inside it as well, so those are made from its shapes without the
    /// effect, and those outside it from the shapes as the effect shows them. Shapes that don't show at
    /// all are left out.
    pub(super) fn scopes(&self, d: &Document) -> Result<Vec<Scope>> {
        let new = |frame| (frame, Scope { frame, sources: vec![], shapes: vec![] });
        // In paint order, what any two shapes share is what two neighbors between them share. The copies
        // of a group's shapes are in turn, but no traps between them go inside the group.
        let mut scopes: BTreeMap<Option<usize>, Scope> = (1..self.shapes.len()).map(|i| new(self.frame(i - 1, i))).collect();
        if scopes.is_empty() {
            scopes.extend([new(self.frame(0, 0))]);
        }
        let mut regions = Regions::new();
        for (i, shape) in self.shapes.iter().enumerate() {
            let Some(mut whole) = node_path(&shape.node) else { continue };
            let place = self.place(i);
            let mut source = trap_source(d, &shape.node, whole.1);
            if place.iter().filter_map(|s| self.steps.get(*s)).any(|s| s.clear) {
                source.fill = Paint::None;
            }
            if let Some(clip) = &shape.clip {
                whole = clipped(whole.0, whole.1, clip, false, UNITE_RUN_PRECISION)?;
            }
            let frames = place.iter().enumerate().map(|(depth, s)| (Some(*s), depth + 1));
            for (frame, below) in [(None, 0)].into_iter().chain(frames) {
                let Some(scope) = scopes.get_mut(&frame) else { continue };
                // The outermost group between the frame and the shape that shifts it has moved the shape.
                let shift = (below..place.len()).find(|at| self.shifts_at(place, *at));
                if shift.and_then(|at| place.get(at)) != shape.moved.as_ref() {
                    continue;
                }
                let steps = place.get(below..shift.unwrap_or(place.len())).unwrap_or_default();
                let (path, rule) = self.cut(d, whole.clone(), steps, &mut regions)?;
                if !path.is_empty() {
                    scope.sources.push(TrapSource { path, rule, ..source.clone() });
                    scope.shapes.push(i);
                }
            }
        }
        Ok(scopes.into_values().collect())
    }

    /// `path` where the clip groups among `steps`, which hold it, show it.
    fn cut(&self, d: &Document, (path, rule): (PathData, FillRule), steps: &[usize], regions: &mut Regions) -> Result<(PathData, FillRule)> {
        let mut clips = steps.iter().copied().filter(|s| self.clips(*s)).peekable();
        let Some(outermost) = clips.peek().copied() else { return Ok((path, rule)) };
        let mut region: Option<Arc<Clip>> = None;
        for s in clips {
            let Some(first) = self.steps.get(s).and_then(|s| s.clip.as_ref()) else { continue };
            let inner = match regions.get(&(s, outermost)) {
                Some(known) => known.clone(),
                None if self.clips_uncombined(d, s) => return Err(too_complex(effects::trap::TRAP_LABEL)),
                None => Arc::new(clip_region(first, region.as_deref(), UNITE_RUN_PRECISION)?),
            };
            regions.insert((s, outermost), inner.clone());
            region = Some(inner);
        }
        match region {
            Some(region) => clipped(path, rule, &region, false, UNITE_RUN_PRECISION),
            None => Ok((path, rule)),
        }
    }

    /// The most shapes in one of `scopes` that have a fill that [`can_trap`].
    pub(super) fn able(scopes: &[Scope]) -> usize {
        scopes.iter().map(|scope| scope.sources.iter().filter(|s| can_trap(&s.fill)).count()).max().unwrap_or_default()
    }

    /// The traps between the shapes in `scopes`, `from` and `into` being places in `shapes`. One
    /// failure of [`try_traps_between`] fails them all.
    pub(super) fn traps(&self, scopes: &[Scope], options: &TrapOptions) -> std::result::Result<Vec<TrapPiece>, TrapFailure> {
        let mut out = vec![];
        for Scope { frame, sources, shapes } in scopes {
            let shape = |source: usize| shapes.get(source).copied();
            let here = |a, b| shape(a).zip(shape(b)).is_some_and(|(a, b)| self.frame(a, b) == *frame);
            let around = |source, (a, b), below: Option<usize>| match (shape(source), shape(a), shape(b)) {
                (Some(source), Some(a), Some(b)) => self.cover_around(source, (a, b), below.and_then(shape)),
                _ => Cover::Opaque,
            };
            for piece in try_traps_between(sources, options, here, around)? {
                let (Some(from), Some(into)) = (shape(piece.from), shape(piece.into)) else { continue };
                out.push(TrapPiece { from, into, ..piece });
            }
        }
        Ok(out)
    }

    /// The object that a trap from object `from` into object `into` goes above, and the steps around
    /// it: above the topmost selected object in the innermost group that holds both and changes how it
    /// draws them, or above the topmost selected object of all. That one can be in a layer that
    /// changes how it draws its members and doesn't hold `into`, and a group can't go beside a
    /// top-level layer: the trap, which lies in the area of `into`, then goes in the layer of `into`.
    fn anchor(&self, from: &Object, into: &Object) -> Option<(NodeId, &[usize])> {
        let common = self.common(&from.place, &into.place);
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

    /// The opacity of the objects around the shape at `shape` in `shapes`, without those among `around` and
    /// without those whose opacity the shape itself has: for one that geometry effects moved, the objects
    /// inside the step that has the effects.
    fn opacity_outside(&self, shape: usize, around: &[usize]) -> f64 {
        let place = self.place(shape);
        let moved = self.shapes.get(shape).and_then(|s| s.moved);
        let end = moved.and_then(|step| place.iter().position(|s| *s == step)).map_or(place.len(), |at| at + 1);
        let outside = place.get(shared(place, around)..end).unwrap_or_default();
        outside.iter().filter_map(|s| self.steps.get(*s)).map(|s| s.opacity).product()
    }

    /// Adds `pieces`, which [`Self::traps`] gives, as one group for each place they go. The fill of a trap has
    /// the opacity of the shape it spreads from, and the trap that of the groups around the shape that it is
    /// not inside. Gives the groups in paint order.
    pub(super) fn put(&self, d: &mut Document, pieces: Vec<TrapPiece>) -> Result<Vec<NodeId>> {
        // By how deep the objects they go above lie: none of one depth is inside another.
        let mut above: BTreeMap<Reverse<usize>, BTreeMap<NodeId, Vec<Arc<Node>>>> = BTreeMap::new();
        let mut paint_holders = BTreeSet::new();
        for piece in pieces {
            let (Some(from), Some(into)) = (self.object(piece.from), self.object(piece.into)) else { continue };
            let Some((anchor, around)) = self.anchor(from, into) else { continue };
            let opacity = self.opacity_outside(piece.from, around);
            paint_holders.extend(around.iter().filter_map(|s| self.steps.get(*s)).filter(|s| s.clip_paint).map(|s| s.id));
            let mut n = shape_node(d, piece.path, None);
            n.appearance = trap_appearance(piece.paint, piece.opacity).into();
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
