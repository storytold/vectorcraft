//! The pattern colors of the script object model, as the help pages
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Patterns/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Pattern/> and
//! <https://ai-scripting.docsforadobe.dev/jsobjref/PatternColor/> describe them. The `resources`
//! module lists, adds, renames and removes the patterns themselves.
//!
//! VectorCraft's own rules, which the help pages do not state:
//! - A `Pattern` is a pattern of the document, listed in the order the document holds them, with or
//!   without a swatch. `patterns.add()` makes one with no art and a swatch of the same name. Renaming
//!   a `Pattern` renames its swatches of that name, and renaming a swatch does not rename its pattern.
//!   Removing a `Pattern` removes its swatches, and what it paints is left with no paint. A pattern
//!   that is being edited cannot be removed.
//! - The `matrix` of a `PatternColor` holds the whole placement of the pattern: the transformation
//!   from where its art was drawn to where the paint draws it, in script coordinates with Y up and
//!   the script's document origin, whatever `app.coordinateSystem` is. Left out, it is the identity.
//!   A matrix that cannot be undone throws.
//! - `reflect`, `reflectAngle`, `rotation`, `scaleFactor`, `shearAngle`, `shearAxis`, `shiftAngle`
//!   and `shiftDistance` always read as `false`, 0 and `[100, 100]`. Any other value given to one
//!   throws an error that says to use `matrix`.
//! - The `matrix` of a color read from text places the pattern on the page too, whatever moved or
//!   turned the text.
//! - A character or paragraph style has no place on the page, so the `matrix` of a color of a style
//!   places the pattern in the type that uses the style, with Y up about the type's own origin (point
//!   type's anchor), and moves, turns and scales with that type.
//! - The `pattern` of a `PatternColor` read from an object, from a character or paragraph style or
//!   from the default colors is null when the document does not have the pattern. Assigning a
//!   `PatternColor` whose `pattern` is null or was never given throws.
//! - A swatch holds its pattern without a placement, so `Swatch.color` keeps the `pattern` of the
//!   color and not its `matrix`.

use craft_geom::{Affine, Point};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_js::{Data, HostError};

use super::matrix::{self, IDENTITY, Matrix};
use super::transform::on_page;
use super::{Coords, Doc, Host, colors, frame, num, text, with_doc};
use crate::cmd::gradient::same_placement;

/// The result of a function that can throw.
type Outcome<T> = std::result::Result<T, HostError>;

/// The members of a `PatternColor` that place the pattern next to its `matrix`, each with the only
/// value it has.
fn fixed_members() -> [(&'static str, Data); 8] {
    [
        ("reflect", Data::Bool(false)),
        ("reflectAngle", num(0.0)),
        ("rotation", num(0.0)),
        ("scaleFactor", Data::Array(vec![num(100.0), num(100.0)])),
        ("shearAngle", num(0.0)),
        ("shearAxis", num(0.0)),
        ("shiftAngle", num(0.0)),
        ("shiftDistance", num(0.0)),
    ]
}

/// A `PatternColor` of `pattern`, left out when it is `None`, placed by `m`.
fn pattern_color(pattern: Option<Data>, m: Matrix) -> Outcome<Data> {
    let mut items = vec![("typename".to_string(), text("PatternColor"))];
    items.extend(pattern.map(|p| ("pattern".to_string(), p)));
    items.push(("matrix".into(), matrix::record(m)?));
    items.extend(fixed_members().map(|(k, v)| (k.to_string(), v)));
    Ok(Data::Object(items))
}

/// `new PatternColor()`: a color with no pattern yet.
pub(super) fn new_color() -> Outcome<Data> {
    pattern_color(None, IDENTITY)
}

/// The script's document origin, the bottom-left corner of the first artboard, on the page of `doc`.
pub(super) fn origin(h: &Host, doc: Doc) -> Outcome<Point> {
    with_doc(h, doc, |_, st| frame(st).map(|f| f.to_document(Coords::Document, [0.0, 0.0])))
}

/// The point the `matrix` of a style's `PatternColor` is about: the origin of the type that uses the
/// style.
pub(super) const TYPE_ORIGIN: Point = Point::ORIGIN;

/// The transformation `xf` of the page (Y down) as a matrix (Y up) about `o`, which [`on_page`]
/// turns back.
fn in_script(xf: Affine, o: Point) -> Matrix {
    let [a, b, c, d, e, f] = xf.as_coeffs();
    if [a, b, c, d] == [1.0, 0.0, 0.0, 1.0] {
        return [1.0, 0.0, 0.0, 1.0, e, 0.0 - f];
    }
    let at = xf * o;
    [a, 0.0 - b, 0.0 - c, d, at.x - o.x, o.y - at.y]
}

/// The `PatternColor` that reading a paint of `pattern` (a `Pattern`, or null) placed by `xf` gives,
/// its `matrix` about `o`: the document's [`origin`], or [`TYPE_ORIGIN`] for the paint of a style.
pub(super) fn read_color(pattern: Data, xf: Affine, o: Point) -> Outcome<Data> {
    pattern_color(Some(pattern), in_script(xf, o))
}

/// The `pattern` and the `matrix` of `d` when it is a `PatternColor`, else `None`. Another placement
/// member with a value of its own throws, and so does a matrix that cannot be undone.
pub(super) fn parts(d: &Data) -> Outcome<Option<(&Data, Matrix)>> {
    let Some(o) = colors::color_of(d, "PatternColor") else { return Ok(None) };
    for (key, only) in fixed_members() {
        let given = colors::property(o, key);
        if !matches!(given, Data::Undefined) && *given != only {
            return Err(HostError::Error(format!("PatternColor.{key} is not available yet; place the pattern with PatternColor.matrix")));
        }
    }
    let m = match colors::property(o, "matrix") {
        Data::Undefined => IDENTITY,
        d => matrix::matrix(d, "PatternColor.matrix")?,
    };
    // Without its translation, which lies about the first artboard's corner and not about the origin.
    let turn = on_page([m[0], m[1], m[2], m[3], 0.0, 0.0], Point::ORIGIN);
    if !turn.determinant().is_normal() || !turn.inverse().is_finite() {
        return Err(HostError::Error("PatternColor.matrix cannot be undone: its determinant is 0, or it or the inverse is out of range".into()));
    }
    Ok(Some((colors::property(o, "pattern"), m)))
}

/// The params `paint.setFill` and `paint.setStroke` take to paint with the pattern `name` of `doc`
/// placed by `m`, or `None` when the paint `now` is that already.
pub(super) fn paint_params(h: &Host, doc: Doc, name: &str, m: Matrix, now: &Paint) -> Outcome<Option<Value>> {
    Ok(paint_params_in(name, m, now, Affine::IDENTITY, origin(h, doc)?))
}

/// [`paint_params`] for a paint `now` that `space` maps to the coordinates of `m`, a matrix about
/// `o` (the document's [`origin`], or [`TYPE_ORIGIN`] for the paint of a style). Returns `None` when
/// the pattern matches and the placement agrees in page or script coordinates, or in both spaces
/// after allowing for rounding in the text-to-page round trip.
pub(super) fn paint_params_in(name: &str, m: Matrix, now: &Paint, space: Affine, o: Point) -> Option<Value> {
    let to = on_page(m, o);
    if let Paint::Pattern { pattern, xf } = now
        && pattern == name
    {
        let at = space * *xf;
        if at.is_finite() && to.is_finite() && (at == to || in_script(at, o) == m || same_placement(space, *xf, to, at)) {
            return None;
        }
    }
    Some(placed(name, to))
}

/// `paint`, which lies in a space `space` maps to the page, with its pattern placed on the page.
pub(super) fn on_page_from(paint: &Paint, space: Affine) -> Paint {
    match paint {
        Paint::Pattern { pattern, xf } => Paint::Pattern { pattern: pattern.clone(), xf: space * *xf },
        _ => paint.clone(),
    }
}

/// The pattern `name` placed by `xf`, as `paint.setFill` and `paint.setStroke` take it.
pub(super) fn placed(name: &str, xf: Affine) -> Value {
    json!({"pattern": name, "patternMatrix": xf.as_coeffs()})
}
