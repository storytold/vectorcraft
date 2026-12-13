use super::{
    AngleProfile, Appearance, Arc, Beside, Cap, Color, Document, EngineError, FillRule, Join, Node, NodeId, NodeKind, Paint, PathData, Point,
    PressureProfile, Rect, Result, Selection, Session, SubPath, Value, Vec2, bad, index, json, number_or, po,
};
use crate::DocState;
use vectorcraft_doc::{LineCap, LineJoin, StrokeLayer, WidthProfile};

// ---------- helpers ----------

/// `[[x,y]…]` or `[{x,y}…]`.
pub(super) fn points_param(p: &Value, key: &str, cmd: &str) -> Result<Vec<Point>> {
    Ok(samples_param(p, key, cmd)?.into_iter().map(|s| s.pt).collect())
}

/// One point of a stroke, with what a pen read there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Sample {
    pub(super) pt: Point,
    /// Pressure, 0..1.
    pressure: Option<f64>,
    /// Tilt `[x, y]` in degrees, each −90..90, in document axes (x positive leaning right, y
    /// positive leaning down the page).
    tilt: Option<[f64; 2]>,
    /// Barrel rotation, degrees clockwise.
    rotation: Option<f64>,
    /// The airbrush finger wheel, 0..1.
    wheel: Option<f64>,
}

/// The keys of a point's pen values, in the order a point given as an array holds them after its
/// x and y.
const PEN_KEYS: [&str; 5] = ["pressure", "tiltX", "tiltY", "rotation", "wheel"];

/// The range each of [`PEN_KEYS`] takes: pressure 0..1, each tilt −90..90 degrees, rotation
/// 0..360 degrees (360 is the same direction as 0) and the wheel 0..1.
const PEN_RANGES: [(f64, f64); PEN_KEYS.len()] = [(0.0, 1.0), (-90.0, 90.0), (-90.0, 90.0), (0.0, 360.0), (0.0, 1.0)];

/// Blob Brush and Eraser Tool Options' Size, in points.
pub(super) const SIZES: (f64, f64) = (0.1, 1000.0);

/// Blob Brush and Eraser Tool Options' Size Variation, in points.
pub(super) const SIZE_VARIATIONS: (f64, f64) = (0.0, 1000.0);

/// `v`, or an error naming `key` when it is outside `lo..=hi` (or not a number at all, NaN).
fn within(v: f64, key: &str, (lo, hi): (f64, f64), cmd: &str) -> Result<f64> {
    if (lo..=hi).contains(&v) { Ok(v) } else { Err(bad(cmd, format!("`{key}` must be from {lo} to {hi}"))) }
}

/// The number `p` gives for `key`, `default` when it leaves it out or gives null, as [`number_or`]
/// reads it, or an error naming `key` when the number is outside `range`.
pub(super) fn ranged(p: &Value, key: &str, default: f64, range: (f64, f64), cmd: &str) -> Result<f64> {
    within(number_or(p, key, default, cmd)?, key, range, cmd)
}

/// The point `[x, y, …]` or `{x, y, …}` that `v` holds, or an error when its x or y is not a finite
/// number.
pub(super) fn point_entry(v: &Value, cmd: &str) -> Result<Point> {
    let xy = match v {
        Value::Array(xy) => xy.first().and_then(Value::as_f64).zip(xy.get(1).and_then(Value::as_f64)),
        Value::Object(_) => v.get("x").and_then(Value::as_f64).zip(v.get("y").and_then(Value::as_f64)),
        _ => None,
    };
    xy.filter(|(x, y)| x.is_finite() && y.is_finite()).map(|(x, y)| Point::new(x, y)).ok_or_else(|| bad(cmd, "x and y must both be numbers"))
}

/// [`points_param`] with what a pen read at each point, as far as it is given:
/// `[[x,y,pressure,tiltX,tiltY,rotation,wheel]…]` or `[{x,y,pressure,tiltX,tiltY,rotation,wheel}…]`.
/// Pressure is 0..1; tilt in degrees, each −90..90 (one of the two without the other is 0);
/// rotation in degrees clockwise, 0..360; the wheel 0..1. A point whose x or y is not a number,
/// whose pressure, tilt, rotation or wheel is neither a number nor null or is outside its range,
/// or an array of more than seven numbers, is an error.
pub(super) fn samples_param(p: &Value, key: &str, cmd: &str) -> Result<Vec<Sample>> {
    let a = p.get(key).and_then(Value::as_array).ok_or_else(|| bad(cmd, format!("missing array `{key}`")))?;
    let pts: Vec<Sample> = a
        .iter()
        .enumerate()
        .map(|(at, v)| {
            const MAX_ITEMS: usize = 2 + PEN_KEYS.len();
            if let Value::Array(xy) = v
                && xy.len() > MAX_ITEMS
            {
                let key = format!("{key}[{at}]");
                return Err(bad(cmd, format!("`{key}` must be an array of at most {MAX_ITEMS} entries")));
            }
            let mut pen = [None; PEN_KEYS.len()];
            for (i, ((key, range), slot)) in PEN_KEYS.iter().zip(PEN_RANGES).zip(&mut pen).enumerate() {
                let given = match v {
                    Value::Array(xy) => xy.get(i + 2),
                    _ => v.get(*key),
                };
                *slot = match given {
                    None | Some(Value::Null) => None,
                    Some(n @ Value::Number(_)) => n.as_f64().map(|x| within(x, key, range, cmd)).transpose()?,
                    Some(v) => return Err(bad(cmd, format!("`{key}` must be a number, not {v}"))),
                };
            }
            let [pressure, tx, ty, rotation, wheel] = pen;
            let tilt = (tx.is_some() || ty.is_some()).then(|| [tx, ty].map(|t| t.unwrap_or(0.0)));
            Ok(Sample { pt: point_entry(v, cmd)?, pressure, tilt, rotation, wheel })
        })
        .collect::<Result<_>>()?;
    if pts.is_empty() {
        return Err(bad(cmd, "need at least one point"));
    }
    Ok(pts)
}

/// Where each sample of a freehand stroke is along its polyline, as a fraction of its length.
fn along(samples: &[Sample]) -> Vec<f64> {
    let mut at = 0.0;
    let mut prev: Option<Point> = None;
    let dist: Vec<f64> = samples
        .iter()
        .map(|s| {
            at += prev.map_or(0.0, |q| q.distance(s.pt));
            prev = Some(s.pt);
            at
        })
        .collect();
    dist.into_iter().map(|s| if at > 1e-9 { s / at } else { 0.0 }).collect()
}

/// The pen pressure along a freehand stroke (positions measured along its polyline), when any of
/// its samples has one; samples without one count as full pressure, as a pen event without one.
fn stroke_pressure(samples: &[Sample]) -> Option<PressureProfile> {
    if samples.iter().all(|s| s.pressure.is_none()) {
        return None;
    }
    PressureProfile::from_samples(along(samples).into_iter().zip(samples).map(|(t, s)| (t, s.pressure.unwrap_or(1.0))))
}

/// Where an airbrush pen's finger wheel was set along a freehand stroke, when any of its samples
/// has it; samples without it count as the middle of its travel, which draws a brush's own value.
fn stroke_wheel(samples: &[Sample]) -> Option<PressureProfile> {
    if samples.iter().all(|s| s.wheel.is_none()) {
        return None;
    }
    PressureProfile::from_samples(along(samples).into_iter().zip(samples).map(|(t, s)| (t, s.wheel.unwrap_or(PressureProfile::MID))))
}

/// A pen that leans less than this many degrees from upright leans no way in particular: its
/// bearing is the one before it.
const UPRIGHT: f64 = 1.0;

/// How far the pen leaned from upright (0 upright to 1 flat), which way (degrees
/// counter-clockwise on the page from the x axis) and how far its barrel turned (degrees
/// counter-clockwise) along a freehand stroke, each when any sample has it. A sample without the
/// tilt or the rotation that others have counts as half way over (45°) or unturned, which draws a
/// brush's own value. The bearing of a pen within 1° of upright is the bearing before it (the
/// first one the stroke has, at its start).
fn stroke_pose(samples: &[Sample]) -> (Option<PressureProfile>, Option<AngleProfile>, Option<AngleProfile>) {
    let at = along(samples);
    // The tilt's lean as a direction on the page, and the angle from upright (as Pointer Events'
    // tiltX and tiltY convert to an altitude and an azimuth).
    let lean = |t: [f64; 2]| t.map(|d| d.to_radians().tan());
    let from_upright = |t: [f64; 2]| {
        let [x, y] = lean(t);
        x.hypot(y).atan().to_degrees()
    };
    let tilt = samples.iter().any(|s| s.tilt.is_some()).then(|| {
        let tilts = at.iter().zip(samples).map(|(t, s)| (*t, s.tilt.map_or(PressureProfile::MID, |q| from_upright(q) / 90.0)));
        PressureProfile::from_samples(tilts)
    });
    let bearing = samples.iter().any(|s| s.tilt.is_some()).then(|| {
        let leans: Vec<Option<f64>> =
            samples.iter().map(|s| s.tilt.filter(|q| from_upright(*q) >= UPRIGHT).map(lean).map(|[x, y]| (-y).atan2(x).to_degrees())).collect();
        let mut last = leans.iter().flatten().next().copied().unwrap_or(0.0);
        AngleProfile::from_samples(at.iter().zip(leans).map(|(t, b)| {
            last = b.unwrap_or(last);
            (*t, last)
        }))
    });
    let rotation = samples
        .iter()
        .any(|s| s.rotation.is_some())
        .then(|| AngleProfile::from_samples(at.iter().zip(samples).map(|(t, s)| (*t, -s.rotation.unwrap_or(0.0)))));
    (tilt.flatten(), bearing.flatten(), rotation.flatten())
}

/// What a pen recorded along a stroke ([`StrokeLayer`]'s `pressure`, `tilt`, `bearing`,
/// `rotation` and `wheel`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct PenRecord {
    pressure: Option<PressureProfile>,
    tilt: Option<PressureProfile>,
    bearing: Option<AngleProfile>,
    rotation: Option<AngleProfile>,
    wheel: Option<PressureProfile>,
}

impl PenRecord {
    /// What a freehand stroke's samples recorded.
    pub(super) fn of_samples(samples: &[Sample]) -> Self {
        let (tilt, bearing, rotation) = stroke_pose(samples);
        Self { pressure: stroke_pressure(samples), tilt, bearing, rotation, wheel: stroke_wheel(samples) }
    }
    pub(super) fn of(st: &StrokeLayer) -> Self {
        Self {
            pressure: st.pressure.clone(),
            tilt: st.tilt.clone(),
            bearing: st.bearing.clone(),
            rotation: st.rotation.clone(),
            wheel: st.wheel.clone(),
        }
    }
    pub(super) fn is_empty(&self) -> bool {
        *self == Self::default()
    }
    /// The record of a path `old_len` long (this one) continued at its end by a stroke
    /// `added_len` long (`added`).
    pub(super) fn extended(&self, old_len: f64, added: &Self, added_len: f64) -> Self {
        Self {
            pressure: PressureProfile::extended(self.pressure.as_ref(), old_len, added.pressure.as_ref(), added_len),
            tilt: PressureProfile::extended(self.tilt.as_ref(), old_len, added.tilt.as_ref(), added_len),
            bearing: AngleProfile::extended(self.bearing.as_ref(), old_len, added.bearing.as_ref(), added_len),
            rotation: AngleProfile::extended(self.rotation.as_ref(), old_len, added.rotation.as_ref(), added_len),
            wheel: PressureProfile::extended(self.wheel.as_ref(), old_len, added.wheel.as_ref(), added_len),
        }
    }
    /// The record along the path reversed.
    pub(super) fn reversed(&self) -> Self {
        Self {
            pressure: self.pressure.as_ref().map(PressureProfile::reversed),
            tilt: self.tilt.as_ref().map(PressureProfile::reversed),
            bearing: self.bearing.as_ref().map(AngleProfile::reversed),
            rotation: self.rotation.as_ref().map(AngleProfile::reversed),
            wheel: self.wheel.as_ref().map(PressureProfile::reversed),
        }
    }
    /// Keep the record on stroke `st`.
    pub(super) fn write(self, st: &mut StrokeLayer) {
        st.pressure = self.pressure;
        st.tilt = self.tilt;
        st.bearing = self.bearing;
        st.rotation = self.rotation;
        st.wheel = self.wheel;
    }
}

/// Blob Brush and Eraser Tool Options' Size set to Pressure (`sizeMode: "pressure"`) or, for the
/// Blob Brush, Stylus Wheel (`sizeMode: "stylusWheel"`), with `sizeVariation` in points, 0..1000:
/// the stroke's pen pressure or airbrush finger wheel along it (0..1, the size less the variation
/// at 0 and plus it at 1) and the variation. `None` for Fixed (the default), no variation or a
/// stroke without that reading (a mouse, a pen without a wheel), which keeps the size. A
/// `sizeVariation` outside its range is an error with Fixed too.
pub(super) fn size_profile(p: &Value, samples: &[Sample], cmd: &str) -> Result<Option<(PressureProfile, f64)>> {
    const MODES: &str = "\"fixed\", \"pressure\" or \"stylusWheel\"";
    let variation = ranged(p, "sizeVariation", 0.0, SIZE_VARIATIONS, cmd)?;
    let read = match crate::cmd::given(p, "sizeMode").map(|v| v.as_str().ok_or(v)) {
        None | Some(Ok("fixed")) => return Ok(None),
        Some(Ok("pressure")) => stroke_pressure(samples),
        Some(Ok("stylusWheel")) => stroke_wheel(samples),
        Some(Ok(other)) => return Err(bad(cmd, format!("sizeMode is {MODES}, not `{other}`"))),
        Some(Err(other)) => return Err(bad(cmd, format!("sizeMode is {MODES}, not {other}"))),
    };
    Ok(read.filter(|_| variation > 0.0).map(|prof| (prof, variation)))
}

/// The area a stroke along `spine` covers with Size set to Pressure or Stylus Wheel: as wide at
/// each point as [`vectorcraft_tools::draw2::pressure_size`] gives for the reading `prof` records there, with
/// round ends and joins, its overlaps united into one outline.
pub(super) fn pressure_region(spine: &PathData, size: f64, variation: f64, prof: &PressureProfile) -> Result<PathData> {
    let widest = size + variation;
    let width = |t: f64| vectorcraft_tools::draw2::pressure_size(size, variation, prof.at(t)) / widest;
    let profile = WidthProfile { points: prof.points.iter().map(|&(t, _)| (t, width(t), width(t))).collect() };
    let round = StrokeLayer { cap: LineCap::Round, join: LineJoin::Round, ..StrokeLayer::new(Paint::None, widest) };
    let outline = PathData::from_bezpath(&vectorcraft_render::width_outline(&spine.to_bezpath(), widest, &profile, &round, 0.05));
    po::try_unite_all(&[(&outline, FillRule::NonZero)]).map_err(|e| EngineError::Other(e.to_string()))
}

/// The length of a subpath.
pub(super) fn subpath_len(sp: &SubPath) -> f64 {
    use kurbo::ParamCurveArclen;
    PathData::single(sp.clone()).to_bezpath().segments().map(|s| s.arclen(0.01)).sum()
}

/// The bound, in points, on the length of a `path.reshapeSegment` delta and on the x and y of a
/// point given to `path.convertAnchor` or `path.freehand`. The blend spine commands set the same
/// bound (`object.blend.spine.reshapeSegment`, `object.blend.spine.moveAnchor`).
pub(super) const MAX_INPUT: f64 = 1e9;

/// Whether `q` is finite and its x and y are each smaller than [`MAX_INPUT`] in size.
pub(super) fn within_input_bound(q: Point) -> bool {
    q.x.is_finite() && q.y.is_finite() && q.x.abs() < MAX_INPUT && q.y.abs() < MAX_INPUT
}

/// The whole number of 0 or more that `key` holds, read with [`u64_req`](crate::cmd::u64_req) and [`index`].
pub(super) fn usize_req(p: &Value, key: &str, cmd: &str) -> Result<usize> {
    crate::cmd::u64_req(p, key, cmd).map(index)
}

/// The whole number of 0 or more that `key` holds, or `None` when `key` is absent, as
/// [`index_opt`](crate::cmd::index_opt) reads it. Any other value, null included, is an error:
/// "`{key}` must be a whole number".
pub(in super::super) fn usize_opt(p: &Value, key: &str, cmd: &str) -> Result<Option<usize>> {
    crate::cmd::index_opt(p, key, cmd)
}

pub(super) fn path_mut(d: &mut Document, id: NodeId) -> Result<&mut PathData> {
    let n = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
    match &mut n.kind {
        NodeKind::Path { path, live, .. } => {
            *live = None;
            Ok(path)
        }
        _ => Err(EngineError::Other(format!("object {id} is not a path"))),
    }
}

/// Edit path or text anchors in document space. Text retains its frame or baseline and reflows.
/// Each area contour stays closed with at least three anchors; baselines keep at least two.
pub(in super::super) fn with_anchor_path<R>(
    d: &mut Document,
    sel: &mut vectorcraft_doc::Selection,
    id: NodeId,
    f: impl FnOnce(&mut PathData) -> Result<R>,
) -> Result<R> {
    if !matches!(d.node(id).map(|n| &n.kind), Some(NodeKind::Text(_))) {
        return f(path_mut(d, id)?);
    }
    let before_corners = d.node(id).and_then(vectorcraft_doc::LiveCorners::of).map(|lc| lc.sources().to_vec());
    let n = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
    let mut path = n.anchor_path().map(std::borrow::Cow::into_owned).ok_or_else(|| EngineError::Other(format!("object {id} is not a path")))?;
    let old_counts: Vec<_> = path.subpaths.iter().map(|sp| sp.anchors.len()).collect();
    let r = f(&mut path)?;
    let NodeKind::Text(t) = &mut n.kind else { return Err(EngineError::NoNode(id)) };
    let is_area = matches!(t.kind, vectorcraft_doc::TextKind::Area { .. });
    if is_area {
        if path.subpaths.iter().enumerate().any(|(i, sp)| {
            sp.anchors.len() < 3 && (sp.anchors.len() < old_counts.get(i).copied().unwrap_or(3) || old_counts.get(i).copied().unwrap_or(3) >= 3)
        }) {
            return Err(EngineError::Other("An area text frame needs at least three anchors per closed contour.".into()));
        }
        for sp in &mut path.subpaths {
            sp.closed = true;
        }
    }
    let within = path.bounds().is_some_and(|b| [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.abs() <= crate::MAX_COORD));
    if !within {
        let message = if is_area {
            "An area text frame must stay within the canvas."
        } else {
            "type on a path keeps at least two anchors on its path, within the canvas"
        };
        return Err(EngineError::Other(format!("{message} (object {id})")));
    }
    if !is_area && (path.subpaths.is_empty() || path.subpaths.iter().any(|sp| sp.anchors.len() < 2)) {
        return Err(EngineError::Other(format!("type on a path keeps at least two anchors on its path, within the canvas (object {id})")));
    }
    let mut mapped_sources = None;
    if !t.set_anchor_path_with_mapping(&path, &mut mapped_sources) {
        return Err(EngineError::Other(format!("the path of object {id} would not be finite")));
    }
    crate::cmd::typecmd::refresh_bounds(t);
    if is_area
        && !t
            .area_frame()
            .and_then(|p| p.bounds())
            .is_some_and(|b| [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite() && v.abs() <= crate::MAX_COORD))
    {
        return Err(EngineError::Other(format!("An area text frame must stay within the canvas. (object {id})")));
    }
    if let Some(before) = before_corners
        && let Some(lc) = vectorcraft_doc::LiveCorners::of(n)
    {
        let after = mapped_sources.unwrap_or_else(|| lc.sources().to_vec());
        super::super::path::remap_corner_anchors(sel, id, &before, &after);
    }
    Ok(r)
}

pub(super) fn path_of(d: &Document, id: NodeId) -> Result<(PathData, FillRule)> {
    match d.node(id).map(|n| &n.kind) {
        Some(NodeKind::Path { path, rule, .. }) => Ok((path.clone(), *rule)),
        Some(_) => Err(EngineError::Other(format!("object {id} is not a path"))),
        None => Err(EngineError::NoNode(id)),
    }
}

pub(super) fn dist_to_polyline(pts: &[Point], q: Point) -> f64 {
    if pts.len() == 1 {
        return pts[0].distance(q);
    }
    pts.windows(2)
        .map(|w| {
            let (a, b) = (w[0], w[1]);
            let ab = b - a;
            let l2 = ab.hypot2();
            let t = if l2 < 1e-18 { 0.0 } else { ((q - a).dot(ab) / l2).clamp(0.0, 1.0) };
            (a + ab * t).distance(q)
        })
        .fold(f64::INFINITY, f64::min)
}

pub(super) fn poly_bounds(pts: &[Point], pad: f64) -> Rect {
    let r = pts.iter().fold(Rect::from_points(pts[0], pts[0]), |r, p| r.union_pt(*p));
    r.inflate(pad, pad)
}

/// The filled area painted by a round brush of diameter `size` along `pts`.
pub(super) fn brush_region(pts: &[Point], size: f64) -> PathData {
    let mut pts = pts.to_vec();
    if pts.len() == 1 {
        pts.push(pts[0] + Vec2::new(0.01, 0.0));
    }
    po::outline_stroke(&PathData::single(SubPath::polyline(&pts, false)), size, Cap::Round, Join::Round, 4.0)
}

/// Path leaves the area tools act on: under the selected objects, or every path when nothing is
/// selected. Only editable, non-guide paths whose bounds meet `area`, and in isolation mode only
/// those in the isolated object.
pub(super) fn target_paths(st: &DocState, sel: &Selection, area: Rect) -> Vec<NodeId> {
    let doc = &st.doc;
    let mut out = vec![];
    let mut push = |n: &Node| {
        if let NodeKind::Path { guide: false, path, .. } = &n.kind
            && path.control_bounds().is_some_and(|b| b.inflate(0.5, 0.5).intersect(area).area() > 0.0 || b.width() == 0.0 || b.height() == 0.0)
            && !out.contains(&n.id)
        {
            out.push(n.id);
        }
    };
    if sel.is_empty() {
        doc.walk(&mut push);
    } else {
        for id in &sel.objects {
            if let Some(n) = doc.node(*id) {
                n.walk(&mut |c: &Node| push(c));
            }
        }
    }
    let editable = st.editable_in_isolation();
    out.retain(|id| editable(*id));
    out
}

/// Any visible non-None fill, including one below a topmost None.
pub(super) fn has_fill(n: &Node) -> bool {
    n.appearance.items.iter().any(|item| item.is_fill() && item.visible() && !item.paint().is_none())
}

/// Whether a node has a visible painted stroke with positive width.
pub(super) fn has_painted_stroke(n: &Node) -> bool {
    n.appearance.items.iter().any(
        |item| matches!(item, vectorcraft_doc::AppearanceItem::Stroke(stroke) if stroke.visible && !stroke.paint.is_none() && stroke.width > 0.0),
    )
}

/// A container stroke that paints this target's open geometry. A clipping container's own
/// paint follows its clipping outline, and a compound shape paints its combined area instead.
/// Neither makes its descendants' implicit fill-closing edges into new stroked edges.
pub(super) fn has_painted_ancestor_stroke(doc: &Document, id: NodeId) -> bool {
    doc.ancestry(id)
        .unwrap_or_default()
        .into_iter()
        .rev()
        .skip(1)
        .filter_map(|id| doc.node(id))
        .take_while(|node| !node.clips() && !node.is_compound_shape())
        .any(|node| matches!(node.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && has_painted_stroke(node))
}

/// [`target_paths`] of the selection for the tools that cut fills, with each target's geometry and
/// fill rule: the members of a compound path whose members are all closed paths give the compound
/// path itself, once, so its fill (holes included) is cut as one shape under its own fill rule.
/// With `open_fills`, an open compound with a visible fill and no painted visible stroke does too.
/// An isolated member stays a separate target with its compound’s fill rule.
pub(super) fn fill_targets(st: &DocState, area: Rect, open_fills: bool) -> Result<Vec<(NodeId, PathData, FillRule)>> {
    let doc = &st.doc;
    let area_compound = |n: &Node| {
        let filled = open_fills && has_fill(n) && !has_painted_stroke(n) && !has_painted_ancestor_stroke(doc, n.id);
        matches!(&n.kind, NodeKind::Compound { children, .. }
            if children.iter().all(|c| matches!(&c.kind, NodeKind::Path { path, .. } if path.is_closed() || filled)))
    };
    let editable = st.editable_in_isolation();
    let mut out: Vec<(NodeId, PathData, FillRule)> = vec![];
    for id in target_paths(st, &st.selection, area) {
        let compound = doc.parent_of(id).and_then(|p| doc.node(p)).filter(|p| area_compound(p) && editable(p.id));
        let target = compound.map_or(id, |c| c.id);
        if out.iter().any(|t| t.0 == target) {
            continue;
        }
        let (pd, rule) = match compound.map(|c| &c.kind) {
            Some(NodeKind::Compound { children, rule }) => {
                (PathData::new(children.iter().filter_map(|c| c.path_data()).flat_map(|p| p.subpaths.clone()).collect()), *rule)
            }
            _ => {
                let (pd, rule) = path_of(doc, id)?;
                let rule = match doc.parent_of(id).and_then(|p| doc.node(p)).map(|p| &p.kind) {
                    Some(NodeKind::Compound { rule, .. }) => *rule,
                    _ => rule,
                };
                (pd, rule)
            }
        };
        out.push((target, pd, rule));
    }
    Ok(out)
}

/// The members of a compound path with geometry `pd`: one path per subpath, with fresh ids.
fn compound_members(d: &mut Document, pd: PathData) -> Vec<Arc<Node>> {
    pd.subpaths.into_iter().map(|sp| Arc::new(Node::path(d.alloc_id(), PathData::single(sp), Appearance::default()))).collect()
}

/// Give path or compound path `id` the geometry `pd` (dropping a live shape; a compound's members
/// are rebuilt, one per subpath).
pub(in super::super) fn set_geometry(d: &mut Document, id: NodeId, pd: PathData) -> Result<()> {
    if matches!(d.node(id).map(|n| &n.kind), Some(NodeKind::Compound { .. })) {
        let members = compound_members(d, pd);
        if let Some(NodeKind::Compound { children, .. }) = d.node_mut(id).map(|n| &mut n.kind) {
            *children = members;
        }
        return Ok(());
    }
    *path_mut(d, id)? = pd;
    Ok(())
}

/// A copy of path or compound path node `id` (fresh ids, no live shape) with geometry `pd`.
pub(super) fn sibling_with(d: &mut Document, id: NodeId, pd: PathData) -> Result<Node> {
    let mut n = d.node(id).ok_or(EngineError::NoNode(id))?.clone();
    n.id = d.alloc_id();
    match &mut n.kind {
        NodeKind::Path { path, live, .. } => {
            *path = pd;
            *live = None;
        }
        NodeKind::Compound { children, .. } => *children = compound_members(d, pd),
        _ => {}
    }
    Ok(n)
}

/// Set every stroke of node `id`, and every stroke of the compound path it is a member of (whose
/// strokes its members show), to Center alignment. Every other stroke and fill setting stays as it
/// is, and an appearance whose strokes are all centered stays shared with its other copies.
pub(in super::super) fn center_strokes(d: &mut Document, id: NodeId) {
    use vectorcraft_doc::{AppearanceItem, StrokeAlign};
    let parent = d.parent_of(id).filter(|p| matches!(d.node(*p).map(|n| &n.kind), Some(NodeKind::Compound { .. })));
    for n in [Some(id), parent].into_iter().flatten() {
        let Some(n) = d.node_mut(n) else { continue };
        let off = |it: &AppearanceItem| matches!(it, AppearanceItem::Stroke(st) if st.align != StrokeAlign::Center);
        if !n.appearance.items.iter().any(off) {
            continue;
        }
        for it in &mut n.appearance.items {
            if let AppearanceItem::Stroke(st) = it {
                st.align = StrokeAlign::Center;
            }
        }
    }
}

/// Replace path or compound path `id` with `pieces` (first keeps the id, the rest go right above
/// it; none removes it). `cut` removes the path or puts the other pieces above it. Returns ids.
pub(in super::super) fn replace_with_pieces(d: &mut Document, cut: &mut Beside, id: NodeId, pieces: Vec<PathData>) -> Result<Vec<NodeId>> {
    let mut it = pieces.into_iter();
    let Some(first) = it.next() else {
        cut.put(d, id, vec![])?;
        return Ok(vec![]);
    };
    let mut ids = vec![id];
    let mut above = vec![];
    for pd in it {
        let n = sibling_with(d, id, pd)?;
        ids.push(n.id);
        above.push(n);
    }
    set_geometry(d, id, first)?;
    if !above.is_empty() {
        let n = d.node(id).cloned().ok_or(EngineError::NoNode(id))?;
        cut.put(d, id, [n].into_iter().chain(above).collect())?;
    }
    Ok(ids)
}

/// [`replace_with_pieces`] for the tools that also cut a clip group's clipping path (its first
/// child): the clipping path keeps the contours of every piece in its own slot, and an empty mask
/// stays there too, so the clipped art never becomes the mask. Other targets become the pieces.
pub(in super::super) fn replace_cut_pieces(d: &mut Document, cut: &mut Beside, id: NodeId, pieces: Vec<PathData>) -> Result<Vec<NodeId>> {
    let clipping_path = d.position(id).is_some_and(|(parent, i, _)| i == 0 && parent.and_then(|p| d.node(p)).is_some_and(|p| p.clips()));
    if !clipping_path {
        return replace_with_pieces(d, cut, id, pieces);
    }
    set_geometry(d, id, PathData::new(pieces.into_iter().flat_map(|p| p.subpaths).collect()))?;
    Ok(vec![id])
}

pub(in super::super) fn ids_json(ids: &[NodeId]) -> Value {
    json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() })
}

pub(super) fn stroke_paint(s: &Session) -> Paint {
    if s.paint.stroke.is_none() { Paint::solid(Color::BLACK) } else { s.paint.stroke.clone() }
}

pub(super) fn path_kind(path: PathData) -> NodeKind {
    NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: false, guide: false }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn area_frame_edit_allows_an_untouched_one_anchor_subpath() {
        let mut doc = Document::new(500.0, 500.0);
        let mut frame = craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 220.0, 120.0));
        frame.subpaths.push(SubPath::new(vec![craft_geom::Anchor::corner(Point::new(300.0, 300.0))], true));
        let mut text = vectorcraft_doc::TextObject::point(Point::ZERO, "Frame", Default::default());
        text.kind = vectorcraft_doc::TextKind::Area { frame };
        let id = doc.alloc_id();
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();
        let mut selection = Selection::default();

        with_anchor_path(&mut doc, &mut selection, id, |path| {
            path.subpaths[0].anchors[0].h_out.x += 1.0;
            Ok(())
        })
        .unwrap();

        let path = doc.node(id).unwrap().anchor_path().unwrap();
        assert_eq!(path.subpaths.len(), 2);
        assert_eq!(path.subpaths[1].anchors.len(), 1);
        assert!(path.subpaths[1].closed);
    }
}
