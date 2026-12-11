//! SVG path data (`path.create`'s `d`) read into anchors, with bounded work and output.
//!
//! Every command of SVG path data is read (`M L H V C S Q T A Z`, absolute or relative, with
//! implicit repeats, whitespace and at most one comma between numbers, an arc's flags with no
//! separator after them, and a command after `Z` that starts the next subpath where the closed one
//! did). Lines, cubics and quadratics (raised to cubics) give the anchors kurbo's
//! [`craft_geom::BezPath::from_svg`] read through [`PathData::from_bezpath`] gives them. An
//! elliptical arc (`A`) becomes one cubic per quarter turn, and more where its radius is so large
//! that a quarter turn would be more than [`ARC_TOLERANCE`] off the ellipse, but never more than
//! [`MAX_ARC_CUBICS`], where that reader split it at an absolute tolerance with no limit. A `d`
//! that would make more than [`MAX_PATH_DATA_ANCHORS`] anchors is refused.
//!
//! `S` and `T` follow SVG: `S` reflects only a previous `C` or `S`'s second control point and `T`
//! only a previous `Q` or `T`'s control point; after any other command (another kind of curve, a
//! line, an arc, `M` or `Z`) the first control point is the current point. kurbo reflected the
//! previous command's control point whatever its kind, and kept it across `Z`.
//!
//! Path data is validated, not read up to its first mistake: a byte that is neither a command,
//! a number nor a separator; a comma anywhere but alone between two numbers (before or after a
//! command letter, or doubled); a number after `Z` with no command; and a number out of range,
//! or a current point that relative steps take out of range (or control points that reflections
//! or arcs do), are refused. A number may carry a leading `+`, as SVG
//! allows.
//!
//! The anchors' kinds are [`PathData::from_bezpath`]'s (smooth where the handles line up on
//! opposite sides, in a closed subpath and in the last open one), and also smooth at a join whose
//! handles `S` or `T` made collinear by reflection and at the joins inside an arc, which are smooth
//! by construction.

use craft_geom::{Anchor, AnchorKind, PathData, Point, SubPath, Vec2, normalize_deg};

/// The most anchors one `d` may make. An anchor takes 56 bytes, so this is about 56 MB of
/// anchors, which the web build can hold beside a document, and a `d` that reaches it is already
/// several megabytes of text: far past any path drawn by hand or written by a tool for one
/// command. The file reader's own limit (`craft_geom::path::MAX_READ_ANCHORS`) is for a whole
/// document, and one command could take gigabytes under it.
pub(crate) const MAX_PATH_DATA_ANCHORS: usize = 1_000_000;
// One command's cap stays well under what a whole file may read.
const _: () = assert!(MAX_PATH_DATA_ANCHORS <= craft_geom::path::MAX_READ_ANCHORS / 4);

/// How far, in the path's units, an arc's cubics may be from the ellipse before it takes more of
/// them than one per quarter turn: kurbo's tolerance, which `path.create` read arcs at before.
const ARC_TOLERANCE: f64 = 0.1;

/// The most cubics one arc becomes. Within [`ARC_TOLERANCE`] that covers a whole turn of radius up
/// to about 3e9; past that the arc is coarser (each cubic still within 3.3e-11 of the radius),
/// and the work and anchors of one arc stay bounded however large it is.
const MAX_ARC_CUBICS: u32 = 64;

/// How near the start a closing anchor folds into it, as [`PathData::from_bezpath`] folds it.
const CLOSE_FOLD: f64 = 1e-7;

/// The largest radius an arc is a straight line at, exactly `L`: kurbo's
/// rule (`SvgArc::is_straight_line`), which `path.create` has always read arcs by. SVG itself makes
/// only a zero radius a line. The threshold is in the path's own units.
const ARC_LINE_RADIUS: f64 = 1e-5;

/// The grace, in degrees, an arc's span has over each quarter turn before it takes another cubic:
/// far above any rounding of the angles, so that the count is the span's alone, and a cubic of
/// 90.5° still stays within 0.03% of the radius.
const ARC_PIECE_GRACE: f64 = 0.5;

/// `d` read into anchors (see the module documentation); `Err` says what is wrong with it.
pub(crate) fn read(d: &str) -> Result<PathData, String> {
    read_within(d, MAX_PATH_DATA_ANCHORS)
}

/// [`read`], refusing path data of more than `max` anchors.
fn read_within(d: &str, max: usize) -> Result<PathData, String> {
    let subpaths = Reader { s: d.as_bytes(), i: 0, after_number: false, cmd: b'M', cmd_at: 0 }.subpaths(max)?;
    // Relative coordinates, reflections and arcs can reach past the largest number.
    if !subpaths.iter().flat_map(|s| s.anchors.iter()).all(|a| a.p.is_finite() && a.h_in.is_finite() && a.h_out.is_finite()) {
        return Err("a coordinate is out of range".into());
    }
    Ok(PathData::new(subpaths))
}

/// The kinds [`PathData::from_bezpath`] gives a finished subpath's anchors: from their handles,
/// keeping the smooth ones the reader made.
fn infer_kinds(sp: &mut SubPath) {
    for a in sp.anchors.iter_mut() {
        if a.kind != AnchorKind::Smooth {
            *a = Anchor::with_handles(a.p, a.h_in, a.h_out);
        }
    }
}

/// `sp` closed as [`PathData::from_bezpath`] closes a subpath: one whose anchors and handles all
/// sit on one point becomes that point; otherwise a last anchor within [`CLOSE_FOLD`] of the
/// first (of three or more, so that a loop of one curve keeps its segment) is the end of the
/// closing segment, dropped, its in handle given to the first.
fn close(sp: &mut SubPath) {
    if let Some(p) = sp.anchors.first().map(|a| a.p)
        && sp.anchors.iter().all(|a| [a.p, a.h_in, a.h_out].iter().all(|q| *q == p))
    {
        sp.anchors.truncate(1);
    } else if sp.anchors.len() > 2
        && let (Some(first), Some(last)) = (sp.anchors.first().map(|a| a.p), sp.anchors.last().map(|a| a.p))
        && first.distance(last) < CLOSE_FOLD
        && let Some(end) = sp.anchors.pop()
        && let Some(a0) = sp.anchors.first_mut()
    {
        a0.h_in = end.h_in;
    }
    sp.closed = true;
    infer_kinds(sp);
}

/// A cubic from the last anchor of `sp` (whose out handle becomes `c1`) to a new corner at `p`
/// with in handle `c2`.
fn push_cubic(sp: &mut SubPath, c1: Point, c2: Point, p: Point) {
    if let Some(a) = sp.anchors.last_mut() {
        a.h_out = c1;
    }
    sp.anchors.push(Anchor { p, h_in: c2, h_out: p, kind: AnchorKind::Corner });
}

/// `at` reflected through the current point `from`, as kurbo reflects `S` and `T`'s control points.
fn reflect(from: Point, at: Point) -> Point {
    (2.0 * from.to_vec2() - at.to_vec2()).to_point()
}

/// `(sin, cos)` of `deg`, exact at quarter turns.
fn sin_cos_deg(deg: f64) -> (f64, f64) {
    quarter_turn(deg).unwrap_or_else(|| deg.to_radians().sin_cos())
}

/// `(sin, cos)` of `deg` when it is a whole number of quarter turns.
fn quarter_turn(deg: f64) -> Option<(f64, f64)> {
    let d = normalize_deg(deg);
    if d == 0.0 {
        Some((0.0, 1.0))
    } else if d == 90.0 {
        Some((1.0, 0.0))
    } else if d == 180.0 {
        Some((0.0, -1.0))
    } else if d == -90.0 {
        Some((-1.0, 0.0))
    } else {
        None
    }
}

/// `deg` on the nearest quarter turn when it is within a hundred-thousandth of a degree of it and
/// the turn moves a point of an ellipse of largest radius `radius` by no more than [`SNAP`], so
/// that an arc's quarter turns are drawn with exact sines and cosines (and a span that is zero but
/// for rounding is zero) while a large radius keeps the angle it has. It decides no piece count.
fn snap_quarter(deg: f64, radius: f64) -> f64 {
    let quarter = (deg / 90.0).round() * 90.0;
    let off = (deg - quarter).abs();
    if off <= 1e-5 && off.to_radians() * radius <= SNAP { quarter } else { deg }
}

/// How far, in the path's units, rounding an arc's angle to a quarter turn may move its points.
const SNAP: f64 = 1e-9;

/// An arc read as cubics `[c1, c2, end]`.
struct ArcCubics {
    cubics: Vec<[Point; 3]>,
}

/// SVG's elliptical arc from `from` to `to` (radii `rx`, `ry` finite and past [`ARC_LINE_RADIUS`];
/// the ellipse's x axis turned `rotation` degrees) as cubics: one per quarter turn of its span
/// with [`ARC_PIECE_GRACE`], or as many as keep it within [`ARC_TOLERANCE`] of the ellipse when
/// that is more, up to [`MAX_ARC_CUBICS`]; each the standard approximation of its part, the first
/// starting at `from` and the last ending exactly at `to`. `Ok(None)` when the arc is its chord: a
/// small arc whose span is zero but for rounding, or whose ends are a smallest step apart. A large
/// arc whose span is zero but for rounding is the whole turn round. `Err` when the ellipse (radii
/// scaled up past the largest number) or the radii's ratio leaves the finite range.
///
/// The center comes from SVG's endpoint-to-center conversion (SVG 1.1 Appendix F.6.5), radii too
/// small to reach scaled up as F.6.6 says. It is worked in the unit circle the ellipse maps to, as
/// a unit direction and a distance, and each point is placed from the start point, so that tiny or
/// huge numbers neither overflow nor underflow on the way and a far center's rounding does not
/// throw a point off.
fn arc_cubics(from: Point, to: Point, rx: f64, ry: f64, rotation: f64, large_arc: bool, sweep: bool) -> Result<Option<ArcCubics>, String> {
    let (sin, cos) = sin_cos_deg(rotation);
    // Half the chord, each end halved first so that far-apart ends do not overflow.
    let half = (from.x * 0.5 - to.x * 0.5, from.y * 0.5 - to.y * 0.5);
    // The start point from the chord's midpoint, in the ellipse's axes.
    let (x1, y1) = (cos * half.0 + sin * half.1, -sin * half.0 + cos * half.1);
    if x1 == 0.0 && y1 == 0.0 {
        return Ok(None);
    }
    // The radii's ratio both ways round. One can pass the largest number, and the ellipse then
    // has no direction to work in. Past this guard neither is zero either.
    let (q, ratio) = (ry / rx, rx / ry);
    if !(q.is_finite() && ratio.is_finite()) {
        return Err("an arc's radii are out of range: one is more than the largest number times the other".into());
    }
    // The start point's direction in unit-circle terms, (x1/rx, y1/ry) normalized, worked over the
    // larger coordinate so that it neither overflows nor underflows away.
    let (ua, ub) = {
        let m = x1.abs().max(y1.abs());
        let (a, b) = if q >= 1.0 { (x1 / m, y1 / m / q) } else { (x1 / m * q, y1 / m) };
        let n = a.hypot(b);
        (a / n, b / n)
    };
    let (mut rx, mut ry) = (rx, ry);
    let d = (x1 / rx).hypot(y1 / ry);
    // The center's offset from the midpoint along the perpendicular of the start point's
    // direction, and the start point's distance from the center, in unit-circle terms: at the
    // midpoint, one radius away, when the radii have to grow to reach (F.6.6).
    let (s, dist) = if d >= 1.0 {
        if d.is_finite() {
            rx *= d;
            ry *= d;
        } else {
            // rx·d and ry·d without the overflow of d.
            (rx, ry) = (x1.hypot(y1 * ratio), (x1 / ratio).hypot(y1));
        }
        if !(rx.is_finite() && ry.is_finite()) {
            return Err("an arc's ellipse is out of range: its radii, scaled up to reach its end points, pass the largest number".into());
        }
        (0.0, 1.0)
    } else {
        let s = ((1.0 - d) * (1.0 + d)).sqrt();
        (if large_arc == sweep { -s } else { s }, d)
    };
    let (cu, cv) = (s * ub, -s * ua);
    let (pa, pb) = (dist * ua, dist * ub);
    let theta1 = (pb - cv).atan2(pa - cu).to_degrees();
    let largest = rx.max(ry);
    let mut delta = snap_quarter((-pb - cv).atan2(-pa - cu).to_degrees() - theta1, largest);
    if !delta.is_finite() {
        return Err("an arc's angles are out of range".into());
    }
    if sweep && delta < 0.0 {
        delta += 360.0;
    } else if !sweep && delta > 0.0 {
        delta -= 360.0;
    }
    // A span far below the radius leaves the two angles equal once rounded: the small arc is then
    // the chord and the large one the whole turn round.
    if delta == 0.0 {
        if !large_arc {
            return Ok(None);
        }
        delta = if sweep { 360.0 } else { -360.0 };
    }
    let span = (delta.abs() - ARC_PIECE_GRACE).max(0.0);
    let quarters: u32 = if span <= 90.0 {
        1
    } else if span <= 180.0 {
        2
    } else if span <= 270.0 {
        3
    } else {
        4
    };
    // A cubic of a circle's arc of `a` radians is at most r·(4/27)·sin⁶(a/4)/cos²(a/4) off it, and
    // the ellipse is the circle stretched by at most its larger radius: the largest step within
    // ARC_TOLERANCE, with a fifth to spare for the cosine (at least cos² 22.5° ≈ 0.85).
    let fine = 4.0 * (ARC_TOLERANCE * 0.8 * 27.0 / 4.0 / largest).powf(1.0 / 6.0).min(1.0).asin().to_degrees();
    let by_tolerance = (delta.abs() / fine).ceil();
    let pieces = if by_tolerance.is_finite() && by_tolerance > f64::from(quarters) {
        if by_tolerance >= f64::from(MAX_ARC_CUBICS) { MAX_ARC_CUBICS } else { by_tolerance as u32 }
    } else {
        quarters
    };
    let theta1 = snap_quarter(theta1, largest);
    let step = delta / f64::from(pieces);
    // The handle's length along the tangent, as a fraction of the radius.
    let k = 4.0 / 3.0 * (step.to_radians() / 4.0).tan();
    // `p` plus a vector of the unit circle's plane in the path's coordinates; on a radius near the
    // largest number, a vector that overflows alone though the point it reaches does not is added
    // in quarters.
    let place = |p: Point, u: f64, v: f64| {
        let along = |u: f64, v: f64| {
            let (x, y) = (u * rx, v * ry);
            Vec2::new(cos * x - sin * y, sin * x + cos * y)
        };
        let q = p + along(u, v);
        if q.is_finite() {
            return q;
        }
        let h = along(u * 0.25, v * 0.25);
        p + h + h + h + h
    };
    let (s1, c1) = sin_cos_deg(theta1);
    let exact = |deg: f64| quarter_turn(deg).is_some();
    // The point at `t` degrees, from the start point: cos t − cos θ1 and sin t − sin θ1 taken
    // directly between quarter turns (exact), else by the sum-to-product identities (no
    // cancellation when the two are close, as on a huge radius).
    let point = |t: f64, st: f64, ct: f64| {
        if exact(t) && exact(theta1) {
            return place(from, ct - c1, st - s1);
        }
        let (sm, cm) = ((t + theta1) / 2.0).to_radians().sin_cos();
        let sh = ((t - theta1) / 2.0).to_radians().sin();
        place(from, -2.0 * sm * sh, 2.0 * cm * sh)
    };
    let mut out = ArcCubics { cubics: Vec::with_capacity(pieces as usize) };
    let (mut start, mut s0, mut c0) = (from, s1, c1);
    for i in 1..=pieces {
        let t = theta1 + step * f64::from(i);
        let (st, ct) = sin_cos_deg(t);
        let end = if i == pieces { to } else { point(t, st, ct) };
        out.cubics.push([place(start, -s0 * k, c0 * k), place(end, st * k, -ct * k), end]);
        (start, s0, c0) = (end, st, ct);
    }
    Ok(Some(out))
}

struct Reader<'a> {
    s: &'a [u8],
    i: usize,
    /// Whether the last thing read was a number or a flag, which a comma may follow.
    after_number: bool,
    /// The command being read, and the byte it starts at (its letter, or its first number when it
    /// is an implicit repeat).
    cmd: u8,
    cmd_at: usize,
}

impl Reader<'_> {
    fn skip_whitespace(&mut self) {
        while self.s.get(self.i).is_some_and(u8::is_ascii_whitespace) {
            self.i += 1;
        }
    }

    /// Whitespace, and at most one comma, which SVG allows only between two numbers (a flag
    /// counts as one): never before or after a command letter, and never two.
    fn separator(&mut self) -> Result<(), String> {
        self.skip_whitespace();
        if self.s.get(self.i) == Some(&b',') {
            let at = self.i;
            self.i += 1;
            self.skip_whitespace();
            let number_next = self.s.get(self.i).is_some_and(|c| c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.'));
            if !(self.after_number && number_next) {
                return Err(format!("a comma at byte {at} is not between two numbers"));
            }
        }
        Ok(())
    }

    /// Whether `Z` is the next command.
    fn z_next(&self) -> bool {
        self.s.get(self.i..).unwrap_or_default().iter().find(|c| !c.is_ascii_whitespace()).is_some_and(|c| matches!(c, b'Z' | b'z'))
    }

    /// `p`, refused when it is past the largest number, as relative steps can take it.
    fn finite(&self, p: Point) -> Result<Point, String> {
        if p.is_finite() { Ok(p) } else { Err(format!("`{}` at byte {} reaches past the largest number", char::from(self.cmd), self.cmd_at)) }
    }

    fn number(&mut self) -> Result<f64, String> {
        self.separator()?;
        let start = self.i;
        let digits = |r: &mut Self| {
            let from = r.i;
            while r.s.get(r.i).is_some_and(u8::is_ascii_digit) {
                r.i += 1;
            }
            r.i > from
        };
        if matches!(self.s.get(self.i), Some(b'-' | b'+')) {
            self.i += 1;
        }
        let mut any = digits(self);
        if self.s.get(self.i) == Some(&b'.') {
            self.i += 1;
            any |= digits(self);
        }
        if !any {
            return Err(format!("a number was expected at byte {start}"));
        }
        if matches!(self.s.get(self.i), Some(b'e' | b'E')) {
            let mark = self.i;
            self.i += 1;
            if matches!(self.s.get(self.i), Some(b'-' | b'+')) {
                self.i += 1;
            }
            if !digits(self) {
                self.i = mark;
            }
        }
        let text = std::str::from_utf8(self.s.get(start..self.i).unwrap_or_default()).map_err(|e| e.to_string())?;
        let x: f64 = text.parse().map_err(|_| format!("`{text}` is not a number"))?;
        if !x.is_finite() {
            return Err(format!("`{text}` is out of range"));
        }
        self.after_number = true;
        Ok(x)
    }

    /// An arc's flag: `0` or `1`, which needs no separator after it (`a10 10 0 1110 10`).
    fn flag(&mut self) -> Result<bool, String> {
        self.separator()?;
        let flag = match self.s.get(self.i) {
            Some(b'0') => false,
            Some(b'1') => true,
            _ => return Err(format!("an arc's flag (0 or 1) was expected at byte {}", self.i)),
        };
        self.i += 1;
        self.after_number = true;
        Ok(flag)
    }

    fn pair(&mut self, rel: bool, from: Point) -> Result<Point, String> {
        let p = Point::new(self.number()?, self.number()?);
        self.finite(if rel { from + p.to_vec2() } else { p })
    }

    fn subpaths(&mut self, max: usize) -> Result<Vec<SubPath>, String> {
        let mut out: Vec<SubPath> = Vec::new();
        let mut cur: Option<SubPath> = None;
        // The current point, and the first point of the current (or last closed) subpath.
        let (mut at, mut start) = (Point::ZERO, Point::ZERO);
        let mut command: Option<u8> = None;
        // The control point a following `S` (after `C` or `S`) or `T` (after `Q` or `T`) reflects.
        let (mut cubic_c2, mut quad_c): (Option<Point>, Option<Point>) = (None, None);
        // Whether the open subpath began after `Z` without `M`.
        let mut opened_after_z = false;
        // Anchors in finished subpaths. Each command adds at most MAX_ARC_CUBICS + 1 (an arc's
        // cubics after the start a command after `Z` takes), so checking after each one bounds
        // the work.
        let mut done = 0usize;
        loop {
            let held = done + cur.as_ref().map_or(0, |sp| sp.anchors.len());
            // One past the cap is left for a `Z` right after, which may fold it into the start;
            // the count after it is checked again.
            if held > max && !(held == max + 1 && self.z_next()) {
                return Err(format!("the path data makes more than {max} anchors, the most one path may have"));
            }
            // Every command but those four leaves nothing to reflect.
            let (prev_c2, prev_q) = (cubic_c2.take(), quad_c.take());
            self.separator()?;
            let Some(&c) = self.s.get(self.i) else { break };
            self.cmd_at = self.i;
            let cmd = if c.is_ascii_alphabetic() {
                self.i += 1;
                self.after_number = false;
                c
            } else {
                // Implicit repeat: pairs after a moveto are linetos.
                match command {
                    Some(b'M') => b'L',
                    Some(b'm') => b'l',
                    Some(c) if !matches!(c, b'Z' | b'z') => c,
                    _ => return Err(format!("a command (M, L, H, V, C, S, Q, T, A or Z) was expected at byte {}", self.i)),
                }
            };
            command = Some(cmd);
            self.cmd = cmd;
            let rel = cmd.is_ascii_lowercase();
            match cmd.to_ascii_uppercase() {
                b'M' => {
                    // An open subpath that another follows keeps corners, as in
                    // `PathData::from_bezpath`.
                    if let Some(sp) = cur.take() {
                        done += sp.anchors.len();
                        out.push(sp);
                    }
                    at = self.pair(rel, at)?;
                    start = at;
                    opened_after_z = false;
                    cur = Some(SubPath::new(vec![Anchor::corner(at)], false));
                }
                b'Z' => {
                    let Some(mut sp) = cur.take() else {
                        // A second Z right after one closes an empty subpath at the start: nothing.
                        if out.last().is_some_and(|sp| sp.closed) {
                            continue;
                        }
                        return Err("path data starts with `M`".into());
                    };
                    close(&mut sp);
                    done += sp.anchors.len();
                    out.push(sp);
                    at = start;
                }
                upper @ (b'L' | b'H' | b'V' | b'C' | b'S' | b'Q' | b'T' | b'A') => {
                    if cur.is_none() {
                        if out.last().is_none_or(|s| !s.closed) {
                            return Err("path data starts with `M`".into());
                        }
                        // After `Z`, the next subpath starts where the closed one did.
                        cur = Some(SubPath::new(vec![Anchor::corner(start)], false));
                        opened_after_z = true;
                    }
                    let Some(sp) = cur.as_mut() else { continue };
                    let from = at;
                    match upper {
                        b'L' => at = self.pair(rel, at)?,
                        b'H' => {
                            let x = self.number()?;
                            at = self.finite(Point::new(if rel { at.x + x } else { x }, at.y))?;
                        }
                        b'V' => {
                            let y = self.number()?;
                            at = self.finite(Point::new(at.x, if rel { at.y + y } else { y }))?;
                        }
                        b'C' | b'S' => {
                            // `S`'s first control point is the previous `C` or `S`'s second reflected
                            // through the current point, or the current point after anything else.
                            let reflected = if upper == b'S' { prev_c2.filter(|c| *c != from) } else { None };
                            let c1 = if upper == b'C' { self.pair(rel, from)? } else { reflected.map_or(from, |c| reflect(from, c)) };
                            let c2 = self.pair(rel, from)?;
                            at = self.pair(rel, from)?;
                            if reflected.is_some()
                                && let Some(a) = sp.anchors.last_mut()
                            {
                                a.kind = AnchorKind::Smooth;
                            }
                            push_cubic(sp, c1, c2, at);
                            cubic_c2 = Some(c2);
                            continue;
                        }
                        b'Q' | b'T' => {
                            // A quadratic is the cubic whose handles lie two thirds of the way to its
                            // control point; `T` reflects the previous `Q` or `T`'s control point.
                            let reflected = if upper == b'T' { prev_q.filter(|c| *c != from) } else { None };
                            let q = if upper == b'Q' { self.pair(rel, from)? } else { reflected.map_or(from, |c| reflect(from, c)) };
                            at = self.pair(rel, from)?;
                            if reflected.is_some()
                                && let Some(a) = sp.anchors.last_mut()
                            {
                                a.kind = AnchorKind::Smooth;
                            }
                            push_cubic(sp, from + (q - from) * (2.0 / 3.0), at + (q - at) * (2.0 / 3.0), at);
                            quad_c = Some(q);
                            continue;
                        }
                        _ => {
                            let (rx, ry) = (self.number()?.abs(), self.number()?.abs());
                            let rotation = self.number()?;
                            let (large_arc, sweep) = (self.flag()?, self.flag()?);
                            at = self.pair(rel, from)?;
                            // SVG F.6.2: an arc to its own start point is left out, whatever its
                            // radii.
                            if from == at {
                                // Nor is the subpath it would have started after `Z`.
                                if opened_after_z && sp.anchors.len() == 1 {
                                    cur = None;
                                }
                                continue;
                            }
                            // A radius at or below ARC_LINE_RADIUS (zero included, SVG F.6.2) is
                            // exactly `L`, as kurbo reads it.
                            if rx <= ARC_LINE_RADIUS || ry <= ARC_LINE_RADIUS {
                                sp.anchors.push(Anchor::corner(at));
                                continue;
                            }
                            if let Some(arc) = arc_cubics(from, at, rx, ry, rotation, large_arc, sweep)? {
                                let joins = arc.cubics.len().saturating_sub(1);
                                for (i, [c1, c2, p]) in arc.cubics.into_iter().enumerate() {
                                    push_cubic(sp, c1, c2, p);
                                    // The joins inside one arc are smooth, as the ellipse is there.
                                    if i < joins
                                        && let Some(a) = sp.anchors.last_mut()
                                    {
                                        a.kind = AnchorKind::Smooth;
                                    }
                                }
                                continue;
                            }
                        }
                    }
                    sp.anchors.push(Anchor::corner(at));
                }
                _ => return Err(format!("`{}` is not path data: SVG's commands are M, L, H, V, C, S, Q, T, A and Z (either case)", char::from(cmd))),
            }
        }
        if let Some(mut sp) = cur {
            infer_kinds(&mut sp);
            out.push(sp);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests;
