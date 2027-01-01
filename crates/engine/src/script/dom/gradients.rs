//! The gradients of the script object model, as the help pages
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Gradients/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Gradient/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/GradientStops/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/GradientStop/> and
//! <https://ai-scripting.docsforadobe.dev/jsobjref/GradientColor/> describe them.
//!
//! VectorCraft's own rules, which the help pages do not state:
//! - A `Gradient` is a gradient swatch of the document, and shares its name with the `Swatch`.
//!   Adding, renaming, changing and removing one runs `swatch.new`, `swatch.edit` and
//!   `swatch.delete`. A new gradient is linear and runs from white to black.
//! - Changing a `Gradient` changes its swatch. Art painted with it keeps the gradient it was given
//!   until a `GradientColor` of that `Gradient` is assigned to it again.
//! - `type` reads `undefined` for a conic, diamond, freeform or contour gradient, which
//!   `GradientType` does not name. Assigning a type turns any gradient into a linear or radial one
//!   with the same stops.
//! - `gradientStops` lists the stops by `rampPoint`, stops at the same point in the order they came
//!   there. A stop object keeps naming its stop when the stop or another one moves, is added or is
//!   removed through these objects, and when the spot a stop is linked to is recolored, renamed or
//!   removed; any other change to the gradient's stops, merging that spot into another swatch
//!   included, leaves it stale, also when a later command puts the stops back.
//!   `gradientStops.add()` puts a stop halfway between the last two, with the color and opacity the
//!   gradient has there. A gradient keeps at least two stops: removing one of two throws, and
//!   `gradientStops.removeAll()` keeps the first and the last. The stops of a freeform gradient,
//!   which are its points' colors evenly spaced, can be read and not changed. Stops have no names, so looking one
//!   up by name throws `Not found`.
//! - A stop's `color` takes a `SpotColor`, which links the stop to the spot at its tint, or a solid
//!   color; an `RGBColor` in a CMYK document is stored as CMYK. `midPoint` is 13 to 87, and
//!   `rampPoint` and `opacity` are 0 to 100; another value throws a `RangeError`. A midpoint past
//!   that range, which a file can hold, moves into it when the gradient's type or stops change.
//! - The `gradient` of a `GradientColor` read from an object, a swatch, a character or paragraph
//!   style or the default colors names the gradient swatch it was painted with, and is null when the
//!   document does not have it.
//!   Assigning a `GradientColor` whose `gradient` is null throws; one that was never given a
//!   `gradient` stands for the default gradient, from white to black. The angle, origin and other
//!   placement members of a `GradientColor` are not read or written, and a path, text or style that
//!   draws the gradient already keeps it at the angle and place it has. A style given another
//!   gradient fits it to each type object that uses the style, with the aspect ratio and focal
//!   point its swatch was saved with, as a default color does.

use serde_json::{Value, json};
use vectorcraft_color::gradient::{insert_stop, move_stop, remove_stop};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint, cms};
use vectorcraft_doc::inks::shown_gradient;
use vectorcraft_js::{Data, HostClass, HostError, HostMember, MemberInfo, host_ref};

use super::resources::{Kind, Res, assigned_spot, is_cmyk, paint_color, resource_at, run_on, settle_removed, stored_in, this_res};
use super::{
    Answer, Doc, Host, Link, NOT_FOUND, arg, class, colors, float, function, get, handle_of, method, named, num, number, property, returns, text,
    typed, typename_of, whole, with_doc,
};
use crate::cmd::gradient::unplaced;

/// The result of a function that can throw.
type Outcome<T> = std::result::Result<T, HostError>;

/// The gradient kinds `GradientType` names.
const TYPES: [(GradientKind, &str); 2] = [(GradientKind::Linear, "GradientType.LINEAR"), (GradientKind::Radial, "GradientType.RADIAL")];

/// The least and the greatest `midPoint`, the range [`vectorcraft_color::gradient::MIDPOINT_RANGE`]
/// as a percentage.
const MIDPOINTS: (f64, f64) = (13.0, 87.0);

/// The default gradient, linear from white to black, as `paint.setFill` and `swatch.new` take it.
pub(super) fn default_paint() -> Value {
    json!({"gradient": {"kind": "linear"}})
}

/// The gradient [`default_paint`] gives in the document `doc`.
fn default_gradient(h: &Host, doc: Doc) -> Gradient {
    let mut g = Gradient::default();
    for stop in &mut g.stops {
        stop.color = stored_in(h, doc, stop.color);
    }
    g
}

/// The gradient of the gradient swatch `name` of the document `doc`.
fn gradient_of(h: &Host, doc: Doc, name: &str) -> Option<GradientPaint> {
    with_doc(h, doc, |_, st| match &st.doc.swatch(name)?.paint {
        Paint::Gradient(g) => Some((**g).clone()),
        _ => None,
    })
}

/// Whether the swatch paint `now` is the gradient of the swatch `given`, or the default gradient
/// when `given` is `None`.
pub(super) fn holds(h: &Host, doc: Doc, given: Option<&str>, now: &Paint) -> bool {
    let Paint::Gradient(now) = now else { return false };
    match given {
        Some(name) => gradient_of(h, doc, name).is_some_and(|g| g == **now),
        None => now.gradient == default_gradient(h, doc),
    }
}

/// Whether the paint `now` of an object is linked to the gradient swatch `given` and has its kind,
/// stops (stored or unplaced) and contour settings, or is the default gradient with no swatch
/// when `given` is `None`. The angle and the place of the gradient on the object do not count.
pub(super) fn draws(h: &Host, doc: Doc, given: Option<&str>, now: &Paint) -> bool {
    let Paint::Gradient(now) = now else { return false };
    if now.swatch.as_deref() != given {
        return false;
    }
    match given {
        Some(name) => gradient_of(h, doc, name)
            .is_some_and(|stored| stored.gradient == now.gradient && stored.contour() == now.contour() || paints_as(stored, now)),
        None => now.gradient == default_gradient(h, doc),
    }
}

/// Whether art painted with the gradient `held` of a swatch has the kind, stops and contour
/// settings of `now`. A freeform gradient `now` that has points is compared by their colors and
/// opacities, since the art places as many points as its shape takes and colors them along the
/// stops.
fn paints_as(held: GradientPaint, now: &GradientPaint) -> bool {
    if held.contour() != now.contour() {
        return false;
    }
    let Paint::Gradient(given) = unplaced(&Paint::Gradient(Box::new(held))) else { return false };
    let Some(points) = now.freeform.as_ref().filter(|f| now.gradient.kind == GradientKind::Freeform && !f.points.is_empty()) else {
        return given.gradient == now.gradient;
    };
    let options = |g: &Gradient| Gradient { stops: vec![], ..g.clone() };
    let own = given.gradient.stops.iter().map(|s| (s.color, s.opacity)).eq(points.points.iter().map(|p| (p.color, p.opacity)));
    let along = || {
        let mut colored = points.clone();
        colored.recolor(&given.gradient);
        colored == *points
    };
    options(&given.gradient) == options(&now.gradient) && (own || along())
}

/// A Gradient an object names: its swatch and the gradient it holds now, with the stops by offset.
struct Ramp {
    res: Res,
    paint: GradientPaint,
    /// The id of each stop.
    ids: Vec<u64>,
    /// Where the swatch holds each stop; empty when the stops stand for the points of a freeform
    /// gradient.
    stored: Vec<usize>,
}

/// The stops `gradientStops` lists for `paint`, by offset, and where `paint` holds each. A freeform
/// gradient that has points lists the stops that stand for its points, which it does not hold, so
/// the places are empty.
pub(super) fn listed_stops(paint: &GradientPaint) -> (Vec<GradientStop>, Vec<usize>) {
    let points = paint.freeform.as_ref().filter(|f| paint.gradient.kind == GradientKind::Freeform && !f.points.is_empty());
    if let Some(points) = points {
        return (points.stops(), vec![]);
    }
    let mut by_offset: Vec<(GradientStop, usize)> = paint.gradient.stops.iter().cloned().zip(0..).collect();
    by_offset.sort_by(|(a, _), (b, _)| a.offset.total_cmp(&b.offset));
    by_offset.into_iter().unzip()
}

/// The gradient of `res`, its stops charged to the run ([`listed_stops`]).
fn ramp(h: &Host, res: Res) -> Outcome<Ramp> {
    let mut paint = gradient_of(h, res.doc, &res.name).ok_or_else(|| Kind::Gradient.stale())?;
    let (stops, stored) = listed_stops(&paint);
    h.charge_call(16 * stops.len() as u64)?;
    let ids = h.dom.resources.borrow_mut().stop_ids(res.slot, stops.len());
    paint.gradient.stops = stops;
    Ok(Ramp { res, paint, ids, stored })
}

/// The Gradient that `this`, an object of `class`, belongs to, and the rest of its handle.
fn owner(h: &Host, a: &[Data], class: &str) -> Outcome<(Res, Option<f64>)> {
    let not_one = || HostError::Type(format!("this is not a {class}"));
    let handle = handle_of(arg(a, 0), class).ok_or_else(not_one)?;
    let (&[run, uid, slot], rest) = handle.split_first_chunk::<3>().ok_or_else(not_one)?;
    Ok((resource_at(h, Kind::Gradient, [run, uid, slot])?, rest.first().copied()))
}

/// The gradient whose stops `this` lists.
fn this_stops(h: &Host, a: &[Data]) -> Outcome<Ramp> {
    ramp(h, owner(h, a, "GradientStops")?.0)
}

/// The gradient of the stop `this`, and the stop's place among its stops now.
fn this_stop(h: &Host, a: &[Data]) -> Outcome<(Ramp, usize)> {
    let (res, id) = owner(h, a, "GradientStop")?;
    let r = ramp(h, res)?;
    let at = id.and_then(whole).and_then(|id| r.ids.iter().position(|i| *i == id));
    at.map(|i| (r, i)).ok_or_else(|| HostError::Error("Stale GradientStop".into()))
}

fn gradient_handle(h: &Host, res: &Res) -> [f64; 3] {
    [float(h.run), float(res.doc.uid), float(res.slot as u64)]
}

fn stop_ref(h: &Host, res: &Res, id: u64) -> Data {
    let [run, uid, slot] = gradient_handle(h, res);
    host_ref("GradientStop", &[run, uid, slot, float(id)])
}

/// Stores the gradient of `r` in its swatch with `swatch.edit`, which keeps the colors as given.
/// `from` names the stop of `r` that each of its stops now was when it was read, so that a stop
/// that prints process inks with its spot keeps the color it shows.
fn write(h: &Host, r: &Ramp, from: &[Option<usize>]) -> Outcome<()> {
    let mut gradient = vectorcraft_tools::params::gradient_params(&r.paint);
    if let Some(stops) = gradient["stops"].as_array_mut() {
        for (stop, from) in stops.iter_mut().zip(from) {
            if let Some(i) = from.and_then(|i| r.stored.get(i)) {
                stop["sourceStop"] = json!(i);
            }
        }
    }
    run_on(h, r.res.doc, "swatch.edit", &json!({"name": r.res.name, "paint": {"gradient": gradient, "keepModel": true}}))?;
    Ok(())
}

/// Gives the gradient `r` the stops `stops`; `from` names the stop each one was, `None` for a new
/// stop. The objects of the stops it keeps name them after. → the id of each stop.
fn write_stops(h: &Host, mut r: Ramp, stops: Vec<GradientStop>, from: &[Option<usize>]) -> Outcome<(Res, Vec<u64>)> {
    if r.paint.gradient.kind == GradientKind::Freeform {
        return Err(HostError::Error(format!("{} is a freeform gradient, whose stops can be read and not changed", r.res.name)));
    }
    r.paint.gradient.stops = stops;
    write(h, &r, from)?;
    let stored = gradient_of(h, r.res.doc, &r.res.name).ok_or_else(|| Kind::Gradient.stale())?.gradient.stops.len();
    // The change this command noted is applied before the stops get their ids.
    settle_removed(h);
    let mut table = h.dom.resources.borrow_mut();
    let ids: Vec<u64> = from.iter().map(|i| i.and_then(|i| r.ids.get(i).copied()).unwrap_or_else(|| table.new_stop())).collect();
    if stored == ids.len() {
        table.keep_stop_ids(r.res.slot, ids.clone());
    }
    drop(table);
    Ok((r.res, ids))
}

/// Changes stop `i` of `r` and stores `r`. Every stop keeps its place.
fn write_stop(h: &Host, r: Ramp, i: usize, change: impl FnOnce(&mut GradientStop)) -> Answer {
    let mut stops = r.paint.gradient.stops.clone();
    if let Some(stop) = stops.get_mut(i) {
        change(stop);
    }
    let from: Vec<Option<usize>> = (0..stops.len()).map(Some).collect();
    write_stops(h, r, stops, &from)?;
    Ok(Data::Undefined)
}

// ---- Gradient ----

fn gradient_type(h: &Host, a: &[Data]) -> Answer {
    let r = ramp(h, this_res(h, a, Kind::Gradient)?)?;
    Ok(TYPES.iter().find(|(kind, _)| *kind == r.paint.gradient.kind).map_or(Data::Undefined, |(_, name)| text(*name)))
}

fn set_gradient_type(h: &Host, a: &[Data]) -> Answer {
    let given = match arg(a, 1) {
        Data::String(s) => TYPES.iter().find(|(_, name)| name == s),
        _ => None,
    };
    let Some((kind, _)) = given else { return Err(HostError::Type("Gradient.type must be GradientType.LINEAR or GradientType.RADIAL".into())) };
    let mut r = ramp(h, this_res(h, a, Kind::Gradient)?)?;
    if r.paint.gradient.kind == *kind {
        return Ok(Data::Undefined);
    }
    // The placement of a gradient of another kind does not fit this one.
    r.paint.gradient.kind = *kind;
    (r.paint.geom, r.paint.freeform, r.paint.contour) = (None, None, None);
    write_stop(h, r, 0, |_| {})
}

fn gradient_stops(h: &Host, a: &[Data]) -> Answer {
    let res = this_res(h, a, Kind::Gradient)?;
    Ok(host_ref("GradientStops", &gradient_handle(h, &res)))
}

/// The members `Gradient` has besides those every resource has.
pub(super) fn gradient_members(l: &Link) -> Vec<(&'static str, HostMember, MemberInfo)> {
    vec![
        ("type", property(l, gradient_type, set_gradient_type), typed("GradientType")),
        ("gradientStops", get(l, gradient_stops), MemberInfo { collection: true, ..typed("GradientStops") }),
    ]
}

// ---- GradientStops ----

fn stops_length(h: &Host, a: &[Data]) -> Answer {
    Ok(num(float(this_stops(h, a)?.ids.len() as u64)))
}

fn stops_parent(h: &Host, a: &[Data]) -> Answer {
    let (res, _) = owner(h, a, "GradientStops")?;
    Ok(host_ref("Gradient", &gradient_handle(h, &res)))
}

fn stops_at(h: &Host, a: &[Data]) -> Answer {
    let r = this_stops(h, a)?;
    let Data::Number(n) = arg(a, 1) else { return Ok(Data::Undefined) };
    let id = whole(*n).and_then(|i| usize::try_from(i).ok()).and_then(|i| r.ids.get(i));
    Ok(id.map_or(Data::Undefined, |id| stop_ref(h, &r.res, *id)))
}

fn stops_by_name(h: &Host, a: &[Data]) -> Answer {
    let Data::String(_) = arg(a, 1) else { return Err(HostError::Type("give a name, as a string".into())) };
    this_stops(h, a)?;
    Err(HostError::Error(NOT_FOUND.into()))
}

fn stops_index(h: &Host, a: &[Data]) -> Answer {
    match arg(a, 1) {
        Data::String(_) => stops_by_name(h, a),
        Data::Number(_) => match stops_at(h, a)? {
            Data::Undefined => Err(HostError::Error(NOT_FOUND.into())),
            stop => Ok(stop),
        },
        _ => Err(HostError::Type("give a name or an index".into())),
    }
}

/// `gradientStops.add()`: a stop halfway between the last two, with the color and opacity the
/// gradient shows there, which for stops linked to two spots is the two inks printed over each other.
fn stops_add(h: &Host, a: &[Data]) -> Answer {
    let r = this_stops(h, a)?;
    let (doc, g) = (r.res.doc, &r.paint.gradient);
    let offset = match g.stops.as_slice() {
        [.., a, b] => f32::midpoint(a.offset, b.offset),
        _ => 1.0,
    };
    let cmyk = is_cmyk(h, doc);
    // Mixed through the profiles of its own document, whichever document is in front.
    let (mut stops, at) = with_doc(h, doc, |_, st| {
        cms::with_active(crate::cmd::colormgmt::doc_cms(&st.doc), || {
            let shown = shown_gradient(&st.doc, g);
            insert_stop(g, offset, Some(shown.as_ref().unwrap_or(g)), cmyk)
        })
    });
    if let Some(new) = stops.get_mut(at) {
        new.color = stored_in(h, doc, new.color);
    }
    let mut from: Vec<Option<usize>> = (0..g.stops.len()).map(Some).collect();
    from.insert(at, None);
    let (res, ids) = write_stops(h, r, stops, &from)?;
    ids.get(at).map(|id| stop_ref(h, &res, *id)).ok_or_else(|| HostError::Error("the stop was not made".into()))
}

/// `gradientStops.removeAll()`: keeps the first and the last stop.
fn stops_remove_all(h: &Host, a: &[Data]) -> Answer {
    let r = this_stops(h, a)?;
    let stops = &r.paint.gradient.stops;
    let (first, last) = match stops.as_slice() {
        [first, _, .., last] => (first.clone(), last.clone()),
        _ => return Ok(Data::Undefined),
    };
    let from = [Some(0), Some(stops.len() - 1)];
    write_stops(h, r, vec![first, last], &from)?;
    Ok(Data::Undefined)
}

// ---- GradientStop ----

fn stop_typename(h: &Host, a: &[Data]) -> Answer {
    this_stop(h, a)?;
    Ok(text("GradientStop"))
}

fn stop_parent(h: &Host, a: &[Data]) -> Answer {
    let (r, _) = this_stop(h, a)?;
    Ok(host_ref("Gradient", &gradient_handle(h, &r.res)))
}

fn stop_remove(h: &Host, a: &[Data]) -> Answer {
    let (r, i) = this_stop(h, a)?;
    let Some(stops) = remove_stop(&r.paint.gradient.stops, i) else {
        return Err(HostError::Error("a gradient keeps at least two stops".into()));
    };
    let mut from: Vec<Option<usize>> = (0..r.ids.len()).map(Some).collect();
    from.remove(i);
    write_stops(h, r, stops, &from)?;
    Ok(Data::Undefined)
}

/// The paint a solid object of the stop's color, link and tint has.
fn stop_paint(s: &GradientStop) -> Paint {
    Paint::Solid { color: s.color, swatch: s.swatch.clone(), tint: s.tint }
}

fn stop_color(h: &Host, a: &[Data]) -> Answer {
    let (r, i) = this_stop(h, a)?;
    paint_color(h, r.res.doc, &stop_paint(&r.paint.gradient.stops[i]))
}

fn set_stop_color(h: &Host, a: &[Data]) -> Answer {
    let given = arg(a, 1);
    if let Some((spot, tint)) = colors::spot_parts(given)? {
        return set_stop_spot(h, a, spot, tint);
    }
    let color = colors::solid(given, "GradientStop.color")?;
    let (r, i) = this_stop(h, a)?;
    let doc = r.res.doc;
    if colors::unchanged(given, Some(color), &stop_paint(&r.paint.gradient.stops[i]), |c| stored_in(h, doc, c)) {
        return Ok(Data::Undefined);
    }
    let stored: Color = stored_in(h, doc, color);
    write_stop(h, r, i, |stop| stop.set_color(stored, None))
}

/// Links the stop to the Spot `spot` at `tint` (0 to 100), unless it is linked to it at that tint
/// already.
fn set_stop_spot(h: &Host, a: &[Data], spot: &Data, tint: f64) -> Answer {
    let (r, i) = this_stop(h, a)?;
    let doc = r.res.doc;
    let name = assigned_spot(h, spot, doc)?;
    let tint = colors::unit(tint, 100.0);
    let now = &r.paint.gradient.stops[i];
    #[allow(clippy::float_cmp)]
    if now.swatch.as_deref() == Some(name.as_str()) && now.tint == tint {
        return Ok(Data::Undefined);
    }
    let color = with_doc(h, doc, |_, st| st.doc.tint_paint(&name, tint)).and_then(|p| p.color());
    let color = color.ok_or_else(|| HostError::Error(format!("{name} is not a spot color")))?;
    write_stop(h, r, i, |stop| stop.set_color(color, Some((name, tint))))
}

/// The percentage argument `what`, from `min` to `max`, as the stop holds it, 0 to 1.
fn percent(a: &[Data], what: &str, (min, max): (f64, f64)) -> Outcome<f32> {
    let n = number(arg(a, 1), what)?;
    if !(min..=max).contains(&n) {
        return Err(HostError::Range(format!("{what} must be from {min} to {max}")));
    }
    Ok(colors::unit(n, 100.0))
}

fn stop_ramp_point(h: &Host, a: &[Data]) -> Answer {
    let (r, i) = this_stop(h, a)?;
    Ok(num(colors::shown(r.paint.gradient.stops[i].offset, 100.0)))
}

#[allow(clippy::float_cmp)]
fn set_stop_ramp_point(h: &Host, a: &[Data]) -> Answer {
    let offset = percent(a, "GradientStop.rampPoint", (0.0, 100.0))?;
    let (r, i) = this_stop(h, a)?;
    if r.paint.gradient.stops[i].offset == offset {
        return Ok(Data::Undefined);
    }
    let (stops, to) = move_stop(&r.paint.gradient.stops, i, offset);
    let mut from: Vec<Option<usize>> = (0..r.ids.len()).map(Some).collect();
    let moved = from.remove(i);
    from.insert(to, moved);
    write_stops(h, r, stops, &from)?;
    Ok(Data::Undefined)
}

fn stop_mid_point(h: &Host, a: &[Data]) -> Answer {
    let (r, i) = this_stop(h, a)?;
    Ok(num(colors::shown(r.paint.gradient.stops[i].midpoint, 100.0)))
}

#[allow(clippy::float_cmp)]
fn set_stop_mid_point(h: &Host, a: &[Data]) -> Answer {
    const WHAT: &str = "GradientStop.midPoint";
    let given = number(arg(a, 1), WHAT)?;
    let (r, i) = this_stop(h, a)?;
    // A gradient read from a file can hold a midpoint past the range, which reads back as it is.
    if colors::shown(r.paint.gradient.stops[i].midpoint, 100.0) == given {
        return Ok(Data::Undefined);
    }
    let midpoint = percent(a, WHAT, MIDPOINTS)?;
    write_stop(h, r, i, |stop| stop.midpoint = midpoint)
}

fn stop_opacity(h: &Host, a: &[Data]) -> Answer {
    let (r, i) = this_stop(h, a)?;
    Ok(num(colors::shown(r.paint.gradient.stops[i].opacity, 100.0)))
}

#[allow(clippy::float_cmp)]
fn set_stop_opacity(h: &Host, a: &[Data]) -> Answer {
    let opacity = percent(a, "GradientStop.opacity", (0.0, 100.0))?;
    let (r, i) = this_stop(h, a)?;
    if r.paint.gradient.stops[i].opacity == opacity {
        return Ok(Data::Undefined);
    }
    write_stop(h, r, i, |stop| stop.opacity = opacity)
}

/// The classes `GradientStops` and `GradientStop`.
pub(super) fn stop_classes(l: &Link) -> Vec<HostClass> {
    let stops = named(vec![
        ("typename", typename_of("GradientStops"), typed("string")),
        ("length", get(l, stops_length), typed("number")),
        ("parent", get(l, stops_parent), typed("Gradient")),
        ("index", method(l, stops_index), returns("GradientStop", &[("itemKey", "*")])),
        ("getByName", method(l, stops_by_name), returns("GradientStop", &[("name", "string")])),
        ("add", method(l, stops_add), returns("GradientStop", &[])),
        ("removeAll", method(l, stops_remove_all), returns("undefined", &[])),
    ]);
    let stop = named(vec![
        ("typename", get(l, stop_typename), typed("string")),
        ("parent", get(l, stop_parent), typed("Gradient")),
        ("color", property(l, stop_color, set_stop_color), typed("Color")),
        ("rampPoint", property(l, stop_ramp_point, set_stop_ramp_point), typed("number")),
        ("midPoint", property(l, stop_mid_point, set_stop_mid_point), typed("number")),
        ("opacity", property(l, stop_opacity, set_stop_opacity), typed("number")),
        ("remove", method(l, stop_remove), returns("undefined", &[])),
    ]);
    vec![class("GradientStops", None, stops, Some(function(l, stops_at))), class("GradientStop", None, stop, None)]
}
