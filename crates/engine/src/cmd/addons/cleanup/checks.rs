//! Document Health Check: the kinds of issue Artwork Cleanup looks for, and how each is fixed. A
//! check runs a kind's fix on a copy of the document, so what a check finds is what Fix changes.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{PathData, Point, Rect, Shape, SubPath};
use craft_pathops::addons as po;
use vectorcraft_color::BlendMode;
use vectorcraft_doc::appearance::AppearanceItem;
use vectorcraft_doc::live::{generation_refusals, is_live};
use vectorcraft_doc::repeater_template::template_name_in;
use vectorcraft_doc::{Appearance, Document, Knockout, Node, NodeExtras, NodeId, NodeKind, RepeatKind, RepeatSpec, Selection, SymbolBoxes};
use vectorcraft_tools::addons::box3d::CustomShape;

use super::super::super::edit::outermost;
use super::super::super::layer::{empty_artboards, remove_artboards};
use crate::Result;

/// Sine of the turn below which an anchor on a straight run is collinear.
const COLLINEAR: f64 = 0.005;
/// Distance (pt) within which anchors coincide, handles are tiny and path ends meet.
const NEAR: f64 = 0.01;
/// Most objects a check looks at; the rest of a larger document is left as it is.
pub(super) const MAX_OBJECTS: usize = 250_000;
/// Most anchors Near Anchors compares.
const MAX_ANCHORS: usize = 1_000_000;
/// Most rounds of unwrapping nested groups.
const MAX_PASSES: usize = 64;

/// One kind of issue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    EmptyText,
    StrayPoints,
    Unpainted,
    ZeroOpacity,
    DuplicateObjects,
    OffArtboard,
    DuplicateAnchors,
    TinyHandles,
    CollinearAnchors,
    NearPoints,
    NearlyClosed,
    FilledOpenPaths,
    NeedlessClipGroups,
    NeedlessCompounds,
    NeedlessGroups,
    EmptyArtboards,
}

impl Kind {
    /// Every kind, in the order Fix runs them (removing art first can leave groups to unwrap).
    pub(super) const ALL: [Kind; 16] = [
        Kind::EmptyText,
        Kind::StrayPoints,
        Kind::Unpainted,
        Kind::ZeroOpacity,
        Kind::DuplicateObjects,
        Kind::OffArtboard,
        Kind::DuplicateAnchors,
        Kind::TinyHandles,
        Kind::CollinearAnchors,
        Kind::NearPoints,
        Kind::NearlyClosed,
        Kind::FilledOpenPaths,
        Kind::NeedlessClipGroups,
        Kind::NeedlessCompounds,
        Kind::NeedlessGroups,
        Kind::EmptyArtboards,
    ];

    /// (id, label) of the kind.
    fn names(self) -> (&'static str, &'static str) {
        match self {
            Kind::EmptyText => ("emptyText", "Empty Text"),
            Kind::StrayPoints => ("strayPoints", "Stray Points"),
            Kind::Unpainted => ("unpainted", "Unpainted Objects"),
            Kind::ZeroOpacity => ("zeroOpacity", "Zero-Opacity Objects"),
            Kind::DuplicateObjects => ("duplicateObjects", "Duplicate Objects"),
            Kind::OffArtboard => ("offArtboard", "Off-Artboard Art"),
            Kind::DuplicateAnchors => ("duplicateAnchors", "Duplicate Anchors"),
            Kind::TinyHandles => ("tinyHandles", "Tiny Handles"),
            Kind::CollinearAnchors => ("collinearAnchors", "Collinear Anchors"),
            Kind::NearPoints => ("nearPoints", "Nearly Coincident Anchors"),
            Kind::NearlyClosed => ("nearlyClosed", "Nearly Closed Paths"),
            Kind::FilledOpenPaths => ("filledOpenPaths", "Filled Open Paths"),
            Kind::NeedlessClipGroups => ("needlessClipGroups", "Needless Clipping Groups"),
            Kind::NeedlessCompounds => ("needlessCompounds", "Needless Compound Paths"),
            Kind::NeedlessGroups => ("needlessGroups", "Needless Groups"),
            Kind::EmptyArtboards => ("emptyArtboards", "Empty Artboards"),
        }
    }

    pub(super) fn id(self) -> &'static str {
        self.names().0
    }

    pub(super) fn label(self) -> &'static str {
        self.names().1
    }

    pub(super) fn parse(id: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.id() == id)
    }

    /// Fix this kind of issue in `scope` of `d` → what changed.
    pub(super) fn fix(self, d: &mut Document, sel: &mut Selection, scope: &mut Scope) -> Result<Outcome> {
        match self {
            Kind::DuplicateAnchors => renumber(d, sel, scope, |sp| po::merge_duplicate_anchors_mapped(sp, NEAR).into_iter().map(Some).collect()),
            Kind::TinyHandles => reshape(d, scope, |_, p| p.subpaths.iter_mut().map(|sp| po::retract_tiny_handles(sp, NEAR)).sum()),
            Kind::CollinearAnchors => renumber(d, sel, scope, |sp| po::remove_collinear_anchors_mapped(sp, COLLINEAR)),
            Kind::NearlyClosed => renumber(d, sel, scope, close_ends),
            // Closing a path whose fill Don't Fill Open Paths keeps from drawing would make it draw.
            Kind::FilledOpenPaths => {
                let hidden: HashSet<NodeId> = objects(d, scope).iter().map(|(n, _)| n.id).filter(|id| d.hides_open_fill_of(*id)).collect();
                reshape(d, scope, |n, p| if hidden.contains(&n.id) { 0 } else { close_filled(n, p) })
            }
            Kind::NearPoints => near_points(d, scope),
            Kind::EmptyArtboards => artboards(d, sel, scope),
            _ => restructure(d, scope, self),
        }
    }

    /// What replaces object `n` (at `place`) when it is this kind of issue: nothing to remove it,
    /// its members to unwrap it. `None` when it isn't one.
    fn replacement(self, cx: &Context, n: &Node, place: Place) -> Option<Vec<Node>> {
        let removable = !place.clips && !is_guide_or_clip(n);
        let gone = |is: bool| is.then(Vec::new);
        match self {
            Kind::EmptyText => gone(removable && matches!(&n.kind, NodeKind::Text(t) if t.plain_text().trim().is_empty())),
            Kind::StrayPoints => gone(removable && matches!(&n.kind, NodeKind::Path { path, .. } if path.anchor_count() <= 1)),
            Kind::Unpainted => gone(removable && !place.in_compound && is_shape(n) && !is_painted(&n.appearance)),
            Kind::ZeroOpacity => gone(removable && !place.in_compound && n.opacity <= 0.0),
            Kind::DuplicateObjects => gone(removable && duplicates_the_one_below(cx.d, n)),
            Kind::OffArtboard => gone(place.top && removable && off_artboards(cx, n)),
            // Without a clipping path, the first object it clips would become the clipping path, and
            // a member on its own could clip or paint what the group around it did not.
            Kind::NeedlessGroups if !place.clips => needless_group(n),
            Kind::NeedlessCompounds => needless_compound(n).filter(|left| !place.clips || !left.is_empty()),
            Kind::NeedlessClipGroups if !place.clips => needless_clip_group(cx, n),
            _ => None,
        }
        .filter(|left| !is_repeater_boundary(cx, n) && (left.is_empty() || !unwrapping_changes_sources(cx, n, left)))
    }
}

/// The Repeat that `n` is a shape of.
fn repeat_around<'a>(cx: &Context<'a>, n: &Node) -> Option<&'a RepeatSpec> {
    match &cx.d.node(cx.d.parent_of(n.id)?)?.kind {
        NodeKind::Repeat(spec) => Some(spec),
        _ => None,
    }
}

/// Is `n` the boundary of a Repeater? The document refuses to remove or replace one, also by a path,
/// so it is no issue to fix.
fn is_repeater_boundary(cx: &Context, n: &Node) -> bool {
    repeat_around(cx, n).and_then(RepeatSpec::boundary).is_some_and(|b| b.id == n.id)
}

/// Does putting `left` in the place of `n` change what the Template Repeater around `n` can place? It
/// places a source by its name and fits its box to the area
/// ([`vectorcraft_doc::RepeatSpec::as_template_source`]). When `n` is a source, `left` has to be one
/// source for the same area with the same box, and otherwise `left` can hold no source, also when
/// another shape fills the area now. An object whose unwrapping changes the sources is not needless,
/// and neither is one that has an area's name but no box to place ([`named_for_an_area`]).
fn unwrapping_changes_sources(cx: &Context, n: &Node, left: &[Node]) -> bool {
    let Some(spec) = repeat_around(cx, n).filter(|spec| spec.template_layout()) else { return false };
    let source = |node: &Node| spec.as_template_source(&Arc::new(node.clone()), &cx.symbols);
    match (source(n), left) {
        (None, left) => named_for_an_area(cx, spec, n) || left.iter().any(|l| source(l).is_some()),
        // The box is not known.
        (Some((_, None)), _) => true,
        // The Repeater fits a clip group by its clipping path, which the art on its own would lose.
        (Some(_), _) if matches!(n.kind, NodeKind::Group { clip: true, .. }) => true,
        (placed, [one]) => source(one) != placed,
        _ => true,
    }
}

/// Does `n` have the name of an area of `spec`, the Template Repeater around it?
fn named_for_an_area(cx: &Context, spec: &RepeatSpec, n: &Node) -> bool {
    let RepeatKind::Repeater(grid) = &spec.kind else { return false };
    let Some(name) = template_name_in(n, Some(cx.d)) else { return false };
    grid.template.as_deref().is_some_and(|t| t.areas().iter().any(|area| area.name == name))
}

/// What a fix changed (or a check found): how many issues, the objects they are on and the
/// artboards (by index) they are.
#[derive(Clone, Debug, Default)]
pub(super) struct Outcome {
    pub count: usize,
    pub ids: Vec<NodeId>,
    pub artboards: Vec<usize>,
}

/// What a check looks at: the whole document, or the objects given and what is inside them.
#[derive(Clone, Debug)]
pub(super) enum Scope {
    Document,
    Objects(Vec<NodeId>),
}

/// Where an object sits.
#[derive(Clone, Copy, Default)]
struct Place {
    /// A member of a compound path.
    in_compound: bool,
    /// Geometry of the clipping path of a group or layer, including descendants.
    clips: bool,
    /// A top-level object of the scope (on a layer, or given).
    top: bool,
}

/// The document a pass looks at, with its symbols measured once.
struct Context<'a> {
    d: &'a Document,
    symbols: SymbolBoxes<'a>,
    /// The symbols looked at so far, and whether [`holds_unmeasured_clip`] is true of each one's art.
    unmeasured: RefCell<HashMap<String, bool>>,
    /// [`generation_refusals`] when the pass began.
    refusals: u64,
}

/// The visible, unlocked objects in `scope` with where they sit, in paint order: groups, layers,
/// clip groups and compound paths are looked into; live and generated art (blends, envelopes,
/// graphs, symbols…) is taken as it is.
fn objects<'a>(d: &'a Document, scope: &Scope) -> Vec<(&'a Node, Place)> {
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
    let inner = |clip: bool, i: usize, top: bool| Place { clips: place.clips || clip && i == 0, top, in_compound: false };
    match &n.kind {
        // A layer's objects are top-level ones.
        NodeKind::Layer { children, clip, .. } => children.iter().enumerate().for_each(|(i, c)| visit(c, inner(*clip, i, true), out)),
        NodeKind::Group { children, clip } if !is_generated(n) => {
            out.push((n, place));
            children.iter().enumerate().for_each(|(i, c)| visit(c, inner(*clip, i, false), out));
        }
        NodeKind::Compound { children, .. } => {
            out.push((n, place));
            children.iter().for_each(|c| visit(c, Place { in_compound: true, clips: place.clips, ..Place::default() }, out));
        }
        _ => out.push((n, place)),
    }
}

/// Is `id` inside the clipping geometry of a group or layer?
fn is_clipping_path(d: &Document, id: NodeId) -> bool {
    d.ancestry(id)
        .unwrap_or_default()
        .iter()
        .any(|id| d.position(*id).is_some_and(|(parent, i, _)| i == 0 && parent.and_then(|p| d.node(p)).is_some_and(Node::clips)))
}

/// A group that stands for live or generated art: its members aren't loose art to clean.
fn is_generated(n: &Node) -> bool {
    let e = n.extras();
    e.graph.is_some() || e.shaper.is_some() || e.dimension.is_some() || e.objects_on_path.is_some() || e.live_paint_gaps.is_some() || e.compound_shape
}

fn is_guide_or_clip(n: &Node) -> bool {
    n.is_guide() || matches!(n.kind, NodeKind::Path { clipping: true, .. })
}

fn is_shape(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
}

fn is_painted(a: &Appearance) -> bool {
    a.items.iter().any(|i| match i {
        AppearanceItem::Fill(f) => f.visible && !f.paint.is_none(),
        AppearanceItem::Stroke(s) => s.visible && !s.paint.is_none() && s.width > 0.0,
    })
}

/// A container with nothing of its own to show: full opacity, normal blending, no fill, stroke,
/// effect, mask, knockout or anything else attached. Clipping and mesh expansion history
/// by themselves do not draw anything.
fn is_plain(n: &Node) -> bool {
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
fn duplicates_the_one_below(d: &Document, n: &Node) -> bool {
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
    })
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

fn meets(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

/// Does `n` lie wholly off every artboard (a document without artboards has none off them)? Not when
/// live art too large to evaluate leaves what it draws unknown.
fn off_artboards(cx: &Context, n: &Node) -> bool {
    let refusals = generation_refusals();
    // As Delete Empty Artboards measures: a millionth of a point covers rounding at the edges.
    let off = |b| !cx.d.artboards.iter().any(|a| meets(a.rect.inflate(1e-6, 1e-6), b));
    !cx.d.artboards.is_empty()
        && n.visual_bounds_with(&cx.symbols).is_some_and(off)
        && drawn_box(cx, n).is_none_or(off)
        && !holds_unmeasured_clip(cx, n)
        && !refused_since(cx, refusals, n)
}

/// Was some live art of `n` too large to evaluate, counting the refusals ([`generation_refusals`])
/// since there were `refusals`? The measurements of a symbol are kept for all its instances, so a
/// refusal anywhere in the pass counts for an object that holds an instance.
fn refused_since(cx: &Context, refusals: u64, n: &Node) -> bool {
    fn holds_instance(n: &Node) -> bool {
        matches!(n.kind, NodeKind::SymbolInstance { .. }) || n.children().is_some_and(|c| c.iter().any(|c| holds_instance(c)))
    }
    let now = generation_refusals();
    now != refusals || (now != cx.refusals && holds_instance(n))
}

/// A box around what `n` draws with its live effects, which can be away from its own box. The
/// clip groups in its plain groups are measured by the regions they show, with the effects on their
/// clipping paths and by the glyphs of the type that clips, and by what those clipping paths paint.
fn drawn_box(cx: &Context, n: &Node) -> Option<Rect> {
    let children = match &n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children,
        _ => return vectorcraft_render::drawn_bounds_with(&cx.symbols, n),
    };
    if n.clips() || has_look(n) {
        let own = vectorcraft_render::drawn_bounds_with(&cx.symbols, n);
        let clip = children.first().filter(|clip| n.clips() && moves_clip(clip));
        let region = clip.and_then(|clip| vectorcraft_render::effects::clip_outline(clip));
        let region = region.filter(|(path, _)| !path.elements().is_empty()).map(|(path, _)| path.bounding_box());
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
fn holds_unmeasured_clip(cx: &Context, n: &Node) -> bool {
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
            return moved && children.first().is_some_and(|clip| moves_clip(clip));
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

/// A plain group of one member or none: its member, or nothing.
fn needless_group(n: &Node) -> Option<Vec<Node>> {
    let NodeKind::Group { children, clip: false } = &n.kind else { return None };
    (children.len() <= 1 && is_plain(n)).then(|| children.iter().map(|c| (**c).clone()).collect())
}

/// A compound path of one path or none: that path, shown and painted as the compound was, or
/// nothing.
fn needless_compound(n: &Node) -> Option<Vec<Node>> {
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
fn needless_clip_group(cx: &Context, n: &Node) -> Option<Vec<Node>> {
    let NodeKind::Group { children, clip: true } = &n.kind else { return None };
    if !is_plain(n) {
        return None;
    }
    let Some((clip, art)) = children.split_first() else { return Some(vec![]) };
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
        Some(Some((bp, _))) => bp.bounding_box(),
        Some(None) => return Some(vec![]),
        None if !clip.has_clip_shapes() => return Some(vec![]),
        None => clip.clip_box(Some(&cx.symbols))?,
    };
    // Each object's own box, and that of what its live effects draw.
    let boxes: Vec<Rect> = art.iter().flat_map(|a| [a.visual_bounds_with(&cx.symbols), drawn_box(cx, a)]).flatten().collect();
    let clear = |region: Rect| !boxes.iter().any(|b| meets(region, *b));
    let away = clear(clip_box) && (evaluated.is_some() || stray_boxes(clip).into_iter().all(clear));
    let whole = !away && evaluated.is_none() && is_rectangle(clip) && boxes.iter().all(|b| inside(*b, clip_box.inflate(1e-6, 1e-6)));
    if !(away || whole) || art.iter().any(|a| holds_unmeasured_clip(cx, a)) || refused_since(cx, refusals, n) {
        return None;
    }
    Some(if whole { art.iter().map(|a| (**a).clone()).collect() } else { vec![] })
}

/// Is `n` a path drawing a square-to-the-page rectangle: four corners on its bounds, no curves?
fn is_rectangle(n: &Node) -> bool {
    let NodeKind::Path { path, .. } = &n.kind else { return false };
    let (Some(b), [sp]) = (path.bounds(), path.subpaths.as_slice()) else { return false };
    let corner = |p: Point| ((p.x - b.x0).abs() < 1e-6 || (p.x - b.x1).abs() < 1e-6) && ((p.y - b.y0).abs() < 1e-6 || (p.y - b.y1).abs() < 1e-6);
    sp.closed && sp.anchors.len() == 4 && sp.anchors.iter().all(|a| !a.has_in() && !a.has_out() && corner(a.p))
}

/// Replace the objects with this kind of issue (the outermost ones each round, until none is
/// left) by what [`Kind::replacement`] gives.
fn restructure(d: &mut Document, scope: &mut Scope, kind: Kind) -> Result<Outcome> {
    let mut out = Outcome::default();
    for _ in 0..MAX_PASSES {
        let found: Vec<(NodeId, Vec<Node>)> = {
            let d: &Document = d;
            let cx = Context { d, symbols: d.symbol_boxes(), unmeasured: RefCell::default(), refusals: generation_refusals() };
            let all: Vec<(NodeId, Vec<Node>)> =
                objects(d, scope).into_iter().filter_map(|(n, pl)| Some((n.id, kind.replacement(&cx, n, pl)?))).collect();
            let keep: HashSet<NodeId> = outermost(d, all.iter().map(|(id, _)| *id).collect()).into_iter().collect();
            all.into_iter().filter(|(id, _)| keep.contains(id)).collect()
        };
        if found.is_empty() {
            break;
        }
        if let Scope::Objects(roots) = scope {
            *roots = replace_roots(roots, &found);
        }
        out.ids.extend(found.iter().map(|(id, _)| *id));
        d.insert_beside(found, true)?;
    }
    out.count = out.ids.len();
    Ok(out)
}

#[cfg(test)]
thread_local! {
    /// Tests: how many scope roots [`replace_roots`] looked at on this thread.
    pub(super) static ROOTS_SEEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The scope's objects after a pass replaced `found`: each found object gives way to the ids of
/// what replaces it, in its place, and the others keep their order. An id that `roots` lists more
/// than once is replaced at its first places, once for each time `found` lists it. One walk of
/// `roots`.
pub(super) fn replace_roots(roots: &[NodeId], found: &[(NodeId, Vec<Node>)]) -> Vec<NodeId> {
    let mut with: HashMap<NodeId, (&[Node], usize)> = HashMap::with_capacity(found.len());
    for (id, nodes) in found {
        with.entry(*id).or_insert((nodes.as_slice(), 0)).1 += 1;
    }
    let mut out = Vec::with_capacity(roots.len());
    for r in roots {
        #[cfg(test)]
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
fn reshape(d: &mut Document, scope: &Scope, f: impl Fn(&Node, &mut PathData) -> usize) -> Result<Outcome> {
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
fn renumber(d: &mut Document, sel: &mut Selection, scope: &Scope, f: impl Fn(&mut SubPath) -> Vec<Option<usize>>) -> Result<Outcome> {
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

/// Nearly Closed Paths: close `sp` when its ends meet, its last anchor going to its first.
fn close_ends(sp: &mut SubPath) -> Vec<Option<usize>> {
    let mut to: Vec<Option<usize>> = (0..sp.anchors.len()).map(Some).collect();
    if po::close_nearly_closed(sp, NEAR)
        && let Some(last) = to.last_mut()
    {
        *last = Some(0);
    }
    to
}

/// Give path `id` the geometry `p` (it stops being a live shape).
pub(super) fn set_path(d: &mut Document, id: NodeId, p: PathData) {
    let Some(n) = d.node_mut(id) else { return };
    CustomShape::anchors_edited(n);
    if let NodeKind::Path { path, live, .. } = &mut n.kind {
        *path = p;
        *live = None;
    }
}

/// Filled Open Paths: close the open subpaths of a path with a fill and no stroke.
fn close_filled(n: &Node, p: &mut PathData) -> usize {
    let items = &n.appearance.items;
    let filled = items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if f.visible && !f.paint.is_none()));
    let stroked = items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none() && s.width > 0.0));
    if !filled || stroked {
        return 0;
    }
    let mut count = 0;
    for sp in p.subpaths.iter_mut().filter(|sp| !sp.closed && sp.anchors.len() >= 2) {
        sp.closed = true;
        count += 1;
    }
    count
}

/// Nearly Coincident Anchors: anchors of the paths in scope within [`NEAR`] of one another (but
/// not neighbours on one path, which Duplicate Anchors merges) move onto the first of them.
fn near_points(d: &mut Document, scope: &Scope) -> Result<Outcome> {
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

/// Empty Artboards: the artboards with no art on them (as Delete Empty Artboards finds them),
/// deleted with their guides. Only a check of the whole document looks at artboards.
fn artboards(d: &mut Document, sel: &mut Selection, scope: &Scope) -> Result<Outcome> {
    let Scope::Document = scope else { return Ok(Outcome::default()) };
    let empty = empty_artboards(d);
    if empty.is_empty() {
        return Ok(Outcome::default());
    }
    remove_artboards(d, sel, &empty)?;
    Ok(Outcome { count: empty.len(), ids: vec![], artboards: empty })
}
