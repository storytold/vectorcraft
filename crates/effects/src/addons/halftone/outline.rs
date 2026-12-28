//! The outline that Clip to Art clips the dots to: the areas of the art, with the strokes of the
//! paths that paint nothing else and what outward contour gradients paint around them. Without those
//! strokes, the dots of a stroked line would be clipped to a path that encloses no area, and the line
//! would disappear.

use std::sync::Arc;

use craft_geom::kurbo::{ParamCurveExtrema, Vec2};
use craft_geom::{Affine, BezPath, FillRule, ParamCurve, PathData, PathSeg, Point, Rect, Shape, SubPath};
use vectorcraft_doc::color::{Color, ContourGradient, Paint};
use vectorcraft_doc::contour_corners::OutwardCorner;
use vectorcraft_doc::live::with_placement_work;
use vectorcraft_doc::{AppearanceItem, Document, LineJoin, Node, NodeId, NodeKind, StrokeLayer};

use super::strokes::{DEEPEST, MOST_EVALUATED, Piece, drawn_art_within, is_plain_container, not_drawn, pieces};

/// The most strokes the outline takes in.
const MOST_STROKES: usize = 4096;
/// The most path elements that what those strokes paint may have together. A dashed stroke has some
/// for each of its dashes.
const MOST_ELEMENTS: usize = 65_536;
/// A path whose points are all this near one line, in points, encloses no area.
const FLAT: f64 = 1e-6;
/// The most bands a [`Boundary`] is sorted into.
const MOST_BANDS: usize = 256;
/// The most bands that hold a copy of one segment.
const MOST_COPIES: usize = 8;
/// The most times [`clip_dots`] clips.
const MOST_CLIPS: usize = 16;
/// The most strokes with too many path elements that the walk makes before it stops.
const MOST_OVERSIZED: usize = 16;
/// The most spikes of sharp corners that are united with their area. More of them overlap it.
const MOST_SPIKES: usize = 1024;

/// The art a brushed stroke paints along a path, as objects that have no brush. `None` for a stroke
/// that draws without a brush. The objects and anchors made of a brush's own art come off the number
/// given, and no more are made once it is 0.
pub type BrushPieces<'a> = &'a dyn Fn(&PathData, &StrokeLayer, &mut usize) -> Option<Vec<Node>>;

/// The outline Clip to Art clips the dots of `nodes`, art drawn in `doc`, to: their clip outline
/// taken together, with what the strokes paint of each path that has no visible fill, and of the
/// subpaths that enclose no area on a path that has one. A brushed stroke with such a subpath is taken
/// in whole. An outward contour gradient on a fill, or on a stroke that is taken in, adds the area it
/// paints around it.
///
/// The strokes past [`MOST_STROKES`] are left out, and so is a stroke that would take the elements past
/// [`MOST_ELEMENTS`]. After [`MOST_OVERSIZED`] of the latter, the rest of the strokes are too.
///
/// `None`, for dots that are not clipped, when nothing in the art has an outline, when strokes were
/// left out of art with no area besides, and when the outline has no area because the art draws
/// something that is not in it (a symbol instance, a 3D effect, a plug-in's art).
pub fn art_outline(doc: &Document, nodes: &[Node], brush_pieces: BrushPieces) -> Option<(BezPath, FillRule)> {
    art_outline_within(doc, nodes, brush_pieces, (MOST_STROKES, MOST_ELEMENTS))
}

/// [`art_outline`] with at most `strokes` strokes, whose paint has at most `elements` path elements.
fn art_outline_within(doc: &Document, nodes: &[Node], brush_pieces: BrushPieces, (strokes, elements): (usize, usize)) -> Option<(BezPath, FillRule)> {
    let outline = crate::clip_outline(&group(nodes))?;
    let mut walk = Strokes {
        doc,
        brush_pieces,
        strokes_left: strokes,
        elements_left: elements,
        evaluated_left: MOST_EVALUATED,
        inline_left: MOST_EVALUATED,
        placed: Affine::IDENTITY,
        grown: vec![],
        grown_left: elements,
        grown_out: 0,
        regions: vec![],
        missed: false,
        left_out: 0,
    };
    for n in nodes {
        walk.add(&doc.with_open_fills_hidden_in(n), DEEPEST);
    }
    // The dots stay whole without an outline.
    if walk.left_out > 0 && !has_area(&outline.0) {
        return None;
    }
    if walk.grown_out > 0 {
        crate::note_incomplete_effect();
    }
    if walk.left_out == 0 && walk.regions.is_empty() && walk.grown.is_empty() {
        return (!walk.missed || has_area(&outline.0)).then_some(outline);
    }
    let outline = has_area(&outline.0).then_some(outline);
    match unite(outline.iter().chain(&walk.regions).chain(&walk.grown)) {
        Some(united) => (!walk.missed || has_area(&united)).then_some((united, FillRule::NonZero)),
        None => outline,
    }
}

/// `regions` as one path to fill non-zero, or `None` when one of them is not a path that can be
/// resolved, such as one too far from the origin.
fn unite<'a>(regions: impl Iterator<Item = &'a (BezPath, FillRule)>) -> Option<BezPath> {
    let paths: Vec<(PathData, FillRule)> = regions.map(|(bp, rule)| (PathData::from_bezpath(bp), *rule)).collect();
    let refs: Vec<(&PathData, FillRule)> = paths.iter().map(|(path, rule)| (path, *rule)).collect();
    let united = craft_pathops::try_unite_all(&refs).ok().or_else(|| wound_alike(&refs))?;
    Some(united.to_bezpath())
}

/// `paths`, too complex to unite, as the subpaths of one path. Each is resolved and wound the same way,
/// so that where two of them overlap they add up and a hole in one is not filled.
fn wound_alike(paths: &[(&PathData, FillRule)]) -> Option<PathData> {
    let mut subpaths = vec![];
    for (path, rule) in paths {
        let mut path = craft_pathops::try_normalize(path, *rule).ok()?;
        if path.subpaths.iter().map(SubPath::signed_area).sum::<f64>() < 0.0 {
            path.reverse();
        }
        subpaths.extend(path.subpaths);
    }
    Some(PathData::new(subpaths))
}

/// The area `contour`, an outward gradient, paints on the fill of `path` under `rule` and around it:
/// the box around that paint when the area cannot be worked out. `None` when the fill has no area, or
/// is too complex for the gradient, which then paints only the fill. The distance is measured in the
/// space that `placed` brings to that of `path`, as in type with a transform. The path is enlarged as
/// it is to be painted, so a tiny one keeps its area.
fn grown(path: &PathData, rule: FillRule, contour: ContourGradient, placed: Affine) -> Option<(BezPath, FillRule)> {
    let placed = if placed.determinant().abs() > 0.0 && placed.inverse().is_finite() { placed } else { Affine::IDENTITY };
    let path = path.clone().transformed(placed.inverse());
    let shape = path.bounds()?;
    let (area, there, scale) = crate::contour::enlarged_region(&path.to_bezpath(), rule, contour)?;
    let large = ContourGradient { distance: contour.distance * scale, ..contour };
    let around = grown_area(&area, large).map(|around| there.inverse() * around);
    let around = around.unwrap_or_else(|| contour.bounds(shape).to_path(0.1));
    Some((placed * around, FillRule::NonZero))
}

/// [`grown`] of `area`, a clean path. A stroke of twice the distance reaches as far as round corners
/// do, and the spikes of sharp ones are added to it.
fn grown_area(area: &PathData, contour: ContourGradient) -> Option<BezPath> {
    let corners = if contour.is_sharp() { OutwardCorner::of(area) } else { vec![] };
    let mut edge = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0 * contour.distance);
    edge.join = LineJoin::Round;
    let edge = crate::stroke::without_lobe_fallback(|| crate::stroke::try_outline_region(area, FillRule::NonZero, &edge)).ok()?;
    let spikes = corners.iter().map(|corner| {
        let mut spike = BezPath::new();
        for (i, p) in corner.spike(contour.distance).into_iter().enumerate() {
            if i == 0 { spike.move_to(p) } else { spike.line_to(p) }
        }
        spike.close_path();
        PathData::from_bezpath(&spike)
    });
    let parts: Vec<PathData> = [area.clone(), edge].into_iter().chain(spikes).collect();
    let refs: Vec<(&PathData, FillRule)> = parts.iter().map(|part| (part, FillRule::NonZero)).collect();
    let united = if corners.len() > MOST_SPIKES { None } else { craft_pathops::try_unite_all(&refs).ok() };
    united.or_else(|| wound_alike(&refs)).map(|area| area.to_bezpath())
}

/// The contour gradient of `paint`, when it paints around what it is on.
fn outward(paint: &Paint) -> Option<ContourGradient> {
    let clear = matches!(paint, Paint::Gradient(g) if g.has_only_transparent_stops());
    paint.contour().filter(|contour| contour.outset() > 0.0 && !clear)
}

/// Type `n` split into character paint and object paint, retaining strokes that can grow the outline.
fn outward_type(n: &Node) -> [Option<Node>; 2] {
    let NodeKind::Text(t) = &n.kind else { return [None, None] };
    let visible_fill = |item: &AppearanceItem| item.is_fill() && crate::paints(item) && item.opacity() > 0.0;
    let object_fill = n.appearance.items.iter().any(visible_fill);
    let character_fill = t.runs.iter().any(|r| !r.style.fill.is_none());
    let bare_object = !character_fill && !object_fill;
    let bare_character = |style: &vectorcraft_doc::CharStyle| !object_fill && style.fill.is_none() && style.has_stroke();
    let on_items = |items: &[AppearanceItem], allow_strokes| {
        items.iter().any(|item| (item.is_fill() || allow_strokes && crate::paints(item) && item.opacity() > 0.0) && outward(item.paint()).is_some())
    };
    let characters =
        t.runs.iter().any(|r| outward(&r.style.fill).is_some() || bare_character(&r.style) && outward(&r.style.stroke).is_some()).then(|| {
            let mut n = n.clone();
            n.appearance.items.clear();
            if let NodeKind::Text(t) = &mut n.kind {
                t.type_path_paint = None;
                for run in &mut t.runs {
                    if !bare_character(&run.style) && outward(&run.style.stroke).is_some() {
                        run.style.stroke = Paint::None;
                    }
                }
            }
            n
        });
    let whole = (on_items(&n.appearance.items, bare_object) || t.type_path_appearance().is_some_and(|a| on_items(&a.items, true))).then(|| {
        let mut n = n.clone();
        if !bare_object {
            for item in &mut n.appearance.items {
                if !item.is_fill() && outward(item.paint()).is_some() {
                    *item.paint_mut() = Paint::None;
                }
            }
        }
        if let NodeKind::Text(t) = &mut n.kind {
            for run in &mut t.runs {
                (run.style.fill, run.style.stroke) = (Paint::None, Paint::None);
            }
        }
        n
    });
    [characters, whole]
}

fn group(nodes: &[Node]) -> Node {
    Node::group(NodeId(u64::MAX), nodes.iter().cloned().map(Arc::new).collect())
}

/// A walk over the art for the strokes that its outline takes in.
struct Strokes<'a> {
    doc: &'a Document,
    brush_pieces: BrushPieces<'a>,
    strokes_left: usize,
    elements_left: usize,
    evaluated_left: usize,
    /// The evaluation budget for contour paint in inline graphics.
    inline_left: usize,
    /// The transform of live type whose character gradients are measured in text space.
    placed: Affine,
    /// What outward gradients paint, with the fills and strokes they are on, how many more path
    /// elements that may have, and how many were left out for having more.
    grown: Vec<(BezPath, FillRule)>,
    grown_left: usize,
    grown_out: usize,
    /// What the strokes paint, each under its own fill rule.
    regions: Vec<(BezPath, FillRule)>,
    /// Whether the art draws something that is neither in its clip outline nor in `regions`.
    missed: bool,
    /// How many strokes were left out. At [`MOST_OVERSIZED`] only contour growth is collected.
    left_out: usize,
}

impl Strokes<'_> {
    fn add(&mut self, n: &Node, deeper: usize) {
        // A clip group shows its art in the area of its clipping path, which is in the clip outline.
        if (self.left_out >= MOST_OVERSIZED && self.grown_out >= MOST_OVERSIZED) || not_drawn(n, false) || n.opacity <= 0.0 || n.clips() {
            return;
        }
        if crate::has_revolve(n) || crate::has_solid(n) || crate::has_plugin_effect(n) {
            self.missed = true;
            return;
        }
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } if !crate::has_transform_art(n) && !crate::has_transform_copies(n) => {
                self.leaf(n, deeper);
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } if is_plain_container(n) => {
                for c in children.iter().skip(usize::from(n.extras().shaper.is_some())) {
                    self.add(c, deeper);
                }
            }
            // The clip outline holds their glyphs and frames, and not the paint around the glyphs.
            NodeKind::Text(t) => {
                let characters = if crate::reshape::reshapes_for_drawing(n) { Affine::IDENTITY } else { t.xf };
                if deeper > 0
                    && self.grown_out < MOST_OVERSIZED
                    && self.inline_left > 0
                    && t.runs.iter().any(|r| r.inline.is_some())
                    && let Some(art) = crate::measuring_effects(|| Self::evaluated_type(self.doc, n, &mut self.inline_left))
                {
                    crate::reshape::each_inline(&art, &mut |graphic| self.grow_inline(graphic, deeper - 1));
                }
                for (part, placed) in outward_type(n).into_iter().zip([characters, Affine::IDENTITY]) {
                    let Some(part) = part else { continue };
                    let Some((mut art, deeper)) =
                        deeper.checked_sub(1).and_then(|deeper| Some((Self::evaluated_type(self.doc, &part, &mut self.evaluated_left)?, deeper)))
                    else {
                        self.missed = true;
                        continue;
                    };
                    crate::reshape::without_inlines(&mut art);
                    let around = std::mem::replace(&mut self.placed, placed);
                    self.add(&art, deeper);
                    self.placed = around;
                }
            }
            NodeKind::Image(_) | NodeKind::PlacedDocument(_) => {}
            NodeKind::SymbolInstance { .. } => self.missed = true,
            _ if self.left_out >= MOST_OVERSIZED && !may_grow(n) => {}
            _ => match deeper.checked_sub(1).and_then(|deeper| Some((self.evaluated(n)?, deeper))) {
                Some((art, deeper)) => self.add(&art, deeper),
                None => self.missed = true,
            },
        }
    }

    /// `n` as the art it draws, taken from the budget of evaluated nodes.
    /// Without evaluated art, the outline takes in no strokes of `n`.
    fn evaluated(&mut self, n: &Node) -> Option<Node> {
        drawn_art_within(self.doc, n, &mut self.evaluated_left).flatten()
    }

    /// Type laid out with its inline graphics and reshaped by its object effects.
    fn evaluated_type(doc: &Document, n: &Node, left: &mut usize) -> Option<Node> {
        with_placement_work(left, || {
            let art = crate::reshape::painted_type_art(doc, n);
            let nodes = art.as_ref().map_or(0, Node::count_with_masks);
            (art, nodes)
        })?
        .0
    }

    /// Add the contour paint of placed inline artwork in document units.
    fn grow_inline(&mut self, n: &Node, deeper: usize) {
        if self.grown_out >= MOST_OVERSIZED || not_drawn(n, false) || n.opacity <= 0.0 || n.clips() {
            return;
        }
        if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || crate::has_transform_art(n) || crate::has_transform_copies(n) {
            if is_plain_container(n)
                && let Some(children) = n.children()
            {
                for child in children.iter().skip(usize::from(n.extras().shaper.is_some())) {
                    self.grow_inline(child, deeper);
                }
            } else if let Some(deeper) = deeper.checked_sub(1)
                && let Some(art) = crate::measuring_effects(|| drawn_art_within(self.doc, n, &mut self.inline_left)).flatten()
            {
                self.grow_inline(&art, deeper);
            }
            return;
        }
        if n.appearance.items.iter().any(|item| outward(item.paint()).is_some()) {
            for piece in pieces(n).into_iter().filter(|piece| outward(piece.item.paint()).is_some()) {
                match &piece.item {
                    AppearanceItem::Fill(fill) => self.grow_at(&fill.paint, &piece.path, piece.rule, Affine::IDENTITY),
                    AppearanceItem::Stroke(stroke) if stroke.brush.is_none() => {
                        if let Ok(region) =
                            crate::stroke::without_lobe_fallback(|| crate::stroke::try_outline_region(&piece.path, piece.rule, stroke))
                        {
                            self.grow_at(&stroke.paint, &region, FillRule::NonZero, Affine::IDENTITY);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// The strokes of `n`, a path or compound path, and what its fills paint around it.
    fn leaf(&mut self, n: &Node, deeper: usize) {
        if self.grown_out < MOST_OVERSIZED && n.appearance.items.iter().any(|item| item.is_fill() && outward(item.paint()).is_some()) {
            for piece in pieces(n).into_iter().filter(|p| p.item.is_fill()) {
                self.grow(piece.item.paint(), &piece.path, piece.rule);
            }
        }
        let grows_stroke = |item: &AppearanceItem| !item.is_fill() && outward(item.paint()).is_some();
        if self.left_out >= MOST_OVERSIZED && (self.grown_out >= MOST_OVERSIZED || !n.appearance.items.iter().any(grows_stroke)) {
            return;
        }
        for (piece, bare) in bare_strokes(n) {
            let AppearanceItem::Stroke(stroke) = &piece.item else { continue };
            let keep = self.left_out < MOST_OVERSIZED && self.strokes_left > 0;
            if keep {
                self.strokes_left -= 1;
            } else {
                self.left_out = MOST_OVERSIZED;
                if self.grown_out >= MOST_OVERSIZED || !grows_stroke(&piece.item) {
                    continue;
                }
            }
            self.stroke(piece.path, &bare, piece.rule, stroke, deeper, keep);
        }
    }

    /// Adds `region` to the outline, or notes that it has too many elements for it.
    fn push(&mut self, region: (BezPath, FillRule)) {
        match self.elements_left.checked_sub(region.0.elements().len()) {
            Some(left) => {
                self.elements_left = left;
                self.regions.push(region);
            }
            None => self.left_out += 1,
        }
    }

    /// Adds what `paint` on the fill of `path` paints around it. What has no room in `grown` is left
    /// out, and takes no room from the strokes.
    fn grow(&mut self, paint: &Paint, path: &PathData, rule: FillRule) {
        self.grow_at(paint, path, rule, self.placed);
    }

    fn grow_at(&mut self, paint: &Paint, path: &PathData, rule: FillRule, placed: Affine) {
        if self.grown_out >= MOST_OVERSIZED {
            return;
        }
        let Some(around) = outward(paint).and_then(|contour| grown(path, rule, contour, placed)) else { return };
        match self.grown_left.checked_sub(around.0.elements().len()) {
            Some(left) => {
                self.grown_left = left;
                self.grown.push(around);
            }
            None => self.grown_out += 1,
        }
    }

    /// What `stroke` paints along the `bare` subpaths of `path`. A brush draws along the whole path:
    /// where it puts its art can depend on every subpath.
    fn stroke(&mut self, mut path: PathData, bare: &[bool], rule: FillRule, stroke: &StrokeLayer, deeper: usize, keep: bool) {
        // Making one more than is left tells a brush with too much art from one that fills the room.
        let mut left = if keep { self.elements_left } else { self.grown_left }.saturating_add(1);
        let Some(art) = (self.brush_pieces)(&path, stroke, &mut left) else {
            keep_bare(&mut path, bare);
            // The outline only clips the dots: an inner lobe it keeps is not a warning about the art.
            match crate::stroke::without_lobe_fallback(|| crate::stroke::try_outline_region(&path, rule, stroke)) {
                Ok(region) if region.is_empty() => {}
                Ok(region) => {
                    if keep {
                        self.push((region.to_bezpath(), FillRule::NonZero));
                    }
                    self.grow(&stroke.paint, &region, FillRule::NonZero);
                }
                Err(_) => self.missed = true,
            }
            return;
        };
        if left == 0 {
            if keep {
                self.left_out += 1;
            }
            if outward(&stroke.paint).is_some() {
                self.grown_out += 1;
            }
            return;
        }
        if art.is_empty() {
            return;
        }
        if keep {
            match crate::clip_outline(&group(&art)) {
                Some(outline) if has_area(&outline.0) => self.push(outline),
                Some(_) => {}
                None => self.missed = true,
            }
        }
        // The brush's art can hold strokes too.
        let Some(deeper) = deeper.checked_sub(1) else {
            self.missed = true;
            return;
        };
        for n in &art {
            self.add(n, deeper);
        }
    }
}

/// Whether the source art has contour paint or inline artwork that can supply it.
fn may_grow(n: &Node) -> bool {
    let rows = |a: &vectorcraft_doc::Appearance| a.items.iter().any(|item| outward(item.paint()).is_some());
    n.try_walk(&mut |n| {
        let characters = matches!(&n.kind, NodeKind::Text(t) if t.type_path_appearance().is_some_and(rows)
            || t.runs.iter().any(|r| r.inline.is_some() || outward(&r.style.fill).is_some() || outward(&r.style.stroke).is_some()));
        if characters || rows(&n.appearance) { std::ops::ControlFlow::Break(()) } else { std::ops::ControlFlow::Continue(()) }
    })
    .is_break()
}

/// The strokes of `n`, a path or compound path, that the outline takes in, bottom to top. Each comes
/// with which subpaths of its path are bare: those in which no fill paints an area.
pub(super) fn bare_strokes(n: &Node) -> Vec<(Piece, Vec<bool>)> {
    let pieces = pieces(n);
    // For each fill, which of its subpaths enclose an area.
    let fills: Vec<Vec<bool>> = pieces.iter().filter(|p| p.item.is_fill()).map(|p| p.path.subpaths.iter().map(|sp| !is_flat(sp)).collect()).collect();
    let bare = |piece: &Piece| -> Vec<bool> {
        // The effects of the rows can bend one and the same subpath in one row and not in another.
        let count = piece.path.subpaths.len();
        let filled =
            |(i, sp): (usize, &SubPath)| fills.iter().any(|fill| if fill.len() == count { fill[i] } else { fill.contains(&true) && !is_flat(sp) });
        piece.path.subpaths.iter().enumerate().map(|sp| !filled(sp)).collect()
    };
    let strokes = pieces.into_iter().filter(|p| !p.item.is_fill());
    strokes.map(|p| (bare(&p), p)).filter(|(bare, _)| bare.contains(&true)).map(|(bare, p)| (p, bare)).collect()
}

/// Takes the subpaths of `path` that are not `bare` ([`bare_strokes`]) out of it.
pub(super) fn keep_bare(path: &mut PathData, bare: &[bool]) {
    let mut bare = bare.iter();
    path.subpaths.retain(|_| bare.next() == Some(&true));
}

/// Does any subpath of `path` enclose an area, once closed?
fn has_area(path: &BezPath) -> bool {
    PathData::from_bezpath(path).subpaths.iter().any(|sp| !is_flat(sp))
}

/// Do all the points of `sp`, those of its curves' handles included, lie on one line?
fn is_flat(sp: &SubPath) -> bool {
    let curves = || (0..sp.segment_count()).map(|i| sp.segment(i));
    let Some(start) = curves().next().map(|c| c.p0) else { return true };
    let from_start = || curves().flat_map(|c| [c.p1, c.p2, c.p3]).map(|p| p - start);
    let far = from_start().fold(Vec2::ZERO, |far, v| if v.hypot2() > far.hypot2() { v } else { far });
    let length = far.hypot();
    length <= FLAT || from_start().all(|v| far.cross(v).abs() <= FLAT * length)
}

/// The segments of an outline whose subpaths are all closed, sorted into bands from top to bottom, so
/// that finding those near a dot does not look at every segment of the outline.
pub(super) struct Boundary {
    top: f64,
    /// The height of a band.
    step: f64,
    /// The segments that reach into each band. A segment can be in several.
    bands: Vec<Band>,
    /// The segments that reach into more than [`MOST_COPIES`] bands.
    tall: Band,
}

/// Some of the segments of a [`Boundary`].
#[derive(Clone, Default)]
struct Band {
    /// The box of each segment.
    boxes: Vec<Rect>,
    /// Each segment as an open subpath.
    edges: BezPath,
}

impl Band {
    fn push(&mut self, segment: &PathSeg, bounds: Rect) {
        self.boxes.push(bounds);
        self.edges.move_to(segment.start());
        self.edges.push(segment.as_path_el());
    }
}

impl Boundary {
    pub(super) fn new(segments: Vec<PathSeg>) -> Self {
        let boxes: Vec<Rect> = segments.iter().map(ParamCurveExtrema::bounding_box).collect();
        let (top, bottom) = boxes.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(top, bottom), b| (top.min(b.y0), bottom.max(b.y1)));
        let count = if bottom > top { boxes.len().clamp(1, MOST_BANDS) } else { 1 };
        let mut made = Self { top, step: (bottom - top) / count as f64, bands: vec![Band::default(); count], tall: Band::default() };
        for (segment, b) in segments.iter().zip(boxes) {
            let reached = made.reached(b);
            if reached.end() - reached.start() >= MOST_COPIES {
                made.tall.push(segment, b);
                continue;
            }
            for band in &mut made.bands[reached] {
                band.push(segment, b);
            }
        }
        made
    }

    /// The band at height `y`: the first or the last one when `y` is above or below them all.
    fn band(&self, y: f64) -> usize {
        (((y - self.top) / self.step) as usize).min(self.bands.len() - 1)
    }

    /// The bands that `r` reaches into.
    fn reached(&self, r: Rect) -> std::ops::RangeInclusive<usize> {
        let (a, b) = (self.band(r.y0), self.band(r.y1));
        a.min(b)..=a.max(b)
    }

    /// Does the box of any segment touch `r`?
    pub(super) fn touches(&self, r: Rect) -> bool {
        let near = self.bands[self.reached(r)].iter().chain([&self.tall]);
        near.flat_map(|band| &band.boxes).any(|b| touch(*b, r))
    }

    /// Is `p` in the area the outline fills under `rule`? The segments that a level line through `p`
    /// meets are in the band of `p` or are tall ones.
    pub(super) fn fill_contains(&self, rule: FillRule, p: Point) -> bool {
        let winding = self.bands[self.band(p.y)].edges.winding(p) + self.tall.edges.winding(p);
        match rule {
            FillRule::NonZero => winding != 0,
            FillRule::EvenOdd => winding % 2 != 0,
        }
    }
}

/// Do `a` and `b` have a point in common, one on their edges included?
pub(super) fn touch(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && a.x1 >= b.x0 && a.y0 <= b.y1 && a.y1 >= b.y0
}

/// `dots` clipped by `clip`, which gives `None` for more than it can clip at once: they are then
/// clipped in halves, and again in halves of those. The dots left after [`MOST_CLIPS`] tries stay
/// whole.
pub(super) fn clip_dots(dots: &[PathData], clip: impl Fn(&PathData) -> Option<PathData>) -> Vec<SubPath> {
    let (mut out, mut tries) = (vec![], MOST_CLIPS);
    // The parts still to clip, the first of them last.
    let mut parts = vec![dots];
    while let Some(part) = parts.pop() {
        let whole = PathData::new(part.iter().flat_map(|dot| dot.subpaths.iter().cloned()).collect());
        let clipped = if tries > 0 { clip(&whole) } else { None };
        match clipped {
            Some(clipped) => out.extend(clipped.subpaths),
            None if tries > 1 && part.len() > 1 => {
                let (first, second) = part.split_at(part.len() / 2);
                parts.extend([second, first]);
            }
            None => out.extend(whole.subpaths),
        }
        tries = tries.saturating_sub(1);
    }
    out
}

#[cfg(test)]
mod tests {
    use craft_geom::hit::fill_contains;
    use craft_geom::{Line, shapes};
    use serde_json::json;
    use vectorcraft_doc::color::{ContourCorners, ContourDirection, Gradient, GradientKind, GradientPaint};
    use vectorcraft_doc::{
        Appearance, BlendSpacing, BlendSpec, CharStyle, Dash, FillLayer, InlineArt, PerspectiveAttachment, Symbol, TextObject, TextRun,
    };

    use super::*;

    const UNBRUSHED: BrushPieces = &|_, _, _| None;

    fn fill() -> AppearanceItem {
        AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)))
    }

    fn stroke(width: f64) -> AppearanceItem {
        AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), width))
    }

    fn path(id: u64, path: PathData, items: Vec<AppearanceItem>) -> Node {
        Node::path(NodeId(id), path, Appearance { items, ..Default::default() })
    }

    /// A line from (0, `y`) to (100, `y`).
    fn line(id: u64, y: f64, items: Vec<AppearanceItem>) -> Node {
        path(id, shapes::line(Point::new(0.0, y), Point::new(100.0, y)), items)
    }

    /// An open arc that rises from (0, 0) and comes down at (100, 0), its top at (50, -30).
    fn arc(items: Vec<AppearanceItem>) -> Node {
        let mut arc = BezPath::new();
        arc.move_to((0.0, 0.0));
        arc.curve_to((0.0, -40.0), (100.0, -40.0), (100.0, 0.0));
        path(1, PathData::from_bezpath(&arc), items)
    }

    fn outline(nodes: &[Node]) -> Option<(BezPath, FillRule)> {
        art_outline(&Document::new(200.0, 200.0), nodes, UNBRUSHED)
    }

    fn holds((path, rule): &(BezPath, FillRule), x: f64, y: f64) -> bool {
        fill_contains(path, *rule, Point::new(x, y))
    }

    /// A straight line encloses nothing, with or without a fill: the outline is the stroke, and ends
    /// where the stroke does.
    #[test]
    fn a_straight_line_is_outlined_by_its_stroke() {
        for items in [vec![stroke(20.0)], vec![fill(), stroke(20.0)]] {
            let o = outline(&[line(1, 50.0, items.clone())]).unwrap();
            assert!(holds(&o, 50.0, 41.0) && holds(&o, 50.0, 59.0), "{items:?}: {:?}", o.0.bounding_box());
            assert!(!holds(&o, 50.0, 39.0) && !holds(&o, 50.0, 61.0), "{items:?}: {:?}", o.0.bounding_box());
        }
        // The box of a slanted line has an area, and the line has none.
        let slanted = path(1, shapes::line(Point::new(0.0, 0.0), Point::new(100.0, 70.0)), vec![fill(), stroke(20.0)]);
        let o = outline(&[slanted]).unwrap();
        assert!(holds(&o, 50.0, 28.0) && holds(&o, 50.0, 42.0), "{:?}", o.0.bounding_box());
        assert!(!holds(&o, 50.0, 10.0) && !holds(&o, 50.0, 60.0), "{:?}", o.0.bounding_box());
    }

    fn contour(distance: f64, direction: ContourDirection, corners: ContourCorners) -> Paint {
        let contour = Some(ContourGradient { distance, direction, corners });
        let gradient = Gradient { kind: GradientKind::Contour, ..Gradient::default() };
        Paint::Gradient(Box::new(GradientPaint { contour, ..GradientPaint::new(gradient) }))
    }

    #[test]
    fn halftone_inline_contours_keep_their_document_distance() {
        let mut doc = Document::new(400.0, 400.0);
        let paint = contour(12.0, ContourDirection::Outward, ContourCorners::Round);
        let square = path(2, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), vec![AppearanceItem::Fill(FillLayer::new(paint.clone()))]);
        doc.symbols.push(Symbol { name: "Square".into(), art: Arc::new(square), dynamic: false });
        for fill in [paint, Paint::solid(Color::BLACK)] {
            let style = CharStyle { fill, size: 40.0, ..Default::default() };
            let mut t = TextObject::point(Point::new(100.0, 150.0), "H", style.clone());
            t.xf *= Affine::scale(0.5);
            let mut inline = InlineArt::new("Square");
            inline.baseline_shift = 100.0;
            t.runs.push(TextRun::inline(inline, style.clone()));
            t.runs.push(TextRun::new("H", style));
            let n = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
            let art = crate::reshape::painted_type_art(&doc, &n).unwrap();
            let mut graphic = None;
            crate::reshape::each_inline(&art, &mut |n| graphic = n.geometric_bounds());
            let b = graphic.unwrap();
            let o = art_outline(&doc, &[n], UNBRUSHED).unwrap();
            let x = b.center().x;
            assert!(holds(&o, x, b.y0 - 10.0), "{b:?}");
            assert!(!holds(&o, x, b.y0 - 14.0), "{b:?}");
        }
    }

    #[test]
    fn halftone_projected_type_contours_keep_their_document_distance() {
        let fill = contour(20.0, ContourDirection::Outward, ContourCorners::Round);
        let style = CharStyle { fill, size: 40.0, ..Default::default() };
        let mut t = TextObject::point(Point::new(40.0, 60.0), "H", style);
        t.xf *= Affine::scale(0.25);
        let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
        let mut plane = PerspectiveAttachment::new("left", 0.0);
        plane.projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.002, 0.0, 1.0]);
        n.extras_mut().perspective = Some(Box::new(plane));
        let b = crate::clip_outline(&n).unwrap().0.bounding_box();
        let o = outline(&[n]).unwrap().0.bounding_box();
        assert!(o.x1 > b.x1 + 18.0 && o.x1 < b.x1 + 21.0, "{o:?} around {b:?}");
    }

    #[test]
    fn halftone_reshaped_type_contours_keep_their_document_distance() {
        let fill = contour(20.0, ContourDirection::Outward, ContourCorners::Round);
        let style = CharStyle { fill, size: 40.0, ..Default::default() };
        let mut t = TextObject::point(Point::new(40.0, 60.0), "H", style);
        t.xf *= Affine::scale(0.25);
        let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
        n.appearance.effects.push(crate::new_effect("distort.transform", &json!({"moveV": 70})).unwrap());
        let b = crate::clip_outline(&n).unwrap().0.bounding_box();
        let o = outline(&[n]).unwrap().0.bounding_box();
        assert!(o.x1 > b.x1 + 18.0 && o.x1 < b.x1 + 21.0, "{o:?} around {b:?}");
    }

    #[test]
    fn halftone_grows_only_bare_type_contour_strokes() {
        let paint = contour(12.0, ContourDirection::Outward, ContourCorners::Round);
        for character_stroke in [true, false] {
            for (character_fill, object_fill) in [(false, false), (true, false), (false, true)] {
                let mut style = CharStyle { fill: Paint::None, size: 40.0, ..Default::default() };
                if character_fill {
                    style.fill = Paint::solid(Color::BLACK);
                }
                if character_stroke {
                    style.stroke = paint.clone();
                    style.stroke_width = 4.0;
                }
                let t = TextObject::point(Point::new(40.0, 60.0), "H", style);
                let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
                if object_fill {
                    n.appearance.items.push(fill());
                }
                if !character_stroke {
                    n.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(paint.clone(), 4.0)));
                }
                let b = crate::clip_outline(&n).unwrap().0.bounding_box();
                let o = outline(&[n]).unwrap().0.bounding_box();
                let bare = !character_fill && !object_fill;
                assert_eq!(o.x1 > b.x1 + 10.0, bare, "{character_stroke}, {character_fill}, {object_fill}: {o:?} around {b:?}");
            }
        }
    }

    #[test]
    fn halftone_reports_when_contour_growth_exceeds_the_outline_budget() {
        let square = |id, x| {
            let paint = contour(10.0, ContourDirection::Outward, ContourCorners::Round);
            path(id, shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0)), vec![AppearanceItem::Fill(FillLayer::new(paint))])
        };
        let nodes = [square(1, 0.0), square(2, 100.0)];
        let doc = Document::new(200.0, 200.0);
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
        let paint = nodes[0].appearance.items[0].paint();
        let one = grown(&path, FillRule::NonZero, outward(paint).unwrap(), Affine::IDENTITY).unwrap().0.elements().len();
        let (partial, incomplete) = crate::noting_incomplete_effects(|| art_outline_within(&doc, &nodes, UNBRUSHED, (MOST_STROKES, one)));
        let partial = partial.unwrap();
        assert!(holds(&partial, 45.0, 20.0) && !holds(&partial, 145.0, 20.0));
        assert!(incomplete);
    }

    #[test]
    fn halftone_contours_have_a_budget_separate_from_bare_strokes() {
        let paint = contour(10.0, ContourDirection::Outward, ContourCorners::Round);
        let square = path(2, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), vec![AppearanceItem::Fill(FillLayer::new(paint.clone()))]);
        let contour_line = line(3, 80.0, vec![AppearanceItem::Stroke(StrokeLayer::new(paint, 4.0))]);
        let nodes = [line(1, 60.0, vec![stroke(4.0)]), square, contour_line];
        let doc = Document::new(200.0, 200.0);
        for (elements, fits) in [(MOST_ELEMENTS, true), (0, false)] {
            let (o, incomplete) = crate::noting_incomplete_effects(|| art_outline_within(&doc, &nodes, UNBRUSHED, (0, elements)));
            let o = o.unwrap();
            assert!(!holds(&o, 50.0, 60.0));
            assert_eq!(holds(&o, 45.0, 20.0), fits);
            assert_eq!(holds(&o, 50.0, 89.0), fits);
            assert_eq!(incomplete, !fits);
        }
        // Lines alone go without an outline when a stroke is left out: the gradient around one of them
        // must not clip the others away.
        let lines = [nodes[0].clone(), nodes[2].clone()];
        assert!(art_outline_within(&doc, &lines, UNBRUSHED, (0, MOST_ELEMENTS)).is_none());

        let small = shapes::line(Point::new(0.0, 60.0), Point::new(100.0, 60.0));
        let region = crate::stroke::try_outline_region(&small, FillRule::NonZero, &StrokeLayer::new(Paint::solid(Color::BLACK), 4.0)).unwrap();
        let elements = region.to_bezpath().elements().len();
        let mut many = vec![nodes[1].clone(); MOST_OVERSIZED];
        many.push(nodes[0].clone());
        let (o, incomplete) = crate::noting_incomplete_effects(|| art_outline_within(&doc, &many, UNBRUSHED, (1, elements)));
        assert!(incomplete);
        assert!(holds(&o.unwrap(), 50.0, 60.0));
    }

    /// An outward gradient paints around the square, so its dots are kept there: as far as the
    /// distance, with the corners the gradient has. An inward one adds nothing.
    #[test]
    fn an_outward_gradient_grows_the_outline_by_its_distance() {
        let square = |paint| path(1, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), vec![AppearanceItem::Fill(FillLayer::new(paint))]);
        for (corners, at_corner) in [(ContourCorners::Round, false), (ContourCorners::Sharp, true)] {
            let o = outline(&[square(contour(10.0, ContourDirection::Outward, corners))]).unwrap();
            assert!(holds(&o, 20.0, 20.0) && holds(&o, 49.0, 20.0) && holds(&o, 20.0, -9.0), "{corners:?}: {:?}", o.0);
            assert!(!holds(&o, 51.0, 20.0) && !holds(&o, 20.0, -11.0), "{corners:?}: {:?}", o.0);
            assert_eq!(holds(&o, 49.0, 49.0), at_corner, "{corners:?}: {:?}", o.0);
        }
        let o = outline(&[square(contour(10.0, ContourDirection::Inward, ContourCorners::Round))]).unwrap();
        assert!(holds(&o, 39.0, 20.0) && !holds(&o, 41.0, 20.0), "{:?}", o.0);
    }

    /// A square too small to resolve at its own size is painted around all the same.
    #[test]
    fn an_outward_gradient_grows_a_tiny_square() {
        let tiny = shapes::rectangle(Rect::new(50.0, 50.0, 50.008, 50.008));
        let paint = contour(10.0, ContourDirection::Outward, ContourCorners::Round);
        let o = outline(&[path(1, tiny, vec![AppearanceItem::Fill(FillLayer::new(paint))])]).unwrap();
        assert!(holds(&o, 59.0, 50.0) && holds(&o, 50.0, 41.0) && !holds(&o, 61.0, 50.0), "{:?}", o.0);
    }

    /// The tips of sharp corners are kept however many there are.
    #[test]
    fn an_outward_gradient_keeps_the_tips_of_many_sharp_corners() {
        // Each triangle's sides meet at about 11 degrees at its top, past the miter limit.
        let triangle = |i: usize| {
            let x = 100.0 * i as f64;
            let mut t = BezPath::new();
            t.move_to((x, 0.0));
            t.line_to((x + 2.0, 20.0));
            t.line_to((x - 2.0, 20.0));
            t.close_path();
            PathData::from_bezpath(&t).subpaths
        };
        let paint = contour(5.0, ContourDirection::Outward, ContourCorners::Sharp);
        for count in [1, MOST_SPIKES / 3 + 1] {
            let many = PathData::new((0..count).flat_map(triangle).collect());
            let o = outline(&[path(1, many, vec![AppearanceItem::Fill(FillLayer::new(paint.clone()))])]).unwrap();
            assert!(holds(&o, 0.0, -19.0) && !holds(&o, 0.0, -21.0), "{count}");
        }
    }

    /// A path with too many points for the gradient is painted inside only.
    #[test]
    fn an_outward_gradient_does_not_grow_a_path_it_cannot_paint_around() {
        let steps = 5000;
        let around = (0..steps).map(|i| 40.0 * Vec2::from_angle(std::f64::consts::TAU * f64::from(i) / f64::from(steps)));
        let mut circle = BezPath::new();
        for (i, v) in around.enumerate() {
            let p = Point::new(50.0, 50.0) + v;
            if i == 0 { circle.move_to(p) } else { circle.line_to(p) }
        }
        circle.close_path();
        let paint = contour(10.0, ContourDirection::Outward, ContourCorners::Round);
        let o = outline(&[path(1, PathData::from_bezpath(&circle), vec![AppearanceItem::Fill(FillLayer::new(paint))])]).unwrap();
        assert!(holds(&o, 89.0, 50.0) && !holds(&o, 92.0, 50.0), "{:?}", o.0.bounding_box());
    }

    /// A gradient with only transparent stops paints nothing around the square.
    #[test]
    fn a_transparent_outward_gradient_does_not_grow_the_outline() {
        let mut paint = contour(10.0, ContourDirection::Outward, ContourCorners::Round);
        if let Paint::Gradient(g) = &mut paint {
            g.gradient.stops.iter_mut().for_each(|stop| stop.opacity = 0.0);
        }
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
        let solid = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
        let o = outline(&[path(1, square, vec![solid, AppearanceItem::Fill(FillLayer::new(paint))])]).unwrap();
        assert!(holds(&o, 39.0, 20.0) && !holds(&o, 41.0, 20.0), "{:?}", o.0);
    }

    /// The gradient of a stroke that the outline takes in grows it too.
    #[test]
    fn an_outward_gradient_on_a_bare_stroke_grows_the_outline() {
        let paint = contour(10.0, ContourDirection::Outward, ContourCorners::Round);
        let o = outline(&[line(1, 50.0, vec![AppearanceItem::Stroke(StrokeLayer::new(paint, 20.0))])]).unwrap();
        assert!(holds(&o, 50.0, 31.0) && holds(&o, 50.0, 69.0), "{:?}", o.0.bounding_box());
        assert!(!holds(&o, 50.0, 29.0) && !holds(&o, 50.0, 71.0), "{:?}", o.0.bounding_box());
    }

    /// The area in the hole of a frame that is farther from it than the gradient reaches stays out.
    #[test]
    fn an_outward_gradient_grows_into_a_hole() {
        let mut frame = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        frame.subpaths.extend(shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)).subpaths);
        let paint = contour(10.0, ContourDirection::Outward, ContourCorners::Round);
        let mut n = path(1, frame, vec![AppearanceItem::Fill(FillLayer::new(paint))]);
        if let NodeKind::Path { rule, .. } = &mut n.kind {
            *rule = FillRule::EvenOdd;
        }
        let o = outline(&[n]).unwrap();
        assert!(holds(&o, 29.0, 50.0) && holds(&o, 109.0, 50.0), "{:?}", o.0);
        assert!(!holds(&o, 31.0, 50.0) && !holds(&o, 50.0, 50.0), "{:?}", o.0);
    }

    /// A line that no stroke paints draws nothing, so its outline stays without area.
    #[test]
    fn a_line_with_only_a_fill_has_no_area() {
        let hidden = |mut item: AppearanceItem| {
            if let AppearanceItem::Stroke(s) = &mut item {
                s.visible = false;
            }
            item
        };
        for items in [vec![fill()], vec![fill(), hidden(stroke(20.0))]] {
            let o = outline(&[line(1, 50.0, items.clone())]).unwrap();
            assert!(!has_area(&o.0), "{items:?}: {:?}", o.0);
        }
    }

    /// Other art with an area does not take a line's stroke out of the outline, and the space between
    /// them stays out of it.
    #[test]
    fn a_line_beside_a_filled_square_keeps_its_stroke() {
        let square = path(1, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), vec![fill()]);
        let line = line(2, 80.0, vec![stroke(10.0)]);
        let grouped = Node::group(NodeId(3), vec![Arc::new(square.clone()), Arc::new(line.clone())]);
        for nodes in [vec![square, line], vec![grouped]] {
            let o = outline(&nodes).unwrap();
            assert!(holds(&o, 20.0, 20.0) && holds(&o, 90.0, 83.0), "{:?}", o.0);
            assert!(!holds(&o, 20.0, 60.0) && !holds(&o, 90.0, 20.0), "{:?}", o.0);
        }
    }

    /// The straight subpath of a filled path keeps its stroke, and the outline of the other subpath
    /// stays that of the fill.
    #[test]
    fn a_straight_subpath_of_a_filled_path_keeps_its_stroke() {
        let mut both = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
        both.subpaths.extend(shapes::line(Point::new(0.0, 80.0), Point::new(100.0, 80.0)).subpaths);
        let o = outline(&[path(1, both, vec![fill(), stroke(10.0)])]).unwrap();
        assert!(holds(&o, 20.0, 20.0) && holds(&o, 90.0, 83.0), "{:?}", o.0);
        assert!(!holds(&o, 43.0, 20.0), "{:?}", o.0);
    }

    /// A curve without a fill is outlined on both sides of the path. With a fill, the outline is the
    /// area of the fill.
    #[test]
    fn a_curve_without_a_fill_is_outlined_on_both_sides_of_its_path() {
        let o = outline(&[arc(vec![stroke(20.0)])]).unwrap();
        assert!(holds(&o, 50.0, -38.0) && holds(&o, 50.0, -22.0), "{:?}", o.0.bounding_box());
        let filled = arc(vec![fill(), stroke(20.0)]);
        let o = outline(&[filled]).unwrap();
        assert!(holds(&o, 50.0, -22.0) && !holds(&o, 50.0, -38.0), "{:?}", o.0.bounding_box());
    }

    /// The outline of a brushed line is that of the brush's art, the strokes in that art included.
    #[test]
    fn a_brushed_line_is_outlined_by_the_brush_art() {
        // The stroke in the art has no brush, so it draws as a plain one.
        let art = |path: &PathData, s: &StrokeLayer, _: &mut usize| {
            s.brush.as_ref()?;
            let b = path.bounds()?;
            let square = self::path(0, shapes::rectangle(Rect::new(b.x0, b.y0 - 30.0, b.x0 + 20.0, b.y0)), vec![fill()]);
            Some(vec![square, line(0, b.y0 + 30.0, vec![stroke(10.0)])])
        };
        let mut brushed = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
        brushed.brush = Some("Marks".into());
        let o = art_outline(&Document::new(200.0, 200.0), &[line(1, 50.0, vec![AppearanceItem::Stroke(brushed)])], &art).unwrap();
        assert!(holds(&o, 10.0, 30.0) && holds(&o, 60.0, 83.0), "{:?}", o.0);
        assert!(!holds(&o, 60.0, 50.0), "the stroke itself is not drawn: {:?}", o.0);
    }

    /// The steps of a blend of lines are art of their own, and each keeps its stroke.
    #[test]
    fn the_lines_of_a_blend_keep_their_strokes() {
        let children = [(1, 0.0), (2, 100.0)].map(|(id, y)| Arc::new(line(id, y, vec![stroke(10.0)]))).to_vec();
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        let blend = Node::new(NodeId(3), NodeKind::Blend { children, spec });
        let o = outline(&[blend]).unwrap();
        for y in [0.0, 50.0, 100.0] {
            assert!(holds(&o, 50.0, y + 3.0), "the line at {y}: {:?}", o.0);
        }
        assert!(!holds(&o, 50.0, 25.0), "{:?}", o.0);
    }

    /// The solid that a line is revolved into, and a symbol instance beside a line that paints
    /// nothing, are not in the outline: the dots are not clipped.
    #[test]
    fn art_that_is_not_in_an_outline_without_area_is_not_clipped() {
        let mut revolved = line(1, 50.0, vec![stroke(2.0)]);
        revolved.appearance.effects.push(crate::new_effect("threeD.revolve", &json!({})).unwrap());
        assert_eq!(outline(&[revolved]), None);
        let symbol = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        assert_eq!(outline(&[line(1, 50.0, vec![fill()]), symbol.clone()]), None);
        assert!(outline(&[line(1, 50.0, vec![stroke(4.0)]), symbol]).is_some_and(|o| holds(&o, 50.0, 51.0)));
    }

    /// A fill that encloses nothing does not take the stroke out of the outline when Zig Zag on the
    /// stroke's own row bends the line.
    #[test]
    fn a_filled_line_with_a_bent_stroke_keeps_the_stroke() {
        let mut bent = stroke(12.0);
        bent.effects_mut().push(crate::new_effect("distort.zigZag", &json!({"size": 10})).unwrap());
        let height = |items| outline(&[line(1, 50.0, items)]).unwrap().0.bounding_box().height();
        let (filled, bare) = (height(vec![fill(), bent.clone()]), height(vec![bent]));
        assert!((filled - bare).abs() < 0.5, "{filled} with a fill, {bare} without");
    }

    /// A brush gets every subpath of a path that has one without an area, as when it is drawn: where it
    /// puts its art can depend on all of them.
    #[test]
    fn a_brush_draws_along_the_whole_path() {
        let subpaths = std::cell::Cell::new(0);
        let art = |path: &PathData, _: &StrokeLayer, _: &mut usize| {
            subpaths.set(path.subpaths.len());
            Some(vec![self::path(0, shapes::rectangle(Rect::new(80.0, 70.0, 90.0, 90.0)), vec![fill()])])
        };
        let mut both = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
        both.subpaths.extend(shapes::line(Point::new(0.0, 80.0), Point::new(100.0, 80.0)).subpaths);
        let o = art_outline(&Document::new(200.0, 200.0), &[path(1, both, vec![fill(), stroke(2.0)])], &art).unwrap();
        assert_eq!(subpaths.get(), 2);
        assert!(holds(&o, 20.0, 20.0) && holds(&o, 85.0, 85.0), "{:?}", o.0);
    }

    /// The strokes past a limit are left out: other art and the strokes before them still clip the
    /// dots, and strokes alone leave the dots unclipped.
    #[test]
    fn strokes_past_the_limits_are_left_out() {
        let lines = [line(1, 60.0, vec![stroke(4.0)]), line(2, 80.0, vec![stroke(4.0)])];
        let square = path(3, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), vec![fill()]);
        let within = |nodes: &[Node], limits| art_outline_within(&Document::new(200.0, 200.0), nodes, UNBRUSHED, limits);
        let mixed = [vec![square], lines.to_vec()].concat();
        let first = shapes::line(Point::new(0.0, 60.0), Point::new(100.0, 60.0));
        let region = crate::stroke::try_outline_region(&first, FillRule::NonZero, &StrokeLayer::new(Paint::solid(Color::BLACK), 4.0)).unwrap();
        let one = region.to_bezpath().elements().len();
        for limits in [(1, MOST_ELEMENTS), (MOST_STROKES, one)] {
            assert_eq!(within(&lines, limits), None, "{limits:?}");
            let o = within(&mixed, limits).unwrap();
            assert!(holds(&o, 20.0, 20.0) && holds(&o, 50.0, 60.0) && !holds(&o, 50.0, 80.0), "{limits:?}: {:?}", o.0);
        }
        let o = within(&mixed, (2, MOST_ELEMENTS)).unwrap();
        assert!(holds(&o, 20.0, 20.0) && holds(&o, 50.0, 60.0) && holds(&o, 50.0, 80.0), "{:?}", o.0);

        // A stroke with too many elements is left out alone, until there are too many of those.
        let mut both = shapes::line(Point::new(0.0, 100.0), Point::new(100.0, 100.0));
        both.subpaths.extend(shapes::line(Point::new(0.0, 120.0), Point::new(100.0, 120.0)).subpaths);
        let big = path(4, both, vec![stroke(4.0)]);
        for (count, kept) in [(1, true), (MOST_OVERSIZED - 1, true), (MOST_OVERSIZED, false)] {
            let nodes = [&mixed[..1], &vec![big.clone(); count], &lines[..1]].concat();
            let o = within(&nodes, (MOST_STROKES, one)).unwrap();
            assert!(holds(&o, 20.0, 20.0) && !holds(&o, 50.0, 100.0), "{count}: {:?}", o.0);
            assert_eq!(holds(&o, 50.0, 60.0), kept, "{count}: {:?}", o.0);
        }

        // So are the strokes of one path.
        let mut dashed = StrokeLayer::new(Paint::solid(Color::BLACK), 4.0);
        dashed.dash = Some(Dash { pattern: vec![5.0, 5.0], ..Default::default() });
        for (count, kept) in [(1, true), (MOST_OVERSIZED - 1, true), (MOST_OVERSIZED, false)] {
            let mut items = vec![AppearanceItem::Stroke(dashed.clone()); count];
            items.push(stroke(4.0));
            let o = within(&[mixed[0].clone(), line(4, 60.0, items)], (MOST_STROKES, one)).unwrap();
            assert!(holds(&o, 20.0, 20.0), "{count} on one path: {:?}", o.0);
            assert_eq!(holds(&o, 50.0, 60.0), kept, "{count} on one path: {:?}", o.0);
        }
    }

    /// A brush that would make more art than the outline can hold is told how much there is room for,
    /// and its stroke is left out.
    #[test]
    fn a_brush_with_too_much_art_is_left_out() {
        let square = |y: f64| self::path(0, shapes::rectangle(Rect::new(0.0, y, 20.0, y + 20.0)), vec![fill()]);
        let room = std::cell::Cell::new(0);
        let art = |_: &PathData, _: &StrokeLayer, left: &mut usize| {
            room.set(*left);
            *left = left.saturating_sub(5);
            Some(vec![square(80.0)])
        };
        let within = |nodes: &[Node], elements| art_outline_within(&Document::new(200.0, 200.0), nodes, &art, (MOST_STROKES, elements));
        let brushed = line(1, 50.0, vec![stroke(2.0)]);
        let nodes = [square(0.0), brushed.clone()];
        for (elements, held) in [(100, true), (4, false)] {
            let o = within(&nodes, elements).unwrap();
            assert_eq!(room.get(), elements + 1);
            assert!(holds(&o, 10.0, 10.0), "{elements}: {:?}", o.0);
            assert_eq!(holds(&o, 10.0, 90.0), held, "{elements}: {:?}", o.0);
        }
        assert_eq!(within(&[brushed], 4), None);
    }

    /// Regions that cannot be united give no outline.
    #[test]
    fn regions_too_far_out_to_unite_give_none() {
        let far = |x: f64| (shapes::rectangle(Rect::new(x, 0.0, x * 2.0, x)).to_bezpath(), FillRule::NonZero);
        assert!(unite([far(10.0), far(40.0)].iter()).is_some());
        assert!(unite([far(10.0), far(1e100)].iter()).is_none());
    }

    /// Paths that are not united still cover what any of them covers: overlapping ones that run in
    /// opposite directions do not cancel out, and the hole of an even-odd ring stays open.
    #[test]
    fn paths_wound_alike_cover_what_each_covers() {
        let square = |x: f64| shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0));
        let mut backward = square(20.0);
        backward.reverse();
        let mut ring = square(100.0);
        ring.subpaths.extend(shapes::rectangle(Rect::new(110.0, 10.0, 130.0, 30.0)).subpaths);
        let nonzero = FillRule::NonZero;
        let o = (wound_alike(&[(&square(0.0), nonzero), (&backward, nonzero), (&ring, FillRule::EvenOdd)]).unwrap().to_bezpath(), nonzero);
        assert!(holds(&o, 10.0, 20.0) && holds(&o, 30.0, 20.0) && holds(&o, 50.0, 20.0), "{:?}", o.0);
        assert!(holds(&o, 105.0, 20.0) && !holds(&o, 120.0, 20.0), "{:?}", o.0);
    }

    /// The bands find a box wherever it lies, one that reaches over many of them too.
    #[test]
    fn a_boundary_finds_the_boxes_that_touch() {
        // The box of a line from one corner to the other.
        let line = |x0: f64, y0: f64, x1: f64, y1: f64| PathSeg::Line(Line::new((x0, y0), (x1, y1)));
        let mut lines: Vec<PathSeg> = (0..400).map(|k| f64::from(k) * 10.0).map(|y| line(0.0, y, 5.0, y + 5.0)).collect();
        lines.push(line(100.0, 0.0, 101.0, 4000.0));
        let boundary = Boundary::new(lines);
        for (r, touches) in [
            (Rect::new(1.0, 1.0, 2.0, 2.0), true),
            (Rect::new(1.0, 3993.0, 2.0, 3994.0), true),
            (Rect::new(1.0, 2006.0, 2.0, 2009.0), false),
            (Rect::new(1.0, 2006.0, 2.0, 2011.0), true),
            (Rect::new(99.0, 2006.0, 100.5, 2009.0), true),
            (Rect::new(50.0, 0.0, 60.0, 4000.0), false),
            (Rect::new(1.0, -20.0, 2.0, -10.0), false),
            (Rect::new(1.0, 4010.0, 2.0, 4020.0), false),
        ] {
            assert_eq!(boundary.touches(r), touches, "{r:?}");
        }
        assert!(!Boundary::new(vec![]).touches(Rect::new(0.0, 0.0, 1.0, 1.0)));
    }

    /// The segments of the band at a point, with the tall ones, tell what the whole outline does about
    /// whether the point is in the fill.
    #[test]
    fn a_boundary_fills_as_the_whole_outline_does() {
        let mut path = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 400.0)).to_bezpath();
        path.extend(shapes::rectangle(Rect::new(20.0, 100.0, 80.0, 300.0)).to_bezpath());
        for k in 0..30 {
            let y = f64::from(k) * 13.0;
            path.extend(shapes::ellipse(Rect::new(60.0, y, 130.0, y + 9.0)).to_bezpath());
        }
        let boundary = Boundary::new(path.segments().collect());
        assert!(!boundary.tall.boxes.is_empty() && boundary.bands.len() > MOST_COPIES);
        for rule in [FillRule::NonZero, FillRule::EvenOdd] {
            for k in 0..2000 {
                let p = Point::new(f64::from(k % 15) * 10.0 - 5.5, f64::from(k) * 0.21 - 5.0);
                assert_eq!(boundary.fill_contains(rule, p), fill_contains(&path, rule, p), "{rule:?} at {p:?}");
            }
        }
        assert!(!Boundary::new(vec![]).fill_contains(FillRule::NonZero, Point::ZERO));
    }

    /// Dots that are too many to clip at once are clipped in parts and keep their order, and dots that
    /// cannot be clipped at all stay whole.
    #[test]
    fn dots_too_many_to_clip_at_once_are_clipped_in_parts() {
        let dots: Vec<PathData> = (0..10).map(|k| shapes::line(Point::new(f64::from(k), 0.0), Point::new(f64::from(k), 1.0))).collect();
        let moved = |path: &PathData| path.transformed(Affine::translate((0.0, 5.0)));
        let all = |dots: &[PathData]| -> Vec<SubPath> { dots.iter().flat_map(|dot| dot.subpaths.clone()).collect() };
        let clipped = clip_dots(&dots, |part| (part.subpaths.len() <= 3).then(|| moved(part)));
        assert_eq!(clipped, all(&dots.iter().map(moved).collect::<Vec<_>>()));

        let tries = std::cell::Cell::new(0);
        let many: Vec<PathData> = dots.iter().cycle().take(200).cloned().collect();
        let whole = clip_dots(&many, |_| {
            tries.set(tries.get() + 1);
            None
        });
        assert_eq!(whole, all(&many));
        assert_eq!(tries.get(), MOST_CLIPS);
    }
}
