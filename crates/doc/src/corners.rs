//! Live Corners on any path: the corners of its uncut outline (a live rectangle's or polygon's, a
//! live path's, or a plain path's own), each one's radius and kind, and the anchors of the path as
//! drawn that belong to each. [`set_corners`] edits them.

use std::borrow::Cow;
use std::collections::BTreeSet;

use craft_geom::corners::{Corner, cut_corners, fitted_radii, path_corners};
use craft_geom::kurbo::ParamCurveNearest;
use craft_geom::shapes::{self, CornerKind};
use craft_geom::{Affine, ParamCurve, PathData, Point, Rect, SubPath};

use crate::node::{LiveShape, Node, NodeKind};
use crate::selection::AnchorRef;

mod recover;

/// Stored corner radii as document lengths for cutting and display (fractions when `relative`).
pub fn resolve_stored_radii(base: &PathData, stored: &[f64], relative: bool) -> Vec<f64> {
    if !relative {
        return stored.to_vec();
    }
    let corners = path_corners(base);
    let mut out = stored.to_vec();
    out.resize(base.anchor_count(), 0.0);
    for c in corners {
        if let Some(r) = out.get_mut(c.index) {
            *r = (*r).clamp(0.0, 1.0) * c.max_radius();
        }
    }
    out
}

fn dormant_radius_scale(base: &PathData) -> f64 {
    base.length().max(1e-12)
}

/// Turn stored absolute radii into fractions of each corner's maximum, or the other way.
/// Anchors without a cuttable corner use the outline's length (at least 1e-12 document units).
/// Their fractions are not capped at 1.
/// When an anchor edit straightens or bends a corner, [`edit_corner_anchors`] converts its
/// radius between these reference lengths, preserving its document length at that edit.
pub fn convert_radii_relative(live: &mut LiveShape, relative: bool) {
    if live.radii_relative() == relative {
        return;
    }
    let shear = live.sheared_rectangle_outline();
    let scale = shear.as_ref().map_or(1.0, |(_, scale)| *scale);
    let base = if let Some((base, _)) = shear {
        base
    } else {
        match live {
            LiveShape::Rectangle { w, h, .. } => shapes::rectangle(Rect::new(0.0, 0.0, *w, *h)),
            LiveShape::Polygon { .. } | LiveShape::Star { .. } | LiveShape::Figure { .. } => live.polygon_outline(),
            LiveShape::Path { base, .. } => base.clone(),
            LiveShape::Ellipse { .. } | LiveShape::Line { .. } => return,
        }
    };
    let corners = path_corners(&base);
    let dormant_scale = dormant_radius_scale(&base);
    let radii: &mut [f64] = match live {
        LiveShape::Rectangle { radii, .. } => radii,
        LiveShape::Polygon { radii, .. } | LiveShape::Star { radii, .. } | LiveShape::Figure { radii, .. } => radii,
        LiveShape::Path { radii, .. } => radii,
        LiveShape::Ellipse { .. } | LiveShape::Line { .. } => return,
    };
    for (index, r) in radii.iter_mut().enumerate() {
        let corner = corners.binary_search_by_key(&index, |c| c.index).ok().map(|i| &corners[i]);
        let max = corner.map_or(dormant_scale, Corner::max_radius) / scale;
        if relative {
            if max > 0.0 {
                *r = if corner.is_some() { (*r / max).clamp(0.0, 1.0) } else { (*r / max).max(0.0) };
            }
        } else {
            *r = if corner.is_some() { (*r).clamp(0.0, 1.0) } else { (*r).max(0.0) } * max;
        }
    }
    match live {
        LiveShape::Rectangle { radii_relative: rel, .. }
        | LiveShape::Polygon { radii_relative: rel, .. }
        | LiveShape::Star { radii_relative: rel, .. }
        | LiveShape::Figure { radii_relative: rel, .. }
        | LiveShape::Path { radii_relative: rel, .. } => {
            *rel = relative;
        }
        LiveShape::Ellipse { .. } | LiveShape::Line { .. } => {}
    }
}

/// The Live Corners of a path.
#[derive(Clone, Debug)]
pub struct LiveCorners<'a> {
    /// The path with its corners uncut, in the corners' own space: a live rectangle's (its size
    /// and radii in document units, see [`LiveShape::folded`]) for unsheared rectangles,
    /// and the document's for sheared rectangles and other paths.
    pub base: Cow<'a, PathData>,
    /// Maps `base` into the document.
    pub xf: Affine,
    /// The corners that can be cut, in anchor order ([`path_corners`] of `base`).
    pub corners: Vec<Corner>,
    radii: Vec<f64>,
    /// The radius each of `corners` is drawn with ([`fitted_radii`]).
    drawn: Vec<f64>,
    kinds: Vec<CornerKind>,
    /// Stored radii are fractions of each corner's maximum, not document lengths.
    relative: bool,
    /// For each anchor of the path as drawn (per subpath), the anchor of `base` it comes from.
    sources: Vec<Vec<usize>>,
}

impl<'a> LiveCorners<'a> {
    /// The Live Corners of `path` and its live shape; `None` for shapes without corners (ellipses,
    /// lines).
    pub fn new(path: &'a PathData, live: Option<&'a LiveShape>) -> Option<Self> {
        let (base, xf, stored, kinds, relative) = match live {
            None => (Cow::Borrowed(path), Affine::IDENTITY, vec![], vec![], false),
            Some(l @ LiveShape::Rectangle { .. }) => {
                let folded = l.folded();
                // A sheared rectangle's corners are cut on its outline in the document
                // so they are measured and shown there too (#12608).
                let shear = folded.sheared_rectangle_outline();
                let LiveShape::Rectangle { w, h, radii, kinds, radii_relative, xf } = folded else { return None };
                if let Some((base, scale)) = shear {
                    let radii = radii.map(|r| if radii_relative { r } else { r * scale });
                    return Some(Self::from_outline(Cow::Owned(base), Affine::IDENTITY, radii.to_vec(), kinds.to_vec(), radii_relative));
                }
                (Cow::Owned(shapes::rectangle(Rect::new(0.0, 0.0, w, h))), xf, radii.to_vec(), kinds.to_vec(), radii_relative)
            }
            Some(
                l @ (LiveShape::Polygon { radii, kinds, radii_relative, .. }
                | LiveShape::Star { radii, kinds, radii_relative, .. }
                | LiveShape::Figure { radii, kinds, radii_relative, .. }),
            ) => (Cow::Owned(l.polygon_outline()), Affine::IDENTITY, radii.clone(), kinds.clone(), *radii_relative),
            Some(LiveShape::Path { base, radii, kinds, radii_relative }) => {
                (Cow::Borrowed(base), Affine::IDENTITY, radii.clone(), kinds.clone(), *radii_relative)
            }
            Some(LiveShape::Ellipse { .. } | LiveShape::Line { .. }) => return None,
        };
        Some(Self::from_outline(base, xf, stored, kinds, relative))
    }

    fn from_outline(base: Cow<'a, PathData>, xf: Affine, stored: Vec<f64>, kinds: Vec<CornerKind>, relative: bool) -> Self {
        let radii = resolve_stored_radii(&base, &stored, relative);
        let sources = if radii.iter().any(|r| *r > 0.0) {
            cut_corners(&base, &radii, &kinds).1
        } else {
            let mut first = 0;
            base.subpaths
                .iter()
                .map(|sp| {
                    first += sp.anchors.len();
                    (first - sp.anchors.len()..first).collect()
                })
                .collect()
        };
        let corners = path_corners(&base);
        let drawn = fitted_radii(&corners, &radii);
        Self { corners, base, xf, radii: stored, drawn, kinds, relative, sources }
    }

    /// The Live Corners of a path object.
    pub fn of(node: &'a Node) -> Option<Self> {
        let NodeKind::Path { path, live, .. } = &node.kind else { return None };
        Self::new(path, live.as_deref())
    }

    /// The corners shown by Direct Selection, including circular corners of an expanded path.
    pub fn for_widgets(node: &'a Node) -> Option<Self> {
        let NodeKind::Path { path, live, .. } = &node.kind else { return None };
        if live.is_none()
            && let Some((base, radii)) = recover::recover_rounds(path)
        {
            return Some(Self::from_outline(Cow::Owned(base), Affine::IDENTITY, radii, Vec::new(), false));
        }
        Self::new(path, live.as_deref())
    }

    /// A live outline for circular corners recovered from a plain, expanded path.
    pub fn recover_shape(path: &PathData) -> Option<LiveShape> {
        let (base, radii) = recover::recover_rounds(path)?;
        Some(LiveShape::Path { base, radii, kinds: Vec::new(), radii_relative: false })
    }

    /// The corner at anchor `index` of `base`.
    pub fn corner(&self, index: usize) -> Option<&Corner> {
        self.corners.binary_search_by_key(&index, |c| c.index).ok().and_then(|i| self.corners.get(i))
    }

    /// Whether corner radii are stored as fractions of each corner's maximum.
    pub fn radii_relative(&self) -> bool {
        self.relative
    }

    /// The radius corner `index` is stored at: document lengths, or a fraction in 0..1 when
    /// [`LiveCorners::radii_relative`]. Dormant anchors use the reference length documented in
    /// [`convert_radii_relative`], and their fractions can exceed 1.
    pub fn radius(&self, index: usize) -> f64 {
        self.radii.get(index).copied().unwrap_or(0.0)
    }

    /// The radius corner `index` is drawn with, in document units: its own, no larger than its
    /// neighbours leave room for (0 for an anchor that is no corner).
    pub fn drawn_radius(&self, index: usize) -> f64 {
        self.corners.binary_search_by_key(&index, |c| c.index).ok().and_then(|i| self.drawn.get(i)).copied().unwrap_or(0.0)
    }
    /// The kind corner `index` is cut with.
    pub fn kind(&self, index: usize) -> CornerKind {
        self.kinds.get(index).copied().unwrap_or_default()
    }

    /// Every corner.
    pub fn all(&self) -> BTreeSet<usize> {
        self.corners.iter().map(|c| c.index).collect()
    }

    /// The corners holding one of `anchors` (of the path as drawn).
    pub fn corners_of(&self, anchors: &BTreeSet<AnchorRef>) -> BTreeSet<usize> {
        anchors.iter().filter_map(|(si, ai)| self.sources.get(*si)?.get(*ai).copied()).filter(|k| self.corner(*k).is_some()).collect()
    }

    /// The corners Live Corners edit for a selection: those holding a selected anchor when the
    /// path is partly selected (Direct Selection), else every corner.
    pub fn picked(&self, partial: Option<&BTreeSet<AnchorRef>>) -> BTreeSet<usize> {
        let picked = partial.map(|a| self.corners_of(a)).unwrap_or_default();
        if picked.is_empty() { self.all() } else { picked }
    }

    /// The anchors of the path as drawn that belong to `corners` (to keep them selected as the
    /// path changes).
    pub fn anchors_of(&self, corners: &BTreeSet<usize>) -> BTreeSet<AnchorRef> {
        let mut out = BTreeSet::new();
        for (si, from) in self.sources.iter().enumerate() {
            out.extend(from.iter().enumerate().filter(|(_, k)| corners.contains(k)).map(|(ai, _)| (si, ai)));
        }
        out
    }

    /// For each anchor of the path as drawn (per subpath), the anchor of `base` it comes from.
    pub fn sources(&self) -> &[Vec<usize>] {
        &self.sources
    }

    /// Whether `path`, the path as drawn, has the anchors [`LiveCorners::sources`] lists in each
    /// subpath. A rectangle saved with skewed corners and sheared almost flat has corners cut that
    /// its outline in the document has no room for, so its anchors can't be matched to them.
    fn lays_out(&self, path: &PathData) -> bool {
        self.sources.len() == path.subpaths.len() && self.sources.iter().zip(&path.subpaths).all(|(from, sp)| from.len() == sp.anchors.len())
    }

    /// Whether any corner has a radius stored, so the path as drawn has its corners cut (or
    /// cuts them again when an edit bends a straightened corner back).
    pub fn is_cut(&self) -> bool {
        self.radii.iter().any(|r| *r > 0.0)
    }

    /// The anchors of `base` (subpath, anchor) that `anchors` of the path as drawn come from.
    pub fn outline_anchors(&self, anchors: &BTreeSet<AnchorRef>) -> BTreeSet<AnchorRef> {
        let ks: BTreeSet<usize> = anchors.iter().filter_map(|(si, ai)| self.sources.get(*si)?.get(*ai).copied()).collect();
        let mut out = BTreeSet::new();
        let mut first = 0;
        for (si, sp) in self.base.subpaths.iter().enumerate() {
            out.extend(ks.range(first..first + sp.anchors.len()).map(|k| (si, k - first)));
            first += sp.anchors.len();
        }
        out
    }

    /// The first anchor of the path as drawn that anchor `(si, ai)` of `base` gives.
    pub fn drawn_anchor(&self, (si, ai): AnchorRef) -> Option<AnchorRef> {
        let first: usize = self.base.subpaths.get(..si)?.iter().map(|sp| sp.anchors.len()).sum();
        let k = first + ai;
        self.sources.get(si)?.iter().position(|s| *s == k).map(|drawn| (si, drawn))
    }

    /// [`LiveCorners::drawn_anchor`] of each of `anchors`, counting the subpaths' anchors once.
    pub fn drawn_anchors(&self, anchors: &BTreeSet<AnchorRef>) -> BTreeSet<AnchorRef> {
        let mut out = BTreeSet::new();
        let mut first = 0;
        for (si, sp) in self.base.subpaths.iter().enumerate() {
            let Some(sources) = self.sources.get(si) else { break };
            for &(_, ai) in anchors.range((si, 0)..(si + 1, 0)) {
                let k = first + ai;
                out.extend(sources.iter().position(|s| *s == k).map(|drawn| (si, drawn)));
            }
            first += sp.anchors.len();
        }
        out
    }

    /// The radius and kind `corners` share (each `None` when they differ, or for no corners).
    /// Radius is what was set ([`LiveCorners::radius`]: document lengths, or a fraction in 0..1
    /// when [`LiveCorners::radii_relative`]), not the fitted draw size ([`LiveCorners::drawn_radius`]).
    pub fn style(&self, corners: &BTreeSet<usize>) -> (Option<f64>, Option<CornerKind>) {
        fn shared<T: Copy>(mut it: impl Iterator<Item = T>, same: impl Fn(T, T) -> bool) -> Option<T> {
            let first = it.next()?;
            it.all(|x| same(x, first)).then_some(first)
        }
        let radius = shared(corners.iter().map(|k| self.radius(*k)), |a, b| (a - b).abs() < 1e-9);
        (radius, shared(corners.iter().map(|k| self.kind(*k)), |a, b| a == b))
    }
}

/// Set `radius` (document units; negative: 0) and/or `kind` on the `corners` (anchor indices of
/// the uncut outline, see [`LiveCorners`]) of a path and its live shape, then cut the path again.
/// A path that isn't a live shape keeps its uncut outline as a [`LiveShape::Path`], which is a
/// plain path again once no radius or nondefault corner kind is stored. A sheared rectangle cuts
/// its corners on its outline in the document, storing absolute radii in its own units.
/// A straight anchor keeps its stored radius. Ellipses and lines have no corners: they stay as they are.
pub fn set_corners(path: &mut PathData, live: &mut Option<Box<LiveShape>>, corners: &BTreeSet<usize>, radius: Option<f64>, kind: Option<CornerKind>) {
    fn edit(
        base: &PathData,
        relative: bool,
        radii: &mut [f64],
        kinds: &mut [CornerKind],
        corners: &BTreeSet<usize>,
        radius: Option<f64>,
        kind: Option<CornerKind>,
    ) {
        let corners_on_base = path_corners(base);
        for k in corners {
            if let (Some(r), Some(slot)) = (radius, radii.get_mut(*k)) {
                *slot = if relative {
                    let max = corners_on_base.iter().find(|c| c.index == *k).map(|c| c.max_radius()).unwrap_or(0.0);
                    if max > 1e-12 { (r / max).clamp(0.0, 1.0) } else { 0.0 }
                } else {
                    r.max(0.0)
                };
            }
            if let (Some(kind), Some(slot)) = (kind, kinds.get_mut(*k)) {
                *slot = kind;
            }
        }
    }
    fn trim_vec_radii(radii: &mut Vec<f64>, kinds: &mut Vec<CornerKind>) {
        if radii.iter().all(|r| *r <= 0.0) {
            radii.clear();
        }
        if kinds.iter().all(|k| *k == CornerKind::Round) {
            kinds.clear();
        }
    }
    let l = live.get_or_insert_with(|| Box::new(LiveShape::Path { base: path.clone(), radii: vec![], kinds: vec![], radii_relative: false }));
    // Radii are document lengths and corners circular, also on a rectangle from a file that kept
    // an uneven scale in its transform (#442).
    l.fold_scale();
    let relative = l.radii_relative();
    let shear = l.sheared_rectangle_outline();
    match &mut **l {
        LiveShape::Rectangle { w, h, radii, kinds, .. } => {
            let (base, scale) = shear.unwrap_or_else(|| (shapes::rectangle(Rect::new(0.0, 0.0, *w, *h)), 1.0));
            // A scale below 1 takes a huge radius past what a number holds.
            let radius = radius.map(|r| if relative { r } else { (r / scale).min(f64::MAX) });
            edit(&base, relative, radii, kinds, corners, radius, kind);
        }
        LiveShape::Polygon { radius: poly_r, sides, xf, radii, kinds, .. } => {
            let outline = shapes::polygon(Point::ZERO, *poly_r, *sides, 0.0).transformed(*xf);
            let n = *sides as usize;
            radii.resize(n, 0.0);
            kinds.resize(n, CornerKind::Round);
            edit(&outline, relative, radii, kinds, corners, radius, kind);
            trim_vec_radii(radii, kinds);
        }
        LiveShape::Star { r1, r2, points, xf, radii, kinds, .. } => {
            let outline = shapes::star(Point::ZERO, *r1, *r2, *points, 0.0).transformed(*xf);
            let n = 2 * *points as usize;
            radii.resize(n, 0.0);
            kinds.resize(n, CornerKind::Round);
            edit(&outline, relative, radii, kinds, corners, radius, kind);
            trim_vec_radii(radii, kinds);
        }
        LiveShape::Figure { figure, w, h, xf, radii, kinds, .. } => {
            let outline = figure.outline(*w, *h).transformed(*xf);
            let n = outline.anchor_count();
            radii.resize(n, 0.0);
            kinds.resize(n, CornerKind::Round);
            edit(&outline, relative, radii, kinds, corners, radius, kind);
            trim_vec_radii(radii, kinds);
        }
        LiveShape::Path { base, radii, kinds, .. } => {
            let n = base.anchor_count();
            radii.resize(n, 0.0);
            kinds.resize(n, CornerKind::Round);
            edit(base, relative, radii, kinds, corners, radius, kind);
            trim_vec_radii(radii, kinds);
        }
        LiveShape::Ellipse { .. } | LiveShape::Line { .. } => return,
    }
    match live.as_deref_mut() {
        Some(LiveShape::Path { base, radii, kinds, .. }) if radii.is_empty() && kinds.is_empty() => {
            *path = std::mem::take(base);
            *live = None;
        }
        Some(l) => *path = l.to_path(),
        None => {}
    }
}

/// Convert relative `radii` (fractions, one per anchor of the outline) after the outline changed
/// from `before` to `after`: a corner that straightened keeps its document length as a fraction of
/// `after`'s length, and a corner that bent again takes that length back as a fraction of its new
/// maximum. Other radii are left as they are.
pub fn rebase_relative_radii(before: &PathData, after: &PathData, radii: &mut [f64]) {
    let (old_corners, new_corners) = (path_corners(before), path_corners(after));
    let (old_dormant_scale, new_dormant_scale) = (dormant_radius_scale(before), dormant_radius_scale(after));
    for (index, r) in radii.iter_mut().enumerate() {
        let old = old_corners.binary_search_by_key(&index, |c| c.index).ok().map(|i| &old_corners[i]);
        let new = new_corners.binary_search_by_key(&index, |c| c.index).ok().map(|i| &new_corners[i]);
        match (old, new) {
            (Some(c), None) => *r = (*r).clamp(0.0, 1.0) * c.max_radius() / new_dormant_scale,
            (None, Some(c)) => *r = (*r * old_dormant_scale / c.max_radius()).clamp(0.0, 1.0),
            _ => {}
        }
    }
}

/// Edit the anchors of the uncut outline that `anchors` (of the path as drawn) come from, while the
/// path keeps its Live Corners: `edit` gets the outline in document space and those of its anchors,
/// and the path is cut again with the same radii and kinds. A live rectangle or polygon becomes a
/// [`LiveShape::Path`] with that outline. [`LiveCorners::sources`] before and after the edit map
/// the anchors as drawn to the corners they come from.
/// A sheared rectangle is cut again on its outline in the document, so one saved with skewed
/// corners gets circular ones.
/// Returns `None`, leaving the path unchanged, when the path has no live shape or
/// no corner with a radius, is a rectangle saved with an uneven scale or flattened, or is drawn
/// with other cuts than its live shape gives ([`LiveCorners::lays_out`]).
pub fn edit_corner_anchors(
    path: &mut PathData,
    live: &mut Option<Box<LiveShape>>,
    anchors: &BTreeSet<AnchorRef>,
    edit: impl FnOnce(&mut PathData, &BTreeSet<AnchorRef>),
) -> Option<()> {
    if live.as_deref().is_none_or(uneven_rectangle) {
        return None;
    }
    let (mut base, moved, mut radii, kinds, relative) = {
        let lc = LiveCorners::new(path, live.as_deref())?;
        // The stored radii decide, not the drawn ones: a corner the edit straightened draws no
        // arc but keeps its radius, and rounds again when a later edit bends it.
        if !lc.is_cut() || !lc.lays_out(path) {
            return None;
        }
        let moved: BTreeSet<usize> = anchors.iter().filter_map(|(si, ai)| lc.sources.get(*si)?.get(*ai).copied()).collect();
        if moved.is_empty() {
            return None;
        }
        let mut radii = lc.radii.clone();
        radii.resize(lc.base.anchor_count(), 0.0);
        (lc.base.transformed(lc.xf), moved, radii, lc.kinds.clone(), lc.relative)
    };
    let mut on_base = BTreeSet::new();
    let mut k = 0;
    for (si, sp) in base.subpaths.iter().enumerate() {
        for ai in 0..sp.anchors.len() {
            if moved.contains(&k) {
                on_base.insert((si, ai));
            }
            k += 1;
        }
    }
    let before = relative.then(|| base.clone());
    edit(&mut base, &on_base);
    if let Some(before) = before {
        rebase_relative_radii(&before, &base, &mut radii);
    }
    let l = LiveShape::Path { base, radii, kinds, radii_relative: relative };
    *path = l.to_path();
    *live = Some(Box::new(l));
    Some(())
}

/// Whether `live` is a rectangle whose transform scales it unevenly without a shear, so its
/// corners are drawn elliptical, or flattens it onto a line or a point. A sheared rectangle's corners are cut on its
/// outline in the document ([`LiveShape::sheared_rectangle_outline`]), so it is not one.
fn uneven_rectangle(live: &LiveShape) -> bool {
    let LiveShape::Rectangle { xf, .. } = live else { return false };
    if live.sheared_rectangle_outline().is_some() {
        return false;
    }
    if xf.determinant() == 0.0 {
        return true;
    }
    let [a, b, c, d, _, _] = xf.as_coeffs();
    let scale = (a * a + b * b).max(c * c + d * d).max(1e-12);
    ((a * a + b * b) - (c * c + d * d)).abs() > 1e-9 * scale || (a * c + b * d).abs() > 1e-9 * scale
}

/// Change the anchors of the uncut outline of a path with cut Live Corners and cut the corners
/// again. `edit` gets the outline in document space and returns, for each of its anchors after
/// the change, the index of the anchor before the change it is (`None` for an anchor it added).
/// Each corner keeps its radius and kind, and an added anchor has none; relative radii keep their
/// document lengths. A live rectangle or polygon becomes a [`LiveShape::Path`] with that outline,
/// and a path left with no radius and no corner kind other than round (or with no anchor) is a
/// plain path. Returns `None`, leaving the path unchanged, as [`edit_corner_anchors`] does, or when
/// `edit` returns `None` or does not list one entry per anchor.
fn rebuild_corner_outline(
    path: &mut PathData,
    live: &mut Option<Box<LiveShape>>,
    edit: impl FnOnce(&mut PathData) -> Option<Vec<Option<usize>>>,
) -> Option<()> {
    if live.as_deref().is_none_or(uneven_rectangle) {
        return None;
    }
    let (mut base, lengths, kinds, relative) = {
        let lc = LiveCorners::new(path, live.as_deref())?;
        if !lc.is_cut() || !lc.lays_out(path) {
            return None;
        }
        let base = lc.base.transformed(lc.xf);
        let mut radii = lc.radii.clone();
        radii.resize(base.anchor_count(), 0.0);
        let lengths = if lc.relative {
            let mut l = LiveShape::Path { base: base.clone(), radii, kinds: vec![], radii_relative: true };
            convert_radii_relative(&mut l, false);
            let LiveShape::Path { radii, .. } = l else { return None };
            radii
        } else {
            radii
        };
        (base, lengths, lc.kinds.clone(), lc.relative)
    };
    let from = edit(&mut base)?;
    if from.len() != base.anchor_count() {
        return None;
    }
    let radii: Vec<f64> = from.iter().map(|f| f.and_then(|i| lengths.get(i).copied()).unwrap_or(0.0)).collect();
    let kinds: Vec<CornerKind> = from.iter().map(|f| f.and_then(|i| kinds.get(i).copied()).unwrap_or_default()).collect();
    if radii.iter().all(|r| *r <= 0.0) && kinds.iter().all(|k| *k == CornerKind::Round) {
        *path = base;
        *live = None;
        return Some(());
    }
    let mut l = LiveShape::Path { base, radii, kinds, radii_relative: false };
    convert_radii_relative(&mut l, relative);
    *path = l.to_path();
    *live = Some(Box::new(l));
    Some(())
}

/// Add an anchor at `t` (0..1) on segment `seg` of subpath `si` of a path with cut Live Corners:
/// it goes on the side of the uncut outline that the segment is part of, at the point of the
/// segment at `t`, and the corners are cut again, keeping their radii and kinds
/// ([`rebuild_corner_outline`]). Returns the new anchor's index in subpath `si` of the path as
/// drawn, or `None`, leaving the path unchanged, for a segment that is a corner's cut, a segment
/// that does not exist, or a path [`edit_corner_anchors`] leaves as it is.
pub fn insert_corner_anchor(path: &mut PathData, live: &mut Option<Box<LiveShape>>, si: usize, seg: usize, t: f64) -> Option<usize> {
    let (target, first, local) = {
        let lc = LiveCorners::new(path, Some(live.as_deref()?))?;
        let sp = path.subpaths.get(si)?;
        let from = lc.sources.get(si)?;
        if seg >= sp.segment_count() || from.len() != sp.anchors.len() {
            return None;
        }
        let (ka, kb) = (*from.get(seg)?, *from.get((seg + 1) % from.len())?);
        // Both ends from one corner: the segment is that corner's cut.
        if ka == kb {
            return None;
        }
        let first: usize = lc.base.subpaths.get(..si)?.iter().map(|s| s.anchors.len()).sum();
        let outline = lc.base.subpaths.get(si)?;
        let local = ka.checked_sub(first).filter(|a| *a < outline.anchors.len())?;
        if !outline.has_segment(local, true) || kb != first + (local + 1) % outline.anchors.len() {
            return None;
        }
        (sp.segment(seg).eval(t.clamp(0.0, 1.0)), first, local)
    };
    let new_index = first + local + 1;
    let (mut p, mut l) = (path.clone(), live.clone());
    rebuild_corner_outline(&mut p, &mut l, |base| {
        let sp = base.subpaths.get_mut(si)?;
        // A straight side is a cubic with its handles on its ends too, so the parameter of the
        // point nearest `target` puts the new anchor there on either kind of side.
        let tb = sp.segment(local).nearest(target, 1e-9).t;
        sp.insert_anchor(local, tb.clamp(0.0, 1.0));
        Some((0..base.anchor_count()).map(|j| if j < new_index { Some(j) } else { (j > new_index).then(|| j - 1) }).collect())
    })?;
    let drawn = match LiveCorners::new(&p, l.as_deref()) {
        Some(lc) => lc.sources.get(si)?.iter().position(|k| *k == new_index)?,
        None => local + 1,
    };
    *path = p;
    *live = l;
    Some(drawn)
}

/// Remove the anchors of the uncut outline that `anchors` (of the path as drawn) come from, so a
/// cut corner goes when either of its anchors is removed, and cut the remaining corners again,
/// keeping their radii and kinds ([`rebuild_corner_outline`]). `remove` takes the listed anchors
/// (in ascending order) out of one subpath of the outline, refitting the curve round each; a
/// subpath left with fewer than two anchors is removed, and a path left with none is an empty plain
/// path. Returns `None`, leaving the path unchanged, when no anchor maps to the outline, when
/// `remove` does not remove exactly the anchors listed, or for a path [`edit_corner_anchors`]
/// leaves as it is.
pub fn remove_corner_anchors(
    path: &mut PathData,
    live: &mut Option<Box<LiveShape>>,
    anchors: &BTreeSet<AnchorRef>,
    mut remove: impl FnMut(&mut SubPath, &[usize]),
) -> Option<()> {
    let outline = LiveCorners::new(path, Some(live.as_deref()?))?.outline_anchors(anchors);
    if outline.is_empty() {
        return None;
    }
    let (mut p, mut l) = (path.clone(), live.clone());
    rebuild_corner_outline(&mut p, &mut l, |base| {
        let mut from = vec![];
        let mut first = 0;
        for (si, sp) in base.subpaths.iter_mut().enumerate() {
            let n = sp.anchors.len();
            let gone: Vec<usize> = outline.range((si, 0)..=(si, usize::MAX)).map(|&(_, ai)| ai).collect();
            if !gone.is_empty() {
                remove(sp, &gone);
                if sp.anchors.len() + gone.len() != n {
                    return None;
                }
            }
            if sp.anchors.len() >= 2 {
                from.extend((0..n).filter(|ai| gone.binary_search(ai).is_err()).map(|ai| Some(first + ai)));
            }
            first += n;
        }
        base.subpaths.retain(|sp| sp.anchors.len() >= 2);
        Some(from)
    })?;
    *path = p;
    *live = l;
    Some(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use craft_geom::{Point, SubPath};

    fn set(v: &[usize]) -> BTreeSet<usize> {
        v.iter().copied().collect()
    }

    fn anchors(v: &[usize]) -> BTreeSet<AnchorRef> {
        v.iter().map(|ai| (0, *ai)).collect()
    }

    #[test]
    fn rectangle_corners_map_to_their_anchors() {
        let l = LiveShape::Rectangle {
            w: 100.0,
            h: 50.0,
            radii: [0.0, 10.0, 0.0, 0.0],
            kinds: Default::default(),
            radii_relative: false,
            xf: Affine::IDENTITY,
        };
        let path = l.to_path();
        let c = LiveCorners::new(&path, Some(&l)).unwrap();
        // Anchors: top-left, the top-right corner's two, bottom-right, bottom-left.
        assert_eq!(c.sources(), [vec![0, 1, 1, 2, 3]]);
        assert_eq!(path.anchor_count(), 5);
        assert_eq!(c.corners_of(&anchors(&[2, 4])), set(&[1, 3]));
        assert!(c.corners_of(&anchors(&[9])).is_empty(), "out of range");
        assert_eq!(c.anchors_of(&set(&[1, 3])), anchors(&[1, 2, 4]));
        // Partly selected: the corners of the selected anchors; wholly (or no anchor): all four.
        assert_eq!(c.picked(Some(&anchors(&[0]))), set(&[0]));
        assert_eq!(c.picked(None), set(&[0, 1, 2, 3]));
        assert_eq!(c.picked(Some(&anchors(&[]))), set(&[0, 1, 2, 3]));
        assert_eq!(c.style(&set(&[1])), (Some(10.0), Some(CornerKind::Round)));
        assert_eq!(c.style(&set(&[0, 1])), (None, Some(CornerKind::Round)));
        assert_eq!(c.style(&set(&[0, 2, 3])), (Some(0.0), Some(CornerKind::Round)));
        let e = LiveShape::Ellipse { w: 1.0, h: 1.0, pie: (0.0, 360.0), xf: Affine::IDENTITY, anchors: 4 };
        assert!(LiveCorners::new(&e.to_path(), Some(&e)).is_none());
    }

    /// #511: a plain path (a star) rounds its corners and keeps them editable; with none cut it
    /// is plain again.
    #[test]
    fn a_plain_path_keeps_its_cut_corners_live() {
        let star = shapes::star(Point::new(100.0, 100.0), 50.0, 25.0, 5, 0.0);
        let (mut path, mut live) = (star.clone(), None);
        set_corners(&mut path, &mut live, &set(&[0, 2]), Some(5.0), None);
        let Some(LiveShape::Path { base, radii, kinds, .. }) = live.as_deref() else { panic!("live corners: {live:?}") };
        assert_eq!((base, radii.len(), kinds.len()), (&star, 10, 0));
        assert_eq!(path.anchor_count(), 12, "two corners cut");
        let c = LiveCorners::new(&path, live.as_deref()).unwrap();
        assert_eq!(c.style(&set(&[0, 2])), (Some(5.0), Some(CornerKind::Round)));
        assert_eq!(c.corners_of(&anchors(&[0, 11])), set(&[0]), "the first corner's cut ends the path");
        // Kinds alone keep it live; squaring every corner makes it the plain star again.
        set_corners(&mut path, &mut live, &set(&[0, 2]), Some(0.0), Some(CornerKind::Chamfer));
        assert!(matches!(live.as_deref(), Some(LiveShape::Path { radii, .. }) if radii.is_empty()));
        set_corners(&mut path, &mut live, &set(&[0, 2]), None, Some(CornerKind::Round));
        assert_eq!((path, live), (star, None));
    }

    /// Mapping a set of outline anchors gives the same anchors as drawn as mapping each one.
    #[test]
    fn drawn_anchors_match_drawn_anchor_across_subpaths() {
        let mut star = shapes::star(Point::new(100.0, 100.0), 50.0, 25.0, 5, 0.0);
        star.subpaths.extend(shapes::star(Point::new(300.0, 100.0), 50.0, 25.0, 4, 0.0).subpaths);
        let (mut path, mut live) = (star, None);
        set_corners(&mut path, &mut live, &set(&[0, 2, 10, 13]), Some(5.0), None);
        let c = LiveCorners::new(&path, live.as_deref()).unwrap();
        let refs: BTreeSet<AnchorRef> = (0..3).flat_map(|si| (0..12).map(move |ai| (si, ai))).collect();
        let one_by_one: BTreeSet<AnchorRef> = refs.iter().filter_map(|r| c.drawn_anchor(*r)).collect();
        assert_eq!(one_by_one.len(), 18, "ten and eight outline anchors");
        assert_eq!(c.drawn_anchors(&refs), one_by_one);
        assert_eq!(c.drawn_anchors(&BTreeSet::from([(1, 3)])), BTreeSet::from([(1, c.drawn_anchor((1, 3)).unwrap().1)]));
    }

    /// A polygon's corners are cut in the document and survive a change of sides when shared.
    #[test]
    fn polygon_corners_follow_their_sides() {
        let mut l =
            LiveShape::Polygon { radius: 50.0, sides: 6, xf: Affine::translate((100.0, 100.0)), radii: vec![], kinds: vec![], radii_relative: false };
        let (mut path, mut live) = (l.to_path(), Some(Box::new(l.clone())));
        set_corners(&mut path, &mut live, &set(&[0, 1, 2, 3, 4, 5]), Some(8.0), None);
        assert_eq!(path.anchor_count(), 12);
        l = *live.clone().unwrap();
        l.set_sides(8);
        assert!(matches!(&l, LiveShape::Polygon { radii, .. } if *radii == vec![8.0; 8]));
        assert_eq!(l.to_path().anchor_count(), 16);
        // Mixed radii: the new corners are sharp.
        set_corners(&mut path, &mut live, &set(&[1]), Some(3.0), None);
        let mut l = *live.unwrap();
        l.set_sides(7);
        assert!(matches!(&l, LiveShape::Polygon { radii, .. } if *radii == [8.0, 3.0, 8.0, 8.0, 8.0, 8.0, 0.0]));
        // An uneven scale keeps the cuts circular: the radius scales by the mean scale.
        let mut p = l.clone();
        assert!(p.transform(Affine::scale_non_uniform(4.0, 1.0)));
        assert!(matches!(&p, LiveShape::Polygon { radii, .. } if (radii[0] - 16.0).abs() < 1e-9));
        assert!(!p.transform(Affine::translate((5.0, 0.0))), "a move needs no new cuts");
    }

    /// Moving the anchor of the only rounded corner into a straight line and back keeps its
    /// stored radius, so the corner is rounded again.
    #[test]
    fn a_straightened_corner_rounds_again_when_it_bends_back() {
        let pen = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(100.0, 80.0)], false));
        let (mut path, mut live) = (pen.clone(), None);
        set_corners(&mut path, &mut live, &set(&[1]), Some(10.0), None);
        let corner = LiveCorners::new(&path, live.as_deref()).unwrap().anchors_of(&set(&[1]));
        let move_corner = |path: &mut PathData, live: &mut Option<Box<LiveShape>>, to: Point| {
            let sel = LiveCorners::new(path, live.as_deref()).unwrap().anchors_of(&set(&[1]));
            let sel = if sel.is_empty() { anchors(&[1]) } else { sel };
            edit_corner_anchors(path, live, &sel, |base, on_base| {
                for &(si, ai) in on_base {
                    if let Some(a) = base.anchor_mut(si, ai) {
                        (a.p, a.h_in, a.h_out) = (to, to, to);
                    }
                }
            })
        };
        assert_eq!(corner.len(), 2, "the corner is cut");
        // Straight: the corner has nothing to cut.
        assert!(move_corner(&mut path, &mut live, Point::new(50.0, 40.0)).is_some());
        assert!(matches!(live.as_deref(), Some(LiveShape::Path { radii, .. }) if radii.get(1) == Some(&10.0)));
        assert_eq!(LiveCorners::new(&path, live.as_deref()).unwrap().drawn_radius(1), 0.0, "the straight corner draws no arc");
        // Bent again: the stored radius cuts it again.
        assert!(move_corner(&mut path, &mut live, Point::new(100.0, 0.0)).is_some(), "the straightened corner stays live");
        let c = LiveCorners::new(&path, live.as_deref()).unwrap();
        assert!((c.drawn_radius(1) - 10.0).abs() < 1e-6, "the corner keeps its radius: {live:?}");

        for relative in [true, false] {
            assert!(move_corner(&mut path, &mut live, Point::new(50.0, 40.0)).is_some());
            assert_eq!(LiveCorners::new(&path, live.as_deref()).unwrap().drawn_radius(1), 0.0);
            let l = live.as_deref_mut().unwrap();
            convert_radii_relative(l, relative);
            assert_eq!(l.radii_relative(), relative);
            path = l.to_path();
            assert!(move_corner(&mut path, &mut live, Point::new(100.0, 0.0)).is_some());
            let c = LiveCorners::new(&path, live.as_deref()).unwrap();
            assert!((c.drawn_radius(1) - 10.0).abs() < 1e-6, "the corner keeps its radius after changing modes: {live:?}");
        }
    }

    #[test]
    fn relative_radii_scale_with_rectangle_size() {
        let l = LiveShape::Rectangle {
            w: 100.0,
            h: 100.0,
            radii: [0.25, 0.25, 0.25, 0.25],
            kinds: Default::default(),
            radii_relative: true,
            xf: Affine::IDENTITY,
        };
        let path = l.to_path();
        let c = LiveCorners::new(&path, Some(&l)).unwrap();
        let r0 = c.drawn_radius(0);
        let l2 = LiveShape::Rectangle {
            w: 200.0,
            h: 200.0,
            radii: [0.25, 0.25, 0.25, 0.25],
            kinds: Default::default(),
            radii_relative: true,
            xf: Affine::IDENTITY,
        };
        let path2 = l2.to_path();
        let c2 = LiveCorners::new(&path2, Some(&l2)).unwrap();
        assert!((c2.drawn_radius(0) / r0 - 2.0).abs() < 0.05, "{r0} → {}", c2.drawn_radius(0));
    }

    #[test]
    fn convert_between_relative_and_absolute_radii() {
        let mut l = LiveShape::Rectangle {
            w: 100.0,
            h: 50.0,
            radii: [10.0, 0.0, 0.0, 0.0],
            kinds: Default::default(),
            radii_relative: false,
            xf: Affine::IDENTITY,
        };
        let before = LiveCorners::new(&l.to_path(), Some(&l)).unwrap().drawn_radius(0);
        convert_radii_relative(&mut l, true);
        assert!(l.radii_relative());
        let mid = LiveCorners::new(&l.to_path(), Some(&l)).unwrap().drawn_radius(0);
        assert!((mid - before).abs() < 0.5);
        convert_radii_relative(&mut l, false);
        assert!(!l.radii_relative());
        let after = LiveCorners::new(&l.to_path(), Some(&l)).unwrap().drawn_radius(0);
        assert!((after - before).abs() < 0.5);
    }

    #[test]
    fn open_paths_and_curves_keep_their_ends_and_smooth_anchors() {
        let pen = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(100.0, 80.0)], false));
        let c = LiveCorners::new(&pen, None).unwrap();
        assert_eq!(c.all(), set(&[1]));
        assert_eq!(c.picked(Some(&anchors(&[0]))), set(&[1]), "an end is no corner: every corner");
        let (mut path, mut live) = (pen.clone(), None);
        set_corners(&mut path, &mut live, &c.all(), Some(10.0), None);
        assert_eq!(path.anchor_count(), 4);
        assert_eq!(path.subpaths[0].anchors[0].p, Point::new(0.0, 0.0));
        assert_eq!(path.subpaths[0].anchors[3].p, Point::new(100.0, 80.0));
    }

    /// A 45° shear: x moves by y.
    const SHEAR: Affine = Affine::new([1.0, 0.0, 1.0, 1.0, 0.0, 0.0]);

    fn square(radii: [f64; 4], radii_relative: bool, xf: Affine) -> LiveShape {
        LiveShape::Rectangle { w: 200.0, h: 200.0, radii, kinds: Default::default(), radii_relative, xf }
    }

    /// The centre of the circle through `a`, `b` and `c`.
    fn circumcentre(a: Point, b: Point, c: Point) -> Point {
        let d = 2.0 * (a.x * (b.y - c.y) + b.x * (c.y - a.y) + c.x * (a.y - b.y));
        let (a2, b2, c2) = (a.to_vec2().hypot2(), b.to_vec2().hypot2(), c.to_vec2().hypot2());
        Point::new((a2 * (b.y - c.y) + b2 * (c.y - a.y) + c2 * (a.y - b.y)) / d, (a2 * (c.x - b.x) + b2 * (a.x - c.x) + c2 * (b.x - a.x)) / d)
    }

    /// Checks that every curved segment of `path` lies on a circle of radius `r`, and returns how
    /// many there are.
    pub(crate) fn circular_arcs(path: &PathData, r: f64) -> usize {
        let mut arcs = 0;
        for sp in &path.subpaths {
            for i in (0..sp.segment_count()).filter(|i| !sp.segment_is_line(*i)) {
                let seg = sp.segment(i);
                let centre = circumcentre(seg.eval(0.0), seg.eval(0.5), seg.eval(1.0));
                for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
                    let d = seg.eval(t).distance(centre);
                    assert!((d - r).abs() < 0.01 * r, "segment {i} at {t} is {d} from its centre, want {r}");
                }
                arcs += 1;
            }
        }
        arcs
    }

    /// #12608: rounding a sheared rectangle cuts circular corners on its outline in the document.
    #[test]
    fn rounding_a_sheared_rectangle_cuts_circular_corners() {
        let l = square([0.0; 4], false, SHEAR);
        let (mut path, mut live) = (l.to_path(), Some(Box::new(l)));
        // The corners are measured where they are cut: on the outline in the document.
        let before = LiveCorners::new(&path, live.as_deref()).unwrap();
        assert_eq!((before.xf, &*before.base), (Affine::IDENTITY, &shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)).transformed(SHEAR)));
        let all = before.all();
        set_corners(&mut path, &mut live, &all, Some(50.0), None);
        assert_eq!(circular_arcs(&path, 50.0), 4);
        assert_eq!(live.as_deref(), Some(&square([50.0; 4], false, SHEAR)));
        let c = LiveCorners::new(&path, live.as_deref()).unwrap();
        assert_eq!((c.xf, c.style(&c.all()).0), (Affine::IDENTITY, Some(50.0)));

        // One corner: the others stay uncut.
        let l = square([0.0; 4], false, SHEAR);
        let (mut path, mut live) = (l.to_path(), Some(Box::new(l)));
        set_corners(&mut path, &mut live, &set(&[1]), Some(50.0), None);
        assert_eq!((circular_arcs(&path, 50.0), path.anchor_count()), (1, 5));
        assert_eq!(live.as_deref(), Some(&square([0.0, 50.0, 0.0, 0.0], false, SHEAR)));
    }

    #[test]
    fn sheared_rectangle_radius_modes_preserve_drawn_radii() {
        let mut l = square([0.0; 4], false, Affine::scale(2.0) * SHEAR);
        let mut path = l.to_path();
        let mut live = Some(Box::new(l));
        for (i, radius) in [20.0, 30.0, 40.0, 50.0].into_iter().enumerate() {
            set_corners(&mut path, &mut live, &set(&[i]), Some(radius), None);
        }
        l = *live.unwrap();
        assert_eq!(l, square([10.0, 15.0, 20.0, 25.0], false, Affine::scale(2.0) * SHEAR));
        let drawn = |l: &LiveShape| {
            let path = l.to_path();
            let c = LiveCorners::new(&path, Some(l)).unwrap();
            std::array::from_fn::<_, 4, _>(|i| c.drawn_radius(i))
        };
        let before = drawn(&l);
        for (a, b) in before.into_iter().zip([20.0, 30.0, 40.0, 50.0]) {
            assert!((a - b).abs() < 1e-9);
        }
        for relative in [true, false] {
            convert_radii_relative(&mut l, relative);
            assert_eq!(l.radii_relative(), relative);
            for (a, b) in drawn(&l).into_iter().zip(before) {
                assert!((a - b).abs() < 1e-9, "{a} vs {b}");
            }
        }
    }

    /// A sheared rectangle left without a corner radius keeps its transform.
    #[test]
    fn a_sheared_rectangle_without_a_radius_stays_a_rectangle() {
        let l = square([0.0; 4], false, SHEAR);
        let (mut path, mut live) = (l.to_path(), Some(Box::new(l)));
        set_corners(&mut path, &mut live, &set(&[0, 1, 2, 3]), Some(0.0), None);
        set_corners(&mut path, &mut live, &set(&[0]), None, Some(CornerKind::Chamfer));
        let Some(LiveShape::Rectangle { kinds, xf, .. }) = live.as_deref() else { panic!("not a rectangle: {live:?}") };
        assert_eq!((kinds[0], *xf), (CornerKind::Chamfer, SHEAR));
        let mut plain = square([0.0; 4], false, Affine::IDENTITY);
        assert!(!plain.transform(SHEAR), "the path is the old one sheared");
        assert_eq!(plain, square([0.0; 4], false, SHEAR));
    }

    /// #12608: shearing a rounded rectangle keeps its corners circular, as for a polygon.
    #[test]
    fn shearing_a_rounded_rectangle_keeps_circular_corners() {
        let mut l = square([50.0; 4], false, Affine::IDENTITY);
        assert!(l.transform(SHEAR), "the path is cut again");
        assert_eq!(circular_arcs(&l.to_path(), 50.0), 4);
        assert_eq!(l, square([50.0; 4], false, SHEAR));
        assert!(l.transform(SHEAR.inverse()), "removing the shear recuts the corners too");
        assert_eq!(circular_arcs(&l.to_path(), 50.0), 4);
        // The radii scale by the mean scale of the transform.
        let mut l = square([50.0, 0.0, 0.0, 0.0], false, Affine::IDENTITY);
        assert!(l.transform(Affine::scale(2.0) * SHEAR));
        assert_eq!(circular_arcs(&l.to_path(), 100.0), 1);
        // Relative radii stay fractions of each corner's largest radius.
        let mut l = square([0.25; 4], true, Affine::IDENTITY);
        assert!(l.transform(SHEAR));
        assert_eq!(l, square([0.25; 4], true, SHEAR));
        // A later uneven scale cuts them again too, rather than stretching the arcs.
        assert!(l.transform(Affine::scale_non_uniform(2.0, 1.0)), "the path is cut again");
        assert_eq!(l, square([0.25; 4], true, Affine::scale_non_uniform(2.0, 1.0) * SHEAR));
        // A move leaves the corner geometry intact.
        let mut l = square([50.0; 4], false, SHEAR);
        assert!(!l.transform(Affine::translate((10.0, 0.0))));
        assert!(matches!(l, LiveShape::Rectangle { .. }));
    }

    /// An uneven scale cuts a path's relative corners again at their fractions, and a move
    /// leaves them as they are.
    #[test]
    fn scaling_a_path_with_relative_radii_unevenly_cuts_its_corners_again() {
        let base = shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0));
        let mut l = LiveShape::Path { base, radii: vec![0.25; 4], kinds: vec![], radii_relative: true };
        assert!(!l.transform(Affine::translate((10.0, 0.0))));
        assert!(l.transform(Affine::scale_non_uniform(2.0, 1.0)), "the path is cut again");
        let LiveShape::Path { radii, .. } = &l else { panic!("not a path: {l:?}") };
        assert_eq!(*radii, [0.25; 4]);
        assert_eq!(circular_arcs(&l.to_path(), 25.0), 4);

        let mut polygon =
            LiveShape::Polygon { radius: 100.0, sides: 6, xf: Affine::IDENTITY, radii: vec![0.25; 6], kinds: vec![], radii_relative: true };
        assert!(polygon.transform(SHEAR), "the polygon is cut again");
        let LiveShape::Polygon { radii, .. } = &polygon else { panic!("not a polygon: {polygon:?}") };
        assert_eq!(*radii, [0.25; 6]);
    }

    /// #12608: every kind of corner on a sheared rectangle, mirrored ones included, is cut as on a
    /// path with the same outline and the same radii in the document.
    #[test]
    fn a_sheared_rectangles_corners_match_a_path_with_its_outline() {
        let kinds = [CornerKind::Round, CornerKind::InvertedRound, CornerKind::Chamfer, CornerKind::Round];
        let mirrored = Affine::scale_non_uniform(-2.0, 2.0) * SHEAR;
        let outline = shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)).transformed(mirrored);
        let pairs = [(false, [10.0, 20.0, 30.0, 0.0], [20.0, 40.0, 60.0, 0.0]), (true, [0.1, 0.2, 0.5, 0.0], [0.1, 0.2, 0.5, 0.0])];
        for (relative, radii, drawn) in pairs {
            let l = LiveShape::Rectangle { w: 200.0, h: 200.0, radii, kinds, radii_relative: relative, xf: mirrored };
            let path = LiveShape::Path { base: outline.clone(), radii: drawn.to_vec(), kinds: kinds.to_vec(), radii_relative: relative };
            let (cut, expected) = (l.to_path(), path.to_path());
            assert_eq!((cut.anchor_count(), expected.anchor_count()), (7, 7));
            for ((_, _, a), (_, _, b)) in cut.anchors().zip(expected.anchors()) {
                assert!(a.p.distance(b.p) < 1e-9 && a.h_in.distance(b.h_in) < 1e-9 && a.h_out.distance(b.h_out) < 1e-9, "{a:?} vs {b:?}");
            }
        }
    }

    /// A rectangle saved with corners its outline in the document can't be cut with (sheared almost
    /// flat), one scaled unevenly and a flattened one can't be edited by their corners, so their
    /// paths and live shapes stay as they are; a sheared one saved with skewed corners can.
    #[test]
    fn only_rectangles_drawn_with_the_corners_of_their_outline_take_anchor_edits() {
        let flat = Affine::new([1.0, 0.0, 1.0, 0.0, 0.0, 0.0]);
        let almost_flat = Affine::new([1.0, 0.0, 1e7, 1.0, 0.0, 0.0]);
        let uneven = Affine::scale_non_uniform(2.0, 1.0);
        let xfs = [(almost_flat, false), (uneven, false), (flat, false), (Affine::scale(0.0), false), (SHEAR, true)];
        for (xf, kept) in xfs {
            let l = square([10.0; 4], false, xf);
            let saved = shapes::rectangle_with_corners(Rect::new(0.0, 0.0, 200.0, 200.0), [10.0; 4], Default::default()).transformed(xf);
            let before = (saved, Some(Box::new(l)));
            let picked = anchors(&[1]);

            let (mut path, mut live) = before.clone();
            let edited = edit_corner_anchors(&mut path, &mut live, &picked, |base, set| {
                for &(si, ai) in set {
                    base.anchor_mut(si, ai).unwrap().translate(craft_geom::Vec2::new(5.0, 5.0));
                }
            });
            assert_eq!((edited.is_some(), (path, live) != before), (kept, kept), "move, {xf:?}");

            let (mut path, mut live) = before.clone();
            let inserted = insert_corner_anchor(&mut path, &mut live, 0, 0, 0.5);
            assert_eq!((inserted.is_some(), (path, live) != before), (kept, kept), "insert, {xf:?}");

            let (mut path, mut live) = before.clone();
            let removed = remove_corner_anchors(&mut path, &mut live, &picked, |sp, gone| {
                for ai in gone.iter().rev() {
                    sp.anchors.remove(*ai);
                }
            });
            assert_eq!((removed.is_some(), (path, live) != before), (kept, kept), "remove, {xf:?}");
        }
    }

    /// A radius too large for a shrunk sheared rectangle's own units stays a finite number, and a
    /// flattened rectangle has no outline to cut corners on.
    #[test]
    fn extreme_sheared_rectangles_keep_finite_corners() {
        let l = square([0.0; 4], false, Affine::scale(0.5) * SHEAR);
        let (mut path, mut live) = (l.to_path(), Some(Box::new(l)));
        set_corners(&mut path, &mut live, &set(&[0]), Some(f64::MAX), None);
        let Some(LiveShape::Rectangle { radii, .. }) = live.as_deref() else { panic!("not a rectangle: {live:?}") };
        assert!(radii[0].is_finite() && radii[0] > 0.0);
        assert!(path.bounds().is_some_and(|b| b.width().is_finite() && b.width() > 0.0));
        assert!(square([10.0; 4], false, Affine::new([1.0, 0.0, 1.0, 0.0, 0.0, 0.0])).sheared_rectangle_outline().is_none());
    }
}
