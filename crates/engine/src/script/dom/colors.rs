//! The color classes of the script object model, as the help pages
//! <https://ai-scripting.docsforadobe.dev/jsobjref/RGBColor/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/CMYKColor/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/GrayColor/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/LabColor/> and
//! <https://ai-scripting.docsforadobe.dev/jsobjref/NoColor/> describe them.
//!
//! A color is plain data: `new RGBColor()` gives an object with `typename` and its components,
//! which the script can change, and reading `fillColor` or `strokeColor` gives a new one each time.
//! Components are checked when a color is assigned to an object, and a value out of range throws a
//! `RangeError` with nothing changed.
//!
//! VectorCraft's own rules, which the help pages do not state: components left out count as 0,
//! and `new SpotColor()` starts with a `tint` of 100;
//! `new cmykColor()` is the same as `new CMYKColor()`; `LabColor.l` is 0 to 100 and `a` and `b`
//! are -128 to 128. `GrayColor.gray` runs from 0 (black) to 100 (white), as the GrayColor page
//! says. A color read from an object gives that object the same color when it is assigned back.
//! A gray within about 1e-14 % of white reads as 100, since one number cannot hold it; assigning it
//! to a fill or stroke whose gray also reads as 100 leaves that paint as it is, and assigning it to
//! any other paint gives white. A `SpotColor` (<https://ai-scripting.docsforadobe.dev/jsobjref/SpotColor/>),
//! a `GradientColor` (<https://ai-scripting.docsforadobe.dev/jsobjref/GradientColor/>) and a
//! `PatternColor` (the `patterns` module) can be assigned to the `fillColor` and `strokeColor` of a
//! path, of text or of a character or paragraph style, to a document's `defaultFillColor` and
//! `defaultStrokeColor` and to a swatch's `color`.

use std::rc::Rc;

use serde_json::Value;
use vectorcraft_color::{Color, Paint};
use vectorcraft_js::{Data, HostClass, HostError, HostFunction};

use super::{Link, current, num, patterns, text};

/// The classes whose objects [`assigned`] refuses as not available yet. The colors of paths, text,
/// character and paragraph styles and swatches and the default colors of a document take them
/// before [`assigned`] runs; a spot's `color` does not.
const LATER: &[&str] = &["GradientColor", "SpotColor", "PatternColor"];

/// The components of each color class, with the value `new` gives them.
const CLASSES: &[(&str, &[&str])] = &[
    ("RGBColor", &["red", "green", "blue"]),
    ("CMYKColor", &["cyan", "magenta", "yellow", "black"]),
    ("GrayColor", &["gray"]),
    ("LabColor", &["l", "a", "b"]),
    ("NoColor", &[]),
    ("GradientColor", &[]),
    ("SpotColor", &["tint"]),
    ("PatternColor", &[]),
];

pub(super) fn color_object(class: &str, values: &[(&str, f64)]) -> Data {
    let mut items = vec![("typename".to_string(), text(class))];
    items.extend(values.iter().map(|(k, v)| ((*k).to_string(), num(*v))));
    Data::Object(items)
}

/// A component as the script sees it: `exact` rounded to the fewest decimals, from 4 to 9, that
/// `back` turns into the stored `v` again, else `exact` itself, so that assigning a color read
/// from an object gives that object the same color.
fn shown_as(exact: f64, v: f32, back: impl Fn(f64) -> f32) -> f64 {
    let mut scale = 1e4;
    for _ in 4..=9 {
        let r = (exact * scale).round() / scale;
        if back(r) == v {
            return r;
        }
        scale *= 10.0;
    }
    exact
}

/// A component stored as `v`, from 0 to 1, that the script sees times `scale`.
pub(super) fn shown(v: f32, scale: f64) -> f64 {
    shown_as(f64::from(v) * scale, v, |r| unit(r, scale))
}

/// The color object for a solid color.
pub(in crate::script) fn of_color(c: &Color) -> Data {
    match *c {
        Color::Rgb { r, g, b } => color_object("RGBColor", &[("red", shown(r, 255.0)), ("green", shown(g, 255.0)), ("blue", shown(b, 255.0))]),
        Color::Cmyk { c, m, y, k } => color_object(
            "CMYKColor",
            &[("cyan", shown(c, 100.0)), ("magenta", shown(m, 100.0)), ("yellow", shown(y, 100.0)), ("black", shown(k, 100.0))],
        ),
        Color::Gray { k } => color_object("GrayColor", &[("gray", shown_as((1.0 - f64::from(k)) * 100.0, k, |g| unit(100.0 - g, 100.0)))]),
        Color::Lab { l, a, b } => color_object("LabColor", &[("l", shown(l, 1.0)), ("a", shown(a, 1.0)), ("b", shown(b, 1.0))]),
    }
}

/// The color object for `paint` without the object it names, which
/// [`super::resources::paint_color`] adds: a new color object, a `SpotColor`
/// with its `tint` for a color linked to a global or spot swatch, a `GradientColor` whose `gradient`
/// is null for a gradient and a `PatternColor` whose `pattern` is null for a pattern.
pub(super) fn of_paint(paint: &Paint) -> Data {
    let without = |class: &str, member: &str| Data::Object(vec![("typename".into(), text(class)), (member.into(), Data::Null)]);
    match paint {
        Paint::None => color_object("NoColor", &[]),
        Paint::Solid { swatch: Some(_), tint, .. } => color_object("SpotColor", &[("tint", shown(*tint, 100.0))]),
        Paint::Solid { color, .. } => of_color(color),
        Paint::Gradient(_) => without("GradientColor", "gradient"),
        Paint::Pattern { .. } => without("PatternColor", "pattern"),
    }
}

/// Whether assigning the color object `d`, read as `assigned`, leaves the paint `now` as it is: a
/// `NoColor` on no paint, or on an unlinked color either a color equal to it once `store` makes
/// it what the document stores, or the components reading `now` gives (a Gray value read back can
/// stand for an ink amount that no Gray value names exactly).
pub(super) fn unchanged(d: &Data, assigned: Option<Color>, now: &Paint, store: impl FnOnce(Color) -> Color) -> bool {
    match (assigned, now) {
        (None, Paint::None) => true,
        (Some(c), Paint::Solid { color, swatch: None, .. }) => store(c) == *color || shows(d, &of_color(color)),
        _ => false,
    }
}

/// Whether the color object `d` has the class and every component of `shown`.
fn shows(d: &Data, shown: &Data) -> bool {
    let (Data::Object(a), Data::Object(b)) = (d, shown) else { return false };
    b.iter().all(|(k, v)| a.iter().any(|(n, w)| n == k && w == v))
}

/// The component `key` of color object `o`, from `min` to `max` (0 when it is left out).
fn component(o: &[(String, Data)], class: &str, key: &str, min: f64, max: f64) -> std::result::Result<f64, HostError> {
    match o.iter().find(|(k, _)| k == key).map(|(_, v)| v) {
        None | Some(Data::Undefined) => Ok(0.0),
        Some(Data::Number(n)) if n.is_finite() && (min..=max).contains(n) => Ok(*n),
        Some(Data::Number(_)) => Err(HostError::Range(format!("{class}.{key} must be from {min} to {max}"))),
        Some(_) => Err(HostError::Type(format!("{class}.{key} must be a number"))),
    }
}

/// The properties of `d` when it is a color object of `class`.
pub(super) fn color_of<'a>(d: &'a Data, class: &str) -> Option<&'a [(String, Data)]> {
    let Data::Object(o) = d else { return None };
    matches!(property(o, "typename"), Data::String(s) if s == class).then_some(o)
}

/// The property `key` of the object `o`, `undefined` when it has none.
pub(super) fn property<'a>(o: &'a [(String, Data)], key: &str) -> &'a Data {
    o.iter().find(|(k, _)| k == key).map_or(&Data::Undefined, |(_, v)| v)
}

/// The `spot` and the `tint` (0 to 100, 0 when left out) of `d` when it is a `SpotColor`, else
/// `None`.
pub(super) fn spot_parts(d: &Data) -> std::result::Result<Option<(&Data, f64)>, HostError> {
    let Some(o) = color_of(d, "SpotColor") else { return Ok(None) };
    let tint = component(o, "SpotColor", "tint", 0.0, 100.0)?;
    Ok(Some((property(o, "spot"), tint)))
}

/// The `gradient` of `d` when it is a `GradientColor`, else `None`.
pub(super) fn gradient_part(d: &Data) -> Option<&Data> {
    color_of(d, "GradientColor").map(|o| property(o, "gradient"))
}

#[allow(clippy::cast_possible_truncation)]
pub(super) fn unit(v: f64, scale: f64) -> f32 {
    (v / scale) as f32
}

/// The color a script assigned, checked: `None` for a `NoColor`. `what` names the property.
pub(super) fn assigned(d: &Data, what: &str) -> std::result::Result<Option<Color>, HostError> {
    let Data::Object(o) = d else { return Err(HostError::Type(format!("{what} must be a color object"))) };
    let class = match o.iter().find(|(k, _)| k == "typename").map(|(_, v)| v) {
        Some(Data::String(s)) => s.as_str(),
        _ => return Err(HostError::Type(format!("{what} must be a color object"))),
    };
    let c = |key: &str, min: f64, max: f64| component(o, class, key, min, max);
    Ok(Some(match class {
        "NoColor" => return Ok(None),
        "RGBColor" => {
            Color::Rgb { r: unit(c("red", 0.0, 255.0)?, 255.0), g: unit(c("green", 0.0, 255.0)?, 255.0), b: unit(c("blue", 0.0, 255.0)?, 255.0) }
        }
        "CMYKColor" => Color::Cmyk {
            c: unit(c("cyan", 0.0, 100.0)?, 100.0),
            m: unit(c("magenta", 0.0, 100.0)?, 100.0),
            y: unit(c("yellow", 0.0, 100.0)?, 100.0),
            k: unit(c("black", 0.0, 100.0)?, 100.0),
        },
        "GrayColor" => Color::Gray { k: unit(100.0 - c("gray", 0.0, 100.0)?, 100.0) },
        "LabColor" => Color::Lab { l: unit(c("l", 0.0, 100.0)?, 1.0), a: unit(c("a", -128.0, 128.0)?, 1.0), b: unit(c("b", -128.0, 128.0)?, 1.0) },
        l if LATER.contains(&l) => return Err(HostError::Error(format!("assigning a {l} is not available yet"))),
        _ => return Err(HostError::Type(format!("{what} must be a color object"))),
    }))
}

/// The solid color a script gave `what`, checked as [`assigned`] checks it: a `NoColor`, a
/// `GradientColor`, a `SpotColor` or a `PatternColor` throws a `TypeError`.
pub(super) fn solid(d: &Data, what: &str) -> std::result::Result<Color, HostError> {
    let not_solid = || HostError::Type(format!("{what} must be an RGBColor, CMYKColor, GrayColor or LabColor"));
    match assigned(d, what) {
        Ok(Some(c)) => Ok(c),
        // A NoColor, or one of the LATER classes, which `assigned` refuses with a plain error.
        Ok(None) | Err(HostError::Error(_)) => Err(not_solid()),
        Err(e) => Err(e),
    }
}

/// `color` as `paint.setFill` and `paint.setStroke` take it.
pub(super) fn param(color: &Color) -> Value {
    serde_json::to_value(color).unwrap_or(Value::Null)
}

/// The constructors of the color classes, and `cmykColor`.
pub(super) fn classes(link: &Link) -> Vec<HostClass> {
    let make = |name: &str, components: &'static [&'static str]| {
        let l = link.clone();
        let class = name.to_string();
        let f: HostFunction = Rc::new(move |_| {
            current(&l)?.charge_call(64)?;
            if class == "PatternColor" {
                return patterns::new_color();
            }
            let zeros: Vec<(&str, f64)> = components.iter().map(|k| (*k, if *k == "tint" { 100.0 } else { 0.0 })).collect();
            Ok(color_object(&class, &zeros))
        });
        f
    };
    let mut out: Vec<HostClass> = CLASSES
        .iter()
        .map(|(name, components)| HostClass {
            name: (*name).into(),
            parent: None,
            members: Vec::new(),
            info: Vec::new(),
            index: None,
            construct: Some(make(name, components)),
        })
        .collect();
    out.push(HostClass {
        name: "cmykColor".into(),
        parent: None,
        members: Vec::new(),
        info: Vec::new(),
        index: None,
        construct: Some(make("CMYKColor", CLASSES[1].1)),
    });
    out
}
