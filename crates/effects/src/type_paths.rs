//! The outline of laid-out type as its fills and strokes paint it: fills on the contours of the
//! fonts, strokes around the outside of letters whose contours overlap.

use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashSet;
use std::marker::PhantomData;
use std::sync::{Arc, OnceLock};

use craft_geom::{Affine, BezPath, Rect, Shape};
use kurbo::PathEl;
use vectorcraft_doc::{AppearanceItem, Document, Effect, Node, NodeId, NodeKind};

use crate::reshape::{outlines_stroke, paints_a_fill, type_outline};
use crate::type_overlap::{distance, encloses, segments};

/// Glyphs and bars of laid-out type as the path that a fill paints and the path that a stroke
/// follows. A fill takes the contours of the fonts and a stroke takes each glyph's [`type_outline`],
/// as on the canvas.
#[derive(Clone, Debug, Default)]
pub struct TypePaths {
    fill: BezPath,
    /// The path of strokes, when it holds a letter's outside in place of its contours.
    stroke: Option<BezPath>,
    /// Of each glyph and bar, where its elements end in `fill`, and whether `stroke` holds its outside.
    glyphs: Vec<(usize, bool)>,
    fills_alike: OnceLock<bool>,
}

impl TypePaths {
    /// Add `outline`, a glyph or bar. `stroked`: a stroke paints on it.
    pub fn push(&mut self, outline: &BezPath, stroked: bool) {
        match type_outline(outline, stroked) {
            Cow::Owned(outside) => self.push_outline(outline, Some(&outside)),
            Cow::Borrowed(_) => self.push_outline(outline, None),
        }
    }

    /// Add `outline`, a glyph or bar. Strokes follow `outside` in place of its contours when given.
    pub(crate) fn push_outline(&mut self, outline: &BezPath, outside: Option<&BezPath>) {
        let _ = self.fills_alike.take();
        if outside.is_some() && self.stroke.is_none() {
            self.stroke = Some(self.fill.clone());
        }
        if let Some(stroke) = &mut self.stroke {
            stroke.extend(outside.unwrap_or(outline).iter());
        }
        self.fill.extend(outline.iter());
        self.glyphs.push((self.fill.elements().len(), outside.is_some()));
    }

    /// The path that fills paint.
    pub fn fill(&self) -> &BezPath {
        &self.fill
    }

    /// The path that fills paint, by value.
    pub fn into_fill(self) -> BezPath {
        self.fill
    }

    /// The path that strokes follow, by value.
    pub fn into_stroke(self) -> BezPath {
        self.stroke.unwrap_or(self.fill)
    }

    /// The path that strokes follow.
    pub fn stroke(&self) -> &BezPath {
        self.stroke.as_ref().unwrap_or(&self.fill)
    }

    /// The path that a fill paints on type that a stroke paints on too: that of the stroke while a fill
    /// covers the same area on it, so that the two stay one shape.
    pub fn fill_with_stroke(&self) -> &BezPath {
        if self.fills_alike() { self.stroke() } else { &self.fill }
    }

    /// The paths of a region to clip by, which strokes go along too: the outside of the letters where a
    /// fill covers the same area on it, and the contours of the fonts otherwise.
    pub(crate) fn into_region(self) -> Self {
        if self.fills_alike() { self } else { Self { stroke: None, ..self } }
    }

    /// Does the type have no outlines?
    pub fn is_empty(&self) -> bool {
        self.fill.elements().is_empty()
    }

    /// Move the paths by `xf`.
    pub fn apply_affine(&mut self, xf: Affine) {
        let _ = self.fills_alike.take();
        self.fill.apply_affine(xf);
        if let Some(stroke) = &mut self.stroke {
            stroke.apply_affine(xf);
        }
    }

    /// `items`, fills and strokes in the order they paint, by the path that they paint. All of them
    /// share [`Self::stroke`] while a fill covers the same area on it as on [`Self::fill`]. Those that draw
    /// nothing go with the others ([`drawn_runs`]).
    pub fn rows<'a>(&'a self, items: &'a [AppearanceItem]) -> Vec<(&'a BezPath, &'a [AppearanceItem])> {
        if !paints_a_fill(items) || self.fills_alike() {
            return vec![(self.stroke(), items)];
        }
        drawn_runs(items).into_iter().map(|(fills, row)| (if fills { &self.fill } else { self.stroke() }, row)).collect()
    }

    /// [`Self::rows`] for paths that stay editable: fills and strokes that draw nothing start rows too, so
    /// that each has the path that it paints once it is shown.
    pub fn kept_rows<'a>(&'a self, items: &'a [AppearanceItem]) -> Vec<(&'a BezPath, &'a [AppearanceItem])> {
        if !paints_a_fill(items) || self.fills_alike() {
            return vec![(self.stroke(), items)];
        }
        kept_runs(items).into_iter().map(|(fills, row)| (if fills { &self.fill } else { self.stroke() }, row)).collect()
    }

    /// Does a nonzero fill cover the same area on both paths? The outside of a letter counts once
    /// where its contours count twice, so a letter that runs the other way there uncovers the one and
    /// not the other. Letters that wind one way fill alike, and so do letters whose boxes are apart.
    /// Overlapping boxes can require separate paths if a contour crosses itself or the letters
    /// wind differently. It is false past 20 million pairs of boxes and segments.
    pub fn fills_alike(&self) -> bool {
        *self.fills_alike.get_or_init(|| self.stroke.is_none() || !self.letters_oppose(|a, b| a.outside || b.outside))
    }

    /// Do the letters cover the same area on a path each, filled nonzero, as together on [`Self::fill`]?
    /// Contours that run against each other leave spots open on one path that a letter on a path of its
    /// own fills. It is false where [`Self::fills_alike`] can't tell.
    pub fn letters_fill_alone(&self) -> bool {
        !self.letters_oppose(|_, _| true)
    }

    /// Do the boxes of two letters that `counts` holds for overlap where the letters can wind
    /// differently? True past [`CHECKS`].
    fn letters_oppose(&self, counts: impl Fn(&Letter<'_>, &Letter<'_>) -> bool) -> bool {
        let mut start = 0;
        let mut letters = Vec::with_capacity(self.glyphs.len());
        for &(end, outside) in &self.glyphs {
            let contours = self.fill.elements().get(start..end).unwrap_or_default();
            start = end;
            if !contours.is_empty() {
                letters.push(Letter { bounds: contours.bounding_box(), contours, outside, forward: OnceCell::new() });
            }
        }
        // Along the longer side of the type, each letter has the fewest others beside it.
        let all = self.fill.bounding_box();
        let down = all.height() > all.width();
        let along = |b: &Rect| if down { (b.y0, b.y1) } else { (b.x0, b.x1) };
        letters.sort_unstable_by(|a, b| along(&a.bounds).0.total_cmp(&along(&b.bounds).0));
        let mut checks = CHECKS;
        for (i, a) in letters.iter().enumerate() {
            let end = along(&a.bounds).1;
            for b in letters.get(i + 1..).unwrap_or_default().iter().take_while(|b| along(&b.bounds).0 < end) {
                if checks == 0 || (counts(a, b) && a.opposes(b, &mut checks)) {
                    return true;
                }
                checks = checks.saturating_sub(1);
            }
        }
        false
    }
}

/// `items` as runs of fills and runs of strokes, each with whether it is one of fills.
pub(crate) fn kept_runs(items: &[AppearanceItem]) -> Vec<(bool, &[AppearanceItem])> {
    items.chunk_by(|a, b| a.is_fill() == b.is_fill()).map(|run| (run.first().is_some_and(AppearanceItem::is_fill), run)).collect()
}

/// `items` as runs of fills and runs of strokes, each with whether it is one of fills. A fill or stroke that
/// draws nothing ([`crate::draws`]) starts no run: it goes with those before it, or with the first run.
pub(crate) fn drawn_runs(items: &[AppearanceItem]) -> Vec<(bool, &[AppearanceItem])> {
    let mut runs = vec![];
    let mut rest = items;
    while !rest.is_empty() {
        let drawn = || rest.iter().enumerate().filter(|(_, i)| crate::draws(i));
        let fills = drawn().next().is_some_and(|(_, i)| i.is_fill());
        let end = drawn().find(|(_, i)| i.is_fill() != fills).map_or(rest.len(), |(at, _)| at);
        let (run, later) = rest.split_at(end);
        runs.push((fills, run));
        rest = later;
    }
    runs
}

/// The most pairs of boxes and segments [`TypePaths::letters_oppose`] compares.
const CHECKS: usize = 20_000_000;

/// A glyph or bar of [`TypePaths`].
struct Letter<'a> {
    bounds: Rect,
    contours: &'a [PathEl],
    /// Do strokes follow its outside in place of its contours?
    outside: bool,
    /// Its [`direction`].
    forward: OnceCell<Option<bool>>,
}

impl Letter<'_> {
    /// Do the boxes of this letter and `other` overlap, and can the two wind differently?
    fn opposes(&self, other: &Self, checks: &mut usize) -> bool {
        if self.bounds.intersect(other.bounds).area() <= 0.0 {
            return false;
        }
        let forward = *self.forward.get_or_init(|| direction(self.contours, checks));
        forward.is_none() || forward != *other.forward.get_or_init(|| direction(other.contours, checks))
    }
}

/// A contour that runs with the area of its glyph.
struct Outer {
    area: f64,
    bounds: Rect,
    path: BezPath,
    /// The boxes of the counters in it.
    counters: Vec<Rect>,
}

/// Whether the area of the glyph `contours` is positive, when they all wind one way around what they
/// cover: each contour that runs against the others lies inside one of them, beside its other
/// counters. A self-crossing contour can wind both ways even when its area is nonzero. Returns
/// `None` when a single direction cannot be established within `checks` box and segment pairs.
fn direction(contours: &[PathEl], checks: &mut usize) -> Option<bool> {
    let contours: Vec<(f64, BezPath)> =
        contours.chunk_by(|_, next| !matches!(next, PathEl::MoveTo(_))).map(|contour| (contour.area(), contour.iter().copied().collect())).collect();
    let total: f64 = contours.iter().map(|(area, _)| area).sum();
    if total == 0.0 {
        return None;
    }
    for (_, path) in &contours {
        if crosses_itself(path, checks)? {
            return None;
        }
    }
    let (with, against): (Vec<_>, Vec<_>) = contours.into_iter().filter(|(area, _)| *area != 0.0).partition(|(area, _)| area * total > 0.0);
    let mut outers: Vec<Outer> =
        with.into_iter().map(|(area, path)| Outer { area: area.abs(), bounds: path.bounding_box(), path, counters: vec![] }).collect();
    // The smallest contour around a counter is the one it is cut from.
    outers.sort_by(|a, b| a.area.total_cmp(&b.area));
    for (_, inner) in against {
        let bounds = inner.bounding_box();
        let mut inside = false;
        for outer in &mut outers {
            *checks = checks.checked_sub(1 + outer.counters.len())?;
            let beside = outer.counters.iter().all(|counter| counter.intersect(bounds).area() <= 0.0);
            if beside && outer.bounds.union(bounds) == outer.bounds && encloses(&outer.path, &inner, checks)? {
                outer.counters.push(bounds);
                inside = true;
                break;
            }
        }
        if !inside {
            return None;
        }
    }
    Some(total > 0.0)
}

/// Whether nonadjacent segments of the contour meet, allowing lobes with opposite winding. It is
/// flattened within 1/100000 of its size, so a lobe that is lost is too small to see. Returns `None` if
/// the segments and the pairs of them to compare exceed `checks`.
fn crosses_itself(path: &BezPath, checks: &mut usize) -> Option<bool> {
    let bounds = path.bounding_box();
    if bounds.area() <= 0.0 {
        return Some(false);
    }
    let tolerance = bounds.width().max(bounds.height()) / 100_000.0;
    let mut lines = segments(path, tolerance);
    lines.retain(|line| line.p0 != line.p1);
    let closing = lines.first().zip(lines.last()).map(|(first, last)| kurbo::Line::new(last.p1, first.p0));
    lines.extend(closing.filter(|line| line.p0 != line.p1));
    *checks = checks.checked_sub(lines.len())?;
    // Along the longer side of the contour, each segment has the fewest others beside it.
    let down = bounds.height() > bounds.width();
    let along = |b: &Rect| if down { (b.y0, b.y1) } else { (b.x0, b.x1) };
    let last = lines.len().saturating_sub(1);
    let mut edges: Vec<_> = lines.iter().enumerate().map(|(at, line)| (at, line, Rect::from_points(line.p0, line.p1))).collect();
    edges.sort_unstable_by(|(_, _, a), (_, _, b)| along(a).0.total_cmp(&along(b).0));
    for (i, (at, a, ab)) in edges.iter().enumerate() {
        let end = along(ab).1;
        for (beside, b, bb) in edges.get(i + 1..).unwrap_or_default().iter().take_while(|(_, _, b)| along(b).0 <= end) {
            *checks = checks.checked_sub(1)?;
            let apart = at.abs_diff(*beside);
            let adjacent = apart == 1 || apart == last;
            if !adjacent && ab.x0 <= bb.x1 && bb.x0 <= ab.x1 && ab.y0 <= bb.y1 && bb.y0 <= ab.y1 && distance(a, b) == 0.0 {
                return Some(true);
            }
        }
    }
    Some(false)
}

/// How a stroke of a group or layer goes along the outlines of type.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum GroupStroke {
    None,
    /// On paths that fills paint too, which keep the area of the fills.
    Shared,
    /// On paths that only the stroke paints.
    StrokeOnly,
}

thread_local! {
    /// Do the fills and strokes of type that is outlined share a path ([`TypeOnOnePath`])?
    static ON_ONE_PATH: Cell<bool> = const { Cell::new(false) };
    /// Does anything but the copies of Transform effects keep it there ([`TypeOnOnePath::but_for_copies`])?
    static RESHAPED: Cell<bool> = const { Cell::new(false) };
    /// Does a stroke of a group or layer go along the outlines of type ([`TypeOnOnePath::is_stroked`])?
    static STROKED: Cell<GroupStroke> = const { Cell::new(GroupStroke::None) };
    /// Do only the own fills of a group or layer paint the outlines of type ([`TypeOnOnePath::filled`])?
    static FILLED: Cell<bool> = const { Cell::new(false) };
    /// The group or layer whose own fills and strokes take no shapes from its members as they are drawn
    /// ([`OwnPaintApart`]).
    static PAINT_APART: Cell<Option<NodeId>> = const { Cell::new(None) };
    /// The type objects that give the own fills and strokes around them only their letters
    /// ([`LettersAlone`]).
    static LETTERS_ALONE: RefCell<HashSet<NodeId>> = RefCell::new(HashSet::new());
}

/// Until it is dropped, the own fills and strokes of a group or layer do not keep the type in it on one
/// path: their shapes come from outlines of their own.
#[must_use = "it counts only while it is held"]
pub(crate) struct OwnPaintApart(Option<NodeId>);

impl OwnPaintApart {
    pub(crate) fn enter(owner: &Node) -> Self {
        Self(PAINT_APART.replace(Some(owner.id)))
    }
}

impl Drop for OwnPaintApart {
    fn drop(&mut self) {
        PAINT_APART.set(self.0);
    }
}

/// Until it is dropped, the type objects in the groups and layers of some art give the own fills and
/// strokes around them only their letters ([`Self::takes`]), as live type does
/// ([`crate::group::member_shapes`]). Type in live objects, and in groups that reshape their members, is not
/// among them: its painted frame and its inline graphics are shapes there.
#[must_use = "it counts only while it is held"]
pub(crate) struct LettersAlone(HashSet<NodeId>);

impl LettersAlone {
    pub(crate) fn enter(art: &Node) -> Self {
        fn collect(n: &Node, ids: &mut HashSet<NodeId>) {
            for c in n.children().into_iter().flatten() {
                match c.kind {
                    // The art of live objects shares the id 0.
                    NodeKind::Text(_) if c.id != NodeId(0) => {
                        ids.insert(c.id);
                    }
                    NodeKind::Group { .. } | NodeKind::Layer { .. } if !reshapes_member_paths(c) => collect(c, ids),
                    _ => {}
                }
            }
        }
        let mut ids = HashSet::new();
        collect(art, &mut ids);
        Self(LETTERS_ALONE.replace(ids))
    }

    /// Are the painted frame and the inline graphics of the type `n` no shapes in the outlines made now?
    /// Only in those for the own fills or the own strokes alone, also where effects of the type keep it on
    /// one path ([`takes_own_paths`]). Not where such an effect makes pieces of its own of every path: a
    /// 3D effect, Vector Bevel, a plug-in, or one that works on what the type draws.
    pub(crate) fn takes(n: &Node) -> bool {
        let makes_pieces = |e: &Effect| crate::reshape::works_on_art(e) || (e.visible && vectorcraft_plugins::effect::plugin_id(&e.id).is_some());
        LETTERS_ALONE.with_borrow(|ids| ids.contains(&n.id))
            && (TypeOnOnePath::is_for_one_paint() || takes_own_paths(n))
            && !(crate::has_vector_bevel(n) || crate::has_solid(n) || crate::has_revolve(n))
            && !n.appearance.effects.iter().any(makes_pieces)
    }
}

impl Drop for LettersAlone {
    fn drop(&mut self) {
        LETTERS_ALONE.set(std::mem::take(&mut self.0));
    }
}

/// Until it is dropped, type outlined on this thread keeps its fills and strokes on one path when what
/// holds the outlines goes on taking them as shapes.
#[must_use = "it counts only while it is held"]
pub struct TypeOnOnePath {
    was: bool,
    was_reshaped: bool,
    was_stroked: GroupStroke,
    was_filled: bool,
    // Drop restores the settings on the thread that creates the guard.
    _thread: PhantomData<*const ()>,
}

impl TypeOnOnePath {
    fn new((one, reshaped): (bool, bool), stroked: GroupStroke, filled: bool) -> Self {
        Self {
            was: ON_ONE_PATH.replace(one),
            was_reshaped: RESHAPED.replace(reshaped),
            was_stroked: STROKED.replace(stroked),
            was_filled: FILLED.replace(filled),
            _thread: PhantomData,
        }
    }

    /// These paths, for the members of `owner`. When `owner` does nothing but move and copy its members
    /// ([`places_groups`]), the groups in it can still draw their own fills and strokes first
    /// ([`groups_paint_first`]).
    fn but_for_copies(self, owner: &Node) -> Self {
        if places_groups(owner) && !crate::group::has_own_paint(owner) {
            RESHAPED.set(self.was_reshaped);
        }
        self
    }

    /// Keep all type on one path.
    pub fn enter() -> Self {
        Self::when(true)
    }

    /// Leave type as it is without another of these around it, for art of its own such as a mask.
    pub fn separate() -> Self {
        Self::new((false, false), GroupStroke::None, false)
    }

    /// Keep the type in `n` on one path when `n` takes its members as shapes. A stroke of `n` shares
    /// their paths when its effects allow it.
    pub fn in_members_of(n: &Node) -> Self {
        // Its own fills and strokes leave the paths of the members as they are.
        let filled = FILLED.get() && !reshapes_member_paths(n);
        let paths = Self::sharing(takes_member_paths(n), shares_stroke(n));
        FILLED.set(filled);
        paths
    }

    /// Keep the type `id` of `doc` on one path when something it is in takes the paths of its members
    /// as shapes. The outlines replace the type, so an own stroke that shows on any of those objects
    /// shares their paths, whatever its effects.
    pub fn under_ancestors_of(doc: &Document, id: NodeId) -> Self {
        let around = doc.ancestry(id).unwrap_or_default();
        let around: Vec<&Node> = around.iter().filter(|a| **a != id).filter_map(|a| doc.node(*a)).collect();
        Self::sharing(around.iter().any(|n| takes_member_paths(n)), around.iter().any(|n| crate::group::has_own_stroke(n)))
    }

    /// Keep all type on one path that a stroke of a group or layer goes along.
    pub(crate) fn stroked() -> Self {
        Self::with(true, GroupStroke::StrokeOnly)
    }

    /// Outline type for the own fills of a group or layer alone: each type object is one path with the
    /// contours of its fonts and nothing else that it paints. Type that an effect of its own or around it
    /// reshapes is outlined as [`Self::enter`] has it.
    pub(crate) fn filled() -> Self {
        Self::new((true, true), STROKED.get(), true)
    }

    /// Keep the type that the effects of `owner` take, in it or `owner` itself, on one path when they
    /// reshape it ([`effects_take_paths`]). A stroke of `owner` itself then goes along what they make.
    pub(crate) fn under_effects_of(owner: &Node) -> Self {
        let takes_paths = effects_take_paths(owner);
        Self::sharing(takes_paths, takes_paths && crate::group::has_own_stroke(owner)).but_for_copies(owner)
    }

    /// [`Self::under_effects_of`] without the own stroke of `owner`.
    pub(crate) fn under_effects_alone(owner: &Node) -> Self {
        Self::when(effects_take_paths(owner)).but_for_copies(owner)
    }

    /// Keep all type on one path when `one`, or while another of these does.
    pub(crate) fn when(one: bool) -> Self {
        Self::with(one, GroupStroke::None)
    }

    fn sharing(one: bool, stroked: bool) -> Self {
        Self::with(one, if stroked { GroupStroke::Shared } else { GroupStroke::None })
    }

    fn with(one: bool, stroked: GroupStroke) -> Self {
        Self::new((one || ON_ONE_PATH.get(), one || RESHAPED.get()), stroked.max(STROKED.get()), FILLED.get() && !one)
    }

    /// Are these outlines for the own fills or the own strokes of a group or layer alone?
    pub(crate) fn is_for_one_paint() -> bool {
        FILLED.get() || Self::is_stroke_only()
    }

    /// Is the type `n` outlined only for the own fills of a group or layer ([`Self::filled`])?
    pub(crate) fn only_fills(n: &Node) -> bool {
        FILLED.get() && !takes_own_paths(n) && !crate::has_item_geometry(n)
    }

    /// Does a stroke of a group or layer go along the type outlined now?
    pub fn is_stroked() -> bool {
        STROKED.get() != GroupStroke::None
    }

    /// Are these outlines for the stroke of a group or layer alone?
    pub(crate) fn is_stroke_only() -> bool {
        STROKED.get() == GroupStroke::StrokeOnly
    }

    /// Keep the font contours where the shared outline would change the fill region and the type
    /// has no stroke of its own along the path.
    pub(crate) fn shared_paths(paths: TypePaths, own_stroke: bool) -> TypePaths {
        if STROKED.get() == GroupStroke::Shared && !own_stroke { paths.into_region() } else { paths }
    }
}

/// Does a group stroke share the member paths? Geometry effects that only place the members let
/// the stroke take a separate outline.
fn shares_stroke(n: &Node) -> bool {
    crate::group::has_own_stroke(n) && (!crate::has_geometry(&n.appearance.effects) || effects_take_paths(n))
}

impl Drop for TypeOnOnePath {
    fn drop(&mut self) {
        ON_ONE_PATH.set(self.was);
        RESHAPED.set(self.was_reshaped);
        STROKED.set(self.was_stroked);
        FILLED.set(self.was_filled);
    }
}

/// Does `n` take the paths of its members as shapes: a live object that does more than place copies, a
/// Shaper group, a compound shape, or an object with a visible geometry ([`effects_take_paths`]),
/// Pathfinder, Vector Bevel or 3D effect or, on a group or layer, a fill or stroke of its own that is
/// not [`OwnPaintApart`]? A fill and a stroke of one letter on two paths would be two shapes there.
pub(crate) fn takes_member_paths(n: &Node) -> bool {
    reshapes_member_paths(n) || (crate::group::has_own_paint(n) && PAINT_APART.get() != Some(n.id))
}

/// Can the groups and layers in `n` draw their own fills and strokes before the effects of `n` apply
/// ([`crate::group::paint_groups_of_type`])? They can when `n` only places them ([`places_groups`]) and
/// nothing around them takes their paths as shapes: with a fill or stroke of its own, `n` does unless it is
/// [`OwnPaintApart`] and makes no copies.
pub(crate) fn groups_paint_first(n: &Node) -> bool {
    let takes_shapes = crate::group::has_own_paint(n) && (PAINT_APART.get() != Some(n.id) || effects_take_paths(n));
    !RESHAPED.get() && places_groups(n) && !takes_shapes
}

/// Do the effects of `n` leave the art of its members as it is, but for the Transform effects that move or
/// copy it? One that changes strokes or patterns too does not: own fills and strokes do not follow it.
pub(crate) fn places_groups(n: &Node) -> bool {
    let places = |e: &&Effect| e.id == "distort.transform" && !crate::reshape::reaches_appearance(e);
    !takes_members_apart(n) && crate::reshape::geometry_effects(n).iter().all(places)
}

/// Does `n` take the paths of its members as shapes for more than its own fills and strokes
/// ([`takes_member_paths`])?
pub(crate) fn reshapes_member_paths(n: &Node) -> bool {
    effects_take_paths(n) || takes_members_apart(n)
}

/// [`reshapes_member_paths`] for anything but its geometry effects.
fn takes_members_apart(n: &Node) -> bool {
    let live_takes_paths = match &n.kind {
        NodeKind::Repeat(r) => r.distorted(),
        _ => vectorcraft_doc::live::is_live(n),
    };
    live_takes_paths
        || n.extras().shaper.is_some()
        || n.is_compound_shape()
        || crate::has_pathfinder(n)
        || crate::has_vector_bevel(n)
        || crate::has_solid(n)
        || crate::has_revolve(n)
}

/// Does a visible geometry effect of `n` take the paths of its art as shapes ([`take_paths`])?
pub(crate) fn effects_take_paths(n: &Node) -> bool {
    take_paths(&n.appearance.effects)
}

/// Does a visible geometry effect among `effects` take the paths of the art as shapes? A Transform
/// effect that makes no copies only places them, all of them alike, so it does not count.
pub(crate) fn take_paths(effects: &[Effect]) -> bool {
    effects.iter().any(|e| e.visible && crate::is_geometry(&e.id) && !only_places(e))
}

/// Is `e` a Transform effect that makes no copies?
fn only_places(e: &Effect) -> bool {
    e.id == "distort.transform" && crate::distort::transform_map(Rect::ZERO, &crate::merged_params(&e.id, &e.params), 0).1 == 0
}

/// Do the fills and strokes of the type `n` stay on one path once it is outlined? A geometry effect
/// of the type that reshapes its outlines ([`effects_take_paths`]) reshapes both alike only there. A
/// visible 3D effect on the type or on a visible fill or stroke takes its profile and its paints from
/// that path, and an effect of one can read the others there ([`reads_sibling_rows`]). Vector Bevel
/// makes facets of each path. They do under a [`TypeOnOnePath`] too.
pub fn outlines_as_one_path(n: &Node) -> bool {
    ON_ONE_PATH.get() || takes_own_paths(n)
}

/// Does an effect of the type `n` keep its fills and strokes on one path ([`outlines_as_one_path`])?
fn takes_own_paths(n: &Node) -> bool {
    effects_take_paths(n) || crate::has_vector_bevel(n) || crate::has_solid(n) || crate::has_revolve(n) || reads_sibling_rows(&n.appearance.items)
}

/// Does a visible effect of a visible fill or stroke among `items` read the others? Outline Stroke
/// on a fill takes the settings of the stroke, and a plug-in is given all the fills and strokes.
pub(crate) fn reads_sibling_rows(items: &[AppearanceItem]) -> bool {
    let plugin = |effects: &[Effect]| effects.iter().any(|e| e.visible && vectorcraft_plugins::effect::plugin_id(&e.id).is_some());
    items.iter().filter(|item| item.visible()).any(|item| plugin(item.effects()) || (item.is_fill() && outlines_stroke(item.effects())))
}

/// How many pieces at the end of `pieces`, the members of outlined type ([`crate::outline_text_to_paint`]),
/// draw `items`, the object's own fills and strokes over its characters. They are one path, or one
/// for each row of [`TypePaths::rows`].
pub fn pieces_of_rows(pieces: &[Arc<Node>], items: &[AppearanceItem]) -> usize {
    let mut left = items.len();
    let mut count = 0;
    for piece in pieces.iter().rev().take_while(|piece| matches!(piece.kind, NodeKind::Path { .. })) {
        let held = piece.appearance.items.len();
        if held == 0 || held > left {
            break;
        }
        left -= held;
        count += 1;
    }
    if left == 0 { count } else { 0 }
}
