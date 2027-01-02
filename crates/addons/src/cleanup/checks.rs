//! What Check Document and Fix Document look for, and the edits that repair it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{PathData, Point, Rect, Shape, SubPath};
use craft_pathops::addons as po;
use vectorcraft_color::BlendMode;
use vectorcraft_doc::live::{generation_refusals, is_live};
use vectorcraft_doc::random_transform::{settle_own, takes_own_shares};
use vectorcraft_doc::{Appearance, Document, Knockout, Node, NodeExtras, NodeId, NodeKind, Selection, SymbolBoxes};
use vectorcraft_engine_base::Result;
use vectorcraft_tools::addons::box3d::CustomShape;

/// Distance (pt) within which anchors coincide, handles are tiny and path ends meet.
pub const NEAR: f64 = 0.01;
/// Most objects a check looks at; the rest of a larger document is left as it is.
pub const MAX_OBJECTS: usize = 250_000;
/// Most anchors Near Anchors compares.
const MAX_ANCHORS: usize = 1_000_000;

/// What a fix changed (or a check found): how many issues, the objects they are on and the
/// artboards (by index) they are.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub count: usize,
    pub ids: Vec<NodeId>,
    pub artboards: Vec<usize>,
}

/// What a check looks at: the whole document, or the objects given and what is inside them.
#[derive(Clone, Debug)]
pub enum Scope {
    Document,
    Objects(Vec<NodeId>),
}

/// Where an object sits.
#[derive(Clone, Copy, Default)]
pub struct Place {
    /// A member of a compound path.
    pub in_compound: bool,
    /// Geometry of the clipping path of a group or layer, including descendants.
    pub clips: bool,
    /// A top-level object of the scope (on a layer, or given).
    pub top: bool,
}

/// The document a pass looks at, with its symbols measured once.
pub struct Context<'a> {
    pub d: &'a Document,
    pub symbols: SymbolBoxes<'a>,
    /// The symbols looked at so far, and whether [`holds_unmeasured_clip`] is true of each one's art.
    pub unmeasured: RefCell<HashMap<String, bool>>,
    /// [`generation_refusals`] when the pass began.
    pub refusals: u64,
    /// Clipping paths by parent ID, including parents without a mask.
    clips: RefCell<HashMap<NodeId, Option<CachedClip<'a>>>>,
}

struct CachedClip<'a> {
    /// Retains the mask's ID for skipping its own paint and the node for lazy measurement.
    mask: &'a Node,
    bounds: Option<ClipBounds>,
}

#[derive(Clone, Copy)]
enum ClipBounds {
    Measured(Rect),
    Empty,
    Unknown,
}

impl ClipBounds {
    fn measure(mask: &Node) -> Self {
        let refusals = generation_refusals();
        let outline = vectorcraft_render::effects::clip_outline(mask);
        if generation_refusals() != refusals {
            return Self::Unknown;
        }
        let Some((path, _)) = outline else { return Self::Unknown };
        if path.elements().is_empty() {
            return Self::Empty;
        }
        let bounds = path.bounding_box();
        if bounds.is_finite() && bounds.width() > 0.0 && bounds.height() > 0.0 { Self::Measured(bounds) } else { Self::Unknown }
    }
}

impl<'a> Context<'a> {
    pub fn new(d: &'a Document) -> Self {
        Self { d, symbols: d.symbol_boxes(), unmeasured: RefCell::default(), refusals: generation_refusals(), clips: RefCell::default() }
    }

    /// Limit an isolated brush box by known enclosing clips. Returns `None` if no overlap remains.
    pub fn clip_brush_box(&self, n: &Node, mut bounds: Rect) -> Option<Rect> {
        let Some(ancestry) = self.d.ancestry(n.id) else { return Some(bounds) };
        let parents = ancestry.windows(2).filter_map(|pair| self.d.node(pair[0]).map(|parent| (parent, pair[1])));
        // An enclosing appearance or generated object can move the paint beyond these boxes.
        if parents.clone().any(|(parent, _)| {
            !matches!(parent.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
                || is_generated(parent)
                || parent.projection().is_some()
                || vectorcraft_render::effects::has_container_appearance(parent)
                || vectorcraft_render::effects::has_pathfinder(parent)
                || parent.appearance.items.iter().any(|i| i.visible() && i.effects().iter().any(|e| e.visible))
        }) {
            return Some(bounds);
        }
        for (parent, child) in parents {
            let mut clips = self.clips.borrow_mut();
            let Some(clip) = clips.entry(parent.id).or_insert_with(|| parent.clipping_path().map(|mask| CachedClip { mask, bounds: None })) else {
                continue;
            };
            let mask = clip.mask;
            if mask.id == child {
                continue;
            }
            match *clip.bounds.get_or_insert_with(|| ClipBounds::measure(mask)) {
                ClipBounds::Measured(limit) => {
                    if !meets(bounds, limit) {
                        return None;
                    }
                    bounds = bounds.intersect(limit);
                }
                ClipBounds::Empty => return None,
                ClipBounds::Unknown => {}
            }
        }
        Some(bounds)
    }
}

/// The visible, unlocked objects in `scope` with where they sit, in paint order: groups, layers,
/// clip groups and compound paths are looked into; live and generated art (blends, envelopes,
/// graphs, symbols…) is taken as it is.
pub fn objects<'a>(d: &'a Document, scope: &Scope) -> Vec<(&'a Node, Place)> {
    let mut out = vec![];
    let top = Place { top: true, ..Place::default() };
    match scope {
        Scope::Document => d.layers.iter().for_each(|l| visit(l, top, &mut out)),
        Scope::Objects(ids) => {
            ids.iter().filter_map(|id| d.node(*id)).for_each(|n| visit(n, Place { clips: is_clipping_path(d, n.id), ..top }, &mut out))
        }
    }
    let editable = d.editable();
    out.retain(|(n, _)| editable(n.id));
    out
}

fn visit<'a>(n: &'a Node, place: Place, out: &mut Vec<(&'a Node, Place)>) {
    if !n.visible || n.locked || n.is_ruler_guide() || out.len() >= MAX_OBJECTS {
        return;
    }
    let clip_at = n.clipping_path_index();
    let inner = |i: usize, top: bool| Place { clips: place.clips || clip_at == Some(i), top, in_compound: false };
    match &n.kind {
        // A layer's objects are top-level ones.
        NodeKind::Layer { children, .. } => children.iter().enumerate().for_each(|(i, c)| visit(c, inner(i, true), out)),
        NodeKind::Group { children, .. } if !is_generated(n) => {
            out.push((n, place));
            children.iter().enumerate().for_each(|(i, c)| visit(c, inner(i, false), out));
        }
        NodeKind::Compound { children, .. } => {
            out.push((n, place));
            children.iter().for_each(|c| visit(c, Place { in_compound: true, clips: place.clips, ..Place::default() }, out));
        }
        _ => out.push((n, place)),
    }
}

/// Is `id` inside the clipping geometry of a group or layer?
pub(crate) fn is_clipping_path(d: &Document, id: NodeId) -> bool {
    d.ancestry(id)
        .unwrap_or_default()
        .iter()
        .any(|id| d.position(*id).is_some_and(|(parent, i, _)| parent.and_then(|p| d.node(p)).and_then(Node::clipping_path_index) == Some(i)))
}

/// A group that stands for live or generated art: its members aren't loose art to clean.
fn is_generated(n: &Node) -> bool {
    let e = n.extras();
    e.graph.is_some() || e.shaper.is_some() || e.dimension.is_some() || e.objects_on_path.is_some() || e.live_paint_gaps.is_some() || e.compound_shape
}

/// A container with nothing of its own to show: full opacity, normal blending, no fill, stroke,
/// effect, mask, knockout or anything else attached. Clipping and mesh expansion history
/// by themselves do not draw anything.
pub fn is_plain(n: &Node) -> bool {
    let plain = NodeExtras { expanded_mesh_session: n.extras().expanded_mesh_session, ..NodeExtras::default() };
    n.opacity >= 1.0
        && n.blend == BlendMode::Normal
        && n.appearance.items.is_empty()
        && n.appearance.effects.is_empty()
        && !n.isolate
        && n.knockout == Knockout::Neutral
        && (*n.extras() == plain || *n.extras() == NodeExtras { clip_wrapper: true, ..plain })
}

/// Is `n` a plain path or type object (full opacity, normal blending) that doubles the object just
/// below it?
pub fn duplicates_the_one_below(d: &Document, n: &Node) -> bool {
    if n.opacity < 1.0 || n.blend != BlendMode::Normal {
        return false;
    }
    let below = d.position(n.id).and_then(|(parent, i, _)| d.children(parent)?.get(i.checked_sub(1)?).cloned());
    below.is_some_and(|b| {
        b.visible
            && same_art(&b.kind, &n.kind)
            && b.appearance == n.appearance
            && b.opacity == n.opacity
            && b.blend == n.blend
            && b.extras() == n.extras()
            && same_shares(&b, n)
    })
}

/// Do `a` and `b`, paths or type with equal appearances, still look alike with the random values that
/// each object's Transform effects take by its id, those on the path of type included?
fn same_shares(a: &Node, b: &Node) -> bool {
    fn path_paint(n: &Node) -> Option<&Appearance> {
        match &n.kind {
            NodeKind::Text(t) => t.type_path_paint.as_deref(),
            _ => None,
        }
    }
    if !takes_own_shares(a) {
        return true;
    }
    let [a, b] = [a, b].map(|n| {
        let mut settled = n.clone();
        settle_own(&mut settled);
        settled
    });
    a.appearance == b.appearance && path_paint(&a) == path_paint(&b)
}

/// Distance (pt) within which doubled type counts as stacked: text set twice from a PDF or an old
/// file, or for a fake bold, is often a fraction of a point off.
const DOUBLED_TYPE: f64 = 1.0;

/// The same path, or the same type (text, styles, size and turn) within [`DOUBLED_TYPE`] of it.
fn same_art(a: &NodeKind, b: &NodeKind) -> bool {
    match (a, b) {
        (NodeKind::Path { .. }, NodeKind::Path { .. }) => a == b,
        (NodeKind::Text(a), NodeKind::Text(b)) => {
            let ([a0, a1, a2, a3, ax, ay], [b0, b1, b2, b3, bx, by]) = (a.xf.as_coeffs(), b.xf.as_coeffs());
            [a0, a1, a2, a3] == [b0, b1, b2, b3] && (ax - bx).hypot(ay - by) <= DOUBLED_TYPE && {
                // `b` placed on `a`, with `a`'s layout caches (they are in document space).
                let mut moved = b.without_new_type();
                moved.xf = a.xf;
                moved.cached_bounds = a.cached_bounds;
                moved.cached_baselines.clone_from(&a.cached_baselines);
                moved.cached_ink = a.cached_ink;
                moved.cached_fit = a.cached_fit;
                a.without_new_type() == moved
            }
        }
        _ => false,
    }
}

fn inside(a: Rect, b: Rect) -> bool {
    a.x0 >= b.x0 && a.y0 >= b.y0 && a.x1 <= b.x1 && a.y1 <= b.y1
}

pub fn meets(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

/// Was some live art of `n` too large to evaluate, counting the refusals ([`generation_refusals`])
/// since there were `refusals`? The measurements of a symbol are kept for all its instances, so a
/// refusal anywhere in the pass counts for an object that holds an instance.
pub fn refused_since(cx: &Context, refusals: u64, n: &Node) -> bool {
    fn holds_instance(n: &Node) -> bool {
        matches!(n.kind, NodeKind::SymbolInstance { .. }) || n.children().is_some_and(|c| c.iter().any(|c| holds_instance(c)))
    }
    let now = generation_refusals();
    now != refusals || (now != cx.refusals && holds_instance(n))
}

/// A box around what `n` draws with its live effects, which can be away from its own box. The
/// clip groups in its plain groups are measured by the regions they show, with the effects on their
/// clipping paths and by the glyphs of the type that clips, and by what those clipping paths paint.
pub fn drawn_box(cx: &Context, n: &Node) -> Option<Rect> {
    let children = match &n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children,
        _ => return vectorcraft_render::drawn_bounds_with(&cx.symbols, n),
    };
    if n.clips() || has_look(n) {
        let own = vectorcraft_render::drawn_bounds_with(&cx.symbols, n);
        let clip = n.clipping_path().filter(|clip| moves_clip(clip));
        let region = clip.and_then(|clip| vectorcraft_render::effects::preview::clip_region_box(clip));
        // The box of an unpainted live object covers all that its effects can reach.
        let painted = clip.filter(|clip| vectorcraft_render::effects::clip_paints(clip));
        let paint = painted.and_then(|clip| vectorcraft_render::drawn_bounds_with(&cx.symbols, clip));
        return craft_geom::union_opt(craft_geom::union_opt(own, region), paint);
    }
    shown_members(n, children).fold(None, |acc, c| craft_geom::union_opt(acc, drawn_box(cx, c)))
}

/// The `children` of `n` that draw: the visible ones after a Shaper group's source art.
fn shown_members<'a>(n: &Node, children: &'a [Arc<Node>]) -> impl Iterator<Item = &'a Arc<Node>> {
    children.iter().skip(usize::from(n.extras().shaper.is_some())).filter(|c| c.visible)
}

/// Does `n` have paint or effects of its own?
fn has_look(n: &Node) -> bool {
    !n.appearance.effects.is_empty() || !n.appearance.items.is_empty()
}

/// The boxes of the shapes `clip` clips to as a clipping path, before its live effects, when they can
/// stand outside its own box ([`leaves_box`]).
fn stray_boxes(clip: &Node) -> Vec<Rect> {
    if !leaves_box(clip) {
        return vec![];
    }
    let shapes = clip.clip_shapes(Some(&|text| vectorcraft_render::effects::outline_clip_glyphs(text, None)));
    shapes.iter().filter(|(path, _)| !path.elements().is_empty()).map(|(path, _)| path.bounding_box()).collect()
}

/// Does `n` hold a clip group whose region [`drawn_box`] cannot place? That is one in a symbol, in a
/// live object (a blend, envelope, repeat or intertwine) or in a group with paint or effects, whose
/// clipping path has effects, type, a blend or a compound shape in it, or effects in a live object it
/// holds. A symbol that holds an instance of itself counts as one.
pub fn holds_unmeasured_clip(cx: &Context, n: &Node) -> bool {
    fn holds(cx: &Context, n: &Node, moved: bool) -> bool {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            if let Some(&known) = cx.unmeasured.borrow().get(symbol) {
                return known;
            }
            cx.unmeasured.borrow_mut().insert(symbol.clone(), true);
            let held = cx.symbols.symbol(symbol).is_some_and(|s| holds(cx, &s.art, true));
            cx.unmeasured.borrow_mut().insert(symbol.clone(), held);
            return held;
        }
        let Some(children) = n.children() else { return false };
        let moved = moved || is_live(n) || has_look(n);
        if n.clips() {
            return moved && n.clipping_path().is_some_and(|clip| moves_clip(clip));
        }
        shown_members(n, children).any(|c| holds(cx, c, moved))
    }
    holds(cx, n, false)
}

/// Can the region `clip` clips to lie outside its own box?
fn moves_clip(clip: &Node) -> bool {
    vectorcraft_render::effects::clip_has_effects(clip) || leaves_box(clip) || clips_past_members(clip)
}

/// Does `clip` clip by a compound shape, or by a live object whose contents have effects or a
/// compound shape, itself or as a member of its groups? Effects in a live object reshape the region,
/// and the area of a compound shape takes the art that a clip group in it hides. The box of the
/// object leaves both out.
fn clips_past_members(clip: &Node) -> bool {
    let reshapes = |c: &Node| c.is_compound_shape() || !c.appearance.effects.is_empty() || c.appearance.items.iter().any(|i| !i.effects().is_empty());
    if is_live(clip) {
        return clip.live_clip_has_effects(&reshapes);
    }
    clip.is_compound_shape() || vectorcraft_render::effects::clip_members(clip).any(|(_, c)| clips_past_members(c))
}

/// Does `n` hold type, whose glyphs can stand outside its path or frame, or a blend, whose steps can
/// follow a spine away from its keys?
fn leaves_box(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_) | NodeKind::Blend { .. }) || n.children().is_some_and(|c| c.iter().any(|c| leaves_box(c)))
}

/// A compound path of one path or none: that path, shown and painted as the compound was, or
/// nothing.
pub fn needless_compound(n: &Node) -> Option<Vec<Node>> {
    let NodeKind::Compound { children, rule } = &n.kind else { return None };
    let mut path = match children.as_slice() {
        [] => return Some(vec![]),
        [one] => (**one).clone(),
        _ => return None,
    };
    let NodeKind::Path { rule: r, .. } = &mut path.kind else { return None };
    *r = *rule;
    path.visible = n.visible;
    path.appearance = n.appearance.clone();
    path.opacity = n.opacity;
    path.blend = n.blend;
    path.extras = n.extras.clone();
    Some(vec![path])
}

/// A plain clip group whose unpainted clipping path changes nothing: it clips nothing or lies wholly
/// away from its art (nothing shows: nothing is left), or it is a rectangle around all its art (its
/// art is left).
pub fn needless_clip_group(cx: &Context, n: &Node) -> Option<Vec<Node>> {
    let NodeKind::Group { children, clip: true } = &n.kind else { return None };
    if !is_plain(n) {
        return None;
    }
    let Some((clip, art)) = vectorcraft_doc::split_clipping_path(children) else { return Some(vec![]) };
    let paint = clip.clip_paint();
    if paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some() {
        return None;
    }
    // Deletion needs the evaluated clipping bounds. An empty evaluated region hides all art;
    // an evaluated rectangle's bounding box alone cannot prove that unwrapping preserves it. A
    // region or art too large to evaluate is not known to be empty.
    let refusals = generation_refusals();
    let evaluated = vectorcraft_render::effects::reshaped_clip_outline(clip);
    if generation_refusals() != refusals {
        return None;
    }
    let clip_box = match &evaluated {
        Some(Some((bp, _))) => match craft_geom::path::drawn_curve_bounds(bp, false) {
            Some(b) => b,
            None => return Some(vec![]),
        },
        Some(None) => return Some(vec![]),
        None if !clip.has_clip_shapes() || has_no_segments(clip) => return Some(vec![]),
        None => clip.clip_box(Some(&cx.symbols))?,
    };
    // Each object's own box, and that of what its live effects draw.
    let boxes: Vec<Rect> = art.clone().flat_map(|a| [a.visual_bounds_with(&cx.symbols), drawn_box(cx, a)]).flatten().collect();
    let clear = |region: Rect| !boxes.iter().any(|b| meets(region, *b));
    let away = clear(clip_box) && (evaluated.is_some() || stray_boxes(clip).into_iter().all(clear));
    let whole = !away && evaluated.is_none() && is_rectangle(clip) && boxes.iter().all(|b| inside(*b, clip_box.inflate(1e-6, 1e-6)));
    if !(away || whole) || art.clone().any(|a| holds_unmeasured_clip(cx, a)) || refused_since(cx, refusals, n) {
        return None;
    }
    Some(if whole { art.map(|a| (**a).clone()).collect() } else { vec![] })
}

/// Is `n` a path without segments, as a lone anchor is, or a compound path, group or layer of such
/// paths? It clips to nothing, though its box holds the points of its anchors.
fn has_no_segments(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { path, .. } => path.subpaths.iter().all(|sp| sp.segment_count() == 0),
        NodeKind::Compound { children, .. } | NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            children.iter().all(|c| has_no_segments(c))
        }
        _ => false,
    }
}

/// Is `n` a path drawing a square-to-the-page rectangle: four corners on its bounds, no curves?
fn is_rectangle(n: &Node) -> bool {
    let NodeKind::Path { path, .. } = &n.kind else { return false };
    let (Some(b), [sp]) = (path.bounds(), path.subpaths.as_slice()) else { return false };
    let corner = |p: Point| ((p.x - b.x0).abs() < 1e-6 || (p.x - b.x1).abs() < 1e-6) && ((p.y - b.y0).abs() < 1e-6 || (p.y - b.y1).abs() < 1e-6);
    sp.closed && sp.anchors.len() == 4 && sp.anchors.iter().all(|a| !a.has_in() && !a.has_out() && corner(a.p))
}

#[cfg(any(test, feature = "test-access"))]
thread_local! {
    /// Tests: how many scope roots [`replace_roots`] looked at on this thread.
    pub static ROOTS_SEEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The scope's objects after a pass replaced `found`: each found object gives way to the ids of
/// what replaces it, in its place, and the others keep their order. An id that `roots` lists more
/// than once is replaced at its first places, once for each time `found` lists it. One walk of
/// `roots`.
pub fn replace_roots(roots: &[NodeId], found: &[(NodeId, Vec<Node>)]) -> Vec<NodeId> {
    let mut with: HashMap<NodeId, (&[Node], usize)> = HashMap::with_capacity(found.len());
    for (id, nodes) in found {
        with.entry(*id).or_insert((nodes.as_slice(), 0)).1 += 1;
    }
    let mut out = Vec::with_capacity(roots.len());
    for r in roots {
        #[cfg(any(test, feature = "test-access"))]
        ROOTS_SEEN.set(ROOTS_SEEN.get() + 1);
        match with.get_mut(r) {
            Some((nodes, left)) if *left > 0 => {
                *left -= 1;
                out.extend(nodes.iter().map(|n| n.id));
            }
            _ => out.push(*r),
        }
    }
    out
}

/// Run `f` on a copy of each path in scope (not guides), and keep the copies it changed: `f`
/// returns how many issues it fixed.
pub fn reshape(d: &mut Document, scope: &Scope, f: impl Fn(&Node, &mut PathData) -> usize) -> Result<Outcome> {
    let changed: Vec<(NodeId, PathData, usize)> = objects(d, scope)
        .into_iter()
        .filter_map(|(n, _)| {
            let NodeKind::Path { path, guide: false, .. } = &n.kind else { return None };
            let mut p = path.clone();
            let k = f(n, &mut p);
            (k > 0).then_some((n.id, p, k))
        })
        .collect();
    let mut out = Outcome::default();
    for (id, p, k) in changed {
        set_path(d, id, p);
        out.count += k;
        out.ids.push(id);
    }
    Ok(out)
}

/// [`reshape`] with `f` on each subpath. `f` returns where each anchor the subpath had is now
/// (`None` for one that is gone); each anchor fewer is one issue fixed, and the selected anchors
/// and the key anchor of the paths follow their points.
pub fn renumber(d: &mut Document, sel: &mut Selection, scope: &Scope, f: impl Fn(&mut SubPath) -> Vec<Option<usize>>) -> Result<Outcome> {
    let numbers = RefCell::new(vec![]);
    let out = reshape(d, scope, |n, p| {
        let before = p.anchor_count();
        let to: Vec<Vec<Option<usize>>> = p.subpaths.iter_mut().map(&f).collect();
        let fixed = before - p.anchor_count();
        if fixed > 0 {
            numbers.borrow_mut().push((n.id, to));
        }
        fixed
    })?;
    for (id, to) in numbers.into_inner() {
        if let Some(path) = d.node(id).and_then(Node::path_data) {
            sel.renumber_anchors(id, &to, path);
        }
    }
    Ok(out)
}

/// Give path `id` the geometry `p` (it stops being a live shape).
pub fn set_path(d: &mut Document, id: NodeId, p: PathData) {
    let Some(n) = d.node_mut(id) else { return };
    CustomShape::anchors_edited(n);
    if let NodeKind::Path { path, live, .. } = &mut n.kind {
        *path = p;
        *live = None;
    }
}

/// Nearly Coincident Anchors: anchors of the paths in scope within [`NEAR`] of one another (but
/// not neighbours on one path, which Duplicate Anchors merges) move onto the first of them.
pub fn near_points(d: &mut Document, scope: &Scope) -> Result<Outcome> {
    // Each anchor: (path, subpath, anchor, its subpath's length and closedness).
    let mut refs: Vec<(NodeId, usize, usize, usize, bool)> = vec![];
    let mut points: Vec<Point> = vec![];
    for (n, _) in objects(d, scope) {
        let NodeKind::Path { path, guide: false, .. } = &n.kind else { continue };
        for (si, sp) in path.subpaths.iter().enumerate() {
            for (ai, a) in sp.anchors.iter().enumerate().take(MAX_ANCHORS.saturating_sub(points.len())) {
                refs.push((n.id, si, ai, sp.anchors.len(), sp.closed));
                points.push(a.p);
            }
        }
    }
    let neighbours = |i: usize, j: usize| {
        let (Some(a), Some(b)) = (refs.get(i), refs.get(j)) else { return false };
        let gap = a.2.abs_diff(b.2);
        a.0 == b.0 && a.1 == b.1 && (gap == 1 || (a.4 && gap + 1 == a.3))
    };
    let mut moves: HashMap<NodeId, Vec<(usize, usize, Point)>> = HashMap::new();
    let mut count = 0;
    for group in po::near_point_groups(&points, NEAR, neighbours) {
        let Some(&to) = group.first().and_then(|&i| points.get(i)) else { continue };
        for &i in &group {
            if let (Some(&(id, si, ai, ..)), Some(&p)) = (refs.get(i), points.get(i))
                && p != to
            {
                moves.entry(id).or_default().push((si, ai, to));
                count += 1;
            }
        }
    }
    let mut ids: Vec<NodeId> = moves.keys().copied().collect();
    ids.sort_unstable();
    for id in &ids {
        let Some(mut p) = d.node(*id).and_then(Node::path_data).cloned() else { continue };
        for &(si, ai, to) in moves.get(id).into_iter().flatten() {
            if let Some(a) = p.anchor_mut(si, ai) {
                a.translate(to - a.p);
            }
        }
        set_path(d, *id, p);
    }
    Ok(Outcome { count, ids, artboards: vec![] })
}
