use super::{Affine, Arc, BezPath, BlendMode, Color, FillRule, GradientStop, HashMap, Node, PathData, Point, XNode, roxmltree};
use craft_geom::Rect;
use craft_geom::path::{Anchor, AnchorKind, SubPath};
use craft_geom::shapes::KAPPA;
use craft_svg::tree::usvg;
use vectorcraft_color::MidpointCurve;

use super::budget::{link_of, svg_name, value};
use crate::export::{one_place, smooth_offset_decimals};

/// `n` with every object id (its descendants' and its mask art's too) zeroed, to compare art.
pub(super) fn without_ids(n: &Node) -> Node {
    let mut n = n.clone();
    n.resolve_blend_matches();
    n.id = vectorcraft_doc::NodeId(0);
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
        m.art = Arc::new(without_ids(&m.art));
    }
    n.remap_blend_child_ids(|n| {
        for c in n.children_mut().into_iter().flatten() {
            *c = Arc::new(without_ids(c));
        }
    });
    n
}

/// `base`, or `base 2`, `base 3`… : the first that isn't `taken`. `next` keeps where each base's
/// suffixes go on from, so names sharing a base take linear work in all.
pub(super) fn unique_name(base: &str, next: &mut HashMap<String, usize>, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    let k = next.entry(base.to_string()).or_insert(2);
    loop {
        let name = format!("{base} {k}");
        *k += 1;
        if !taken(&name) {
            return name;
        }
    }
}

/// The attribute our export gives a stop it adds for a moved midpoint.
pub(super) const MIDPOINT: &str = "data-vc-midpoint";

/// A midpoint and the curve it is drawn with, as a stop's [`MIDPOINT`] gives them.
pub(super) type MidpointMark = (f32, MidpointCurve);

/// The mark `v`: a midpoint, then its curve unless that is Straight. `None` when the midpoint is not
/// a number (`NaN` parses as one) or the curve is not one of ours.
fn midpoint_mark(v: &str) -> Option<MidpointMark> {
    let mut words = v.split_whitespace();
    let midpoint = words.next()?.parse().ok().filter(|m: &f32| !m.is_nan())?;
    let curve = words.next().map_or(Some(MidpointCurve::Straight), MidpointCurve::parse)?;
    Some((midpoint, curve))
}

/// A stop of a gradient: its offset in the file and the mark of the midpoint it stands for
/// ([`whole_marks`]). A stop without one is an ordinary stop.
pub(super) type MarkedStop = (f32, Option<MidpointMark>);

/// The stops that gradient element `g` has itself.
pub(super) fn own_stops<'a, 'i>(g: XNode<'a, 'i>) -> impl Iterator<Item = XNode<'a, 'i>> {
    g.children().filter(|c| svg_name(*c) == Some("stop"))
}

/// The [`own_stops`] of `g`, each with the offset usvg reads for it.
pub(super) fn stops_with_offsets<'a, 'i>(g: XNode<'a, 'i>) -> impl Iterator<Item = (f32, XNode<'a, 'i>)> {
    own_stops(g).scan(0.0, |before, stop| {
        *before = stop_offset(value(stop, "offset"), *before);
        Some(((*before as f32).clamp(0.0, 1.0), stop))
    })
}

/// The stops of gradient element `g` that usvg reads ([`stops_read`]), when our export added some of
/// them for midpoints ([`MIDPOINT`]).
pub(super) fn marked_stops(g: XNode) -> Option<Vec<MarkedStop>> {
    let written: Vec<Option<&str>> = own_stops(g).map(|c| c.attribute(MIDPOINT)).collect();
    let marks = whole_marks(&written);
    if marks.iter().all(Option::is_none) {
        return None;
    }
    let offsets = stops_with_offsets(g).map(|(offset, _)| offset);
    // When usvg leaves out an ordinary stop, a mark can no longer tell which stops it lies between.
    let mut lost_stop = false;
    let read = stops_read(offsets.zip(marks), |mark| lost_stop |= mark.is_none());
    (!lost_stop && read.iter().any(|s| s.1.is_some())).then_some(read)
}

/// The offset usvg reads from a stop's `offset` attribute: a number or a percentage, else that of
/// the stop `before`.
fn stop_offset(written: Option<&str>, before: f64) -> f64 {
    use svgtypes::LengthUnit;
    match written.and_then(|v| v.parse::<svgtypes::Length>().ok()) {
        Some(length) if length.unit == LengthUnit::None => length.number,
        Some(length) if length.unit == LengthUnit::Percent => length.number / 100.0,
        _ => before,
    }
}

/// Those of a gradient's `stops` that usvg reads: it leaves out the middle one of three stops at
/// [`one_place`]. `left_out` gets what those come with.
pub(super) fn stops_read<T>(stops: impl Iterator<Item = (f32, T)>, mut left_out: impl FnMut(T)) -> Vec<(f32, T)> {
    let mut read: Vec<(f32, T)> = Vec::new();
    let mut stops = stops.peekable();
    while let Some(stop) = stops.next() {
        if read.last().zip(stops.peek()).is_some_and(|(a, b)| one_place(a.0, stop.0) && one_place(stop.0, b.0)) {
            left_out(stop.1);
        } else {
            read.push(stop);
        }
    }
    read
}

/// The marks `written` on a gradient's stops, those that still stand for a midpoint as our export
/// writes one: the stops between two stops without a mark all have the same mark, one that
/// [`midpoint_mark`] reads, and a Straight midpoint has one stop. In an edited file the others are
/// ordinary stops, which keep their colors. A gradient draws its midpoints on one curve, so beside
/// a Smooth one the stops of the Straight ones stay ordinary too.
fn whole_marks(written: &[Option<&str>]) -> Vec<Option<MidpointMark>> {
    let mut marks = vec![None; written.len()];
    let mut start = 0;
    for run in written.chunk_by(|a, b| a.is_some() == b.is_some()) {
        let (from, end) = (start, start + run.len());
        start = end;
        let Some(mark) = run.first().copied().flatten().and_then(midpoint_mark) else { continue };
        let whole = from > 0
            && end < written.len()
            && (run.len() == 1 || !mark.1.is_straight())
            && run.iter().all(|w| w.and_then(midpoint_mark) == Some(mark));
        if whole {
            marks[from..end].fill(Some(mark));
        }
    }
    if marks.iter().flatten().any(|m: &MidpointMark| !m.1.is_straight()) {
        for m in &mut marks {
            *m = m.filter(|m| !m.1.is_straight());
        }
    }
    marks
}

/// How far (0..1) a marked stop's color and opacity may lie from the mix its mark stands for
/// ([`on_the_curve`]): past the rounding of written colors.
const MARK_COLOR_ROOM: f32 = 0.02;

/// The stop `s` of an SVG gradient, unlinked and with a centered midpoint.
fn stop_of(s: &usvg::Stop) -> GradientStop {
    let c = s.color();
    GradientStop { opacity: s.opacity().get(), ..GradientStop::new(s.offset().get(), Color::rgb8(c.red, c.green, c.blue)) }
}

/// The red, green, blue and opacity (0..1) of the stop `s`, as the file has them.
fn channels(s: &GradientStop) -> [f32; 4] {
    let [r, g, b] = match s.color {
        Color::Rgb { r, g, b } => [r, g, b],
        other => other.to_rgb(),
    };
    [r, g, b, s.opacity]
}

/// How far an offset between the stops `ends`, the first with a Smooth midpoint, may lie from where
/// its color is on the curve: the rounding of written offsets ([`smooth_offset_decimals`]), and four
/// steps of single precision for the stops usvg leaves out ([`one_place`]).
fn smooth_room(ends: &[GradientStop; 2]) -> f32 {
    let end = ends[1].offset;
    0.1f32.powi(i32::from(smooth_offset_decimals(ends))) + 4.0 * (end - end.next_down())
}

/// Are the `shown` red, green, blue and opacity those that the mark's midpoint on `a` gives at
/// `offset`, between `a` and `b`? Our export rounds offsets to four decimals, so the mix, one for the
/// color and the opacity, may be that of an offset as near as that ([`smooth_room`] on a Smooth
/// curve). Between two stops with no more room than that, a Smooth curve can't be told from other
/// colors, and nothing counts as on it.
fn on_the_curve((midpoint, curve): MidpointMark, (a, b): (&GradientStop, &GradientStop), offset: f32, shown: [f32; 4]) -> bool {
    let ends = [GradientStop { midpoint: midpoint.clamp(0.0, 1.0), ..a.clone() }, b.clone()];
    let room = if curve.is_straight() { 1.5e-4 } else { smooth_room(&ends) };
    let [from, to] = &ends;
    if !curve.is_straight() && to.offset - from.offset <= 2.0 * room {
        return false;
    }
    if from.offset >= to.offset {
        return true;
    }
    let mix = |t: f32| curve.mix_at(from, to, t.clamp(from.offset, to.offset));
    // The mixes that every channel so far allows.
    let (mut least, mut most) = (mix(offset - room), mix(offset + room));
    for ((x, y), shown) in channels(a).into_iter().zip(channels(b)).zip(shown) {
        let (span, gone) = (y - x, shown - x);
        if span == 0.0 {
            if gone.abs() > MARK_COLOR_ROOM {
                return false;
            }
            continue;
        }
        let (p, q) = ((gone - MARK_COLOR_ROOM) / span, (gone + MARK_COLOR_ROOM) / span);
        (least, most) = (least.max(p.min(q)), most.min(p.max(q)));
    }
    least <= most
}

/// The `marks` of `stops` whose stops still draw the curve they stand for ([`on_the_curve`]), at
/// each stop and halfway to the next: in a file where an editor added, removed, moved or recolored a
/// stop, folding the others would change the gradient.
fn marks_on_curves(stops: &[GradientStop], marks: &[MarkedStop]) -> Vec<Option<MidpointMark>> {
    let mut kept = vec![None; marks.len()];
    let mut start = 0;
    for run in marks.chunk_by(|a, b| a.1.is_some() == b.1.is_some()) {
        let (from, end) = (start, start + run.len());
        start = end;
        let ends = from.checked_sub(1).and_then(|i| stops.get(i)).zip(stops.get(end));
        let (Some(&(_, Some(mark))), Some((a, b))) = (run.first(), ends) else { continue };
        let halfway = |w: &[GradientStop]| {
            let (p, q) = (channels(&w[0]), channels(&w[1]));
            on_the_curve(mark, (a, b), (w[0].offset + w[1].offset) / 2.0, std::array::from_fn(|k| (p[k] + q[k]) / 2.0))
        };
        let at_stops = stops[from..end].iter().all(|s| on_the_curve(mark, (a, b), s.offset, channels(s)));
        if at_stops && stops[from - 1..=end].windows(2).all(halfway) {
            kept[from..end].fill(Some(mark));
        }
    }
    kept
}

/// A gradient's stops, with the midpoint stops `marks` names folded back into the midpoints of
/// the stops before them where they lie on those midpoints' curve ([`marks_on_curves`]), and the
/// curve of those midpoints.
pub(super) fn gradient_stops(g: &usvg::BaseGradient, marks: Option<&[MarkedStop]>) -> (Vec<GradientStop>, MidpointCurve) {
    let mut stops: Vec<GradientStop> = g.stops().iter().map(stop_of).collect();
    let Some(marks) = marks.filter(|m| m.len() == stops.len()) else { return (stops, MidpointCurve::Straight) };
    // usvg moves stops at one place apart, which between close stops is far along a Smooth curve:
    // they keep the offsets of the file, none before that of the stop before it.
    if marks.iter().filter_map(|m| m.1).any(|(_, curve)| !curve.is_straight()) {
        let mut least = 0.0f32;
        for (stop, (offset, _)) in stops.iter_mut().zip(marks) {
            least = least.max(*offset);
            stop.offset = least;
        }
    }
    let marks = marks_on_curves(&stops, marks);
    let mut out: Vec<GradientStop> = Vec::with_capacity(stops.len());
    let mut midpoints = MidpointCurve::Straight;
    for (s, mark) in stops.into_iter().zip(marks) {
        if let (Some((mid, curve)), Some(prev)) = (mark, out.last_mut()) {
            prev.midpoint = mid.clamp(0.0, 1.0);
            if !curve.is_straight() {
                midpoints = curve;
            }
            continue;
        }
        out.push(s);
    }
    (out, midpoints)
}

/// What [`crate::export::MASK_FLAGS`] records on an exported `<mask>`.
#[derive(Clone, Copy)]
pub(super) struct MaskFlags {
    pub(super) clip: bool,
    pub(super) invert: bool,
    /// The art is in an isolated group that export added.
    pub(super) isolated: bool,
    /// The mask hides one or more elements of a knockout group below the elements above them.
    pub(super) knockout: bool,
}

/// The [`MaskFlags`] of the exported `<mask>` elements, by mask id. `intact`: the file is as export
/// wrote it ([`crate::export::knockouts_intact`]); in another, `knockout` masks count as any mask.
pub(super) fn mask_flags(xml: &roxmltree::Document, intact: bool) -> HashMap<String, MaskFlags> {
    let attr = crate::export::MASK_FLAGS;
    if !xml.input_text().contains(attr) {
        return HashMap::new();
    }
    let flags = |n: roxmltree::Node| {
        let has = |f: &str| n.attribute(attr).is_some_and(|v| v.split_whitespace().any(|x| x == f));
        let (clip, invert) = (!has("noclip"), has("invert"));
        Some((n.attribute("id")?.to_string(), MaskFlags { clip, invert, isolated: has("isolated"), knockout: intact && has("knockout") }))
    };
    xml.descendants().filter(|n| n.tag_name().name() == "mask" && n.has_attribute(attr)).filter_map(flags).collect()
}

/// Prefix of the ids [`prepass`] gives the elements it has to find again that have none.
pub(crate) const MADE_UP_ID: &str = "vectorcraft-id-";

/// Is `id` one [`prepass`] made up (not a name)?
pub(super) fn made_up(id: &str) -> bool {
    id.starts_with(MADE_UP_ID)
}

/// The URL element `n` links to: its `href`, else its `xlink:href`, in any order
/// (<https://www.w3.org/TR/SVG2/linking.html#XLinkRefAttrs>). `None` when that is empty.
pub(crate) fn href<'a>(n: XNode<'a, '_>) -> Option<&'a str> {
    link_of(n).filter(|h| !h.is_empty())
}

pub(super) fn aff(t: usvg::Transform) -> Affine {
    Affine::new([t.sx as f64, t.ky as f64, t.kx as f64, t.sy as f64, t.tx as f64, t.ty as f64])
}

pub(super) fn blend(b: usvg::BlendMode) -> BlendMode {
    use craft_svg::tree::usvg::BlendMode as B;
    match b {
        B::Normal => BlendMode::Normal,
        B::Multiply => BlendMode::Multiply,
        B::Screen => BlendMode::Screen,
        B::Overlay => BlendMode::Overlay,
        B::Darken => BlendMode::Darken,
        B::Lighten => BlendMode::Lighten,
        B::ColorDodge => BlendMode::ColorDodge,
        B::ColorBurn => BlendMode::ColorBurn,
        B::HardLight => BlendMode::HardLight,
        B::SoftLight => BlendMode::SoftLight,
        B::Difference => BlendMode::Difference,
        B::Exclusion => BlendMode::Exclusion,
        B::Hue => BlendMode::Hue,
        B::Saturation => BlendMode::Saturation,
        B::Color => BlendMode::Color,
        B::Luminosity => BlendMode::Luminosity,
    }
}

pub(super) fn bezpath(p: &usvg::tiny_skia_path::Path, m: Affine) -> BezPath {
    use craft_svg::tree::usvg::tiny_skia_path::PathSegment as S;
    let pt = |p: usvg::tiny_skia_path::Point| m * Point::new(p.x as f64, p.y as f64);
    let mut bp = BezPath::new();
    for s in p.segments() {
        match s {
            S::MoveTo(p) => bp.move_to(pt(p)),
            S::LineTo(p) => bp.line_to(pt(p)),
            S::QuadTo(a, p) => bp.quad_to(pt(a), pt(p)),
            S::CubicTo(a, b, p) => bp.curve_to(pt(a), pt(b), pt(p)),
            S::Close => bp.close_path(),
        }
    }
    bp
}

/// The path usvg makes of a `<circle>` or `<ellipse>` (`p`: one closed outline of arcs from the
/// right end of the horizontal axis round through the bottom) as the ellipse VectorCraft draws: four
/// smooth anchors on the axes in the same order, each quarter a cubic with handles [`KAPPA`] of the
/// radii long, the ellipse export writes as `<ellipse>`. `None` when `p` is not such an outline.
pub(super) fn drawn_ellipse(p: &usvg::tiny_skia_path::Path) -> Option<PathData> {
    use craft_svg::tree::usvg::tiny_skia_path::PathSegment as S;
    let mut ends = vec![];
    let mut closed = false;
    for s in p.segments() {
        match s {
            S::MoveTo(q) if ends.is_empty() => ends.push(Point::new(q.x as f64, q.y as f64)),
            S::LineTo(q) | S::QuadTo(_, q) | S::CubicTo(_, _, q) if !ends.is_empty() && !closed => ends.push(Point::new(q.x as f64, q.y as f64)),
            S::Close if !closed => closed = true,
            _ => return None,
        }
    }
    let (x0, x1) = ends.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), q| (lo.min(q.x), hi.max(q.x)));
    let (y0, y1) = ends.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), q| (lo.min(q.y), hi.max(q.y)));
    let (c, rx, ry) = (Point::new((x0 + x1) / 2.0, (y0 + y1) / 2.0), (x1 - x0) / 2.0, (y1 - y0) / 2.0);
    // usvg works in f32: points match within a few of its steps at the size of the coordinates, and
    // a radius of fewer than two steps does not survive the conversion.
    let step = f64::from(f32::EPSILON) * [x0, x1, y0, y1].iter().fold(1.0f64, |m, v| m.max(v.abs()));
    let tol = 16.0 * step;
    let axes = [Point::new(x1, c.y), Point::new(c.x, y1), Point::new(x0, c.y), Point::new(c.x, y0)];
    let off = 1e-3 + 4.0 * tol / rx.min(ry);
    let on_ellipse = |q: &Point| (((q.x - c.x) / rx).powi(2) + ((q.y - c.y) / ry).powi(2) - 1.0).abs() <= off;
    if !closed
        || rx < 2.0 * step
        || ry < 2.0 * step
        || ends.first().is_none_or(|s| s.distance(axes[0]) > tol)
        || !axes.iter().all(|a| ends.iter().any(|q| q.distance(*a) <= tol))
        || !ends.iter().all(on_ellipse)
    {
        return None;
    }
    let anchors = (0..4)
        .map(|i| {
            let (p, next, prev) = (axes[i], axes[(i + 1) % 4], axes[(i + 3) % 4]);
            Anchor { p, h_in: p + (prev - c) * KAPPA, h_out: p + (next - c) * KAPPA, kind: AnchorKind::Smooth }
        })
        .collect();
    Some(PathData::single(SubPath::new(anchors, true)))
}

/// The warning for a clip path that another one in it does not cut.
pub(super) const CLIP_NOT_CUT: &str = "clip paths that cannot be combined: some art shows that they clip away";

const MAX_CLIP_DEPTH: usize = 16;

/// Most clip paths read for one clip. They are shared, so children that each name the next one
/// multiply the work at every level: without this, a few lines of SVG would never finish.
const MAX_CLIP_READS: usize = 1024;

/// The shapes a text placeholder path in a clip path stands for (the text's glyph outlines), given
/// the path and the transform `m` that maps its user space to the document; `None` for any other
/// path.
pub(super) type ClipText<'a> = &'a dyn Fn(&usvg::Path, Affine) -> Option<Vec<(BezPath, FillRule)>>;

/// The work of [`clip_shapes`]: the clip paths it can still read, and whether each shape was cut to
/// the clip paths in it.
struct ClipReads {
    left: usize,
    cut: bool,
}

/// The shapes of clip path `cp` on an element whose user space `ts` maps to the document, with the
/// glyph outlines `text` gives for the text in it, and whether they are cut to all the clip paths in it
/// ([`intersect_shapes`]). Only child clips accepted by `clips` cut the shapes.
pub(super) fn clip_shapes(
    cp: &usvg::ClipPath,
    ts: Affine,
    text: ClipText,
    clips: &dyn Fn(&usvg::ClipPath) -> bool,
) -> (Vec<(BezPath, FillRule)>, bool) {
    let mut reads = ClipReads { left: MAX_CLIP_READS, cut: true };
    let shapes = clip_shapes_depth(cp, ts, 0, &mut reads, text, clips).unwrap_or_default();
    (shapes, reads.cut)
}

/// Recursively collect shapes for `cp` in document space. `None` past `MAX_CLIP_DEPTH` and when no
/// `reads` are left: the shapes it would cut stay whole.
fn clip_shapes_depth(
    cp: &usvg::ClipPath,
    ts: Affine,
    depth: usize,
    reads: &mut ClipReads,
    text: ClipText,
    clips: &dyn Fn(&usvg::ClipPath) -> bool,
) -> Option<Vec<(BezPath, FillRule)>> {
    if depth > MAX_CLIP_DEPTH || reads.left == 0 {
        return None;
    }
    reads.left -= 1;
    fn collect(
        g: &usvg::Group,
        m: Affine,
        depth: usize,
        reads: &mut ClipReads,
        text: ClipText,
        clips: &dyn Fn(&usvg::ClipPath) -> bool,
        out: &mut Vec<(BezPath, FillRule)>,
    ) {
        for c in g.children() {
            match c {
                usvg::Node::Group(g) => {
                    let m_child = m * aff(g.transform());
                    if let Some(child_cp) = g.clip_path().filter(|cp| clips(cp)) {
                        let mut child_shapes = Vec::new();
                        collect(g, m_child, depth + 1, reads, text, clips, &mut child_shapes);
                        if !child_shapes.is_empty() {
                            match clip_shapes_depth(child_cp, m_child, depth + 1, reads, text, clips) {
                                Some(clip_paths) => reads.cut &= intersect_shapes(&child_shapes, &clip_paths, out),
                                None => {
                                    out.append(&mut child_shapes);
                                    reads.cut = false;
                                }
                            }
                        }
                    } else {
                        collect(g, m_child, depth, reads, text, clips, out);
                    }
                }
                usvg::Node::Path(p) => match text(p, m) {
                    Some(glyphs) => out.extend(glyphs),
                    None => out.push((bezpath(p.data(), m), p.fill().map(|f| rule(f.rule())).unwrap_or_default())),
                },
                _ => {}
            }
        }
    }
    let mut shapes = Vec::new();
    collect(cp.root(), ts * aff(cp.transform()), depth, reads, text, clips, &mut shapes);
    if !shapes.is_empty()
        && depth > 0
        && let Some(parent_cp) = cp.clip_path()
    {
        match clip_shapes_depth(parent_cp, ts, depth + 1, reads, text, clips) {
            Some(parent_shapes) => {
                let mut intersected = Vec::new();
                reads.cut &= intersect_shapes(&shapes, &parent_shapes, &mut intersected);
                shapes = intersected;
            }
            None => reads.cut = false,
        }
    }
    Some(shapes)
}

/// The bounds of a path that can enclose area.
fn clip_bounds(path: &BezPath) -> Option<Rect> {
    if path.is_empty() {
        return None;
    }
    let bounds = kurbo::Shape::bounding_box(path);
    (bounds.width() > 0.0 && bounds.height() > 0.0).then_some(bounds)
}

fn boxes_touch(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

/// Intersect `shapes` with the union of `clips`, as SVG 1.1 §14.3.5 specifies for the children of a
/// clip path. Shapes and clips outside the other side's combined bounds are discarded. When a
/// Boolean operation refuses the remaining geometry, the affected shapes stay whole and the
/// result is false.
fn intersect_shapes(shapes: &[(BezPath, FillRule)], clips: &[(BezPath, FillRule)], out: &mut Vec<(BezPath, FillRule)>) -> bool {
    if shapes.is_empty() || clips.is_empty() {
        return true;
    }
    let shapes: Vec<_> = shapes.iter().filter_map(|shape| Some((shape, clip_bounds(&shape.0)?))).collect();
    let Some(shape_box) = shapes.iter().map(|(_, bounds)| *bounds).reduce(|a, b| a.union(b)) else { return true };
    let clips: Vec<_> =
        clips.iter().filter_map(|clip| Some((clip, clip_bounds(&clip.0)?))).filter(|(_, bounds)| boxes_touch(*bounds, shape_box)).collect();
    let Some(clip_box) = clips.iter().map(|(_, bounds)| *bounds).reduce(|a, b| a.union(b)) else { return true };
    let mut shapes = shapes.into_iter().filter(|(_, bounds)| boxes_touch(*bounds, clip_box)).map(|(shape, _)| shape).peekable();
    if shapes.peek().is_none() {
        return true;
    }
    let clips: Vec<_> = clips.into_iter().map(|(clip, _)| clip).collect();
    let Some(clip_data) = united(&clips) else {
        out.extend(shapes.cloned());
        return false;
    };
    let mut cut = true;
    for (bp, r) in shapes {
        let child_data = PathData::from_bezpath(bp);
        let op = craft_pathops::BoolOp::Intersect;
        match craft_pathops::try_boolean(&child_data, *r, &clip_data.0, clip_data.1, op, craft_pathops::DEFAULT_PRECISION) {
            Ok(inter) if inter.subpaths.is_empty() => {}
            Ok(inter) => out.push((inter.to_bezpath(), FillRule::NonZero)),
            Err(_) => {
                out.push((bp.clone(), *r));
                cut = false;
            }
        }
    }
    cut
}

/// The area that `shapes`, each with its own fill rule, fill together, with the rule to fill it by. `None` when a
/// Boolean operation refuses them.
fn united(shapes: &[&(BezPath, FillRule)]) -> Option<(PathData, FillRule)> {
    if let [(bp, rule)] = shapes {
        return Some((PathData::from_bezpath(bp), *rule));
    }
    let paths: Vec<(PathData, FillRule)> = shapes.iter().map(|(bp, r)| (PathData::from_bezpath(bp), *r)).collect();
    let refs: Vec<(&PathData, FillRule)> = paths.iter().map(|(p, r)| (p, *r)).collect();
    Some((craft_pathops::try_unite_all(&refs).ok()?, FillRule::NonZero))
}

/// Do `shapes`, each with its own fill rule, fill all of the area in `outline` together? False when a Boolean
/// operation refuses them.
fn cover(shapes: &[(BezPath, FillRule)], outline: &BezPath) -> bool {
    let around = kurbo::Shape::bounding_box(outline);
    // A shape whose edge does not reach the box fills all of it or nothing of it.
    let fills = |(bp, rule): &(BezPath, FillRule)| {
        let edge = || PathData::new(PathData::from_bezpath(bp).subpaths.iter().map(SubPath::closed_for_fill).collect());
        craft_geom::hit::fill_contains(bp, *rule, around.center()) && !craft_geom::hit::intersects_rect(&edge(), around)
    };
    if shapes.iter().any(fills) {
        return true;
    }
    let near: Vec<_> = shapes.iter().filter(|(bp, _)| clip_bounds(bp).is_some_and(|bounds| boxes_touch(bounds, around))).collect();
    united(&near).is_some_and(|(area, rule)| {
        let (outline, op) = (PathData::from_bezpath(outline), craft_pathops::BoolOp::Difference);
        craft_pathops::try_boolean(&outline, FillRule::NonZero, &area, rule, op, craft_pathops::DEFAULT_PRECISION)
            .is_ok_and(|rest| rest.subpaths.is_empty())
    })
}

/// Does clip path `cp` (on an element whose user space `ts` maps to the document) leave `art`,
/// placed by `xf`, whole? Only its bounds are checked: the clip's shapes must [`cover`] the box.
pub(super) fn uncut(cp: &usvg::ClipPath, ts: Affine, art: &Node, xf: Affine, text: ClipText, clips: &dyn Fn(&usvg::ClipPath) -> bool) -> bool {
    let Some(b) = art.visual_bounds() else { return false };
    if cp.clip_path().is_some() {
        return false;
    }
    // Art touching the clip's edge isn't cut by it.
    let e = 1e-6 * (b.width() + b.height()).max(1e-9);
    let b = b.inflate(-e, -e);
    let (shapes, cut) = clip_shapes(cp, ts, text, clips);
    let corners = [Point::new(b.x0, b.y0), Point::new(b.x1, b.y0), Point::new(b.x1, b.y1), Point::new(b.x0, b.y1)];
    // A corner outside all the shapes settles it. With every corner in one, a hole or a notch can still cut the box.
    let holds = |corner: &Point| shapes.iter().any(|(s, rule)| craft_geom::hit::fill_contains(s, *rule, xf * *corner));
    cut && corners.iter().all(holds) && cover(&shapes, &(xf * kurbo::Shape::to_path(&b, 0.1)))
}

/// Convert a usvg fill rule to the document model fill rule.
pub(super) fn rule(r: usvg::FillRule) -> FillRule {
    match r {
        usvg::FillRule::NonZero => FillRule::NonZero,
        usvg::FillRule::EvenOdd => FillRule::EvenOdd,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clip that crosses a shape too often to combine with it leaves the shape as it is, and so do
    /// clips that cannot be united.
    #[test]
    fn a_shape_that_cannot_be_cut_to_its_clips_stays_whole() {
        use craft_geom::shapes;

        let outline = |r: Rect| shapes::rectangle(r).to_bezpath();
        // 1,100 bars across and 1,100 down: 4,840,000 pairs of their edges can cross.
        let bars: BezPath = (0..1100)
            .map(|i| f64::from(i) * 0.5)
            .flat_map(|at| [Rect::new(0.0, at, 550.0, at + 0.25), Rect::new(at, 0.0, at + 0.25, 550.0)])
            .flat_map(|r| outline(r).elements().to_vec())
            .collect();
        let square = (outline(Rect::new(0.0, 0.0, 100.0, 100.0)), FillRule::EvenOdd);
        let clipped = |shape: &(BezPath, FillRule), clips: &[(BezPath, FillRule)]| {
            let mut out = vec![];
            let cut = intersect_shapes(std::slice::from_ref(shape), clips, &mut out);
            (out, cut)
        };
        let dense = (bars.clone(), FillRule::NonZero);
        let distant = [(outline(Rect::new(600.0, 0.0, 610.0, 10.0)), FillRule::NonZero)];
        assert_eq!(clipped(&dense, &distant), (vec![], true), "a complex shape outside its clip");
        assert!(clipped(&dense, std::slice::from_ref(&square)) == (vec![dense], false), "the shape");
        let clips = [(bars, FillRule::EvenOdd), (outline(Rect::new(20.0, 20.0, 30.0, 30.0)), FillRule::NonZero)];
        assert_eq!(clipped(&square, &clips), (vec![square.clone()], false), "the clips");
        let apart = [(outline(Rect::new(200.0, 0.0, 210.0, 10.0)), FillRule::NonZero)];
        assert_eq!(clipped(&square, &apart), (vec![], true), "a shape outside its clip");
    }

    /// The import says that a clip path in a clip path was not used.
    #[test]
    fn a_clip_path_too_complex_to_combine_gives_a_warning() {
        use std::fmt::Write as _;

        let import = |bars: u32| {
            let mut d = String::new();
            for at in (0..bars).map(|i| f64::from(i) * 0.5) {
                write!(d, "M0 {at}h550v.25h-550zM{at} 0h.25v550h-.25z").unwrap();
            }
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="600" height="600"><defs><clipPath id="in"><rect width="100" height="100"/></clipPath><clipPath id="c"><path d="{d}" clip-path="url(#in)"/></clipPath></defs><rect width="600" height="600" clip-path="url(#c)"/></svg>"##
            );
            crate::import_with_report(&svg).unwrap().1
        };
        assert_eq!(import(2), [""; 0]);
        let warnings = import(1100);
        assert_eq!(warnings, [CLIP_NOT_CUT]);
        assert!(crate::is_loss(&warnings[0]));
    }

    /// A clip path nested too deeply to be read cuts nothing, and the shapes around it stay.
    #[test]
    fn shapes_in_clip_paths_nested_past_the_limit_stay_whole() {
        for (levels, expected) in [(3, (10.0, true)), (2 * MAX_CLIP_DEPTH, (100.0, false))] {
            let mut defs = String::from(r#"<clipPath id="c0"><rect width="10" height="10"/></clipPath>"#);
            for n in 1..levels {
                defs += &format!(r#"<clipPath id="c{n}"><rect width="100" height="10" clip-path="url(#c{})"/></clipPath>"#, n - 1);
            }
            let last = levels - 1;
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="20"><defs>{defs}</defs><rect width="200" height="20" clip-path="url(#c{last})"/></svg>"#
            );
            let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
            let clipped = |c: &usvg::Node| matches!(c, usvg::Node::Group(g) if g.clip_path().is_some());
            let Some(usvg::Node::Group(g)) = tree.root().children().iter().find(|c| clipped(c)) else { panic!("{levels}: no clipped group") };
            let (shapes, cut) = clip_shapes(g.clip_path().unwrap(), Affine::IDENTITY, &|_, _| None, &|_| true);
            let width = shapes.iter().filter_map(|(path, _)| clip_bounds(path)).map(|b| b.width()).fold(0.0, f64::max);
            assert_eq!((width.round(), cut), expected, "{levels} levels");
        }
    }

    #[test]
    fn without_ids_normalizes_stored_blend_matches() {
        use vectorcraft_doc::{Appearance, BlendSpec, NodeId, NodeKind};

        let art = |offset: u64| {
            let children = [0_u64, 1]
                .into_iter()
                .map(|i| {
                    let x = i as f64 * 20.0;
                    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 10.0, 10.0));
                    let member = Arc::new(Node::path(NodeId(offset + 2 * i), path, Appearance::default_art()));
                    Arc::new(Node::group(NodeId(offset + 2 * i + 1), vec![member]))
                })
                .collect::<Vec<_>>();
            let mut spec = BlendSpec::default();
            spec.matches = vectorcraft_doc::blend::blend_matches(&children, &spec);
            assert!(!spec.matches[0].members.is_empty());
            Node::new(NodeId(offset + 4), NodeKind::Blend { children, spec: Box::new(spec) })
        };
        let a = art(1);
        let b = art(10);
        assert_eq!(without_ids(&a), without_ids(&b));
    }

    /// Clip paths are shared, so children that each name the next one multiply at every level: ten
    /// children on seven levels would take 10^7 reads unbounded. The paths read stay within ten (the
    /// children of one clip path) per clip path read, and the clip still has shapes.
    #[test]
    fn clip_paths_whose_children_fan_out_are_read_a_bounded_number_of_times() {
        let mut defs = String::from(r#"<clipPath id="c0"><rect width="10" height="10"/></clipPath>"#);
        for n in 1..8 {
            let kids = format!(r#"<rect width="10" height="10" clip-path="url(#c{})"/>"#, n - 1).repeat(10);
            defs += &format!(r#"<clipPath id="c{n}">{kids}</clipPath>"#);
        }
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs>{defs}</defs><rect width="20" height="20" clip-path="url(#c7)"/></svg>"#
        );
        let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
        let cp = tree
            .root()
            .children()
            .iter()
            .find_map(|c| match c {
                usvg::Node::Group(g) => g.clip_path(),
                _ => None,
            })
            .unwrap();
        let visits = std::cell::Cell::new(0usize);
        let (shapes, _) = clip_shapes(
            cp,
            Affine::IDENTITY,
            &|_, _| {
                visits.set(visits.get() + 1);
                None
            },
            &|_| true,
        );
        assert!(!shapes.is_empty());
        assert!(visits.get() <= 10 * MAX_CLIP_READS, "{} paths read", visits.get());
    }
}
