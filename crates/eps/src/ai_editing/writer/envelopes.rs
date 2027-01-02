//! Envelopes (see [`crate::ai_editing`] for the form), written in the form VectorCraft's `.ai`
//! reader opens as live envelopes again: on `%_` lines a group holding the grid that shapes the
//! envelope (while its contents are edited, the contents), then that group's `/ArtDictionary` with
//! Envelope Options as a bit word (`AIDeformOptionsKey`), Keep Stroke Weight when on
//! (`VectorCraftKeepStrokeWeight`), Fidelity (`AIDeformFidelityKey`), Edit Contents
//! (`AIDeformEditModeKey`), a warp's style, bend, distortions and orientation
//! (`DeformStyle`, `DeformValue`, `DeformHoriz`, `DeformVert`, `Rotate`), with Distort Appearance
//! the size of the box the contents map from (`AIDeformArtWidthKey`, `AIDeformArtHeightKey`), the
//! contents in an `X=` … `X+` block (in a symbol's art, in the canvas's space with y down; while
//! they are edited, the grid) as `AIDeformArtKey`, and the
//! kind (`AIDeformStyle`: 1 a warp, 2 a mesh, 3 a top object); then the distorted art on plain
//! lines, and the plugin's `XP` after it. A top object's outline is the edge of the grid written
//! for it, one grid edge to each segment of its sides, a side with fewer segments than the side
//! across from it split into more. An envelope the reader would open in another shape is written as
//! its distorted art.

use std::collections::HashSet;
use std::fmt::Write;
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData};
use kurbo::{CubicBez, ParamCurve, Point, Rect, Shape as _, Vec2};
use vectorcraft_doc::live::{
    Coons, CornerAxes, EnvelopeKind, EnvelopeOptions, GradientMesh, H_DOWN, H_LEFT, H_RIGHT, H_UP, MeshPoint, PreserveShape, WARP_NET,
    envelope_content_boxes, envelope_content_boxes_with, envelope_grid, envelope_margin_lengths, envelope_stroke_margin, top_object_orientation,
    top_object_subpath, warp_grid,
};
use vectorcraft_doc::{Appearance, AppearanceItem, Node, NodeId, NodeKind, Scaling, StrokeLayer, TransformedMasks};
use vectorcraft_effects::stroke;

use super::styles::{StyledMap, styled_contents};
use super::texts::own_contents_strokes;
use super::{EnvelopeContents, MAX_NEST, Writer, Xy, hide};
use crate::import::{
    DEFORM_PLUGIN, EnvelopeGridPoint as GridPoint, KEEP_STROKE_WEIGHT_KEY, envelope_outline, envelope_upright, holds_type, warp_number,
};
use crate::ps;

pub(in crate::ai_editing) const ENVELOPES: &str = "envelopes whose type is threaded, has text wrap options or is written as its outlines, envelopes holding symbols painted with freeform gradients or gradients along or across strokes, envelopes without contents, envelopes of objects with geometry or Pathfinder effects or a group's own fills and strokes, envelopes in opacity masks, pattern tiles, art cut to a clipping object or other envelopes' contents, envelopes in a turned or mirrored frame, warps that bend and are drawn without their style's net, meshes and top objects that the data would open in another shape, envelopes with a Fidelity that isn't a whole number, envelopes that map from a box other than their contents' bounds with or without strokes or keep bounds margins with Distort Appearance off, envelopes after the first 256 envelopes, images with a Warp or a Transform, paths with a Warp or an effect on a fill or stroke and objects of type with a Warp, envelopes past the 2,048 comparisons with artboards they share, and envelopes nested more than 8 deep are written as their art in the editing data for other apps";

/// The most rows or columns of an envelope's grid written (Make with Mesh's own limit, and the
/// reader's).
const MAX_GRID: usize = 50;
/// How far, as a share of the diagonal of a top object's patch, the patch on the outline written for
/// it may lie from its own at any of the places checked.
const TOP_OBJECT_TOLERANCE: f64 = 1e-6;
/// How far apart two bounds margins may be and still count as the same.
const MARGIN_SLACK: f32 = 1e-5;
/// How far, in points, a side of the box that the reader measures may lie from that of the box an
/// envelope maps from.
const BOX_SLACK: f64 = 1e-2;
/// The most a warp's contents are scaled up or down to be written ([`sized_to_margin`]), the most the
/// reader scales them back by.
const MAX_CONTENT_SCALE: f64 = crate::import::MAX_CONTENT_SCALE;
/// The most sizes of a warp's contents that are measured between two that are too large and too small
/// ([`find_shrink`]).
const SHRINK_STEPS: usize = 40;

/// What an envelope's dictionary holds besides its contents: the entries before the contents' block,
/// each on a line of its own, the kind (`AIDeformStyle`) and the grid that shapes it (`rows`, `cols`
/// and its points with their handles, row by row from the top left, in the document), when it has
/// one.
pub(super) struct Record {
    keys: String,
    style: u8,
    grid: Option<(usize, usize, Vec<GridPoint>)>,
    /// The contents it is written with, where they are written at another size than the envelope has
    /// them at ([`sized_to_margin`]).
    contents: Option<Vec<Arc<Node>>>,
    /// How many pages the reader compares the envelope with ([`Writer::page_comparisons_of`]).
    pages: usize,
}

/// The `XP` that ends an envelope, after its distorted art.
pub(super) fn plugin_line() -> String {
    format!("{} 1 0 0 XP", ps::bytes(DEFORM_PLUGIN.as_bytes()))
}

/// Is `n` an envelope whose contents hold type that is written as its outlines ([`Writer::text`]), so
/// that the envelope is written as its art? In a symbol's definition (`in_symbol`), type among them or
/// in a group is; anywhere, type in a blend, a repeat or an Intertwine is, whose drawn art keeps it as
/// type ([`Writer::drawn_art`]). Type in a nested envelope is part of that envelope's art.
pub(super) fn outlines_type(n: &Node, in_symbol: bool) -> bool {
    fn outlined(n: &Node, drawn: bool) -> bool {
        let any = |drawn: bool| n.children().is_some_and(|c| c.iter().any(|c| outlined(c, drawn)));
        match &n.kind {
            NodeKind::Text(_) => drawn,
            NodeKind::Group { .. } => any(drawn),
            NodeKind::Blend { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => any(true),
            _ => false,
        }
    }
    matches!(&n.kind, NodeKind::Envelope { content, .. } if content.iter().any(|c| outlined(c, in_symbol)))
}

/// The record of envelope `n` (its parts given), or `None` where the reader would open it in
/// another shape than it has, or not as an envelope.
fn record(
    n: &Node,
    content: &[Arc<Node>],
    kind: &EnvelopeKind,
    fidelity: f64,
    editing: bool,
    options: &EnvelopeOptions,
    frame: Affine,
) -> Option<Record> {
    // The reader reads Fidelity as a whole number from 0 to 100, and bounds margins only with
    // Distort Appearance on. It has no place for a box that is moved against the contents.
    let whole = (0.0..=100.0).contains(&fidelity) && fidelity.fract() == 0.0;
    let margin_kept = !options.distort_appearance && options.bounds_margin != [0.0; 4] || options.bounds_shift != [0.0; 4];
    if content.is_empty() || frame != Affine::IDENTITY || !whole || margin_kept {
        return None;
    }
    let mut keys = String::new();
    let bit = |on: bool, at: u32| i64::from(on) << at;
    let word = bit(options.distort_appearance, 0)
        | bit(options.distort_pattern_fills, 1)
        | bit(options.distort_linear_gradients, 2)
        | bit(!options.anti_alias, 16)
        | bit(options.preserve_shape == PreserveShape::ClippingMask, 17);
    let _ = writeln!(keys, "{word} /Int (AIDeformOptionsKey) ,");
    if options.distort_appearance && options.keep_stroke_weight {
        let _ = writeln!(keys, "1 /Bool ({KEEP_STROKE_WEIGHT_KEY}) ,");
    }
    let _ = writeln!(keys, "{} /Int (AIDeformFidelityKey) ,", fidelity as i64);
    let _ = writeln!(keys, "{} /Bool (AIDeformEditModeKey) ,", u8::from(editing));
    let real = |keys: &mut String, v: f64, key: &str| {
        ps::push_num_places(keys, v, 9);
        let _ = writeln!(keys, " /Real ({key}) ,");
    };
    let (style, grid) = match kind {
        EnvelopeKind::Warp { style, bend, h, v, horizontal, version } => {
            let fraction = |p: f64| (p.is_finite() && (-100.0..=100.0).contains(&p)).then_some(p / 100.0);
            let (number, bend, h, v) = (warp_number(style)?, fraction(*bend)?, fraction(*h)?, fraction(*v)?);
            // The reader gives every warp the newest map. Without a bend and a distortion, every map
            // leaves the contents as they are.
            if *version != WARP_NET && [bend, h, v] != [0.0; 3] {
                return None;
            }
            let _ = writeln!(keys, "{number} /Int (DeformStyle) ,");
            real(&mut keys, h, "DeformHoriz");
            real(&mut keys, bend, "DeformValue");
            real(&mut keys, v, "DeformVert");
            let _ = writeln!(keys, "{} /Bool (Rotate) ,", u8::from(!*horizontal));
            // The grid of the warp's shape, for apps that read it.
            let mut newest = n.clone();
            if let NodeKind::Envelope { kind, .. } = &mut newest.kind
                && let EnvelopeKind::Warp { version, .. } = &mut **kind
            {
                *version = WARP_NET;
            }
            (1, warp_grid(&newest).and_then(|m| as_read(&m)).and_then(|(rows, cols, pts)| sized(rows, cols).map(|(r, c)| (r, c, pts))))
        }
        EnvelopeKind::Mesh { rows, cols, points, handles } => {
            let (r, c) = sized(*rows, *cols)?;
            let mesh = envelope_grid(*rows, *cols, points, handles)?;
            let pts = as_read(&mesh)?.2;
            // The reader lays the grid out with its first row at the top and its first column at the
            // left: a grid it would lay out another way round would map the contents another way.
            if !reads_as_written(r, c, &pts) {
                return None;
            }
            (2, Some((r, c, pts)))
        }
        EnvelopeKind::TopObject { path, corners, axes } => (3, Some(top_object_grid(path, *corners, axes.and_then(CornerAxes::frame))?)),
    };
    let mut contents = None;
    if options.distort_appearance {
        let (size, sized) = mapped_box(content, options, style == 1)?;
        contents = sized;
        real(&mut keys, size.height(), "AIDeformArtHeightKey");
        real(&mut keys, size.width(), "AIDeformArtWidthKey");
    }
    Some(Record { keys, style, grid, contents, pages: 0 })
}

/// The box that an envelope with Distort Appearance and `options` maps from as the reader finds it, and
/// the contents to write where they aren't `content` itself (`warp`: [`sized_to_margin`]). The reader
/// maps from the size written when it matches the contents' bounds with their strokes, and from their
/// geometric bounds otherwise. `None` where it would map from another box.
fn mapped_box(content: &[Arc<Node>], options: &EnvelopeOptions, warp: bool) -> Option<(Rect, Option<Vec<Arc<Node>>>)> {
    let (stroked, plain) = envelope_content_boxes(content, Affine::IDENTITY)?;
    if options.bounds_margin == [0.0; 4] {
        return Some((plain, None));
    }
    if stroked != plain && has_margin(stroked, plain, options.bounds_margin) {
        return Some((stroked, None));
    }
    if !warp || !options.keep_stroke_weight {
        return None;
    }
    let (sized, size) = sized_to_margin(content, stroked, plain, options)?;
    Some((size, Some(sized)))
}

/// Do contents with the bounds `plain`, and `stroked` with their strokes, have the bounds margin
/// `margin`?
fn has_margin(stroked: Rect, plain: Rect, margin: [f32; 4]) -> bool {
    envelope_stroke_margin(stroked, plain).is_some_and(|m| m.iter().zip(margin).all(|(a, b)| (a - b).abs() <= MARGIN_SLACK))
}

/// The contents `content` of a warp, with the bounds `plain` and `stroked`, at the size at which their
/// strokes, at their own weight, give the bounds margin of `options`, and their bounds with strokes at
/// that size. A warp that was scaled and keeps its stroke weight has them at another size, and the
/// reader takes the scale from the grid written for the warp. `None` where no such size exists.
fn sized_to_margin(content: &[Arc<Node>], stroked: Rect, plain: Rect, options: &EnvelopeOptions) -> Option<(Vec<Arc<Node>>, Rect)> {
    // The side with the largest margin gives the scale with the least rounding.
    let margins = options.bounds_margin;
    let side = (0..margins.len()).max_by(|a, b| margins[*a].total_cmp(&margins[*b]))?;
    let margin_of = |stroked: Rect, plain: Rect| -> Option<f64> {
        let reach = [plain.y0 - stroked.y0, stroked.y1 - plain.y1, plain.x0 - stroked.x0, stroked.x1 - plain.x1];
        Some(reach[side] / envelope_margin_lengths(plain)?[side])
    };
    let scaling = Scaling { keep_type_strokes: true, patterns: options.patterns(), ..Scaling::default() };
    let mut made = None;
    find_shrink(margin_of(stroked, plain)?, f64::from(margins[side]), |shrink| {
        let at = Affine::scale_about(1.0 / shrink, plain.center());
        let mut masks = TransformedMasks::default();
        let sized: Vec<Arc<Node>> = content
            .iter()
            .map(|c| {
                let mut c = (**c).clone();
                c.transform_with(at, scaling, &mut masks);
                Arc::new(c)
            })
            .collect();
        let (stroked, plain) = envelope_content_boxes(&sized, Affine::IDENTITY)?;
        made = Some((sized, stroked, plain));
        margin_of(stroked, plain)
    })?;
    let (sized, stroked, plain) = made?;
    has_margin(stroked, plain, margins).then_some((sized, stroked))
}

/// Calls `margin_at` with numbers to divide the size of a warp's contents by, up to
/// [`MAX_CONTENT_SCALE`] either way, and ends with the one where the margin that it returns is `target`,
/// or as near to it as [`SHRINK_STEPS`] steps come. `margin` is the margin at the contents' own size.
/// The margin grows with the number: in proportion to it for a stroke along the edge of the contents,
/// and later and faster for a stroke inside them. `None` where the margin is not `target` at any size.
fn find_shrink(margin: f64, target: f64, mut margin_at: impl FnMut(f64) -> Option<f64>) -> Option<()> {
    let found = |margin: f64| (margin - target).abs() <= target * f64::from(f32::EPSILON);
    let grows = margin < target;
    let limits = (1.0 / MAX_CONTENT_SCALE, MAX_CONTENT_SCALE);
    let (mut from, mut to) = ((1.0, margin), None);
    for shrink in [(target / margin).clamp(limits.0, limits.1), if grows { limits.1 } else { limits.0 }] {
        let tried = (shrink, margin_at(shrink)?);
        if found(tried.1) {
            return Some(());
        }
        if (tried.1 < target) != grows {
            to = Some(tried);
            break;
        }
        from = tried;
    }
    let mut to = to?;
    for step in 0..SHRINK_STEPS {
        // A straight line between the two ends hits the margin of one stroke. The middle brings the ends
        // closer where several strokes give the margin in turn.
        let shrink = if step % 2 == 0 { from.0 + (to.0 - from.0) * (target - from.1) / (to.1 - from.1) } else { f64::sqrt(from.0 * to.0) };
        let tried = (shrink, margin_at(shrink)?);
        if found(tried.1) {
            break;
        }
        if (tried.1 < target) == grows {
            from = tried;
        } else {
            to = tried;
        }
    }
    Some(())
}

/// Are the sides of the two boxes within `slack` of each other?
fn near_box(a: Rect, b: Rect, slack: f64) -> bool {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() <= slack)
}

/// Does an envelope with `options` map from its contents' bounds with their strokes, whose size it saves
/// ([`record`])?
fn maps_from_strokes(options: &EnvelopeOptions) -> bool {
    options.distort_appearance && options.bounds_margin != [0.0; 4]
}

/// Are the two stroked boxes the same within rounding tolerance?
fn same_stroked_box(a: Rect, b: Rect) -> bool {
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    near(a.x0, b.x0) && near(a.y0, b.y0) && near(a.x1, b.x1) && near(a.y1, b.y1)
}

/// Keep each member's moved strokes if the contents still map from the same box.
fn keep_box(content: &[Arc<Node>], made: &mut [Arc<Node>], ids: &mut HashSet<NodeId>) {
    let blank = envelope_content_boxes_with(content, Affine::IDENTITY, false).is_none();
    let bounds = |n: &Arc<Node>| envelope_content_boxes_with(std::slice::from_ref(n), Affine::IDENTITY, blank).map(|(stroked, _)| stroked);
    let union = craft_geom::union_opt;
    // Each trial uses the accepted prefix and the untouched suffix.
    let mut suffix = Vec::with_capacity(content.len() + 1);
    suffix.push(None);
    for n in content.iter().rev() {
        suffix.push(union(suffix.last().copied().flatten(), bounds(n)));
    }
    let original = suffix.pop().flatten();
    let mut prefix = None;
    for (before, after) in content.iter().zip(made.iter_mut()) {
        let rest = union(prefix, suffix.pop().flatten());
        let changed = !Arc::ptr_eq(before, after);
        let after_box = bounds(after);
        let same = union(rest, after_box).zip(original).is_some_and(|(a, b)| same_stroked_box(a, b));
        if changed && !same {
            before.walk(&mut |n| {
                ids.remove(&n.id);
            });
            *after = before.clone();
            prefix = union(prefix, bounds(before));
        } else {
            prefix = union(prefix, after_box);
        }
    }
    // A member with only one box can still contribute to the whole stroked box.
    let stroked = |nodes: &[Arc<Node>]| envelope_content_boxes(nodes, Affine::IDENTITY).map(|(stroked, _)| stroked);
    if !stroked(content).zip(stroked(made)).is_some_and(|(a, b)| same_stroked_box(a, b)) {
        made.clone_from_slice(content);
        ids.clear();
    }
}

/// `rows` and `cols` as sizes, when the reader reads a grid of them.
fn sized(rows: u32, cols: u32) -> Option<(usize, usize)> {
    let (r, c) = (usize::try_from(rows).ok()?, usize::try_from(cols).ok()?);
    ((1..=MAX_GRID).contains(&r) && (1..=MAX_GRID).contains(&c)).then_some((r, c))
}

/// The points of grid `m` with their handles as the reader reads them back: the handles that point
/// out of the grid, which nothing draws with, are left at the point. `None` for a grid of points
/// or handles that aren't finite.
fn as_read(m: &GradientMesh) -> Option<(u32, u32, Vec<GridPoint>)> {
    let (rows, cols) = (m.rows as usize, m.cols as usize);
    let finite = |v: Vec2| v.x.is_finite() && v.y.is_finite();
    let mut pts = Vec::with_capacity(m.points.len());
    for (i, q) in m.points.iter().enumerate() {
        if !finite(q.p.to_vec2()) || !q.handles.iter().all(|h| finite(*h)) {
            return None;
        }
        let (r, c) = (i / (cols + 1), i % (cols + 1));
        let mut h = q.handles;
        for (slot, out) in [(H_LEFT, c == 0), (H_RIGHT, c == cols), (H_UP, r == 0), (H_DOWN, r == rows)] {
            if out && let Some(h) = h.get_mut(slot) {
                *h = Vec2::ZERO;
            }
        }
        pts.push((q.p, h));
    }
    Some((m.rows, m.cols, pts))
}

/// Does the reader lay out grid `pts` (`rows`×`cols` patches) as it is written?
fn reads_as_written(rows: usize, cols: usize, pts: &[GridPoint]) -> bool {
    let points = pts.iter().map(|(p, handles)| MeshPoint::new(*p, vectorcraft_color::Color::BLACK, 1.0, *handles)).collect();
    let mesh = GradientMesh { rows: rows as u32, cols: cols as u32, points };
    envelope_upright(&mesh).is_some_and(|(r, c, read)| (r as usize, c as usize) == (rows, cols) && read == pts)
}

/// `pieces`, one side of a top object, split into `n` pieces: each piece is split into equal spans
/// of its curve parameter, the extra pieces going one at a time to the piece with the longest
/// control polygon for each of its spans. `None` where `n` is fewer pieces than it has, more than
/// [`MAX_GRID`], or a split leaves a piece of no length.
fn split_to(pieces: &[CubicBez], n: usize) -> Option<Vec<CubicBez>> {
    if n < pieces.len() || n > MAX_GRID {
        return None;
    }
    if n == pieces.len() {
        return Some(pieces.to_vec());
    }
    let polygon = |c: &CubicBez| c.p0.distance(c.p1) + c.p1.distance(c.p2) + c.p2.distance(c.p3);
    let lengths: Vec<f64> = pieces.iter().map(polygon).collect();
    let mut parts = vec![1usize; pieces.len()];
    for _ in pieces.len()..n {
        let most = (0..pieces.len()).max_by(|a, b| (lengths[*a] / parts[*a] as f64).total_cmp(&(lengths[*b] / parts[*b] as f64)))?;
        parts[most] += 1;
    }
    let mut out = Vec::with_capacity(n);
    for (c, p) in pieces.iter().zip(parts) {
        for j in 0..p {
            let piece = c.subsegment(j as f64 / p as f64..(j + 1) as f64 / p as f64);
            if [piece.p1, piece.p2, piece.p3].iter().all(|q| q.distance(piece.p0) <= 1e-9) {
                return None;
            }
            out.push(piece);
        }
    }
    Some(out)
}

/// The grid a top object with outline `path` and corners `corners` (found in the axes `corner_frame`)
/// is written with: its edge runs
/// through the outline's anchors in corner order from the top left corner, one grid edge to a segment,
/// the points inside blending the sides. The top and bottom sides need as many grid edges as each
/// other, as do the left and right sides, so where one side of a pair has fewer segments than the
/// other, its segments are split ([`split_to`]) without changing its shape. `None` where that
/// grid's edge, read back as the top object's outline, doesn't give the same patch
/// ([`Coons::from_top_object`]) at every place checked.
fn top_object_grid(path: &PathData, corners: Option<[u32; 4]>, corner_frame: Option<Affine>) -> Option<(usize, usize, Vec<GridPoint>)> {
    let coons = Coons::from_top_object_in(path, corners, corner_frame)?;
    // The outline, as the patch takes it: the largest subpath.
    let mut sp = path.subpaths.get(top_object_subpath(path)?)?.clone();
    let count = sp.anchors.len();
    let empty = |i: usize| {
        let c = sp.segment(i);
        [c.p1, c.p2, c.p3].iter().all(|p| p.distance(c.p0) <= 1e-9)
    };
    if !sp.closed || count < 4 || (0..count).any(empty) {
        return None;
    }
    let fits = |c: &[usize; 4]| {
        c.iter().all(|i| *i < count) && {
            let gaps = (0..4).map(|k| (c[(k + 1) % 4] + count - c[k]) % count);
            gaps.clone().all(|g| g > 0) && gaps.sum::<usize>() == count
        }
    };
    let (reversed, corners) = top_object_orientation(&sp, corners);
    if reversed {
        sp.reverse();
    }
    // Without fitting stored corners, find the anchors the patch's corners lie on.
    let at = match corners {
        Some(c) => c,
        None => {
            let find = |q: Point| sp.anchors.iter().position(|a| a.p.distance(q) <= 1e-9);
            let [tl, tr, br, bl] = coons.corners();
            let c = [find(tl)?, find(tr)?, find(br)?, find(bl)?];
            if !fits(&c) {
                return None;
            }
            c
        }
    };
    let gap = |k: usize| (at[(k + 1) % 4] + count - at[k]) % count;
    if (0..4).any(|k| gap(k) > MAX_GRID) {
        return None;
    }
    // Each side's segments from its corner on, a straight one as a cubic with its handles a third of
    // the way along, which the patch spreads evenly along, as it does a straight segment.
    let side = |k: usize| -> Vec<CubicBez> {
        (0..gap(k))
            .map(|j| {
                let i = (at[k] + j) % count;
                let seg = sp.segment(i);
                if sp.segment_is_line(i) {
                    CubicBez::new(seg.p0, seg.p0.lerp(seg.p3, 1.0 / 3.0), seg.p0.lerp(seg.p3, 2.0 / 3.0), seg.p3)
                } else {
                    seg
                }
            })
            .collect()
    };
    let mut sides = [side(0), side(1), side(2), side(3)];
    // Opposite sides take as many segments as each other: the one with fewer has some split.
    for k in 0..2 {
        let n = sides[k].len().max(sides[k + 2].len());
        for s in [k, k + 2] {
            sides[s] = split_to(&sides[s], n)?;
        }
    }
    let (cols, rows) = (sides[0].len(), sides[1].len());
    let edge: Vec<CubicBez> = sides.concat();
    let total = edge.len();
    let width = cols + 1;
    let mut pts: Vec<GridPoint> = vec![(Point::ZERO, [Vec2::ZERO; 4]); (rows + 1) * width];
    // Where the `k`th anchor from the top left corner goes, and the slots of the handles of the
    // segment from it to the next anchor: its own, and the next anchor's back.
    let place = |k: usize| -> (usize, usize, usize, usize) {
        if k < cols {
            (0, k, H_RIGHT, H_LEFT)
        } else if k < cols + rows {
            (k - cols, cols, H_DOWN, H_UP)
        } else if k < 2 * cols + rows {
            (rows, cols - (k - cols - rows), H_LEFT, H_RIGHT)
        } else {
            (rows - (k - 2 * cols - rows), 0, H_UP, H_DOWN)
        }
    };
    for (k, seg) in edge.iter().enumerate() {
        let (r, c, out, into) = place(k);
        let (nr, nc, _, _) = place((k + 1) % total);
        if let Some(q) = pts.get_mut(r * width + c) {
            q.0 = seg.p0;
            q.1[out] = seg.p1 - seg.p0;
        }
        if let Some(q) = pts.get_mut(nr * width + nc) {
            q.1[into] = seg.p2 - seg.p3;
        }
    }
    // The points inside, blended from the sides.
    let edge = |r: usize, c: usize| pts.get(r * width + c).map_or(Point::ZERO, |q| q.0).to_vec2();
    let mut inside = vec![];
    for r in 1..rows {
        for c in 1..cols {
            let (u, v) = (c as f64 / cols as f64, r as f64 / rows as f64);
            let p = (1.0 - v) * edge(0, c) + v * edge(rows, c) + (1.0 - u) * edge(r, 0) + u * edge(r, cols)
                - ((1.0 - u) * (1.0 - v) * edge(0, 0) + u * (1.0 - v) * edge(0, cols) + (1.0 - u) * v * edge(rows, 0) + u * v * edge(rows, cols));
            inside.push((r * width + c, p.to_point()));
        }
    }
    for (i, p) in inside {
        if let Some(q) = pts.get_mut(i) {
            q.0 = p;
        }
    }
    if !pts.iter().all(|(p, h)| p.is_finite() && h.iter().all(|h| h.is_finite())) || !reads_as_written(rows, cols, &pts) {
        return None;
    }
    // The top object the reader makes of the grid: its edge, with the corners of the grid.
    let outline = envelope_outline(rows as u32, cols as u32, &pts)?;
    let corners = [0, cols, cols + rows, 2 * cols + rows].map(|c| c as u32);
    let read = Coons::from_top_object(&outline, Some(corners))?;
    let [tl, tr, br, bl] = coons.corners();
    let reach = tl.distance(br).max(tr.distance(bl)).max(1.0) * TOP_OBJECT_TOLERANCE;
    // Each side of both patches runs straight between the places the sides have points
    // ([`Coons::places`]), so two matching sides lie furthest apart at one of those places. A point
    // inside a patch blends its four sides and corners, so where every side lies within a third of
    // `reach` of the other patch's, the patches lie within `reach` of each other everywhere.
    let merge = |a: Vec<f64>, b: Vec<f64>| {
        let mut v = [a, b].concat();
        v.sort_by(f64::total_cmp);
        v.dedup();
        v
    };
    let ([cu, cv], [ru, rv]) = (coons.places(), read.places());
    let (us, vs) = (merge(cu, ru), merge(cv, rv));
    let near = |u: f64, v: f64| coons.eval(u, v).distance(read.eval(u, v)) <= reach / 3.0;
    let same = us.iter().all(|&u| near(u, 0.0) && near(u, 1.0)) && vs.iter().all(|&v| near(0.0, v) && near(1.0, v));
    same.then_some((rows, cols, pts))
}

/// What one attempt to write an envelope live came to ([`Writer::try_envelope`]).
enum EnvelopeWrite {
    /// The envelope is written.
    Live,
    /// Nothing is written. With its strokes left on the characters, the envelope may have room.
    Retry,
    /// Nothing is written, and the envelope is written as its distorted art.
    Flatten,
}

impl Writer<'_> {
    /// Is all the type in `n`, and in anything in it, type the reader can make an envelope's contents
    /// of: none of it is a frame of threaded type or has text wrap options.
    fn enveloped_type_reads_back(&mut self, n: &Node) -> bool {
        match &n.kind {
            NodeKind::Text(_) => n.extras().wrap.is_none() && self.thread_of(n.id).is_none(),
            _ => n.children().is_none_or(|c| c.iter().all(|k| self.enveloped_type_reads_back(k))),
        }
    }

    /// Can the reader make an envelope's contents of `content`: nothing in it is type, or all of it
    /// reads back ([`Self::enveloped_type_reads_back`])?
    fn contents_read_back(&mut self, content: &[Arc<Node>]) -> bool {
        !content.iter().any(|c| holds_type(c)) || content.iter().all(|c| self.enveloped_type_reads_back(c))
    }

    /// Is `n` an envelope that the reader opens in the shape it has ([`record`]), with its type as type
    /// ([`Self::contents_read_back`])?
    pub(super) fn recorded(&mut self, n: &Node) -> bool {
        let NodeKind::Envelope { content, kind, fidelity, editing, options, frame } = &n.kind else { return false };
        self.contents_read_back(content)
            && record(n, content, kind, *fidelity, *editing, options, **frame)
                .is_some_and(|r| self.maps_as_written(content, r.contents.as_deref(), options))
    }

    /// Does the reader map an envelope with `options` around `content` from the box it maps from here,
    /// with the strokes in `content` that are written as filled outlines counted as the paths they
    /// become? Contents written at another size (`sized`, [`sized_to_margin`]) can't hold such strokes:
    /// the reader scales the outlines with the contents, and keeps the weight of strokes.
    fn maps_as_written(&mut self, content: &[Arc<Node>], sized: Option<&[Arc<Node>]>, options: &EnvelopeOptions) -> bool {
        if let Some(sized) = sized {
            return !self.outlines_strokes(sized);
        }
        let Some(written) = self.with_outlined_strokes(content) else { return true };
        let boxes = |content: &[Arc<Node>]| envelope_content_boxes(content, Affine::IDENTITY);
        let Some(((stroked, plain), (read_stroked, read_plain))) = boxes(content).zip(boxes(&written)) else { return false };
        if maps_from_strokes(options) {
            near_box(read_stroked, stroked, BOX_SLACK) || near_box(read_plain, stroked, BOX_SLACK)
        } else {
            near_box(read_plain, plain, BOX_SLACK)
        }
    }

    /// Does an object in `content`, at any depth or in an opacity mask, have a stroke that is written as a
    /// filled outline? An envelope with a stroke inside counts: its drawn art can hold the stroke bent,
    /// as an outline.
    fn outlines_strokes(&mut self, content: &[Arc<Node>]) -> bool {
        let mut stroked: Vec<&Node> = vec![];
        for c in content {
            vectorcraft_doc::swatches::walk_with_masks(c, &mut |n| {
                if matches!(n.kind, NodeKind::Envelope { .. }) || n.appearance.has_drawn_stroke() {
                    stroked.push(n);
                }
            });
        }
        stroked.into_iter().any(|n| match &n.kind {
            NodeKind::Path { guide: true, .. } => false,
            NodeKind::Path { path, rule, .. } => self.outlined_strokes(n, path, *rule).is_some(),
            NodeKind::Compound { rule, .. } => self.outlined_strokes(n, &super::compound_path(n), *rule).is_some(),
            NodeKind::Envelope { .. } => {
                let mut any = false;
                vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| any |= n.appearance.has_drawn_stroke());
                any
            }
            _ => n.appearance.painted_strokes().any(|s| !self.direct_stroke(s)),
        })
    }

    /// An envelope's contents `content` with the strokes that are written as filled outlines
    /// ([`Writer::item`]) as paths as large as those outlines, to measure them by; `None` when no stroke
    /// in them is written so.
    fn with_outlined_strokes(&mut self, content: &[Arc<Node>]) -> Option<Vec<Arc<Node>>> {
        let made: Vec<Option<Arc<Node>>> = content.iter().map(|c| self.with_outlined_stroke(c)).collect();
        if made.iter().all(Option::is_none) {
            return None;
        }
        Some(made.into_iter().zip(content).map(|(made, c)| made.unwrap_or_else(|| c.clone())).collect())
    }

    /// [`Self::with_outlined_strokes`] for one object. A clipping group is measured by its clipping path,
    /// whatever the strokes in it. An envelope, a blend, a repeat or an Intertwine in an envelope's
    /// contents is written as its drawn art, which holds the outlines of its own objects' strokes.
    fn with_outlined_stroke(&mut self, n: &Arc<Node>) -> Option<Arc<Node>> {
        let (rest, outlines) = match &n.kind {
            NodeKind::Path { guide: true, .. } => return None,
            NodeKind::Path { path, rule, .. } => self.outlined_strokes(n, path, *rule)?,
            NodeKind::Compound { rule, .. } => self.outlined_strokes(n, &super::compound_path(n), *rule)?,
            NodeKind::Group { children, clip: false } => {
                let made = self.with_outlined_strokes(children)?;
                let mut out = (**n).clone();
                *out.children_mut()? = made;
                return Some(Arc::new(out));
            }
            NodeKind::Envelope { .. } | NodeKind::Blend { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => {
                self.with_outlined_strokes(n.children()?)?;
                (Some((**n).clone()), n.visual_bounds_with(&self.doc.symbol_boxes()).into_iter().collect())
            }
            _ => return None,
        };
        let mut children: Vec<Arc<Node>> = rest.into_iter().map(Arc::new).collect();
        children.extend(outlines.into_iter().map(|b| Arc::new(Node::path(n.id, PathData::from_bezpath(&b.to_path(0.1)), Appearance::default()))));
        Some(Arc::new(Node::new(n.id, NodeKind::Group { children, clip: false })))
    }

    /// Path or compound path `n`, of outline `path`, without its strokes that are written as filled
    /// outlines, and the boxes of those outlines; `None` when it has no such stroke. A path with no other
    /// paint isn't written itself, and isn't given.
    fn outlined_strokes(&mut self, n: &Node, path: &PathData, rule: FillRule) -> Option<(Option<Node>, Vec<Rect>)> {
        if path.is_empty() || !super::visible_items(n).iter().any(|i| matches!(i, AppearanceItem::Stroke(_))) {
            return None;
        }
        // The paints as the contents are written with ([`Self::try_envelope`]); writing them warns.
        let warned = self.warnings.len();
        let flat = std::mem::replace(&mut self.flat_gradients, true);
        let items = self.items(n, &path.to_bezpath());
        self.flat_gradients = flat;
        self.warnings.truncate(warned);
        let (mut kept, mut outlines, mut outlined) = (vec![], vec![], false);
        for item in items {
            match item {
                AppearanceItem::Stroke(s) if !self.direct_stroke(&s) => {
                    outlined = true;
                    outlines.extend(self.outline_box(path, rule, &s));
                }
                item => kept.push(item),
            }
        }
        if !outlined {
            return None;
        }
        let rest = (!kept.is_empty()).then(|| {
            let mut rest = n.clone();
            rest.appearance = Appearance { items: kept, ..(*n.appearance).clone() }.into();
            rest
        });
        Some((rest, outlines))
    }

    /// The box of the filled paths that stroke `s` of `path` is written as: its brush's art, or its
    /// outline. `None` when it draws nothing. Brush art that there is no room to measure whole
    /// ([`Self::measure_room`]) is taken to reach past every other object.
    fn outline_box(&mut self, path: &PathData, rule: FillRule, s: &StrokeLayer) -> Option<Rect> {
        const UNMEASURED: Rect = Rect::new(-1e9, -1e9, 1e9, 1e9);
        if let Some(name) = s.brush.as_deref() {
            let doc = self.doc;
            self.brushes.get_or_insert_with(|| vectorcraft_brush::library(doc));
            if let Some(brush) = self.brushes.iter().flatten().find(|b| b.name == name) {
                let most = self.copies_worth_making(true).min(self.measure_room());
                if most == 0 {
                    return Some(UNMEASURED);
                }
                let mut left = most;
                let pieces = vectorcraft_brush::stroke_pieces_within(doc, brush, &path.to_bezpath(), s, &mut left);
                let spent = if brush.has_art() { most - left } else { pieces.iter().map(vectorcraft_brush::piece_size).sum() };
                self.measured_pieces = self.measured_pieces.saturating_add(spent);
                #[cfg(test)]
                super::PIECES_MADE.with(|c| c.set(c.get() + pieces.len()));
                if left == 0 {
                    return Some(UNMEASURED);
                }
                return vectorcraft_brush::pieces_bounds(&pieces);
            }
        }
        let outline = stroke::outline_region(path, rule, s);
        (!outline.is_empty()).then(|| outline.to_bezpath().bounding_box())
    }

    /// Envelope `n`, of transparency `xy`, as a live envelope (see the module's form), outside opacity
    /// masks' art, pattern tiles and art cut to a clipping object. On a large canvas it is written at
    /// the document's reduced size, its saved box size included, which the reader reads at the
    /// declared scale. Type in its contents is written as type, which the reader makes the
    /// envelope's contents again.
    /// False, writing nothing, where it is written as its art instead ([`Self::envelope_record`],
    /// [`Self::write_envelope`]).
    pub(super) fn envelope(&mut self, n: &Node, xy: Xy) -> bool {
        let Some(record) = self.envelope_record(n) else { return false };
        self.write_envelope(&record, n, xy)
    }

    /// What envelope `n` is written live with, or `None` where it is written as its art: in opacity
    /// masks' art, pattern tiles and art cut to a clipping object (not on the `%_` lines of a group
    /// with an art style, [`Writer::at_group`]), and where the reader would open it
    /// in another shape, or with its type as drawn art (threaded type, type with text wrap options), or
    /// makes too few more comparisons with pages for it ([`Writer::page_comparisons`]).
    pub(super) fn envelope_record(&mut self, n: &Node) -> Option<Record> {
        let NodeKind::Envelope { content, kind, fidelity, editing, options, frame } = &n.kind else { return None };
        if (self.hidden > 0 && !self.at_group()) || self.clip.is_some() || self.nest >= MAX_NEST || self.checks_left == 0 {
            return None;
        }
        if !self.contents_read_back(content) {
            return None;
        }
        let record = record(n, content, kind, *fidelity, *editing, options, **frame)?;
        if !self.maps_as_written(content, record.contents.as_deref(), options) {
            return None;
        }
        let pages = self.page_comparisons_of(n);
        self.pages_left(pages).then_some(Record { pages, ..record })
    }

    /// Envelope `n` as `record` holds it ([`Self::envelope`]). False, writing nothing, where the art
    /// written since the record was made took the last of the reader's checks or left it too few
    /// comparisons with pages ([`Writer::page_comparisons`]), type in it is written
    /// as its outlines, its contents hold a live instance of a symbol painted with gradients it draws
    /// as their average color, or some of it is left out for the object limit
    /// ([`Self::take_objects`]). If moved strokes make it run out of room, retry with them on the characters.
    pub(super) fn write_envelope(&mut self, record: &Record, n: &Node, xy: Xy) -> bool {
        // Its check is taken before the definitions its contents need, whose art may take checks too.
        let Some(checks) = self.checks_left.checked_sub(1).filter(|_| self.pages_left(record.pages)) else { return false };
        self.checks_left = checks;
        self.page_comparisons += record.pages;
        // Definitions outlive a failed envelope write. Both attempts share the envelope's check.
        self.define_asked_symbols(n);
        // Contents written at another size are bound to the variables of the objects they stand for.
        let sized: Vec<_> = match &n.kind {
            NodeKind::Envelope { content, .. } => {
                record.contents.iter().flatten().zip(content).map(|(a, b)| (Arc::as_ptr(a), Arc::as_ptr(b))).collect()
            }
            _ => vec![],
        };
        self.widened.extend(sized.iter().copied());
        let live = self.try_writes(record, n, xy);
        for (made, _) in sized {
            self.widened.remove(&made);
        }
        if !live {
            self.checks_left += 1;
            self.page_comparisons -= record.pages;
        }
        live
    }

    /// The attempts of [`Self::write_envelope`]: is the envelope written by one of them?
    fn try_writes(&mut self, record: &Record, n: &Node, xy: Xy) -> bool {
        for move_strokes in [true, false] {
            match self.try_envelope(record, n, xy, move_strokes) {
                EnvelopeWrite::Live => return true,
                EnvelopeWrite::Retry => {}
                EnvelopeWrite::Flatten => break,
            }
        }
        false
    }

    /// One attempt of [`Self::write_envelope`], with the strokes beside its characters written as the type
    /// objects' own when `move_strokes` is set ([`Self::contents`]).
    fn try_envelope(&mut self, record: &Record, n: &Node, xy: Xy, move_strokes: bool) -> EnvelopeWrite {
        let NodeKind::Envelope { content, editing, options, .. } = &n.kind else { return EnvelopeWrite::Flatten };
        let content = record.contents.as_ref().unwrap_or(content);
        let stroked = maps_from_strokes(options);
        let start = self.body.len();
        let (state, gs, charges, bound, assets) = (self.state, self.gs, self.charges(), self.bound.len(), self.asset_order.len());
        let (outlined, texts, warnings) = (self.outlined, self.texts.written(), self.warnings.len());
        let typed = self.typed_definitions;
        self.nest += 1;
        self.hidden += 1;
        let flat = std::mem::replace(&mut self.flat_gradients, true);
        let art_before = std::mem::take(&mut self.wrote_gradient_art);
        // The group before the dictionary: the grid, or the contents while they are edited.
        let outer = std::mem::take(&mut self.body);
        let mut moved = false;
        let opened = self.open_group("u");
        if opened {
            if *editing {
                moved = self.contents(content, false, stroked, move_strokes);
            } else {
                self.grid(record.grid.as_ref());
            }
            self.line("U");
        }
        let before = std::mem::replace(&mut self.body, outer);
        hide(&before, &mut self.body);
        self.body.push_str("%_/ArtDictionary :\n");
        hide(&record.keys, &mut self.body);
        self.body.push_str("%_X=\n");
        // The dictionary's art starts unlocked, shown and opaque, as an opacity mask's does.
        let outer = std::mem::take(&mut self.body);
        let at_block = self.state;
        (self.state, self.gs) = (Some((false, false)), Some(Xy::OPAQUE));
        if *editing {
            self.grid(record.grid.as_ref());
        } else if self.open_group("u") {
            // In a symbol's art, the contents in the dictionary are in the canvas's space, y down.
            let to_art = self.to_art;
            if self.in_symbol {
                self.to_art = Affine::translate(self.canvas_origin) * to_art;
            }
            moved = self.contents(content, true, stroked, move_strokes);
            self.to_art = to_art;
            self.end_group("U", Xy::PLAIN);
        }
        let block = std::mem::replace(&mut self.body, outer);
        hide(&block, &mut self.body);
        (self.state, self.gs, self.block_end) = (at_block, None, usize::MAX);
        let _ = writeln!(self.body, "%_X+\n%_ (AIDeformArtKey) ,\n%_{} /Int (AIDeformStyle) ,\n%_;\n%_\n%_9 () XW", record.style);
        // Type in the contents written as its outlines would open as drawn art, not as type.
        let outlines = self.outlined != outlined;
        // Live instances in the contents would draw the gradients their symbols keep, and the drawn
        // art the average colors, so the reader would keep the drawn art.
        let gradient_art = std::mem::replace(&mut self.wrote_gradient_art, art_before);
        self.hidden -= 1;
        self.nest -= 1;
        // The distorted art, which takes the envelope's lock, visibility, transparency, name and
        // opacity mask. The reader opens the envelope live, wrapping type by its bounds, so its text
        // wrap options stay in the art's dictionary.
        self.state(n.locked, !n.visible);
        // Linked images are embedded in the contents, their pixels in the document's RGB profile when
        // the data has it. The reader compares the two, so the drawn ones have the same numbers.
        let was = std::mem::replace(&mut self.envelope_look, true);
        self.drawn_art(n, xy, None, false);
        self.envelope_look = was;
        self.flat_gradients = flat;
        if !opened || outlines || gradient_art || self.left_out_since(charges) {
            let retry = moved && self.left_out_since(charges);
            let lines = self.body.split_off(start);
            self.give_back(charges, &lines);
            self.bound.truncate(bound);
            self.assets_back(assets);
            if retry {
                self.forget_left_out(charges);
                self.outlined = outlined;
            } else {
                self.replaced_since(charges);
            }
            self.texts_back(texts, typed);
            // The warnings of art written as its art again are that art's.
            if !self.left_out_since(charges) {
                self.warnings_back(warnings);
            }
            (self.state, self.gs, self.block_end) = (state, gs, usize::MAX);
            return if retry { EnvelopeWrite::Retry } else { EnvelopeWrite::Flatten };
        }
        self.deform = true;
        EnvelopeWrite::Live
    }

    /// An envelope's contents, where type may be written as type ([`Self::text`]): `copied` when
    /// they are in its dictionary, where the reader reads a copy of each text object. Outside symbols'
    /// art and large canvases, type with solid fills and strokes of its own is written with its art
    /// style ([`styled_contents`]), and so is type whose characters have a stroke beside their outlines
    /// ([`own_contents_strokes`]), unless the envelope maps from a box (`stroked`:
    /// [`maps_from_strokes`]) that the moved stroke would change. Returns whether any stroke moved.
    fn contents(&mut self, content: &[Arc<Node>], copied: bool, stroked: bool, move_strokes: bool) -> bool {
        let plain = self.in_symbol || !self.symbols_live;
        let own = if plain || !move_strokes { None } else { own_contents_strokes(content) };
        let own = own.and_then(|(mut made, mut ids)| {
            if stroked {
                keep_box(content, &mut made, &mut ids);
            }
            (!ids.is_empty()).then_some((made, ids))
        });
        let moved_strokes = own.is_some();
        let (made, ids) = own.unzip();
        // The type is bound to the variables of the object that it is written in place of.
        let object = |n: &Arc<Node>| self.widened.get(&Arc::as_ptr(n)).copied().unwrap_or(Arc::as_ptr(n));
        let moved: Vec<_> =
            made.iter().flatten().zip(content).filter(|(a, b)| !Arc::ptr_eq(a, b)).map(|(a, b)| (Arc::as_ptr(a), object(b))).collect();
        self.widened.extend(moved.iter().copied());
        let content = made.as_deref().unwrap_or(content);
        let own_strokes = std::mem::replace(&mut self.own_strokes, ids.unwrap_or_default());
        let lent = if plain { StyledMap::new() } else { styled_contents(content) };
        let lent = self.lend_styles(lent);
        let previous = self.contents_level;
        let level = (self.hidden, self.nest);
        for c in content {
            self.contents_level = Some(EnvelopeContents { level, copied, member: c.id });
            self.node(c);
        }
        self.contents_level = previous;
        self.styles_back(lent);
        self.own_strokes = own_strokes;
        for (made, _) in moved {
            self.widened.remove(&made);
        }
        moved_strokes
    }

    /// An envelope's grid, when it has one, as a gray gradient mesh (`/Mesh X!` … `/End X!`): its
    /// size (`[cols rows] /Size`), then each patch's place (`[col row] /P`), its four corners
    /// (`/N`: gray, opacity except in version 14 data, the point, the handle towards the next corner
    /// and a weight, the handle towards the previous one and a weight, in art space; in a symbol's
    /// art, in the space a gradient mesh's corners are written in there), from its top left one
    /// down, across and up, and `/E`. One object.
    fn grid(&mut self, grid: Option<&(usize, usize, Vec<GridPoint>)>) {
        let Some((rows, cols, pts)) = grid else { return };
        if !self.take_objects(1) {
            return;
        }
        let (rows, cols, width) = (*rows, *cols, cols + 1);
        // In a symbol's art, corners are written in the space a gradient mesh's are written in there.
        let to_art = if self.in_symbol { self.instance_space } else { self.to_art };
        // Version 1, which version 14 data has, holds no opacity.
        let (version, look) = if self.version.holds(15) { (2, "[0 1") } else { (1, "[0") };
        let s = &mut self.body;
        let _ = writeln!(s, "/Mesh X!\n{version} /Version X#\n/Cartesian /Type X#\n[{cols} {rows}] /Size X#\n/Data X#\n/DeviceGray /CS X#");
        let num = |s: &mut String, v: f64| {
            s.push(' ');
            ps::push_num(s, v);
        };
        for c in 0..cols {
            for r in 0..rows {
                let _ = writeln!(s, "[{c} {r}] /P X#");
                // Each corner with the slots of its handles towards the next corner and the previous one.
                let corners = [((r, c), H_DOWN, H_RIGHT), ((r + 1, c), H_RIGHT, H_UP), ((r + 1, c + 1), H_UP, H_LEFT), ((r, c + 1), H_LEFT, H_DOWN)];
                for ((pr, pc), next, prev) in corners {
                    let (p, h) = pts.get(pr * width + pc).copied().unwrap_or((Point::ZERO, [Vec2::ZERO; 4]));
                    let at = |v: Vec2| to_art * (p + v);
                    s.push_str(look);
                    for q in [at(Vec2::ZERO), at(h[next])] {
                        num(s, q.x);
                        num(s, q.y);
                    }
                    s.push_str(" 1");
                    let q = at(h[prev]);
                    num(s, q.x);
                    num(s, q.y);
                    s.push_str(" 1] /N X#\n");
                }
                s.push_str("/E X#\n");
            }
        }
        s.push_str("/End X!\n");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_brush::{Bristle, Brush, BrushKind, Calligraphic};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Document;

    /// A closed outline through `points`, each side a straight segment.
    fn outline(points: &[(f64, f64)]) -> PathData {
        let mut bp = kurbo::BezPath::new();
        for (i, &(x, y)) in points.iter().enumerate() {
            if i == 0 {
                bp.move_to((x, y));
            } else {
                bp.line_to((x, y));
            }
        }
        bp.close_path();
        PathData::from_bezpath(&bp)
    }

    fn assert_near(got: Option<Point>, want: (f64, f64)) {
        let Some(got) = got else { panic!("no grid point") };
        assert!(got.distance(Point::new(want.0, want.1)) < 1e-9, "{got:?} is not {want:?}");
    }

    /// A brush without source art uses the preview budget, while a missing brush uses the ordinary outline.
    #[test]
    fn brushes_without_source_art_use_the_envelope_preview_budget() {
        let doc = Document::new(100.0, 100.0);
        let mut line = kurbo::BezPath::new();
        line.move_to((10.0, 50.0));
        line.line_to((90.0, 50.0));
        let path = PathData::from_bezpath(&line);
        let plain = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
        let missing = StrokeLayer { brush: Some("Missing brush".into()), ..plain.clone() };
        for kind in [BrushKind::Calligraphic(Calligraphic::default()), BrushKind::Bristle(Bristle::default())] {
            let name = kind.label().to_owned();
            let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
            w.brushes = Some(vec![Brush { name: name.clone(), kind }]);
            let brushed = StrokeLayer { brush: Some(name.clone()), ..plain.clone() };
            let whole = w.outline_box(&path, FillRule::NonZero, &brushed).unwrap();
            let plain_box = w.outline_box(&path, FillRule::NonZero, &plain).unwrap();

            w.measured_pieces += w.measure_room() - 1;
            assert_eq!(w.outline_box(&path, FillRule::NonZero, &brushed), Some(whole), "{name}: measure the whole stroke");
            assert_eq!(w.measure_room(), 0, "{name}: charge the measured pieces");
            assert!(w.outline_box(&path, FillRule::NonZero, &brushed).unwrap().width() > whole.width(), "{name}: skip the next preview");
            assert_eq!(w.outline_box(&path, FillRule::NonZero, &plain), Some(plain_box));
            assert_eq!(w.outline_box(&path, FillRule::NonZero, &missing), Some(plain_box));
        }
    }

    /// A top object with two segments on each side is written as a 2 × 2 grid whose middle point
    /// blends the four sides' middles less the four corners.
    #[test]
    fn a_top_object_with_two_segments_a_side_gets_its_middle_point_from_the_sides() {
        let path = outline(&[(30.0, 10.0), (100.0, 0.0), (170.0, 10.0), (180.0, 50.0), (170.0, 90.0), (100.0, 90.0), (30.0, 90.0), (30.0, 50.0)]);
        let Some((rows, cols, pts)) = top_object_grid(&path, Some([0, 2, 4, 6]), None) else { panic!("the outline is written as a grid") };
        assert_eq!((rows, cols), (2, 2));
        // (100, 0) and (100, 90) halved, (30, 50) and (180, 50) halved, less the corners' mean.
        assert_near(pts.get(4).map(|q| q.0), (105.0, 45.0));
    }

    /// Three segments across and two down: each middle point is weighted by its column across and
    /// its row down, not the other way around.
    #[test]
    fn a_top_object_wider_than_it_is_tall_blends_by_column_across_and_row_down() {
        let path = outline(&[
            (0.0, 0.0),
            (40.0, -6.0),
            (80.0, 4.0),
            (120.0, 0.0),
            (126.0, 40.0),
            (120.0, 80.0),
            (80.0, 86.0),
            (40.0, 84.0),
            (0.0, 80.0),
            (-4.0, 40.0),
        ]);
        let Some((rows, cols, pts)) = top_object_grid(&path, Some([0, 3, 5, 8]), None) else { panic!("the outline is written as a grid") };
        assert_eq!((rows, cols), (2, 3));
        assert_near(pts.get(5).map(|q| q.0), (39.0 + 1.0 / 3.0, 39.0));
        assert_near(pts.get(6).map(|q| q.0), (82.0 + 2.0 / 3.0, 45.0));
    }
}
