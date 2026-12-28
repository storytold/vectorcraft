//! The layout of a text frame in the script object model: the rows and columns of area type and the
//! order text fills them in, where type on a path starts and ends and its spacing round curves, the
//! anchor of point type, and the `opticalAlignment`, `antialias` and `matrix` of every kind, as the
//! help page <https://ai-scripting.docsforadobe.dev/jsobjref/TextFrameItem/> describes them.
//!
//! VectorCraft's own rules, which the help page does not state:
//! - `rowCount`, `columnCount`, `rowGutter`, `columnGutter` and `flowLinksHorizontally` throw for a
//!   frame that is not area type, `startTValue`, `endTValue` and `spacing` for one that is not type
//!   on a path, and `anchor` for one that is not point type, read or set.
//! - A count is a whole number from 1 to 100 and a gutter is 0 to 10000 points. A frame that has a
//!   gutter past that range, from scaled type, reads it and takes it back; any other value past the
//!   range throws. Setting one gutter leaves the other as it is.
//! - `flowLinksHorizontally` is Text Flow: true fills each row's columns before the next row, and
//!   false each column's rows before the next column. It sets the frame alone, and the order of the
//!   frames of a thread stays as it is.
//! - `spacing` is Type on a Path Options › Spacing, -1000 to 1000 points. A frame that has a value
//!   past that range reads it and takes it back; any other value past the range throws.
//! - `opticalAlignment` sets every frame of the thread the frame is in; when one of them is hidden
//!   or locked it throws, unless every frame has the value already. `antialias` sets the frame alone.
//! - A T value counts the path's segments from 0, the one that closes a closed path last: its whole
//!   part is the segment and its fraction the curve's own parameter in that segment, so 1.5 is
//!   halfway through the second segment's parameter range and the number of segments is the end of
//!   the path. A value below 0 or past that number throws.
//! - `endTValue` of type with no end bracket reads the number of segments on an open path and the
//!   start's place on a closed one. Type that starts before an open path's start reads 0 for
//!   `startTValue`, and setting 0 brings it to the path's start.
//! - An `endTValue` set on a closed path is an end bracket, also where the type ends already, so it
//!   stays when `startTValue` changes. With no bracket the end moves with the start.
//! - In `pathText`, an `endTValue` of 0 or none gives the type no end bracket: it ends at the end of
//!   an open path and goes once round a closed one.
//! - `anchor` is where point type's first baseline starts, before rotation or scaling moves the
//!   letters around it; setting it moves the type. Type in perspective gives the place it is drawn
//!   at, and its `matrix` throws, since no `Matrix` holds a projection.
//! - `matrix` is read-only and maps the type's own space to script coordinates. The Y axis of that
//!   space runs the way `app.coordinateSystem`'s does, so upright type has the identity's `a` to
//!   `d` in both coordinate systems.
//! - A value the frame already has runs no command, except an `endTValue` that adds a bracket and a
//!   `startTValue` of 0 for type that starts before an open path.

use craft_geom::kurbo::ParamCurveArclen;
use craft_geom::path::measured_arclen;
use craft_geom::{Affine, Homography, ParamCurve, PathData, PathSeg, Point};
use serde_json::{Value, json};
use vectorcraft_doc::text::TypeAntiAlias;
use vectorcraft_doc::{AreaOptions, Node, TextFlow, TextKind, TextObject};
use vectorcraft_js::{Data, HostError};

use super::super::{
    Answer, Coords, Described, Host, Item, Link, STALE_ITEM, arg, boolean, float, frame, get, list_charge, matrix, named, num, number, pair, point,
    property, selection_ids, text, typed, with_doc,
};
use super::{edit_text, refuse_protected, text_of, this_frame, usize_of};
use crate::NodeKind;
use crate::cmd::threads::with_threads;

/// The most points between rows or columns.
const MAX_GUTTER: f64 = 10_000.0;
/// The most points of `spacing` either way, as `type.pathOptions` limits it.
const MAX_SPACING: f64 = 1000.0;
/// Two places on a path, as fractions of its length or as T values, are the same within this at most.
const SAME_PLACE: f64 = 1e-9;
/// Type on a closed path whose end is less than this part of the path past its start goes all the
/// way round ([`TextKind::path_span`]).
const FULL_TURN: f64 = 1e-9;
/// How closely the whole of a segment is measured, as laid-out type on a path measures it.
const LENGTH_ACCURACY: f64 = 1e-4;
/// How closely part of a segment is measured.
const PART_ACCURACY: f64 = 1e-6;

/// `antialias` values and the methods they name.
const METHODS: [(&str, TypeAntiAlias); 4] = [
    ("TextAntialias.CRISP", TypeAntiAlias::Crisp),
    ("TextAntialias.NONE", TypeAntiAlias::None),
    ("TextAntialias.SHARP", TypeAntiAlias::Sharp),
    ("TextAntialias.STRONG", TypeAntiAlias::Strong),
];

/// The frame `this` names and what `f` reads of its type.
fn read<T>(h: &Host, a: &[Data], f: impl FnOnce(&TextObject) -> Result<T, HostError>) -> Result<(Item, T), HostError> {
    let item = this_frame(h, a)?;
    let v = with_doc(h, item.doc, |_, st| f(text_of(st, item.id).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?))?;
    Ok((item, v))
}

// ---- rows and columns ----

/// The options of area type, or the error of `name` for other type.
fn area<'a>(t: &'a TextObject, name: &str) -> Result<&'a AreaOptions, HostError> {
    match t.kind {
        TextKind::Area { .. } => Ok(&t.area),
        _ => Err(HostError::Error(format!("TextFrame.{name} is for area type only"))),
    }
}

/// The gutter between the rows of area type.
fn row_gutter_of(o: &AreaOptions) -> f64 {
    o.row_gutter.unwrap_or(o.gutter)
}

/// A row or column count argument.
fn count(d: &Data, name: &str) -> Result<usize, HostError> {
    let n = number(d, name)?;
    usize_of(n)
        .filter(|n| (1..=AreaOptions::MAX_ROWS_COLUMNS).contains(n))
        .ok_or_else(|| HostError::Range(format!("{name} must be a whole number from 1 to {}", AreaOptions::MAX_ROWS_COLUMNS)))
}

/// A gutter argument, in points, or `None` for `now`, the gutter the frame has. Scaled type can have
/// a gutter past the limit, and takes its own value back.
fn gutter(d: &Data, now: f64, name: &str) -> Result<Option<f64>, HostError> {
    let n = number(d, name)?;
    if n == now {
        return Ok(None);
    }
    if (0.0..=MAX_GUTTER).contains(&n) { Ok(Some(n)) } else { Err(HostError::Range(format!("{name} must be 0 to {MAX_GUTTER}"))) }
}

/// Runs `text.areaOptions` with `params` on the area type of `item`.
fn set_area(h: &Host, item: Item, mut params: Value) -> Answer {
    if let Some(o) = params.as_object_mut() {
        o.insert("ids".into(), json!([item.id.0]));
    }
    edit_text(h, item, "text.areaOptions", &params)?;
    Ok(Data::Undefined)
}

fn row_count(h: &Host, a: &[Data]) -> Answer {
    Ok(num(float(read(h, a, |t| Ok(area(t, "rowCount")?.rows))?.1 as u64)))
}

fn set_row_count(h: &Host, a: &[Data]) -> Answer {
    let (item, now) = read(h, a, |t| Ok(area(t, "rowCount")?.rows))?;
    let to = count(arg(a, 1), "rowCount")?;
    if to == now { Ok(Data::Undefined) } else { set_area(h, item, json!({"rows": to})) }
}

fn column_count(h: &Host, a: &[Data]) -> Answer {
    Ok(num(float(read(h, a, |t| Ok(area(t, "columnCount")?.columns))?.1 as u64)))
}

fn set_column_count(h: &Host, a: &[Data]) -> Answer {
    let (item, now) = read(h, a, |t| Ok(area(t, "columnCount")?.columns))?;
    let to = count(arg(a, 1), "columnCount")?;
    if to == now { Ok(Data::Undefined) } else { set_area(h, item, json!({"columns": to})) }
}

fn row_gutter(h: &Host, a: &[Data]) -> Answer {
    Ok(num(read(h, a, |t| Ok(row_gutter_of(area(t, "rowGutter")?)))?.1))
}

fn set_row_gutter(h: &Host, a: &[Data]) -> Answer {
    let (item, now) = read(h, a, |t| Ok(row_gutter_of(area(t, "rowGutter")?)))?;
    let Some(to) = gutter(arg(a, 1), now, "rowGutter")? else { return Ok(Data::Undefined) };
    set_area(h, item, json!({"rowGutter": to}))
}

fn column_gutter(h: &Host, a: &[Data]) -> Answer {
    Ok(num(read(h, a, |t| Ok(area(t, "columnGutter")?.gutter))?.1))
}

fn set_column_gutter(h: &Host, a: &[Data]) -> Answer {
    let (item, (now, rows)) = read(h, a, |t| area(t, "columnGutter").map(|o| (o.gutter, row_gutter_of(o))))?;
    let Some(to) = gutter(arg(a, 1), now, "columnGutter")? else { return Ok(Data::Undefined) };
    // A `gutter` given alone is the rows' as well, so the rows' own is given with it.
    set_area(h, item, json!({"gutter": to, "rowGutter": rows}))
}

/// Whether text fills each row's columns before it goes on to the next row.
fn flows_by_rows(o: &AreaOptions) -> bool {
    o.flow == TextFlow::Rows
}

fn flow_horizontally(h: &Host, a: &[Data]) -> Answer {
    Ok(Data::Bool(read(h, a, |t| Ok(flows_by_rows(area(t, "flowLinksHorizontally")?)))?.1))
}

fn set_flow_horizontally(h: &Host, a: &[Data]) -> Answer {
    let (item, now) = read(h, a, |t| Ok(flows_by_rows(area(t, "flowLinksHorizontally")?)))?;
    let to = boolean(arg(a, 1), "flowLinksHorizontally")?;
    let flow = if to { TextFlow::Rows } else { TextFlow::Columns };
    if to == now { Ok(Data::Undefined) } else { set_area(h, item, json!({"flow": flow})) }
}

// ---- type on a path ----

/// The `spacing` of type on a path, or the error for other type.
fn spacing_of(t: &TextObject) -> Result<f64, HostError> {
    match t.kind {
        TextKind::OnPath { .. } => Ok(t.path_spacing),
        _ => Err(HostError::Error("TextFrame.spacing is for type on a path only".into())),
    }
}

fn spacing(h: &Host, a: &[Data]) -> Answer {
    Ok(num(read(h, a, spacing_of)?.1))
}

fn set_spacing(h: &Host, a: &[Data]) -> Answer {
    let (item, now) = read(h, a, spacing_of)?;
    let to = number(arg(a, 1), "spacing")?;
    // Type from a file can have a spacing past the limit, and takes its own value back.
    if to == now {
        return Ok(Data::Undefined);
    }
    if to.abs() > MAX_SPACING {
        return Err(HostError::Range(format!("spacing must be -{MAX_SPACING} to {MAX_SPACING}")));
    }
    edit_text(h, item, "type.pathOptions", &json!({"ids": [item.id.0], "spacing": to}))?;
    Ok(Data::Undefined)
}

/// How many segments `path` has, the ones that close its closed subpaths among them.
fn segment_count(path: &PathData) -> usize {
    path.subpaths.iter().map(|s| s.segment_count()).sum()
}

/// Throws the `RangeError` of `name` for a T value `t` that is not on a path of `count` segments.
fn check_t(t: f64, count: f64, name: &str) -> Result<(), HostError> {
    if (0.0..=count).contains(&t) {
        Ok(())
    } else {
        Err(HostError::Range(format!("{name} must be 0 to {count}, the number of segments of the path")))
    }
}

/// The segments of a type path, each with the length of the path before it and its own length.
struct Segments {
    parts: Vec<(PathSeg, f64, f64)>,
    len: f64,
    closed: bool,
}

impl Segments {
    /// The segments of `path`, the ones with no length among them, charged to the run.
    fn of(h: &Host, path: &PathData) -> Result<Self, HostError> {
        let count = segment_count(path);
        h.charge_call(list_charge(count))?;
        let mut parts = Vec::with_capacity(count);
        let mut len = 0.0;
        for s in &path.subpaths {
            for i in 0..s.segment_count() {
                let c = s.segment(i);
                let seg = if s.segment_is_line(i) { PathSeg::Line(craft_geom::Line::new(c.p0, c.p3)) } else { PathSeg::Cubic(c) };
                // Laid-out type leaves out a segment this short too.
                let l = Some(measured_arclen(&seg, LENGTH_ACCURACY)).filter(|l| *l > 1e-9).unwrap_or(0.0);
                parts.push((seg, len, l));
                len += l;
            }
        }
        Ok(Self { parts, len, closed: path.is_closed() })
    }

    fn count(&self) -> f64 {
        float(self.parts.len() as u64)
    }

    /// The index of the last segment with a length that starts at or before `at` along the path.
    fn segment_at(&self, at: f64) -> Option<usize> {
        self.parts.iter().rposition(|(_, before, l)| *l > 0.0 && *before <= at)
    }

    /// How far apart two places along the path can be and still be the same, in a segment of length
    /// `l`. It is a small part of the segment, so that no place moves over a short one of a long path.
    fn rounding(&self, l: f64) -> f64 {
        (self.len * SAME_PLACE).min((l * 1e-6).max(self.len * 1e-15))
    }

    /// Whether the fractions `a` and `b` of the path's length are the same place. The end of a closed
    /// path is its start.
    fn same_place(&self, a: f64, b: f64) -> bool {
        let apart = (a - b).abs();
        let apart = if self.closed { apart.min((1.0 - apart).abs()) } else { apart };
        if self.len <= 0.0 {
            return apart <= SAME_PLACE;
        }
        let lengths = [a, b].into_iter().filter_map(|f| self.parts.get(self.segment_at(f * self.len)?)).map(|(_, _, l)| *l);
        apart * self.len <= self.rounding(lengths.fold(f64::INFINITY, f64::min))
    }

    /// The T value of the place at `fraction` of the path's length.
    fn t_at(&self, fraction: f64) -> f64 {
        if fraction <= 0.0 {
            return 0.0;
        }
        if fraction >= 1.0 {
            return self.count();
        }
        let at = fraction * self.len;
        let Some(i) = self.segment_at(at) else { return 0.0 };
        let Some((seg, before, l)) = self.parts.get(i) else { return 0.0 };
        let along = at - before;
        let near = self.rounding(*l);
        let t = if along <= near {
            0.0
        } else if along >= l - near {
            // The end of a segment is the start of the next one that has a length, and the end of the
            // last one that has a length is the end of the path.
            let Some(next) = self.parts.iter().skip(i + 1).position(|(_, _, l)| *l > 0.0) else { return self.count() };
            float(next as u64) + 1.0
        } else {
            match seg {
                PathSeg::Line(_) => along / l,
                _ => Some(seg.inv_arclen(along, PART_ACCURACY.max(l * SAME_PLACE))).filter(|t| t.is_finite()).unwrap_or(0.0).clamp(0.0, 1.0),
            }
        };
        float(i as u64) + t
    }

    /// The T value the start of the type reads. One a rounding before a closed path's end is at its
    /// start.
    fn start_t(&self, b: &Brackets) -> f64 {
        let t = self.t_at(b.start);
        if self.closed && (t >= self.count() || self.same_place(b.start, 0.0)) { 0.0 } else { t }
    }

    /// The T value the end of the type reads. One a rounding after a closed path's start is at its
    /// end.
    fn end_t(&self, b: &Brackets) -> f64 {
        let t = self.t_at(b.shown_end);
        if self.closed && (t <= 0.0 || self.same_place(b.shown_end, 0.0)) { self.count() } else { t }
    }

    /// The fraction of the path's length at T value `t`, or the `RangeError` of `name` when `t` is
    /// not on the path.
    fn fraction_at(&self, t: f64, name: &str) -> Result<f64, HostError> {
        check_t(t, self.count(), name)?;
        let Some((seg, before, l)) = usize_of(t.floor()).and_then(|i| self.parts.get(i)) else { return Ok(1.0) };
        if self.len <= 0.0 {
            return Ok(0.0);
        }
        let part = t.fract();
        let along = match seg {
            _ if part == 0.0 => 0.0,
            PathSeg::Line(_) => part * l,
            _ => measured_arclen(&seg.subsegment(0.0..part), PART_ACCURACY.max(l * SAME_PLACE)).min(*l),
        };
        Ok(((before + along) / self.len).clamp(0.0, 1.0))
    }
}

/// Where type on a path starts and ends.
struct Brackets {
    path: PathData,
    /// The start as a fraction of the path's length: below 0 when the type starts before an open
    /// path's start, and 0 at the end of a closed one.
    start: f64,
    /// The end as a fraction of the path's length, `None` when the type has no end bracket.
    end: Option<f64>,
    /// The end as a fraction of the path's length, with or without a bracket.
    shown_end: f64,
}

fn brackets(t: &TextObject, name: &str) -> Result<Brackets, HostError> {
    let TextKind::OnPath { path, start, end } = &t.kind else {
        return Err(HostError::Error(format!("TextFrame.{name} is for type on a path only")));
    };
    let closed = path.is_closed();
    let start = match *start {
        s if !s.is_finite() => 0.0,
        // The end of a closed path is its start, and type on one does not start before it.
        s if closed && (s <= 0.0 || s >= 1.0) => 0.0,
        s => s.min(1.0),
    };
    // An end bracket at a closed path's start is at its end.
    let bracket = end.map(|e| if closed && !(e.is_finite() && e > 0.0) { 1.0 } else { e });
    let shown_end = match bracket {
        // One just after the start is a full turn, as with no bracket.
        Some(e) if closed && start > 0.0 && (e.min(1.0) - start).rem_euclid(1.0) < FULL_TURN => start,
        Some(e) if closed && start <= 0.0 && e < FULL_TURN => 1.0,
        // Below its start, an open path's end bracket reads where it is.
        Some(e) if e.is_finite() => e.clamp(0.0, 1.0),
        Some(_) => start.max(0.0),
        // Round a closed path the type runs on to its start.
        None if closed && start > 0.0 => start,
        None => 1.0,
    };
    Ok(Brackets { path: path.clone(), start, end: *end, shown_end })
}

fn start_t(h: &Host, a: &[Data]) -> Answer {
    let (_, b) = read(h, a, |t| brackets(t, "startTValue"))?;
    Ok(num(Segments::of(h, &b.path)?.start_t(&b)))
}

fn end_t(h: &Host, a: &[Data]) -> Answer {
    let (_, b) = read(h, a, |t| brackets(t, "endTValue"))?;
    Ok(num(Segments::of(h, &b.path)?.end_t(&b)))
}

/// Whether `a` and `b` are the same T value.
fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= SAME_PLACE
}

fn set_start_t(h: &Host, a: &[Data]) -> Answer {
    let (item, b) = read(h, a, |t| brackets(t, "startTValue"))?;
    let mut t = number(arg(a, 1), "startTValue")?;
    let segments = Segments::of(h, &b.path)?;
    let mut to = segments.fraction_at(t, "startTValue")?;
    if segments.closed {
        // A start read from the end bracket is exactly there, as in `set_end_t`.
        if b.end.is_some() && same(t, segments.end_t(&b)) {
            to = b.shown_end;
        }
        // The end of a closed path is its start.
        if segments.same_place(to, 0.0) {
            (to, t) = (0.0, 0.0);
        }
    }
    // Type that starts before an open path, however little, is on no place a T value gives, so it moves
    // to the path's start.
    if b.start >= 0.0 && (segments.same_place(to, b.start) || same(t, segments.start_t(&b))) {
        return Ok(Data::Undefined);
    }
    edit_text(h, item, "type.pathOptions", &json!({"ids": [item.id.0], "start": to}))?;
    Ok(Data::Undefined)
}

fn set_end_t(h: &Host, a: &[Data]) -> Answer {
    let (item, b) = read(h, a, |t| brackets(t, "endTValue"))?;
    let t = number(arg(a, 1), "endTValue")?;
    let segments = Segments::of(h, &b.path)?;
    let mut to = segments.fraction_at(t, "endTValue")?;
    let closed = segments.closed;
    // An end just after the start is a full turn, so it is given exactly at the start.
    let past = (to - b.start).rem_euclid(1.0);
    if closed && past > 0.0 && past < FULL_TURN {
        to = b.start;
    }
    let shown = segments.same_place(to, b.shown_end) || same(t, segments.end_t(&b));
    // With no bracket, the end of type on a closed path moves with its start. An end that is given
    // stays, so it is a bracket even where the end is already.
    if shown && (!closed || b.end.is_some()) {
        return Ok(Data::Undefined);
    }
    // A T value read from the type gives back the exact place it was read from: an end that is
    // less than a rounding past the start would leave the type no room.
    let to = if shown {
        b.shown_end
    } else if closed && same(t, segments.start_t(&b)) {
        b.start
    } else {
        to
    };
    // No bracket is the end of an open path.
    let end = (closed || !segments.same_place(to, 1.0)).then_some(to);
    edit_text(h, item, "type.pathOptions", &json!({"ids": [item.id.0], "end": end}))?;
    Ok(Data::Undefined)
}

/// The T values `pathText` was given for the start and the end of type on the path `path`, `None`
/// when there is nothing to set. They are checked before any command runs, so the points a script
/// read of the path stay valid after a refusal.
pub(super) fn path_values(h: &Host, path: Item, start: &Data, end: &Data) -> Result<Option<[Option<f64>; 2]>, HostError> {
    let count = with_doc(h, path.doc, |_, st| match st.doc.node(path.id).map(|n| &n.kind) {
        Some(NodeKind::Path { path, .. }) => segment_count(path),
        _ => 0,
    });
    let given = |d: &Data, name: &str| match d {
        Data::Undefined => Ok(None),
        d => {
            let t = number(d, name)?;
            check_t(t, float(count as u64), name).map(|()| Some(t))
        }
    };
    let values = [given(start, "startTValue")?, given(end, "endTValue")?.filter(|t| *t != 0.0)];
    Ok(values.iter().any(Option::is_some).then_some(values))
}

/// Sets the T values [`path_values`] read on the new type on a path `frame`.
pub(super) fn set_path_values(h: &Host, frame: &Data, [start, end]: [Option<f64>; 2]) -> Result<(), HostError> {
    if let Some(t) = start {
        set_start_t(h, &[frame.clone(), num(t)])?;
    }
    if let Some(t) = end {
        set_end_t(h, &[frame.clone(), num(t)])?;
    }
    Ok(())
}

// ---- every kind ----

fn optical(h: &Host, a: &[Data]) -> Answer {
    Ok(Data::Bool(read(h, a, |t| Ok(t.optical_margin))?.1))
}

fn set_optical(h: &Host, a: &[Data]) -> Answer {
    let item = this_frame(h, a)?;
    let on = boolean(arg(a, 1), "opticalAlignment")?;
    // The frames of the thread, when any of them does not have the value yet.
    let frames = with_doc(h, item.doc, |_, st| {
        let frames = with_threads(&st.doc, &[item.id]);
        let differs = frames.iter().any(|id| text_of(st, *id).is_some_and(|t| t.optical_margin != on));
        if differs { frames } else { Vec::new() }
    });
    if frames.is_empty() {
        return Ok(Data::Undefined);
    }
    h.charge_call(list_charge(frames.len()))?;
    for id in frames {
        refuse_protected(h, Item { doc: item.doc, id }, "TextFrame")?;
    }
    edit_text(h, item, "type.opticalMarginAlignment", &json!({"ids": [item.id.0], "on": on}))?;
    Ok(Data::Undefined)
}

fn antialias(h: &Host, a: &[Data]) -> Answer {
    let (_, now) = read(h, a, |t| Ok(t.anti_alias))?;
    Ok(METHODS.iter().find(|(_, m)| *m == now).map_or(Data::Undefined, |(name, _)| text(*name)))
}

fn set_antialias(h: &Host, a: &[Data]) -> Answer {
    let (item, now) = read(h, a, |t| Ok(t.anti_alias))?;
    let to = match arg(a, 1) {
        Data::String(s) => METHODS.iter().find(|(name, _)| name == s).map(|(_, m)| *m),
        _ => None,
    }
    .ok_or_else(|| HostError::Type("antialias must be a TextAntialias value".into()))?;
    if to != now {
        edit_text(h, item, "text.setFormat", &json!({"ids": [item.id.0], "antiAlias": to.id()}))?;
    }
    Ok(Data::Undefined)
}

/// The map type in perspective is drawn through, `None` for other type.
fn projection(h: &Host, item: Item) -> Option<Homography> {
    with_doc(h, item.doc, |_, st| st.doc.node(item.id).and_then(Node::projection))
}

/// The frame `this` names and where the document draws the anchor of its point type.
fn anchor_of(h: &Host, a: &[Data]) -> Result<(Item, Point), HostError> {
    let (item, flat) = read(h, a, |t| match t.kind {
        TextKind::Point => Ok(t.xf * Point::ZERO),
        _ => Err(HostError::Error("TextFrame.anchor is for point type only".into())),
    })?;
    Ok((item, projection(h, item).and_then(|p| p.apply(flat)).unwrap_or(flat)))
}

fn anchor(h: &Host, a: &[Data]) -> Answer {
    let (item, at) = anchor_of(h, a)?;
    with_doc(h, item.doc, |_, st| Ok(pair(frame(st)?.to_script(h.dom.coords.get(), at))))
}

fn set_anchor(h: &Host, a: &[Data]) -> Answer {
    let (item, at) = anchor_of(h, a)?;
    let to = point(arg(a, 1), "anchor")?;
    let to = with_doc(h, item.doc, |_, st| Ok::<_, HostError>(frame(st)?.to_document(h.dom.coords.get(), to)))?;
    let (dx, dy) = (to.x - at.x, to.y - at.y);
    if dx.abs() <= 1e-9 && dy.abs() <= 1e-9 {
        return Ok(Data::Undefined);
    }
    refuse_protected(h, item, "TextFrame")?;
    // Outside the group being edited alone, an object does not move.
    selection_ids(h, item.doc, arg(a, 0))?;
    edit_text(h, item, "object.move", &json!({"ids": [item.id.0], "dx": dx, "dy": dy}))?;
    Ok(Data::Undefined)
}

fn frame_matrix(h: &Host, a: &[Data]) -> Answer {
    let (item, xf) = read(h, a, |t| Ok::<Affine, _>(t.xf))?;
    if projection(h, item).is_some() {
        return Err(HostError::Error("the type is in perspective and has no matrix".into()));
    }
    let [a, b, c, d, e, f] = xf.as_coeffs();
    let [x, y] = with_doc(h, item.doc, |_, st| Ok::<_, HostError>(frame(st)?.to_script(h.dom.coords.get(), Point::new(e, f))))?;
    matrix::record(match h.dom.coords.get() {
        // Y is up on both sides of the matrix here, and down on both sides below.
        Coords::Document => [a, 0.0 - b, 0.0 - c, d, x, y],
        Coords::Artboard => [a, b, c, d, x, y],
    })
}

/// The members this module adds to `TextFrame`.
pub(super) fn frame_members(l: &Link) -> Vec<Described> {
    named(vec![
        ("rowCount", property(l, row_count, set_row_count), typed("number")),
        ("columnCount", property(l, column_count, set_column_count), typed("number")),
        ("rowGutter", property(l, row_gutter, set_row_gutter), typed("number")),
        ("columnGutter", property(l, column_gutter, set_column_gutter), typed("number")),
        ("flowLinksHorizontally", property(l, flow_horizontally, set_flow_horizontally), typed("boolean")),
        ("opticalAlignment", property(l, optical, set_optical), typed("boolean")),
        ("startTValue", property(l, start_t, set_start_t), typed("number")),
        ("endTValue", property(l, end_t, set_end_t), typed("number")),
        ("spacing", property(l, spacing, set_spacing), typed("number")),
        ("anchor", property(l, anchor, set_anchor), typed("Array")),
        ("antialias", property(l, antialias, set_antialias), typed("TextAntialias")),
        ("matrix", get(l, frame_matrix), typed("Matrix")),
    ])
}
