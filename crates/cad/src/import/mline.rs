//! MLINE entities: the parallel lines of a multiline with the cuts made in them, and the fill,
//! joints and end caps of its style.

use craft_dxf::model::objects::MLineStyle;
use craft_dxf::model::{self, MLine, MLineVertex};
use craft_geom::{Point, Vec2};
use kurbo::BezPath;
use vectorcraft_doc::source::need_memory;

use super::curve::{self, Vertex};
use super::entity::{Col, Converter, Geom, Item, Props, Shade, line, polygon};
use super::parts::CHUNK_MEMORY;
use super::reader::point;

/// The most lines a multiline style holds.
const MAX_LINES: usize = 16;
/// The most bytes of layer and linetype names the parts of all the multilines of one chunk of a drawing
/// have together: each part copies them. Those past one chunk's need free memory too.
const MAX_NAME_BYTES: usize = if cfg!(test) { 64 << 10 } else { 256 << 20 };
/// How many more bytes of names each check of the free memory is good for.
const NAME_CHECK_BYTES: usize = MAX_NAME_BYTES / 16;

const BAD_MULTILINES: &str = "multilines whose points or lines are missing are left out";
const MANY_LINES: &str = "multilines are limited to 16 lines each";
const LONG_NAMES: &str = "multilines whose layer and linetype names take more than 256 MB in all for each 64 MB of the drawing are left out";
pub(super) const NO_ROOM_FOR_NAMES: &str = "multilines whose layer and linetype names don't fit in the free memory are left out";
const CUT_FILLS: &str = "the fills of multilines with cuts in them come in uncut";
const MISSING_STYLES: &str = "multilines whose style is missing come in as plain lines";
const LONG_STYLES: &str = "multilines whose style has a linetype name longer than 1,024 bytes come in as plain lines";

/// Style flags: the fill, the joints, then the caps of the start (the same ones of the end are 16
/// times larger).
const FILLED: i64 = 1;
const JOINTS: i64 = 2;
const LINE_CAP: i64 = 16;
const INNER_ARCS: i64 = 32;
const OUTER_ARC: i64 = 64;

/// The bulge of a quarter circle (a half circle's is 1).
const QUARTER: f64 = std::f64::consts::SQRT_2 - 1.0;

impl Converter {
    /// Multiline `m` with the properties `own`: its fill, its lines, then its joints and caps. A
    /// style's color and linetype "by layer" or "by block" are the multiline's own.
    pub(super) fn mline(&mut self, m: &MLine, own: &Props) -> Vec<Item> {
        let vertices = m.vertices.as_slice();
        let count = vertices.first().map_or(0, |v| v.element_params.len());
        if count > MAX_LINES {
            self.warn(MANY_LINES);
        }
        let count = count.min(MAX_LINES);
        // The points already hold the style's offsets, the scale and the justification.
        let rails: Option<Vec<Vec<Point>>> = (0..count).map(|i| rail(vertices, i)).collect();
        let Some(rails) = rails.filter(|r| !r.is_empty() && vertices.len() > 1) else {
            self.warn(BAD_MULTILINES);
            return vec![];
        };
        let closed = m.flags & 2 != 0;
        let refs = self.refs.clone();
        let style = refs.mline(m);
        // Its fill, lines, joints and caps are at most twice the lines and one more.
        let linetypes = style.into_iter().flat_map(|s| s.elements.iter().take(count)).map(|e| e.linetype.as_str()).filter(|t| !t.is_empty());
        let names = linetypes.fold(self.name_bytes(&own.layer, &own.linetype), |n, t| n.max(self.name_bytes(&own.layer, t)));
        let names = self.mline_names.saturating_add(names.saturating_mul(2 * count + 1));
        if names > self.chunks.count(MAX_NAME_BYTES) {
            self.warn(LONG_NAMES);
            return vec![];
        }
        if names > MAX_NAME_BYTES.max(self.mline_names_room) {
            self.mline_names_full = self.mline_names_full || need_memory(CHUNK_MEMORY).is_err();
            if self.mline_names_full {
                self.warn(NO_ROOM_FOR_NAMES);
                return vec![];
            }
            self.mline_names_room = names.saturating_add(NAME_CHECK_BYTES);
        }
        self.mline_names = names;
        if style.is_none() && (m.style_handle.is_some() || !m.style.trim().is_empty()) {
            self.warn(if refs.has_long_mline(m) { LONG_STYLES } else { MISSING_STYLES });
        }
        let looks: Vec<Props> = (0..count).map(|i| element_props(style, i, own)).collect();
        // The lines from one side to the other.
        let offset = |i: usize| vertices.first().and_then(|v| v.element_params.get(i)?.first()).copied().unwrap_or(0.0);
        let mut order: Vec<usize> = (0..count).collect();
        order.sort_by(|a, b| offset(*a).total_cmp(&offset(*b)));
        let across: Vec<&[Point]> = order.iter().filter_map(|i| rails.get(*i)).map(Vec::as_slice).collect();
        let flags = style.map_or(0, |s| s.flags);
        let (start, end) = if closed { (0, 0) } else { (if m.flags & 4 == 0 { flags } else { 0 }, if m.flags & 8 == 0 { flags >> 4 } else { 0 }) };
        let ends = Ends { start, end, out: outward(vertices) };

        let mut out = vec![];
        if let Some(style) = style.filter(|s| s.flags & FILLED != 0)
            && let Some(bp) = fill(&across, closed, &ends)
        {
            // The fill's own parameters have no offset before the distances.
            let fill_cut = |p: &Vec<f64>| p.iter().any(|d| *d > 0.0);
            if vertices.iter().any(|v| v.element_params.iter().any(|p| is_cut(p)) || v.fill_params.iter().any(fill_cut)) {
                self.warn(CUT_FILLS);
            }
            let props = Props { color: part_color(own, style.fill), ..own.clone() };
            out.push(Item::new(&props, Geom::Shaded { bp, shade: Shade::Solid }));
        }
        let stroke = |bp: BezPath, look: &Props| Item::new(look, Geom::Path { bp, fill: false, width: 0.0 });
        for (i, (pts, look)) in rails.iter().zip(&looks).enumerate() {
            let bp = cut_rail(vertices, i, pts, closed);
            if !bp.elements().is_empty() {
                out.push(stroke(bp, look));
            }
        }
        let across_looks: Vec<&Props> = order.iter().filter_map(|i| looks.get(*i)).collect();
        // For each line across, the first one that looks like it. Every joint asks, and names can be
        // long, so they are compared once here.
        let first_alike: Vec<Option<usize>> =
            across_looks.iter().map(|p| across_looks.iter().position(|q| q.color == p.color && q.linetype == p.linetype)).collect();
        let same = |a: usize, b: usize| first_alike.get(a) == first_alike.get(b);
        let pieces = joints_and_caps(&across, closed, flags & JOINTS != 0, &ends, same);
        for (bp, look) in pieces.into_iter().zip(across_looks).filter(|(bp, _)| !bp.elements().is_empty()) {
            out.push(stroke(bp, look));
        }
        out
    }
}

/// The caps of a multiline's two ends (the flags of a style's start), and the directions out of it
/// there.
struct Ends {
    start: i64,
    end: i64,
    out: (Vec2, Vec2),
}

/// How far line `i` lies from vertex `v` along its miter: the first of the line's parameters there.
/// `None` when the vertex does not have the line.
fn rail_offset(v: &MLineVertex, i: usize) -> Option<f64> {
    Some(v.element_params.get(i)?.first().copied().unwrap_or(0.0))
}

/// The points of line `i`, seen from above. `None` when a vertex does not have the line.
fn rail(vertices: &[MLineVertex], i: usize) -> Option<Vec<Point>> {
    vertices.iter().map(|v| Some(point(v.location) + point(v.miter).to_vec2() * rail_offset(v, i)?)).collect()
}

/// The height (z) of line `i` at vertex `v`.
fn rail_height(v: &MLineVertex, i: usize) -> f64 {
    let ([_, _, z], [_, _, miter]) = (v.location, v.miter);
    z + miter * rail_offset(v, i).unwrap_or(0.0)
}

/// The color of a part of a multiline: `color` of its style, or the multiline's own when that is
/// "by layer" or "by block".
fn part_color(own: &Props, color: model::Color) -> Col {
    if color == model::Color::ByLayer { own.color } else { own.color.of_part(color) }
}

/// The properties of line `i`: `own` with what `style` sets for it.
fn element_props(style: Option<&MLineStyle>, i: usize, own: &Props) -> Props {
    let mut props = own.clone();
    if let Some(e) = style.and_then(|s| s.elements.get(i)) {
        props.color = part_color(own, e.color);
        if !matches!(e.linetype.as_str(), "" | "BYLAYER" | "BYBLOCK") {
            props.linetype.clone_from(&e.linetype);
        }
    }
    props
}

/// The directions out of the multiline at its first and last vertex.
fn outward(vertices: &[MLineVertex]) -> (Vec2, Vec2) {
    let at = |v: Option<&MLineVertex>| v.map_or(Point::ZERO, |v| point(v.location));
    let n = vertices.len();
    (at(vertices.first()) - at(vertices.get(1)), at(vertices.last()) - at(n.checked_sub(2).and_then(|i| vertices.get(i))))
}

/// Do a line's parameters at a vertex cut the segment that starts there? The second is how far along
/// the segment the line starts. The ones after it are where it stops, starts again and so on, measured
/// from that start (<https://help.autodesk.com/cloudhelp/2024/ENU/AutoCAD-DXF/files/GUID-590E8AE3-C6D9-4641-8485-D7B3693E432C.htm>).
fn is_cut(params: &[f64]) -> bool {
    params.len() > 2 || params.get(1).is_some_and(|start| *start > 0.0)
}

/// Line `i` through `pts`, without the parts cut out of it.
fn cut_rail(vertices: &[MLineVertex], i: usize, pts: &[Point], closed: bool) -> BezPath {
    let mut bp = BezPath::new();
    let params = |k: usize| vertices.get(k).and_then(|v| v.element_params.get(i)).map_or(&[][..], Vec::as_slice);
    let n = pts.len();
    let segments = if closed { n } else { n.saturating_sub(1) };
    if !(0..segments).any(|k| is_cut(params(k))) {
        line(&mut bp, pts, closed);
        return bp;
    }
    let mut pen = None;
    let mut piece = |a: Point, b: Point| {
        if pen != Some(a) {
            bp.move_to(a);
        }
        bp.line_to(b);
        pen = Some(b);
    };
    for k in 0..segments {
        let (Some(&a), Some(&b)) = (pts.get(k), pts.get((k + 1) % n)) else { break };
        let [_, start, stops @ ..] = params(k) else {
            piece(a, b);
            continue;
        };
        // The cuts are measured along the line in space, which seen from above can be shorter.
        let height = |k: usize| vertices.get(k).map_or(0.0, |v| rail_height(v, i));
        let length = a.distance(b).hypot(height((k + 1) % n) - height(k));
        // The line's own points at its ends, so that uncut segments join.
        let at = |d: f64| match d {
            d if d <= 0.0 => a,
            d if d >= length => b,
            d => a.lerp(b, d / length),
        };
        // Where the line starts and stops, from its start.
        let mut marks = std::iter::once(0.0).chain(stops.iter().copied());
        while let Some(from) = marks.next() {
            let from = (start + from).max(0.0);
            let to = marks.next().map_or(length, |to| (start + to).min(length));
            if to > from {
                piece(at(from), at(to));
            }
        }
    }
    bp
}

/// The bulge of the half circle from `a` to `b` on the side that `out` points to.
fn half_circle(a: Point, b: Point, out: Vec2) -> f64 {
    // A positive bulge turns counter-clockwise, to the right of the chord.
    if (b - a).cross(out) < 0.0 { 1.0 } else { -1.0 }
}

/// The area between the outermost lines of `across`, with the round caps of the ends.
fn fill(across: &[&[Point]], closed: bool, ends: &Ends) -> Option<BezPath> {
    let [low, .., high] = across else { return None };
    if closed {
        // The other way round, one outline is a hole in the other.
        let back: Vec<Point> = high.iter().rev().copied().collect();
        let mut bp = polygon(low);
        bp.extend(polygon(&back));
        return Some(bp);
    }
    let (first, last) = ((*high.first()?, *low.first()?), (*low.last()?, *high.last()?));
    let mut around: Vec<Vertex> = low.iter().chain(high.iter().rev()).map(|p| Vertex { p: *p, bulge: 0.0 }).collect();
    if ends.start & OUTER_ARC != 0
        && let Some(v) = around.last_mut()
    {
        v.bulge = half_circle(first.0, first.1, ends.out.0);
    }
    if ends.end & OUTER_ARC != 0
        && let Some(v) = low.len().checked_sub(1).and_then(|i| around.get_mut(i))
    {
        v.bulge = half_circle(last.0, last.1, ends.out.1);
    }
    curve::polyline(&around, true)
}

/// The lines across the multiline at its corners (`joints`) and the caps of its ends, by the line of
/// `across` whose look they take: each half that of the line it starts from, or a whole one that of
/// the last when both lines look the `same`.
fn joints_and_caps(across: &[&[Point]], closed: bool, joints: bool, ends: &Ends, same: impl Fn(usize, usize) -> bool) -> Vec<BezPath> {
    let mut pieces = vec![BezPath::new(); across.len()];
    let [low, .., _] = across else { return pieces };
    let (n, last) = (low.len(), across.len() - 1);
    // From line `i` to the one as far from the other side, at vertex `k`: straight, or around the
    // half circle on the side `out` points to.
    let mut join = |i: usize, k: usize, out: Option<Vec2>| {
        let j = last - i;
        let at = |line: usize| across.get(line).and_then(|pts| pts.get(k)).copied();
        let (Some(a), Some(b)) = (at(i), at(j)) else { return };
        let bulge = out.map_or(0.0, |out| half_circle(a, b, out));
        if same(i, j) {
            span(pieces.get_mut(j), a, b, bulge);
            return;
        }
        // The middle of the line, or the top of the half circle.
        let half = (b - a) / 2.0;
        let middle = a + half + Vec2::new(half.y, -half.x) * bulge;
        let bulge = bulge * QUARTER;
        span(pieces.get_mut(i), a, middle, bulge);
        span(pieces.get_mut(j), middle, b, bulge);
    };
    if joints {
        let corners = if closed { 0..n } else { 1..n.saturating_sub(1) };
        corners.for_each(|k| join(0, k, None));
    }
    for (caps, k, out) in [(ends.start, 0, ends.out.0), (ends.end, n.saturating_sub(1), ends.out.1)] {
        if caps & LINE_CAP != 0 {
            join(0, k, None);
        }
        // Lines the same number from each side join: the outer pair, then the pairs inside it.
        for i in 0..across.len() / 2 {
            let on = if i == 0 { OUTER_ARC } else { INNER_ARCS };
            if caps & on != 0 {
                join(i, k, Some(out));
            }
        }
    }
    pieces
}

/// Add the line from `a` to `b` with `bulge` to `piece`.
fn span(piece: Option<&mut BezPath>, a: Point, b: Point, bulge: f64) {
    if let Some(piece) = piece
        && let Some(bp) = curve::polyline(&[Vertex { p: a, bulge }, Vertex { p: b, bulge: 0.0 }], false)
    {
        piece.extend(bp);
    }
}
