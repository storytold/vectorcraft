//! The members of a script's `PatternColor`
//! (<https://ai-scripting.docsforadobe.dev/jsobjref/PatternColor/>).

use vectorcraft_js::{Data, HostError};

use super::colors::property;
use super::matrix::{self, IDENTITY, Matrix, number, rotate, scaled, then, translate};
use super::{num, text};

/// The members of a `PatternColor` that place the pattern before its `matrix`, each with its value
/// in a new color.
fn placement_members() -> [(&'static str, Data); 8] {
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

/// The transformation (Y up) the placement members of `o`, a `PatternColor`, give its pattern before
/// the color's `matrix`: the shear by `shearAngle` along the line at `shearAxis`, the reflection
/// about the line at `reflectAngle` when `reflect` is true, the counterclockwise `rotation`, the
/// scale by the two percentages of `scaleFactor`, then the move by `shiftDistance` points in the
/// direction `shiftAngle`. Angles are degrees, and a member left out has its value in a new color.
pub fn prototype(o: &[(String, Data)]) -> std::result::Result<Matrix, HostError> {
    let value = |key: &str| number(property(o, key), &format!("PatternColor.{key}"), 0.0);
    let reflect = match property(o, "reflect") {
        Data::Undefined => false,
        Data::Bool(on) => *on,
        _ => return Err(HostError::Type("PatternColor.reflect must be true or false".into())),
    };
    let (reflect_axis, rotation) = (value("reflectAngle")?, value("rotation")?);
    let scale = scale_factor(property(o, "scaleFactor"))?;
    // The same shear at every half turn; the remainder is exact.
    let (shear, shear_axis) = (value("shearAngle")? % 180.0, value("shearAxis")?);
    if shear.abs() == 90.0 {
        return Err(HostError::Range("PatternColor.shearAngle cannot be a right angle".into()));
    }
    let (shift, distance) = (value("shiftAngle")?, value("shiftDistance")?);
    let mut m = IDENTITY;
    if shear != 0.0 {
        m = about_axis([1.0, 0.0, shear.to_radians().tan(), 1.0, 0.0, 0.0], shear_axis);
    }
    if reflect {
        m = then(m, about_axis(scaled(100.0, -100.0), reflect_axis));
    }
    m = then(then(m, rotate(rotation)), scale);
    // `then` takes finite values: a later scale down would hide the overflow.
    if m.iter().any(|v| !v.is_finite()) {
        return Err(HostError::Range("PatternColor.scaleFactor is too large for the shear".into()));
    }
    let [cos, sin, ..] = rotate(shift);
    Ok(then(m, translate(cos * distance, sin * distance)))
}

/// `m`, a transformation along the horizontal axis, along the axis at `degrees` through the origin.
fn about_axis(m: Matrix, degrees: f64) -> Matrix {
    then(then(rotate(-degrees), m), rotate(degrees))
}

/// The scale by `d`, a `scaleFactor`: an array of a horizontal and a vertical percentage.
fn scale_factor(d: &Data) -> std::result::Result<Matrix, HostError> {
    let sides = match d {
        Data::Undefined => return Ok(IDENTITY),
        Data::Array(v) => v.as_slice(),
        _ => &[],
    };
    match sides {
        [Data::Number(x), Data::Number(y)] if x.is_finite() && y.is_finite() => {
            let scale = scaled(*x, *y);
            // A percentage next to 0 rounds to a scale of 0.
            if scale[0] == 0.0 || scale[3] == 0.0 {
                return Err(HostError::Range("PatternColor.scaleFactor cannot hold 0".into()));
            }
            Ok(scale)
        }
        _ => Err(HostError::Type("PatternColor.scaleFactor must be an array of two finite numbers".into())),
    }
}

/// A `PatternColor` of `pattern`, left out when it is `None`, placed by `m`.
pub fn pattern_color(pattern: Option<Data>, m: Matrix) -> std::result::Result<Data, HostError> {
    let mut items = vec![("typename".to_string(), text("PatternColor"))];
    items.extend(pattern.map(|p| ("pattern".to_string(), p)));
    items.push(("matrix".into(), matrix::record(m)?));
    items.extend(placement_members().map(|(k, v)| (k.to_string(), v)));
    Ok(Data::Object(items))
}

/// `new PatternColor()`: a color with no pattern yet.
pub fn new_color() -> std::result::Result<Data, HostError> {
    pattern_color(None, IDENTITY)
}
