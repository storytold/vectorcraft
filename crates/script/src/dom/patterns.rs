//! The members of a script's `PatternColor`
//! (<https://ai-scripting.docsforadobe.dev/jsobjref/PatternColor/>).

use vectorcraft_js::{Data, HostError};

use super::matrix::{self, IDENTITY, Matrix};
use super::{num, text};

/// The members of a `PatternColor` that place the pattern next to its `matrix`, each with the only
/// value it has.
pub fn fixed_members() -> [(&'static str, Data); 8] {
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
pub fn pattern_color(pattern: Option<Data>, m: Matrix) -> std::result::Result<Data, HostError> {
    let mut items = vec![("typename".to_string(), text("PatternColor"))];
    items.extend(pattern.map(|p| ("pattern".to_string(), p)));
    items.push(("matrix".into(), matrix::record(m)?));
    items.extend(fixed_members().map(|(k, v)| (k.to_string(), v)));
    Ok(Data::Object(items))
}

/// `new PatternColor()`: a color with no pattern yet.
pub fn new_color() -> std::result::Result<Data, HostError> {
    pattern_color(None, IDENTITY)
}
