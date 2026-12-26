//! Document Health Check: the kinds of issue Artwork Cleanup looks for, and how each is fixed. A
//! check runs a kind's fix on a copy of the document, so what a check finds is what Fix changes.

use std::cell::RefCell;
use std::collections::HashSet;

use craft_geom::{PathData, SubPath};
use craft_pathops::addons as po;
use vectorcraft_doc::appearance::AppearanceItem;
use vectorcraft_doc::live::generation_refusals;
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind, Selection};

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
            Kind::FilledOpenPaths => reshape(d, scope, close_filled),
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
    }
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
