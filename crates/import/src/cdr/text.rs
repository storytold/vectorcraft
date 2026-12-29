//! A drawing's text as type: artistic text as point type, or as type on the path it is set along,
//! and paragraph text as area type in its frame, each paragraph with its alignment and line spacing
//! and each run with its font, size, weight, slant, fill and outline.

use std::ops::ControlFlow;
use std::sync::Arc;

use craft_cdr::Warning;
use craft_cdr::model as cd;
use craft_geom::path::measured_arclen;
use kurbo::{Affine, CubicBez, ParamCurve, PathSeg, Point, Rect, Vec2};
use vectorcraft_color::Paint;
use vectorcraft_doc::geom::PathData;
use vectorcraft_doc::{CharStyle, Justify, Node, NodeKind, ParaStyle, StrokeAlign, TextKind, TextObject, TextRun};
use vectorcraft_text::{FontDb, FontWait};

use super::shapes::{self, Builder, affine, blend};

/// A line break inside a paragraph, as type stores it.
const LINE_BREAK: char = '\u{2028}';

/// The most subpaths and segments of the paths that text is set along for each chunk of the drawing,
/// each path counted for every text on it, since each text measures the path and holds a copy of it: VectorCraft's own limit.
/// Text past it opens straight.
pub(super) const MAX_TEXT_PATHS: usize = 1 << 18;

/// How many pieces a curve of a text's path is measured in.
const CURVE_PIECES: u32 = 16;

/// How far before the start of an open path a text's place may lie and still be taken as the start,
/// as a part of the length of the line it is measured on.
const PLACE_ROUNDING: f64 = 0.005;

/// The tolerance in points for length lost at a bend or gained at an outside corner.
const CUT_SHORT: f64 = 0.1;

/// The line height of a font that is not available, as a fraction of the size: that of automatic
/// leading.
const DEFAULT_LINE_HEIGHT: f64 = 1.2;

/// Where a text set along a path lies on it, and the scale its matrix gives the letters. The
/// type's space is the document's.
struct Along {
    path: PathData,
    /// The start bracket, as a fraction of the path's length.
    start: f64,
    /// Whether the place is exact within [`CUT_SHORT`]. Bends that cut the line short and offsets
    /// on outside corners can make it approximate.
    exact: bool,
    justify: Justify,
    /// How far the baseline lies from the path, to the left of its direction.
    distance: f64,
    /// The scale of the letters along the line and across it.
    scale: (f64, f64),
}

impl Builder {
    /// Text `t` placed by `to_doc`, as a type object; `None` when it holds no characters, or when
    /// its matrix places it nowhere or places its origin past the document's range, or, for text
    /// that opens as point type, places the estimate of its extent that [`in_range_as_point`]
    /// makes past that range, or when it doesn't fit the document; the last three count it in
    /// `text_left_out` with the limits warning. A
    /// frame of no area, of sizes that are not numbers or past the document's range opens as point
    /// type and sets `text_repaired`. Text set along a path that [`Self::along`] can't place on it
    /// opens straight and sets `text_straightened`.
    pub(super) fn text(&mut self, t: &cd::Text, to_doc: Affine) -> Option<Arc<Node>> {
        let along = self.along(t, to_doc);
        // Text space has y pointing down; the drawing's has y pointing up.
        let xf = to_doc * affine(&t.matrix) * Affine::FLIP_Y;
        let det = xf.determinant();
        let origin = xf * Point::ZERO;
        let placed = xf.as_coeffs().iter().all(|v| v.is_finite()) && det.is_finite() && det.abs() > 1e-12 && in_range(origin);
        if along.is_none() && !placed {
            self.text_left_out += 1;
            self.note(Warning::TooDeep);
            return None;
        }
        // A run's outline width and dashes are in the drawing's points; the type's are in its own
        // space, which the text's matrix scales. Type on a path is in the document's space.
        let scale = if along.is_some() { 1.0 } else { cd_scale(&t.matrix) };
        let mut repaired = false;
        let mut strokes_approximated = false;
        let mut runs: Vec<TextRun> = Vec::new();
        let mut paras = Vec::with_capacity(t.paragraphs.len());
        let last_paragraph = t.paragraphs.len().saturating_sub(1);
        let counts = (self.rgb, self.cmyk);
        for (i, p) in t.paragraphs.iter().enumerate() {
            let mut has_chars = false;
            for r in &p.runs {
                let text = r.text.replace('\n', &LINE_BREAK.to_string());
                if text.is_empty() {
                    continue;
                }
                has_chars = true;
                let (mut style, repair, approximate) = self.char_style(r, &t.matrix, scale);
                style.leading = self.leading(&style, p.line_spacing);
                if let Some(a) = &along {
                    let (sx, sy) = a.scale;
                    style.size *= sy;
                    style.leading = style.leading.map(|l| l * sy);
                    style.h_scale *= sx / sy;
                    style.baseline_shift = a.distance;
                }
                repaired |= repair;
                // A horizontal scale stretches the letters and leaves their outline's width even.
                strokes_approximated |= approximate && along.is_none();
                match runs.last_mut() {
                    Some(last) if last.style == style => last.text.push_str(&text),
                    _ => runs.push(TextRun::new(text, style)),
                }
            }
            if i < last_paragraph {
                // Layout measures a blank paragraph at its newline. A final blank uses the
                // preceding newline, which keeps its own spacing if it already ends a blank.
                let blank = if !has_chars {
                    Some(p)
                } else if i + 1 == last_paragraph && t.paragraphs[last_paragraph].runs.iter().all(|r| r.text.is_empty()) {
                    Some(&t.paragraphs[last_paragraph])
                } else {
                    None
                };
                if let Some(blank) = blank {
                    let mut style = runs.last().map_or_else(CharStyle::default, |last| last.style.clone());
                    style.leading = self.leading(&style, blank.line_spacing);
                    match runs.last_mut() {
                        Some(last) if last.style == style => last.text.push('\n'),
                        _ => runs.push(TextRun::new("\n", style)),
                    }
                } else if let Some(last) = runs.last_mut() {
                    last.text.push('\n');
                }
            }
            paras.push(ParaStyle { justify: justify(p.align), ..ParaStyle::default() });
        }
        if runs.iter().all(|r| r.text.chars().all(|c| c == '\n')) {
            return None;
        }
        // Area type wraps inside its frame, so only the frame's corners are checked.
        let area = t.frame.map(|(w, h)| {
            let frame = Rect::from_points(Point::ZERO, Point::new(w, h));
            let corners = [frame.origin(), Point::new(frame.x1, frame.y0), Point::new(frame.x0, frame.y1), Point::new(frame.x1, frame.y1)];
            (w.is_finite() && h.is_finite() && frame.area() > 0.0 && corners.iter().all(|c| in_range(xf * *c))).then_some(frame)
        });
        if along.is_none() && !matches!(area, Some(Some(_))) && !in_range_as_point(&runs, t.paragraphs.len(), xf) {
            (self.rgb, self.cmyk) = counts;
            self.text_left_out += 1;
            self.note(Warning::TooDeep);
            return None;
        }
        let frame = area.flatten().map(craft_geom::shapes::rectangle);
        let outline = along.as_ref().map(|a| &a.path).or(frame.as_ref());
        if !self.take_room(outline.map_or(0, PathData::anchor_count), 1) {
            (self.rgb, self.cmyk) = counts;
            self.text_left_out += 1;
            return None;
        }
        self.text_repaired |= repaired || matches!(area, Some(None));
        self.text_strokes_approximated |= strokes_approximated;
        self.text_straightened |= t.on_path.is_some() && along.is_none();
        let mut obj = TextObject::point(Point::ZERO, "", CharStyle::default());
        obj.runs = runs;
        obj.xf = xf;
        if let Some(a) = along {
            if !a.exact {
                self.note(Warning::UnsupportedObjects);
            }
            obj.xf = Affine::IDENTITY;
            obj.kind = TextKind::OnPath { path: a.path, start: a.start, end: None };
            // The place along the path is measured on the baseline's line, and so are the letters.
            obj.path_spacing = a.distance;
            paras = vec![ParaStyle { justify: a.justify, ..ParaStyle::default() }];
        } else if let Some(frame) = frame {
            obj.kind = TextKind::Area { frame };
        }
        obj.set_paragraph_styles(paras);
        obj.keep_type_values_in_range();
        let mut n = Node::new(self.doc.alloc_id(), NodeKind::Text(Box::new(obj)));
        n.opacity = if t.opacity.is_finite() { t.opacity.clamp(0.0, 1.0) } else { 1.0 };
        n.blend = blend(t.blend);
        Some(Arc::new(n))
    }

    /// The path text `t` is set along, placed by `to_doc`, and where the text lies on it. `None`
    /// for text that is not on a path, and for text that type on a path can't hold: text of several
    /// lines or in a frame, text its matrix slants, mirrors or flattens, a place that is not a
    /// number or lies past the ends of an open path, and a path without a length, past the
    /// document's range or past what [`MAX_TEXT_PATHS`] still allows.
    fn along(&mut self, t: &cd::Text, to_doc: Affine) -> Option<Along> {
        let on = t.on_path.as_ref()?;
        let one_line = matches!(t.paragraphs.as_slice(), [p] if p.runs.iter().all(|r| !r.text.contains(['\n', LINE_BREAK])));
        if t.frame.is_some() || !one_line || !(on.offset.is_finite() && on.distance.abs() <= crate::MAX_COORD) {
            return None;
        }
        let scale = upright_scale(&t.matrix)?;
        let cost = self.text_path_cost(&on.geometry);
        self.text_paths_left = self.text_paths_left.checked_sub(cost)?;
        let (path, _) = shapes::outline_of(&on.geometry, to_doc * affine(&on.matrix))?;
        if path.is_empty() || !shapes::in_range(&path) {
            return None;
        }
        let (at, exact) = place_along(&path, on.offset, on.distance)?;
        let (start, justify) = match (on.centered, path.is_closed()) {
            // The span is one turn from its start, so its middle is half a turn on.
            (true, true) => ((at - 0.5).rem_euclid(1.0), Justify::Center),
            (true, false) => return None,
            (false, _) => (at, Justify::Left),
        };
        Some(Along { path, start, exact, justify, distance: on.distance, scale })
    }

    /// Cache the path cost, including closing segments. Rectangles and ellipses count as one subpath
    /// with up to eight segments.
    fn text_path_cost(&mut self, geometry: &Arc<cd::Geometry>) -> usize {
        // The drawing is borrowed throughout import, so its geometry pointers stay valid.
        *self.text_path_costs.entry(Arc::as_ptr(geometry)).or_insert_with(|| match geometry.as_ref() {
            cd::Geometry::Path(p) => p.subpaths.iter().fold(0usize, |n, sp| n.saturating_add(1 + sp.segments.len() + usize::from(sp.closed))),
            cd::Geometry::Rect { .. } | cd::Geometry::Ellipse { .. } => 9,
        })
    }

    /// The leading of a run of `style` in a paragraph whose lines lie `spacing` of the font's line
    /// height apart; `None`, automatic leading, without a spacing above 0.
    fn leading(&mut self, style: &CharStyle, spacing: Option<f64>) -> Option<f64> {
        let spacing = spacing.filter(|s| s.is_finite() && *s > 0.0)?;
        let key = (style.font_family.clone(), style.font_style.clone());
        let height = *self.line_heights.entry(key).or_insert_with(|| line_height(style));
        Some(style.size * height * spacing)
    }

    /// The character style of run `r` in text placed by `matrix`, whose mean scale is `scale`. A
    /// run that names no font takes the default type's font, and one that gives no size takes
    /// 12 pt, VectorCraft's own default size; a size of 0 or less, not finite or past
    /// `vectorcraft_doc::MAX_COORD` takes 12 pt too. The style, whether its size was repaired and
    /// whether its outline was approximated are returned for text that is kept.
    fn char_style(&mut self, r: &cd::Run, matrix: &cd::Matrix, scale: f64) -> (CharStyle, bool, bool) {
        let default = CharStyle::default();
        let size = r.size.filter(|s| s.is_finite() && *s > 0.0 && *s <= vectorcraft_doc::MAX_COORD);
        let repaired = r.size.is_some() && size.is_none();
        let mut strokes_approximated = false;
        let mut style = CharStyle {
            font_family: r.font.as_deref().filter(|f| !f.trim().is_empty()).map_or_else(|| default.font_family.clone(), str::to_string),
            font_style: style_name(r.weight, r.italic),
            size: size.unwrap_or(default.size),
            fill: r.fill.as_ref().map_or(Paint::None, |c| self.paint(c)),
            ..default
        };
        if let Some(o) = &r.outline {
            // The type's stroke is drawn in its own space, so a stretch or skew there makes an
            // outline of one width on the page thicker on some sides than on others.
            if !o.scale_with && !conformal(matrix) {
                strokes_approximated = true;
            }
            let l = self.stroke(o, matrix);
            style.stroke = l.paint;
            // `stroke` keeps the width on the page within its limit; the type's own space only
            // rescales it.
            style.stroke_width = l.width / scale;
            // An outline behind a fill shows only its outer half, as a stroke of half the width
            // outside the glyphs does.
            if o.behind_fill && style.fill != Paint::None {
                style.stroke_width /= 2.0;
                style.stroke_align = StrokeAlign::Outside;
            }
            style.stroke_cap = l.cap;
            style.stroke_join = l.join;
            style.stroke_dash = l.dash.map(|mut d| {
                for v in &mut d.pattern {
                    *v /= scale;
                }
                d
            });
            style.keep_stroke_in_range();
        }
        (style, repaired, strokes_approximated)
    }
}

/// The mean scale of `m`: the square root of its area factor, 1 when it has none.
fn cd_scale(m: &cd::Matrix) -> f64 {
    let [a, b, c, d, _, _] = m.0;
    let s = (a * d - b * c).abs().sqrt();
    if s.is_finite() && s > 1e-12 { s } else { 1.0 }
}

/// How much `m` scales text along its lines and across them: `None` when it slants, mirrors or
/// flattens the text or holds a value that is not a number.
fn upright_scale(m: &cd::Matrix) -> Option<(f64, f64)> {
    let [a, b, c, d, _, _] = m.0;
    let (across, det) = (c.hypot(d), a * d - b * c);
    let along = a.hypot(b);
    let upright = m.0.iter().all(|v| v.is_finite()) && det > 1e-12 && (a * c + b * d).abs() <= 1e-3 * along * across;
    (upright && across.is_finite() && along.is_finite()).then_some((along, across))
}

/// The line height of the font of `style` as a fraction of its size: its ascent and descent, without
/// its line gap. A line spacing is a multiple of it. Waits for the installed fonts.
pub fn line_height(style: &CharStyle) -> f64 {
    FontWait::current()
        .waiting()
        .run(|| FontDb::global().style_face(style))
        .map(|f| {
            let (ascent, descent) = f.vertical_metrics();
            (ascent + descent) / f.units_per_em()
        })
        .filter(|h| h.is_finite() && *h > 0.0)
        .unwrap_or(DEFAULT_LINE_HEIGHT)
}

/// The angle from `a` to `b`, positive clockwise where y points down.
fn turn(a: Vec2, b: Vec2) -> f64 {
    a.cross(b).atan2(a.dot(b))
}

/// The directions `c` starts and ends in, of any length; `None` for a curve of one point.
fn directions(c: &CubicBez) -> Option<(Vec2, Vec2)> {
    let some = |v: &Vec2| v.hypot2() > 1e-18;
    let from = [c.p1 - c.p0, c.p2 - c.p0, c.p3 - c.p0].into_iter().find(some)?;
    let to = [c.p3 - c.p2, c.p3 - c.p1, c.p3 - c.p0].into_iter().find(some)?;
    Some((from, to))
}

/// The place on `path`, as a fraction of its length, beside the point that lies `offset` along the
/// line `distance` to the left of the path. That line is longer than the path where the path turns
/// away from it, and shorter where the path turns towards it. A closed path is measured round and
/// round. `None` for a path without a length, for a line the path turns into a point, and for an
/// offset outside the line of an open path or at its end, where no text would show.
/// The place is approximate if a bend cuts the line short by more than the tolerance in
/// [`CUT_SHORT`] or the offset falls on an outside corner whose line is longer than that tolerance.
/// The end of the preceding piece belongs to that piece.
fn place_along(path: &PathData, offset: f64, distance: f64) -> Option<(f64, bool)> {
    let (mut length, mut line, mut exact) = (0.0, 0.0, true);
    let measured: ControlFlow<()> = each_piece(path, distance, &mut |ds, dl| {
        length += ds;
        line += dl.max(0.0);
        exact &= dl > -CUT_SHORT;
        ControlFlow::Continue(())
    });
    if measured.is_break() || !(length > 1e-9 && line > 1e-9 && line.is_finite()) {
        return None;
    }
    let offset = if path.is_closed() {
        offset.rem_euclid(line)
    } else {
        let room = PLACE_ROUNDING * line;
        (-room..line).contains(&offset).then_some(offset.max(0.0))?
    };
    let (mut s, mut l) = (0.0, 0.0);
    let found = each_piece(path, distance, &mut |ds, dl| {
        if dl > 0.0 && l + dl >= offset {
            exact &= ds > 0.0 || dl <= CUT_SHORT;
            return ControlFlow::Break(((s + ds * (offset - l) / dl) / length).clamp(0.0, 1.0));
        }
        s += ds;
        l += dl.max(0.0);
        ControlFlow::Continue(())
    });
    // Only rounding leaves the last piece short of the offset.
    Some((found.break_value().unwrap_or(1.0), exact))
}

/// Gives `visit` the pieces of `path` in order, each with its length and the length of the line
/// `distance` to its left, below 0 where the path turns towards the line in less than the line's
/// distance. A corner between two segments of a subpath is a piece without a length of its own, and
/// there is none between two subpaths.
fn each_piece<B>(path: &PathData, distance: f64, visit: &mut impl FnMut(f64, f64) -> ControlFlow<B>) -> ControlFlow<B> {
    let beside = |length: f64, turn: f64| length + distance * turn;
    for part in &path.subpaths {
        let (mut first, mut last): (Option<Vec2>, Option<Vec2>) = (None, None);
        for i in 0..part.segment_count() {
            let curve = part.segment(i);
            // The line at no distance is the path itself.
            let count = if distance == 0.0 || part.segment_is_line(i) { 1 } else { CURVE_PIECES };
            for j in 0..count {
                let piece = curve.subsegment(f64::from(j) / f64::from(count)..f64::from(j + 1) / f64::from(count));
                let Some((from, to)) = directions(&piece) else { continue };
                if let Some(before) = last {
                    visit(0.0, beside(0.0, turn(before, from)))?;
                }
                let length = measured_arclen(&PathSeg::Cubic(piece), 1e-4);
                visit(length, beside(length, turn(from, to)))?;
                first.get_or_insert(from);
                last = Some(to);
            }
        }
        if let (true, Some(last), Some(first)) = (part.closed, last, first) {
            visit(0.0, beside(0.0, turn(last, first)))?;
        }
    }
    ControlFlow::Continue(())
}

/// Whether point type of `runs` in `paragraphs` paragraphs, placed by `xf`, stays within the
/// document's range by an estimate of its extent for any alignment. The width counts every
/// character at the largest size. The first line counts twice that size. Each additional line
/// counts the larger of twice that size and the largest explicit leading.
fn in_range_as_point(runs: &[TextRun], paragraphs: usize, xf: Affine) -> bool {
    let size = runs.iter().map(|r| r.style.size).fold(0.0_f64, f64::max);
    let first_line = 2.0 * size;
    let leading = runs.iter().filter_map(|r| r.style.leading).fold(first_line, f64::max);
    let characters = runs.iter().map(|r| r.text.chars().count()).sum::<usize>();
    let lines = paragraphs + runs.iter().flat_map(|r| r.text.chars()).filter(|c| *c == LINE_BREAK).count();
    let width = size * characters as f64;
    let height = if lines <= 1 || leading == first_line { first_line * lines as f64 } else { first_line + leading * (lines - 1) as f64 };
    let corners = [Point::new(-width, -height), Point::new(width, -height), Point::new(-width, height), Point::new(width, height)];
    corners.iter().all(|c| in_range(xf * *c))
}

/// Whether `m` keeps circles round: a uniform scale with a rotation, mirrored or not.
fn conformal(m: &cd::Matrix) -> bool {
    let [a, b, c, d, _, _] = m.0;
    let tol = 1e-9 * (a.abs() + b.abs() + c.abs() + d.abs()).max(1e-12);
    ((a - d).abs() <= tol && (b + c).abs() <= tol) || ((a + d).abs() <= tol && (b - c).abs() <= tol)
}

/// Whether `p` is finite and within `MAX_COORD` of the origin.
fn in_range(p: Point) -> bool {
    p.x.is_finite() && p.y.is_finite() && p.x.abs() <= crate::MAX_COORD && p.y.abs() <= crate::MAX_COORD
}

/// The paragraph alignment of `a`: lines spread to both edges keep the last line at the left.
fn justify(a: cd::Align) -> Justify {
    match a {
        cd::Align::None | cd::Align::Left => Justify::Left,
        cd::Align::Center => Justify::Center,
        cd::Align::Right => Justify::Right,
        cd::Align::Justify => Justify::JustifyLeft,
        cd::Align::ForceJustify => Justify::JustifyAll,
    }
}

/// The font style name for weight `weight` (rounded to the nearest hundred) and slant `italic`.
fn style_name(weight: u16, italic: bool) -> String {
    const NAMES: [&str; 9] = ["Thin", "ExtraLight", "Light", "Regular", "Medium", "SemiBold", "Bold", "ExtraBold", "Black"];
    let name = NAMES.get((usize::from(weight.clamp(100, 900)) + 50) / 100 - 1).copied().unwrap_or("Regular");
    match (name, italic) {
        ("Regular", true) => "Italic".into(),
        (n, true) => format!("{n} Italic"),
        (n, false) => n.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_color::Color;
    use vectorcraft_doc::appearance::{LineCap, LineJoin};

    fn run(text: &str) -> cd::Run {
        cd::Run {
            text: text.into(),
            font: Some("Serif A".into()),
            size: Some(18.0),
            weight: 400,
            italic: false,
            fill: Some(cd::Color::Cmyk([0.0, 0.0, 0.0, 1.0])),
            outline: None,
        }
    }

    fn text(frame: Option<(f64, f64)>, matrix: cd::Matrix, paragraphs: Vec<cd::Paragraph>) -> cd::Text {
        cd::Text { frame, matrix, on_path: None, paragraphs, opacity: 1.0, blend: cd::Blend::Normal, flags: cd::Flags::default() }
    }

    fn para(align: cd::Align, runs: Vec<cd::Run>) -> cd::Paragraph {
        cd::Paragraph { align, line_spacing: None, runs }
    }

    fn pt(x: f64, y: f64) -> cd::Pt {
        cd::Pt { x, y }
    }

    /// A path of one part from `start` through `segments`.
    fn part(start: cd::Pt, segments: Vec<cd::Segment>, closed: bool) -> cd::Geometry {
        cd::Geometry::Path(cd::Path { subpaths: vec![cd::SubPath { start, segments, closed }] })
    }

    /// A line of 100 points to the right from the origin.
    fn level() -> cd::Geometry {
        part(pt(0.0, 0.0), vec![cd::Segment::Line(pt(100.0, 0.0))], false)
    }

    /// A circle of radius 100 around the origin, counterclockwise from its rightmost point.
    fn circle() -> cd::Geometry {
        let k = 100.0 * 4.0 * (2.0_f64.sqrt() - 1.0) / 3.0;
        let quarters = [
            (pt(100.0, k), pt(k, 100.0), pt(0.0, 100.0)),
            (pt(-k, 100.0), pt(-100.0, k), pt(-100.0, 0.0)),
            (pt(-100.0, -k), pt(-k, -100.0), pt(0.0, -100.0)),
            (pt(k, -100.0), pt(100.0, -k), pt(100.0, 0.0)),
        ];
        part(pt(100.0, 0.0), quarters.map(|(a, b, e)| cd::Segment::Cubic(a, b, e)).to_vec(), true)
    }

    /// `t` set along `geometry`, `offset` points along it and `distance` points to its left.
    fn on(t: cd::Text, geometry: cd::Geometry, offset: f64, distance: f64, centered: bool) -> cd::Text {
        let path = cd::TextPath { geometry: Arc::new(geometry), matrix: cd::Matrix::IDENTITY, offset, distance, centered };
        cd::Text { on_path: Some(path), ..t }
    }

    fn type_of(n: &Node) -> &TextObject {
        let NodeKind::Text(t) = &n.kind else { panic!("not type: {:?}", n.kind) };
        t
    }

    /// The page maps the drawing's space (y up) to the document's (y down), as `place_pages` does.
    const PAGE: Affine = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]);

    /// Artistic text opens as point type at its baseline origin, reading down the page, with a
    /// paragraph for each paragraph and its alignment, a line break inside a paragraph kept as one,
    /// and each run's font, size, weight, slant and fill.
    #[test]
    fn artistic_text_opens_as_point_type_with_its_runs() {
        let bold = cd::Run { weight: 700, italic: true, fill: Some(cd::Color::Rgb([1.0, 0.0, 0.0])), ..run("B") };
        let t = text(
            None,
            cd::Matrix([1.0, 0.0, 0.0, 1.0, 10.0, -20.0]),
            vec![para(cd::Align::Center, vec![run("Hi "), run("\n"), bold]), para(cd::Align::Right, vec![run("x")])],
        );
        let mut b = Builder::new();
        let n = b.text(&t, PAGE).unwrap();
        let obj = type_of(&n);
        assert_eq!(obj.kind, TextKind::Point);
        assert_eq!(obj.plain_text(), "Hi \u{2028}B\nx");
        // The first line's baseline starts at (10, 20) on the page, and the lines below it go down.
        let start = obj.xf * Point::ZERO;
        assert!((start.x - 10.0).abs() < 1e-9 && (start.y - 20.0).abs() < 1e-9, "{start:?}");
        assert!((obj.xf * Point::new(0.0, 1.0)).y > start.y);
        let justified: Vec<Justify> = obj.paragraph_styles().iter().map(|p| p.justify).collect();
        assert_eq!(justified, [Justify::Center, Justify::Right]);
        let styles: Vec<(&str, &str, f64)> =
            obj.runs.iter().map(|r| (r.style.font_family.as_str(), r.style.font_style.as_str(), r.style.size)).collect();
        assert_eq!(styles, [("Serif A", "Regular", 18.0), ("Serif A", "Bold Italic", 18.0), ("Serif A", "Regular", 18.0)]);
        assert_eq!(obj.runs[1].style.fill, Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        assert_eq!(obj.runs[0].style.stroke, Paint::None);
        assert!(b.notes.is_empty(), "{:?}", b.notes);
    }

    /// Paragraph text opens as area type in its frame, which hangs from the text's origin down the
    /// page.
    #[test]
    fn paragraph_text_opens_as_area_type_in_its_frame() {
        for (align, want_justify) in [(cd::Align::Justify, Justify::JustifyLeft), (cd::Align::ForceJustify, Justify::JustifyAll)] {
            let t = text(Some((200.0, 100.0)), cd::Matrix([1.0, 0.0, 0.0, 1.0, 10.0, -20.0]), vec![para(align, vec![run("one")])]);
            let n = Builder::new().text(&t, PAGE).unwrap();
            let obj = type_of(&n);
            let frame = obj.area_frame().and_then(|f| f.bounds()).unwrap();
            let want = Rect::new(10.0, 20.0, 210.0, 120.0);
            assert!([frame.x0 - want.x0, frame.y0 - want.y0, frame.x1 - want.x1, frame.y1 - want.y1].iter().all(|d| d.abs() < 1e-9), "{frame:?}");
            assert_eq!(obj.para.justify, want_justify);
        }
    }

    /// Text set along an open path opens as type on a copy of the path from the place the drawing
    /// gives it, with its baseline at the distance the drawing gives. The text's own matrix sizes the
    /// letters and does not place them, and an outline keeps its width.
    #[test]
    fn text_on_an_open_path_starts_at_its_place_there() {
        let outline = cd::Outline {
            width: 1.0,
            color: cd::Color::Gray(1.0),
            cap: cd::Cap::Butt,
            join: cd::Join::Miter,
            dashes: vec![],
            behind_fill: false,
            scale_with: false,
        };
        let stroked = cd::Run { outline: Some(outline), ..run("along") };
        let one = cd::Paragraph { line_spacing: Some(1.0), ..para(cd::Align::None, vec![stroked]) };
        // Twice as wide and three times as high, turned by 90 degrees and moved away.
        let t = text(None, cd::Matrix([0.0, 2.0, -3.0, 0.0, 500.0, 500.0]), vec![one]);
        let mut b = Builder::new();
        let n = b.text(&on(t, level(), 30.0, 6.0, false), PAGE).unwrap();
        let obj = type_of(&n);
        assert_eq!(obj.xf, Affine::IDENTITY);
        let TextKind::OnPath { path, start, end: None } = &obj.kind else { panic!("{:?}", obj.kind) };
        assert_eq!(path.bounds(), Some(Rect::new(0.0, 0.0, 100.0, 0.0)));
        assert!((start - 0.3).abs() < 1e-9, "{start}");
        assert_eq!((obj.path_spacing, obj.para.justify), (6.0, Justify::Left));
        let style = &obj.runs[0].style;
        assert_eq!((style.size, style.baseline_shift, style.stroke_width), (54.0, 6.0, 1.0));
        assert!((style.h_scale - 200.0 / 3.0).abs() < 1e-9, "{}", style.h_scale);
        assert!(style.leading.is_some_and(|l| (l - 54.0 * line_height(style)).abs() < 1e-9), "{:?}", style.leading);
        assert!(!b.text_straightened && !b.text_strokes_approximated && b.notes.is_empty(), "{:?}", b.notes);
    }

    /// Text on a closed path has its middle at its place, measured on the line its baseline runs
    /// along: a quarter of the way round the circle of radius 110 outside one of radius 100 is a
    /// quarter of the way round that one too, and the corners of a square count as turns.
    #[test]
    fn text_on_a_closed_path_is_centered_on_its_place_there() {
        let square = part(pt(0.0, 0.0), [(40.0, 0.0), (40.0, 40.0), (0.0, 40.0)].map(|(x, y)| cd::Segment::Line(pt(x, y))).to_vec(), true);
        let turn = std::f64::consts::FRAC_PI_2;
        for (geometry, offset, distance, middle, named) in [
            (circle(), turn * 110.0, -10.0, 0.25, false),
            (circle(), turn * 90.0, 10.0, 0.25, false),
            (circle(), turn * 100.0, 0.0, 0.25, false),
            // Three quarters back from the start.
            (circle(), -3.0 * turn * 100.0, 0.0, 0.25, false),
            // The first side, the turn at its end and half the second side.
            (square.clone(), 40.0 + 10.0 * turn + 20.0, -10.0, 0.375, false),
            (square.clone(), 40.0 + 5.0 * turn, -10.0, 0.25, true),
            // Inside the square the corners cut the line short, which the warnings name.
            (square, 20.0, 5.0, 0.125, true),
        ] {
            let t = on(text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![run("round")])]), geometry, offset, distance, true);
            let mut b = Builder::new();
            let n = b.text(&t, PAGE).unwrap();
            let obj = type_of(&n);
            let TextKind::OnPath { path, start, end: None } = &obj.kind else { panic!("{:?}", obj.kind) };
            assert!(path.is_closed());
            // The span is one turn, so its middle is half a turn past its start.
            let got = (start + 0.5).rem_euclid(1.0);
            assert!((got - middle).abs() < 1e-3, "{offset} at {distance}: {got} for {middle}");
            assert_eq!(obj.para.justify, Justify::Center);
            assert!(!b.text_straightened);
            assert_eq!(b.notes.contains(&Warning::UnsupportedObjects), named, "{offset} at {distance}: {:?}", b.notes);
        }
    }

    /// Text that type on a path can't hold where the drawing puts it opens straight and is named in
    /// the warnings; text that is not on a path is not named.
    #[test]
    fn text_that_does_not_go_on_its_path_opens_straight_with_a_warning() {
        let line = || text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![run("one")])]);
        let two = || vec![para(cd::Align::None, vec![run("one")]), para(cd::Align::None, vec![run("two")])];
        let broken = |text: &str| vec![para(cd::Align::None, vec![run(text)])];
        let point = part(pt(5.0, 5.0), vec![cd::Segment::Line(pt(5.0, 5.0))], false);
        let far = part(pt(0.0, 0.0), vec![cd::Segment::Line(pt(1e300, 0.0))], false);
        let cases = [
            ("two paragraphs", on(cd::Text { paragraphs: two(), ..line() }, level(), 0.0, 0.0, false)),
            ("a line break", on(cd::Text { paragraphs: broken("one\ntwo"), ..line() }, level(), 0.0, 0.0, false)),
            ("a line separator", on(cd::Text { paragraphs: broken("one\u{2028}two"), ..line() }, level(), 0.0, 0.0, false)),
            ("a frame", on(cd::Text { frame: Some((50.0, 50.0)), ..line() }, level(), 0.0, 0.0, false)),
            ("slanted", on(cd::Text { matrix: cd::Matrix([1.0, 0.0, 0.5, 1.0, 0.0, 0.0]), ..line() }, level(), 0.0, 0.0, false)),
            ("mirrored", on(cd::Text { matrix: cd::Matrix([-1.0, 0.0, 0.0, 1.0, 0.0, 0.0]), ..line() }, level(), 0.0, 0.0, false)),
            ("past the end", on(line(), level(), 101.0, 0.0, false)),
            ("before the start", on(line(), level(), -10.0, 0.0, false)),
            ("no place", on(line(), level(), f64::NAN, 0.0, false)),
            ("no distance", on(line(), level(), 0.0, f64::NAN, false)),
            ("an open path to center on", on(line(), level(), 10.0, 0.0, true)),
            ("a line of no length", on(line(), circle(), 10.0, 200.0, true)),
            ("no length", on(line(), point, 0.0, 0.0, false)),
            ("out of range", on(line(), far, 0.0, 0.0, false)),
        ];
        for (why, t) in cases {
            let mut b = Builder::new();
            let n = b.text(&t, PAGE).unwrap_or_else(|| panic!("{why}: left out"));
            assert!(!matches!(type_of(&n).kind, TextKind::OnPath { .. }), "{why}: {:?}", type_of(&n).kind);
            assert!(b.text_straightened, "{why}");
        }
        for (t, named) in [(on(line(), level(), 101.0, 0.0, false), true), (line(), false)] {
            let layer = cd::Layer {
                name: "L".into(),
                kind: cd::LayerKind::Drawing,
                flags: cd::Flags::default(),
                objects: vec![cd::Object::Text(Box::new(t))],
                guides: vec![],
            };
            let d = cd::Drawing {
                version: 1600,
                page_size: None,
                pages: vec![cd::Page { size: None, layers: vec![layer] }],
                master: vec![],
                guides: vec![],
                warnings: vec![],
                left_out: Default::default(),
                open_curves_filled: None,
            };
            let (_, warnings, _) =
                super::super::build(&d, (&[], &[]), super::super::Portion::default(), super::super::note, ("long", "short"), "bitmaps", None)
                    .unwrap();
            assert_eq!(warnings.iter().any(|w| w == super::super::TEXT_STRAIGHT), named, "{warnings:?}");
        }
    }

    /// Text paths use their own budget for subpaths and segments. Text past that budget opens
    /// straight. Master copies cost the same for text with or without a path.
    #[test]
    fn copies_of_text_paths_are_bounded() {
        let t = on(text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![run("one")])]), level(), 0.0, 0.0, false);
        let mut b = Builder::new();
        // The path is one subpath of one segment.
        b.text_paths_left = 3;
        let straight: Vec<bool> = (0..2).map(|_| !matches!(type_of(&b.text(&t, PAGE).unwrap()).kind, TextKind::OnPath { .. })).collect();
        assert_eq!(straight, [false, true]);
        assert!(b.text_straightened);
        let plain = cd::Text { on_path: None, ..t.clone() };
        let rounded = cd::Geometry::Rect { w: 40.0, h: 20.0, radii: [5.0; 4] };
        // Closing the triangle adds its third side.
        let sides = [(40.0, 0.0), (0.0, 40.0)].map(|(x, y)| cd::Segment::Line(pt(x, y))).to_vec();
        let triangle = part(pt(0.0, 0.0), sides, true);
        let cost = |t: &cd::Text| super::super::copy_cost(&[cd::Object::Text(Box::new(t.clone()))]);
        assert_eq!(cost(&t), cost(&plain));
        for geometry in [rounded, triangle] {
            let t = on(plain.clone(), geometry, 0.0, 0.0, false);
            let mut b = Builder::new();
            let n = b.text(&t, PAGE).unwrap();
            let TextKind::OnPath { path, .. } = &type_of(&n).kind else { panic!("straight") };
            let held = path.subpaths.iter().map(|part| 1 + part.segment_count()).sum::<usize>();
            assert!(MAX_TEXT_PATHS - b.text_paths_left >= held, "{held}");
            assert_eq!(cost(&t), cost(&plain));
        }
    }

    /// Type takes the anchors of its frame or its path and one object from what a saved document may
    /// hold, and is left out with the limits warning when either does not fit.
    #[test]
    fn text_past_what_a_saved_document_may_hold_is_left_out() {
        use super::super::room::Room;
        let line = |frame| {
            let rgb = cd::Run { fill: Some(cd::Color::Rgb([1.0, 0.0, 0.0])), ..run("two") };
            text(frame, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![run("one"), rgb])])
        };
        let cases = [("a line", line(None), 0), ("a frame", line(Some((50.0, 50.0))), 4), ("a path", on(line(None), level(), 0.0, 0.0, false), 2)];
        for (what, t, anchors) in cases {
            let mut b = Builder::new();
            b.room = Room { anchors, objects: 1 };
            assert_eq!(b.text(&t, PAGE).map(|n| matches!(type_of(&n).kind, TextKind::Point)), Some(anchors == 0), "{what}");
            assert_eq!(b.room, Room { anchors: 0, objects: 0 }, "{what}");
            assert!(b.notes.is_empty(), "{what}: {:?}", b.notes);
            let short = [Some(Room { anchors, objects: 0 }), anchors.checked_sub(1).map(|anchors| Room { anchors, objects: 1 })];
            for room in short.into_iter().flatten() {
                let mut b = Builder::new();
                b.room = room;
                assert!(b.text(&t, PAGE).is_none(), "{what}: {room:?}");
                assert_eq!((b.room, b.text_left_out, b.notes.as_slice()), (room, 1, [Warning::TooDeep].as_slice()), "{what}");
                assert_eq!((b.rgb, b.cmyk), (0, 0), "{what}");
            }
        }
    }

    /// The jump from one subpath to the next is no corner: text at a distance from a path of two
    /// lines at a right angle keeps its place on the second one.
    #[test]
    fn a_path_of_several_parts_has_no_corner_between_them() {
        let line = |start: cd::Pt, end: cd::Pt| cd::SubPath { start, segments: vec![cd::Segment::Line(end)], closed: false };
        let path = cd::Path { subpaths: vec![line(pt(0.0, 0.0), pt(100.0, 0.0)), line(pt(200.0, 0.0), pt(200.0, 100.0))] };
        let t = text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![run("one")])]);
        for distance in [-20.0, 0.0, 20.0] {
            let n = Builder::new().text(&on(t.clone(), cd::Geometry::Path(path.clone()), 150.0, distance, false), PAGE).unwrap();
            let TextKind::OnPath { start, .. } = &type_of(&n).kind else { panic!("{distance}: straight") };
            assert!((start - 0.75).abs() < 1e-9, "{distance}: {start}");
        }
    }

    /// A paragraph's line spacing becomes its runs' leading: the fraction of each run's font's
    /// ascent and descent at its size. Without one, or with one that is not above 0, the leading is
    /// automatic.
    #[test]
    fn line_spacing_becomes_the_leading_of_the_font() {
        let family = CharStyle::default().font_family;
        let r = |size: f64| cd::Run { font: Some(family.as_str().into()), size: Some(size), ..run("one") };
        let face = FontDb::global().face(&family, "Regular").unwrap();
        let (ascent, descent) = face.vertical_metrics();
        let line = (ascent + descent) / face.units_per_em();
        for (spacing, want) in
            [(Some(1.5), Some(1.5)), (Some(0.8), Some(0.8)), (None, None), (Some(0.0), None), (Some(-1.0), None), (Some(f64::NAN), None)]
        {
            let p = cd::Paragraph { line_spacing: spacing, ..para(cd::Align::Left, vec![r(10.0), r(20.0)]) };
            let n = Builder::new().text(&text(Some((200.0, 100.0)), cd::Matrix::IDENTITY, vec![p]), PAGE).unwrap();
            let got: Vec<Option<f64>> = type_of(&n).runs.iter().map(|r| r.style.leading).collect();
            let want = [10.0, 20.0].map(|size| want.map(|w: f64| w * size * line));
            assert_eq!(got.len(), 2, "{spacing:?}");
            for (got, want) in got.into_iter().zip(want) {
                assert_eq!(got.is_some(), want.is_some(), "{spacing:?}");
                assert!((got.unwrap_or_default() - want.unwrap_or_default()).abs() < 1e-9, "{spacing:?}: {got:?} for {want:?}");
            }
        }
    }

    #[test]
    fn blank_paragraph_break_keeps_its_own_leading() {
        let paragraph = |runs, spacing| cd::Paragraph { line_spacing: Some(spacing), ..para(cd::Align::Left, runs) };
        let paragraphs = vec![paragraph(vec![run("one")], 1.0), paragraph(vec![], 3.0), paragraph(vec![run("two")], 1.0)];
        let t = text(None, cd::Matrix::IDENTITY, paragraphs);
        let n = Builder::new().text(&t, PAGE).unwrap();
        let obj = type_of(&n);
        assert_eq!(obj.plain_text(), "one\n\ntwo");
        let [one, blank, two] = obj.runs.as_slice() else { panic!("expected three runs") };
        assert_eq!((one.text.as_str(), blank.text.as_str(), two.text.as_str()), ("one\n", "\n", "two"));
        let leading = blank.style.leading.unwrap();
        for run in [one, two] {
            assert!((leading - 3.0 * run.style.leading.unwrap()).abs() < 1e-9);
        }
    }

    /// Explicit leading only adds to the estimated height of point text between lines.
    #[test]
    fn point_text_range_counts_explicit_leading_only_between_lines() {
        for (content, line_spacing, kept) in [("a\nb", None, true), ("a\nb", Some(100.0), false), ("ab", Some(100.0), true)] {
            let r = cd::Run { size: Some(100.0), ..run(content) };
            let p = cd::Paragraph { line_spacing, ..para(cd::Align::Left, vec![r]) };
            let t = text(None, cd::Matrix([1.0, 0.0, 0.0, 1.0, 0.0, -crate::MAX_COORD + 1000.0]), vec![p]);
            let mut b = Builder::new();
            assert_eq!(b.text(&t, PAGE).is_some(), kept, "{content:?} at {line_spacing:?}");
            assert_eq!(b.notes.contains(&Warning::TooDeep), !kept, "{content:?} at {line_spacing:?}");
        }
    }

    /// A frame with no area, non-finite dimensions or corners past the document's range opens the
    /// text as point type and sets the repair flag without adding a damage note.
    #[test]
    fn a_damaged_frame_opens_as_point_type_with_a_warning() {
        for frame in [(0.0, 100.0), (f64::NAN, 100.0), (200.0, f64::INFINITY), (200.0, 1e300)] {
            let t = text(Some(frame), cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![run("one")])]);
            let mut b = Builder::new();
            let n = b.text(&t, PAGE).unwrap_or_else(|| panic!("{frame:?}: left out"));
            assert_eq!(type_of(&n).kind, TextKind::Point, "{frame:?}");
            assert!(b.text_repaired, "{frame:?}");
            assert!(b.notes.is_empty(), "{frame:?}: {:?}", b.notes);
        }
    }

    /// Damaged run sizes take the default size and set the repair flag, while a missing size
    /// takes the same default without setting it.
    #[test]
    fn damaged_sizes_are_repaired_but_missing_sizes_take_the_default() {
        for size in [Some(0.0), Some(-1.0), Some(f64::NAN), Some(f64::INFINITY), Some(vectorcraft_doc::MAX_COORD * 2.0), None] {
            let r = cd::Run { size, ..run("one") };
            let t = text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![r])]);
            let mut b = Builder::new();
            let n = b.text(&t, PAGE).unwrap();
            assert_eq!(type_of(&n).runs[0].style.size, CharStyle::default().size, "{size:?}");
            assert_eq!(b.text_repaired, size.is_some(), "{size:?}");
            assert!(b.notes.is_empty(), "{size:?}: {:?}", b.notes);
        }
    }

    /// Damaged frames and sizes are named in the drawing's warnings; a missing size in a normal
    /// frame takes the default without a repair warning.
    #[test]
    fn repaired_text_is_named_in_the_warnings() {
        for (frame, size, repaired) in
            [(Some((0.0, 100.0)), None, true), (Some((200.0, 100.0)), Some(0.0), true), (Some((200.0, 100.0)), None, false)]
        {
            let r = cd::Run { size, ..run("one") };
            let layer = cd::Layer {
                name: "L".into(),
                kind: cd::LayerKind::Drawing,
                flags: cd::Flags::default(),
                objects: vec![cd::Object::Text(Box::new(text(frame, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![r])])))],
                guides: vec![],
            };
            let d = cd::Drawing {
                version: 800,
                page_size: None,
                pages: vec![cd::Page { size: None, layers: vec![layer] }],
                master: vec![],
                guides: vec![],
                warnings: vec![],
                left_out: Default::default(),
                open_curves_filled: None,
            };
            let (_, warnings, _) =
                super::super::build(&d, (&[], &[]), super::super::Portion::default(), super::super::note, ("long", "short"), "bitmaps", None)
                    .unwrap();
            assert_eq!(warnings.iter().any(|w| w == super::super::TEXT_REPAIRED), repaired, "{frame:?} {size:?}: {warnings:?}");
        }
    }

    /// Missing and blank font names use the default type's font family.
    #[test]
    fn missing_or_blank_fonts_take_the_default_family() {
        for font in [None, Some(" \t".into())] {
            let r = cd::Run { font, ..run("one") };
            let t = text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![r])]);
            let n = Builder::new().text(&t, PAGE).unwrap();
            assert_eq!(type_of(&n).runs[0].style.font_family, CharStyle::default().font_family);
        }
    }

    /// Text without characters makes no type object and no warning; text whose matrix places it
    /// nowhere or past the document's range is left out with the limits warning.
    #[test]
    fn empty_or_unplaceable_text_is_left_out() {
        let mut b = Builder::new();
        let empty = text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![run("")]), para(cd::Align::None, vec![])]);
        assert!(b.text(&empty, PAGE).is_none());
        assert!(b.notes.is_empty(), "{:?}", b.notes);
        for m in [
            [0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 1.0, 1e300, 0.0],
            [f64::NAN, 0.0, 0.0, 1.0, 0.0, 0.0],
            [1e200, 0.0, 0.0, 1e200, 0.0, 0.0],
        ] {
            let mut b = Builder::new();
            let t = text(None, cd::Matrix(m), vec![para(cd::Align::None, vec![run("x")])]);
            assert!(b.text(&t, PAGE).is_none(), "{m:?}");
            assert_eq!(b.notes, [Warning::TooDeep], "{m:?}");
        }
    }

    /// Text with an origin in range and a finite determinant is left out when its estimated
    /// extent is past the document's range, without reporting repairs or approximated outlines.
    #[test]
    fn text_with_an_unplaceable_extent_is_left_out() {
        let outline = cd::Outline {
            width: 1.0,
            color: cd::Color::Rgb([1.0, 0.0, 0.0]),
            cap: cd::Cap::Butt,
            join: cd::Join::Miter,
            dashes: vec![],
            behind_fill: false,
            scale_with: false,
        };
        for size in [Some(18.0), Some(0.0)] {
            let r = cd::Run { size, outline: Some(outline.clone()), ..run("abc") };
            let t = text(None, cd::Matrix([1e100, 0.0, 0.0, 1e-100, 0.0, 0.0]), vec![para(cd::Align::None, vec![r])]);
            let mut b = Builder::new();
            assert!(b.text(&t, PAGE).is_none());
            assert_eq!(b.text_left_out, 1);
            assert_eq!(b.notes, [Warning::TooDeep]);
            assert_eq!((b.rgb, b.cmyk), (0, 0));
            assert!(!b.text_repaired);
            assert!(!b.text_strokes_approximated);
        }
    }

    /// Right-aligned point text with its origin in range is left out when its extent reaches
    /// past the negative horizontal limit.
    #[test]
    fn right_aligned_point_text_past_the_negative_limit_is_left_out() {
        let r = cd::Run { size: Some(100.0), ..run("abc") };
        let t = text(None, cd::Matrix([1.0, 0.0, 0.0, 1.0, -crate::MAX_COORD + 10.0, 0.0]), vec![para(cd::Align::Right, vec![r])]);
        assert!(in_range(PAGE * affine(&t.matrix) * Point::ZERO));
        let mut b = Builder::new();
        assert!(b.text(&t, PAGE).is_none());
        assert!(b.notes.contains(&Warning::TooDeep));
    }

    /// Point text with its origin in range is left out when automatic leading takes its estimated
    /// height past the vertical limit.
    #[test]
    fn point_text_with_automatic_leading_past_the_limit_is_left_out() {
        let r = cd::Run { size: Some(100.0), ..run("a\nb") };
        let t = text(None, cd::Matrix([1.0, 0.0, 0.0, 1.0, 0.0, -crate::MAX_COORD + 300.0]), vec![para(cd::Align::Left, vec![r])]);
        assert!(in_range(PAGE * affine(&t.matrix) * Point::ZERO));
        let mut b = Builder::new();
        assert!(b.text(&t, PAGE).is_none());
        assert!(b.notes.contains(&Warning::TooDeep));
    }

    /// Long paragraph text wraps inside a frame that is in range, so it opens as area type even
    /// when its characters on one line would reach past the document's range; the same text as
    /// artistic text is left out.
    #[test]
    fn long_text_in_a_frame_is_kept() {
        let long = cd::Run { size: Some(1000.0), ..run(&"x".repeat(5000)) };
        let framed = text(Some((200.0, 100.0)), cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![long.clone()])]);
        let mut b = Builder::new();
        let n = b.text(&framed, PAGE).unwrap_or_else(|| panic!("left out: {:?}", b.notes));
        assert!(matches!(type_of(&n).kind, TextKind::Area { .. }));
        assert!(b.notes.is_empty(), "{:?}", b.notes);
        let point = text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![long])]);
        assert!(b.text(&point, PAGE).is_none());
        assert_eq!((b.text_left_out, b.notes.as_slice()), (1, [Warning::TooDeep].as_slice()));
    }

    /// A run's outline becomes the characters' stroke at the width the drawing gives it on the
    /// page: one that does not scale with the text keeps its width through a text matrix that
    /// doubles the text, and one that scales with it doubles.
    #[test]
    fn outlines_keep_their_width_on_the_page() {
        let outline = |scale_with| cd::Outline {
            width: 1.0,
            color: cd::Color::Gray(1.0),
            cap: cd::Cap::Round,
            join: cd::Join::Bevel,
            dashes: vec![2.0, 1.0],
            behind_fill: false,
            scale_with,
        };
        for (scale_with, on_page) in [(false, 1.0), (true, 2.0)] {
            let r = cd::Run { outline: Some(outline(scale_with)), ..run("x") };
            let t = text(None, cd::Matrix([2.0, 0.0, 0.0, 2.0, 0.0, 0.0]), vec![para(cd::Align::None, vec![r])]);
            let n = Builder::new().text(&t, PAGE).unwrap();
            let obj = type_of(&n);
            let st = &obj.runs[0].style;
            // The text's own space is drawn at twice its size.
            let drawn = st.stroke_width * obj.xf.determinant().abs().sqrt();
            assert!((drawn - on_page).abs() < 1e-9, "{scale_with}: {}", st.stroke_width);
            assert_eq!((st.stroke_cap, st.stroke_join), (LineCap::Round, LineJoin::Bevel));
            assert_eq!(st.stroke.clone(), Paint::solid(Color::Gray { k: 1.0 }));
            let dash = st.stroke_dash.as_ref().map(|d| d.pattern.iter().map(|v| v * 2.0).collect::<Vec<_>>());
            assert_eq!(dash, Some(vec![2.0 * on_page, on_page]), "{scale_with}");
        }
        // Text drawn at a hundredth of its size keeps a 20 pt outline at 20 pt on the page.
        let r = cd::Run { outline: Some(cd::Outline { width: 20.0, dashes: vec![], ..outline(false) }), ..run("x") };
        let t = text(None, cd::Matrix([0.01, 0.0, 0.0, 0.01, 0.0, 0.0]), vec![para(cd::Align::None, vec![r])]);
        let n = Builder::new().text(&t, PAGE).unwrap();
        let obj = type_of(&n);
        let drawn = obj.runs[0].style.stroke_width * obj.xf.determinant().abs().sqrt();
        assert!((drawn - 20.0).abs() < 1e-9, "{drawn}");
    }

    /// An outline behind a run's fill becomes a stroke of half its width outside the glyphs, the
    /// part the fill leaves showing; without a fill it stays centred at its whole width.
    #[test]
    fn an_outline_behind_the_fill_strokes_outside_the_glyphs() {
        let outline = cd::Outline {
            width: 2.0,
            color: cd::Color::Gray(1.0),
            cap: cd::Cap::Butt,
            join: cd::Join::Miter,
            dashes: vec![],
            behind_fill: true,
            scale_with: false,
        };
        let filled = cd::Run { outline: Some(outline.clone()), ..run("x") };
        let unfilled = cd::Run { fill: None, outline: Some(outline), ..run("y") };
        let t = text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![filled, unfilled])]);
        let n = Builder::new().text(&t, PAGE).unwrap();
        let styles: Vec<(f64, StrokeAlign)> = type_of(&n).runs.iter().map(|r| (r.style.stroke_width, r.style.stroke_align)).collect();
        assert_eq!(styles, [(1.0, StrokeAlign::Outside), (2.0, StrokeAlign::Center)]);
    }

    /// An outline that keeps its width on the page, on text its matrix stretches or skews, is
    /// named in the warnings; one on text that is only scaled, rotated or mirrored, or one that
    /// scales with the text, is not.
    #[test]
    fn outlines_on_stretched_text_are_named_in_the_warnings() {
        let outline = |scale_with| cd::Outline {
            width: 1.0,
            color: cd::Color::Gray(1.0),
            cap: cd::Cap::Butt,
            join: cd::Join::Miter,
            dashes: vec![],
            behind_fill: false,
            scale_with,
        };
        let (r, s) = (0.6_f64.cos() * 2.0, 0.6_f64.sin() * 2.0);
        let cases = [
            ([2.0, 0.0, 0.0, 1.0, 0.0, 0.0], false, true),
            ([1.0, 0.0, 0.5, 1.0, 0.0, 0.0], false, true),
            ([2.0, 0.0, 0.0, 1.0, 0.0, 0.0], true, false),
            ([r, s, -s, r, 0.0, 0.0], false, false),
            ([-1.0, 0.0, 0.0, 1.0, 0.0, 0.0], false, false),
        ];
        for (m, scale_with, named) in cases {
            let stroked = cd::Run { outline: Some(outline(scale_with)), ..run("x") };
            let layer = cd::Layer {
                name: "L".into(),
                kind: cd::LayerKind::Drawing,
                flags: cd::Flags::default(),
                objects: vec![cd::Object::Text(Box::new(text(None, cd::Matrix(m), vec![para(cd::Align::None, vec![stroked])])))],
                guides: vec![],
            };
            let d = cd::Drawing {
                version: 800,
                page_size: None,
                pages: vec![cd::Page { size: None, layers: vec![layer] }],
                master: vec![],
                guides: vec![],
                warnings: vec![],
                left_out: Default::default(),
                open_curves_filled: None,
            };
            let (doc, warnings, _) =
                super::super::build(&d, (&[], &[]), super::super::Portion::default(), super::super::note, ("long", "short"), "bitmaps", None)
                    .unwrap();
            assert_eq!(doc.layers[0].children().map_or(0, |c| c.len()), 1, "{m:?}");
            assert_eq!(warnings.iter().any(|w| w == super::super::TEXT_STROKES), named, "{m:?} {scale_with}: {warnings:?}");
        }
    }

    /// Text in a clipping container opens inside the clipping group with its hidden and locked
    /// states and blend mode. Opacity is clamped to 0 through 1, with non-finite values taking 1.
    #[test]
    fn text_opens_inside_its_container_with_its_states() {
        for (opacity, want_opacity) in [(0.5_f32, 0.5), (f32::NAN, 1.0), (f32::INFINITY, 1.0), (f32::NEG_INFINITY, 1.0), (1.5, 1.0), (-0.5, 0.0)] {
            let t = cd::Text {
                opacity,
                blend: cd::Blend::Multiply,
                flags: cd::Flags { hidden: true, locked: true },
                ..text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![run("inside")])])
            };
            let container = cd::Shape::new(cd::Geometry::Rect { w: 40.0, h: 40.0, radii: [0.0; 4] }, cd::Matrix::IDENTITY, None, None);
            let clip = cd::Object::Clip { container: Box::new(container), objects: vec![cd::Object::Text(Box::new(t))] };
            let nodes = Builder::new().objects(&[clip], PAGE);
            let [group] = nodes.as_slice() else { panic!("{nodes:?}") };
            let NodeKind::Group { children, clip: true } = &group.kind else { panic!("{:?}", group.kind) };
            let [_, inside] = children.as_slice() else { panic!("{children:?}") };
            assert_eq!(type_of(inside).plain_text(), "inside");
            assert!(inside.locked);
            assert_eq!((inside.visible, inside.opacity, inside.blend), (false, want_opacity, vectorcraft_color::BlendMode::Multiply), "{opacity:?}");
        }
    }

    /// A container that loses its only text to placement limits sets `frames_emptied`, while one
    /// whose only text has no characters does not.
    #[test]
    fn a_container_losing_unplaceable_text_is_emptied_but_empty_text_is_not() {
        for (characters, matrix, emptied) in [("inside", cd::Matrix([0.0; 6]), true), ("", cd::Matrix::IDENTITY, false)] {
            let t = text(None, matrix, vec![para(cd::Align::None, vec![run(characters)])]);
            let container = cd::Shape::new(cd::Geometry::Rect { w: 40.0, h: 40.0, radii: [0.0; 4] }, cd::Matrix::IDENTITY, None, None);
            let clip = cd::Object::Clip { container: Box::new(container), objects: vec![cd::Object::Text(Box::new(t))] };
            let mut b = Builder::new();
            let nodes = b.objects(&[clip], PAGE);
            let [group] = nodes.as_slice() else { panic!("{nodes:?}") };
            assert!(matches!(&group.kind, NodeKind::Group { clip: true, .. }));
            assert_eq!(b.frames_emptied, emptied, "{characters:?}");
            assert_eq!(b.notes.contains(&Warning::TooDeep), emptied, "{characters:?}");
        }
    }

    /// Copies of master text onto the pages take from the budget by the object, its paragraphs, its
    /// runs, their text bytes, font name bytes and their outline's dashes: longer font names or
    /// added dashes leave room for fewer copies.
    #[test]
    fn master_copies_count_their_text() {
        let empty = || para(cd::Align::None, vec![]);
        let t = text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![run("abcdefghij")]), empty(), empty(), empty()]);
        let master = cd::Layer {
            name: "M".into(),
            kind: cd::LayerKind::Drawing,
            flags: cd::Flags::default(),
            objects: vec![cd::Object::Text(Box::new(t))],
            guides: vec![],
        };
        let mut d = cd::Drawing {
            version: 800,
            page_size: None,
            pages: (0..10).map(|_| cd::Page { size: None, layers: vec![] }).collect(),
            master: vec![master],
            guides: vec![],
            warnings: vec![],
            left_out: Default::default(),
            open_curves_filled: None,
        };
        for (font, dashes, want_copies) in
            [(Some("Serif A"), vec![], 2), (Some("Serif A"), vec![2.0, 1.0], 1), (Some("Serif A Extended"), vec![], 1), (None, vec![], 3)]
        {
            let cd::Object::Text(t) = &mut d.master[0].objects[0] else { panic!("not text") };
            t.paragraphs[0].runs[0].font = font.map(Into::into);
            t.paragraphs[0].runs[0].outline = Some(cd::Outline {
                width: 1.0,
                color: cd::Color::Gray(1.0),
                cap: cd::Cap::Butt,
                join: cd::Join::Miter,
                dashes,
                behind_fill: false,
                scale_with: false,
            });
            let mut b = Builder::new();
            b.copies_left = 48;
            let doc = b.document(&d);
            let copies = doc.layers.first().and_then(|l| l.children()).map_or(0, |c| c.len());
            assert_eq!(copies, want_copies, "master copy budget");
            assert!(b.notes.contains(&Warning::TooDeep));
        }
    }

    /// A library color used only by text becomes a spot swatch, and the run's fill names it. Its
    /// full-strength color comes from its use at the highest tint, also for a run before that use.
    #[test]
    fn a_spot_color_in_text_becomes_a_swatch() {
        let r = cd::Run { fill: Some(cd::Color::Spot { name: "Text ink".into(), tint: 0.5, look: Some([0.0, 0.0, 1.0]) }), ..run("x") };
        let full = cd::Run { fill: Some(cd::Color::Spot { name: "Text ink".into(), tint: 1.0, look: Some([1.0, 0.0, 0.0]) }), ..run("y") };
        let layer = cd::Layer {
            name: "L".into(),
            kind: cd::LayerKind::Drawing,
            flags: cd::Flags::default(),
            objects: vec![cd::Object::Text(Box::new(text(None, cd::Matrix::IDENTITY, vec![para(cd::Align::None, vec![r, full])])))],
            guides: vec![],
        };
        let d = cd::Drawing {
            version: 800,
            page_size: None,
            pages: vec![cd::Page { size: None, layers: vec![layer] }],
            master: vec![],
            guides: vec![],
            warnings: vec![],
            left_out: Default::default(),
            open_curves_filled: None,
        };
        let doc = Builder::new().document(&d);
        let swatch = doc.swatches.iter().find(|s| s.name == "Text ink").unwrap();
        assert!(swatch.spot && swatch.paint == Paint::solid(Color::rgb(1.0, 0.0, 0.0)), "{swatch:?}");
        let kids = doc.layers[0].children().unwrap();
        let [n] = kids.as_slice() else { panic!("{kids:?}") };
        let Paint::Solid { color, swatch, tint } = &type_of(n).runs[0].style.fill else { panic!("{:?}", type_of(n).runs[0].style.fill) };
        assert_eq!((swatch.as_deref(), *tint), (Some("Text ink"), 0.5));
        assert_eq!(*color, Color::rgb(1.0, 0.0, 0.0).tinted(0.5));
    }
}
