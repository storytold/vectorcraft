//! Document Health Check: the kinds of issue Artwork Cleanup looks for, and how each is fixed. A
//! check runs a kind's fix on a copy of the document, so what a check finds is what Fix changes.

use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::{PathData, SubPath};
use craft_pathops::addons as po;
use vectorcraft_doc::appearance::AppearanceItem;
use vectorcraft_doc::live::generation_refusals;
use vectorcraft_doc::repeater_template::template_name_in;
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind, RepeatKind, RepeatSpec, Selection};

use super::super::super::edit::outermost;
use super::super::super::layer::{empty_artboards, remove_artboards};
use crate::Result;

use vectorcraft_addons::cleanup::checks::{
    Context, NEAR, Place, drawn_box, duplicates_the_one_below, holds_unmeasured_clip, is_plain, meets, near_points, needless_clip_group,
    needless_compound, objects, refused_since, renumber, reshape,
};
pub(super) use vectorcraft_addons::cleanup::checks::{MAX_OBJECTS, Outcome, Scope, replace_roots, set_path};

/// Sine of the turn below which an anchor on a straight run is collinear.
const COLLINEAR: f64 = 0.005;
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
    let Some(name) = template_name_in(n, |symbol| cx.symbols.base_symbol(symbol)) else { return false };
    grid.template.as_deref().is_some_and(|t| t.areas().iter().any(|area| area.name == name))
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
        // A painted clipping path's brush can reach past its plain stroke, onto an artboard.
        && !vectorcraft_render::brush_art_meets_with(&cx.symbols, n, |b| !off(b) && cx.clip_brush_box(n, b).is_some_and(|clipped| !off(clipped)))
        && !refused_since(cx, refusals, n)
}

/// A plain group of one member or none: its member, or nothing.
fn needless_group(n: &Node) -> Option<Vec<Node>> {
    let NodeKind::Group { children, clip: false } = &n.kind else { return None };
    (children.len() <= 1 && is_plain(n)).then(|| children.iter().map(|c| (**c).clone()).collect())
}

/// Replace the objects with this kind of issue (the outermost ones each round, until none is
/// left) by what [`Kind::replacement`] gives.
fn restructure(d: &mut Document, scope: &mut Scope, kind: Kind) -> Result<Outcome> {
    let mut out = Outcome::default();
    for _ in 0..MAX_PASSES {
        let found: Vec<(NodeId, Vec<Node>)> = {
            let d: &Document = d;
            let cx = Context::new(d);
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

/// Filled Open Paths: close the open subpaths of a path with a fill and no stroke by the straight line
/// that the fill already ends at.
fn close_filled(n: &Node, p: &mut PathData) -> usize {
    let items = &n.appearance.items;
    let filled = items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if f.visible && !f.paint.is_none()));
    let stroked = items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none() && s.width > 0.0));
    if !filled || stroked {
        return 0;
    }
    let mut count = 0;
    for sp in p.subpaths.iter_mut().filter(|sp| !sp.closed && sp.anchors.len() >= 2) {
        *sp = sp.closed_for_fill();
        count += 1;
    }
    count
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
