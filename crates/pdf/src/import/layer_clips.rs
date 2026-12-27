//! A clip round all the art of a layer and its sublayers opens as the clipping path of that layer.
//!
//! The import first gives each layer in such a clip a clip group of its own (`Builder::pop_clip`).
//! [`clip_layers`] takes those groups off once the art of every page is read.

use craft_geom::shapes;
use kurbo::Insets;

use super::cid::same_shape;
use super::state::same_outline;
use super::turns::GroupArt;
use super::{Arc, BezPath, HashMap, HashSet, MAX_NESTING, Node, NodeId, NodeKind, Ocgs, PathEl, Rect, is_rectangle};

/// How far apart, in points, the points of a clip and of what its own fill or stroke paints may be. A
/// clip can be written in other coordinates than the paint, and both are rounded to single precision,
/// in steps of about 0.001 at the far end of the largest page.
const SAME_POINT: f64 = 0.002;

/// A clip round art of another optional content group than the one it starts in.
pub(super) struct SharedClip {
    /// The innermost group open where the clip starts, and where it ends.
    pub(super) opened: Option<usize>,
    pub(super) closed: Option<usize>,
    /// The id of the clip path, which no object has when each part of the art is a shape.
    pub(super) clip: NodeId,
    /// The parts of its art, in paint order.
    pub(super) art: Vec<Part>,
}

/// Art of one group in a shared clip: a clip group, or the shape of a gradient that fills the clip.
pub(super) struct Part {
    id: NodeId,
    group: Option<usize>,
    /// How far the rectangle that a gradient fills reaches past the box of its shape.
    reach: Option<Insets>,
}

impl Part {
    /// The part `made` of `group`. `only`: the object it was made of, when it was one.
    pub(super) fn new(made: &Node, group: Option<usize>, only: Option<&Node>) -> Self {
        let boxes = only.filter(|_| cut(made).is_none()).and_then(|only| only.geometric_bounds().zip(made.geometric_bounds()));
        Self { id: made.id, group, reach: boxes.map(|(drawn, shape): (Rect, Rect)| drawn - shape) }
    }
}

/// Group `g` and the groups it is listed under, innermost first.
fn with_parents(g: usize, ocgs: &Ocgs) -> impl Iterator<Item = usize> {
    std::iter::successors(Some(g), move |at| ocgs.list.get(*at)?.parent).take(MAX_NESTING + 2)
}

impl SharedClip {
    /// The layer that the clip can be the clipping path of: the one the clip starts and ends in, or,
    /// for a clip outside every layer, the innermost one that the groups of its art are listed under.
    /// `None` when some of its art is outside that layer.
    fn layer(&self, ocgs: &Ocgs) -> Option<usize> {
        if self.opened != self.closed {
            return None;
        }
        let groups: HashSet<usize> = self.art.iter().map(|part| part.group).collect::<Option<_>>()?;
        let mut each = groups.iter();
        let mut common: Vec<usize> = with_parents(*each.next()?, ocgs).collect();
        for g in each {
            let own: Vec<usize> = with_parents(*g, ocgs).collect();
            common.retain(|at| own.contains(at));
            if common.is_empty() {
                return None;
            }
        }
        match self.opened {
            Some(g) => common.contains(&g).then_some(g),
            // A clip round one layer only is that layer's own.
            None => common.first().copied().filter(|_| groups.len() > 1),
        }
    }
}

/// A clip taken off the art of a layer.
struct Opened {
    layer: usize,
    /// The clipping path of the layer.
    clip: Node,
    /// The shared clips right inside it.
    inner: Vec<usize>,
}

/// The shared clips of a file and the layers they can be the clipping paths of.
struct Clips<'a> {
    shared: &'a [SharedClip],
    /// The layer of each clip ([`SharedClip::layer`]).
    layers: Vec<Option<usize>>,
    /// Those layers, each before its sublayers, with the groups in it that have art.
    inside: Vec<(usize, Vec<usize>)>,
    /// The clip of each part of `shared`, and the part.
    of_art: HashMap<NodeId, (usize, &'a Part)>,
}

impl<'a> Clips<'a> {
    fn new(shared: &'a [SharedClip], art: &GroupArt, ocgs: &Ocgs) -> Self {
        let layers: Vec<Option<usize>> = shared.iter().map(|s| s.layer(ocgs)).collect();
        let mut inside: HashMap<usize, Vec<usize>> = layers.iter().flatten().map(|g| (*g, vec![])).collect();
        if !inside.is_empty() {
            let mut groups: Vec<usize> = art.iter().filter(|(_, runs)| runs.iter().any(|run| !run.is_empty())).map(|(g, _)| *g).collect();
            groups.sort_unstable();
            for g in groups {
                for at in with_parents(g, ocgs) {
                    if let Some(held) = inside.get_mut(&at) {
                        held.push(g);
                    }
                }
            }
        }
        let mut inside: Vec<(usize, Vec<usize>)> = inside.into_iter().collect();
        inside.sort_by_cached_key(|(g, _)| (with_parents(*g, ocgs).count(), *g));
        let of_art = shared.iter().enumerate().flat_map(|(i, s)| s.art.iter().map(move |part| (part.id, (i, part)))).collect();
        Self { shared, layers, inside, of_art }
    }

    /// The clip that `n` was made for.
    fn clip_of(&self, n: &Node) -> Option<usize> {
        self.of_art.get(&n.id).map(|(i, _)| *i)
    }

    /// Takes the clips off the art of the layers they go round, those of `only` when it is given.
    fn open(&self, art: &mut GroupArt, only: Option<&HashSet<usize>>) -> HashMap<usize, Opened> {
        let mut opened = HashMap::new();
        for (layer, groups) in &self.inside {
            // The first art of a sublayer tells which clip it can be.
            let first = groups.iter().filter(|g| *g != layer).find_map(|g| art.get(g)?.iter().flatten().next());
            let Some(i) = first.and_then(|n| self.clip_of(n)) else { continue };
            if only.is_none_or(|only| only.contains(&i))
                && let Some(clip) = self.open_layer(i, *layer, groups, art)
            {
                opened.insert(i, clip);
            }
        }
        opened
    }

    /// Takes clip `i` off the art of `layer`, whose art is in `groups`. `None`, with the art as it is,
    /// when the layer has art outside the clip, other than the stroke of the clip's own path.
    fn open_layer(&self, i: usize, layer: usize, groups: &[usize], art: &mut GroupArt) -> Option<Opened> {
        if self.layers.get(i) != Some(&Some(layer)) {
            return None;
        }
        let shared = self.shared.get(i)?;
        let (first, last) = (shared.art.first()?, shared.art.last()?);
        let before: &GroupArt = art;
        let held = || groups.iter().flat_map(move |g| before.get(g).into_iter().flatten().flatten().map(move |n| (*g, n)));
        let parts = || held().map(|(_, n)| n).filter(move |n| self.clip_of(n) == Some(i));
        let mut clip = match parts().find_map(|n| cut(n)) {
            Some((clip, _)) => Node::clone(clip),
            None => clip_of_shape(parts().next()?, shared.clip)?,
        };
        // The stroke of a clipping path is drawn over the clipped art, outside the clip.
        let mut outside = held().filter(|(_, n)| self.clip_of(n) != Some(i));
        let stroke = match (outside.next(), outside.next()) {
            (None, _) => None,
            (Some((g, n)), None) if g == layer && n.id > last.id && paints_path(n, &clip, false) => Some(Arc::clone(n)),
            _ => return None,
        };
        // Its fill is drawn first in the clip.
        let lowest = before.get(&layer).and_then(|runs| runs.iter().flatten().next()).filter(|n| first.group == Some(layer) && first.id == n.id);
        let fill = lowest
            .and_then(|n| match cut(n) {
                Some((_, inside)) => inside.first(),
                // A gradient shaped to the clip stays as art so the outline clips its rectangle only once.
                // A rectangular outline can carry the gradient as its own fill.
                None => clip.path_data().is_some_and(|path| is_rectangle(&path.to_bezpath())).then_some(n),
            })
            .filter(|n| paints_path(n, &clip, true) && stroke.as_ref().is_none_or(|s| same_look(n, s)))
            .cloned();
        let own = |n: &Node| [&fill, &stroke].into_iter().flatten().any(|part| part.id == n.id);

        let mut inner = vec![];
        for g in groups {
            // A run that loses all of its art stays: the layer takes its runs one by one.
            for run in art.get_mut(g).into_iter().flatten() {
                for mut n in std::mem::take(run) {
                    if own(&n) {
                        continue;
                    }
                    if let Some((_, inside)) = cut(&n) {
                        inner.extend(inside.iter().filter_map(|n| self.clip_of(n)));
                        run.extend(inside.iter().filter(|n| !own(n)).cloned());
                    } else {
                        self.widen(&mut n);
                        run.push(n);
                    }
                }
            }
        }
        give_paint(&mut clip, fill.as_deref(), stroke.as_deref());
        Some(Opened { layer, clip, inner })
    }

    /// Gives `n`, when it is the shape of a gradient that filled a clip, the rectangle it was drawn in.
    fn widen(&self, n: &mut Arc<Node>) {
        let reach = self.of_art.get(&n.id).and_then(|(_, part)| part.reach);
        if let (Some(reach), Some(shape)) = (reach, n.geometric_bounds())
            && let NodeKind::Path { path, .. } = &mut Arc::make_mut(n).kind
        {
            *path = shapes::rectangle(shape + reach);
        }
    }
}

/// A clipping path `id` along `shape`, the shape of a gradient that fills a clip.
fn clip_of_shape(shape: &Node, id: NodeId) -> Option<Node> {
    let NodeKind::Path { path, rule, .. } = &shape.kind else { return None };
    let mut clip = Node::new(id, NodeKind::Path { path: path.clone(), rule: *rule, live: None, clipping: true, guide: false });
    clip.name = Some("<Clipping Path>".into());
    Some(clip)
}

/// The clipping path of clip group `n`, and the art it cuts.
fn cut(n: &Node) -> Option<(&Arc<Node>, &[Arc<Node>])> {
    if let NodeKind::Group { children, clip: true } = &n.kind { children.split_first() } else { None }
}

/// Does path `n` paint nothing but fills (`fill`), or nothing but strokes, on the outline of `clip`?
fn paints_path(n: &Node, clip: &Node, fill: bool) -> bool {
    let NodeKind::Path { path, rule, live: None, clipping: false, guide: false } = &n.kind else { return false };
    let NodeKind::Path { path: outline, rule: clip_rule, .. } = &clip.kind else { return false };
    let items = &n.appearance.items;
    let (path, outline) = (path.to_bezpath(), outline.to_bezpath());
    !items.is_empty()
        && items.iter().all(|i| i.is_fill() == fill)
        && n.appearance.effects.is_empty()
        && n.name.is_none()
        && n.visible
        && n.extras().mask.is_none()
        && if fill { rule == clip_rule } else { closes_alike(&path, &outline) || same_outline(&outline, &path) }
        && same_shape(&path, &outline, SAME_POINT)
}

/// Do `a` and `b` close their subpaths at the same places?
fn closes_alike(a: &BezPath, b: &BezPath) -> bool {
    let closes = |p: &BezPath| p.elements().iter().map(|e| matches!(e, PathEl::ClosePath)).collect::<Vec<_>>();
    closes(a) == closes(b)
}

/// Do `a` and `b` have the same opacity, blend mode and isolation, which one object has once?
fn same_look(a: &Node, b: &Node) -> bool {
    (a.opacity, a.blend, a.isolate) == (b.opacity, b.blend, b.isolate)
}

/// Gives clipping path `clip` the paint of `fill` and `stroke`, drawn on its outline.
fn give_paint(clip: &mut Node, fill: Option<&Node>, stroke: Option<&Node>) {
    for part in [fill, stroke].into_iter().flatten() {
        (clip.opacity, clip.blend, clip.isolate) = (part.opacity, part.blend, part.isolate);
        clip.appearance.items.extend(part.appearance.items.iter().cloned());
    }
    // A clip closes the outline, and a stroke of an open path doesn't. The area is the same.
    if let Some(NodeKind::Path { path: stroked, .. }) = stroke.map(|n| &n.kind)
        && let NodeKind::Path { path, .. } = &mut clip.kind
        && same_outline(&path.to_bezpath(), &stroked.to_bezpath())
    {
        path.clone_from(stroked);
    }
}

/// The layers that open clipping, each with its clipping path. A layer does when one of the `shared`
/// clips, in the order they end, goes round all the art of the layer and its sublayers and nothing
/// else. That art in `art` loses the clip group of that clip. The clip groups stay when a clip inside
/// that one goes round art of several layers too and doesn't open as the clipping path of a layer, as
/// when two clips go round all the sublayers of one layer.
pub(super) fn clip_layers(art: &mut GroupArt, shared: &[SharedClip], ocgs: &Ocgs) -> HashMap<usize, Node> {
    let clips = Clips::new(shared, art, ocgs);
    if clips.inside.is_empty() {
        return HashMap::new();
    }
    let mut taken_off = art.clone();
    let mut opened = clips.open(&mut taken_off, None);
    // A clip ends after those inside it.
    let mut kept = HashSet::new();
    for i in 0..shared.len() {
        if opened.get(&i).is_some_and(|o| o.inner.iter().all(|inner| kept.contains(inner))) {
            kept.insert(i);
        }
    }
    if kept.len() == opened.len() {
        *art = taken_off;
    } else {
        opened = clips.open(art, Some(&kept));
    }
    opened.into_values().map(|o| (o.layer, o.clip)).collect()
}
