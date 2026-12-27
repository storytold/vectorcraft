//! The parts of the script object model that need no document: how its members read their arguments
//! and describe themselves, its colors and matrices, and its option classes.

pub mod colors;
pub mod matrix;
pub mod patterns;
pub mod print_options;
pub mod save_options;

pub use colors::of_color as color_data;
use vectorcraft_js::{ArgInfo, Data, HostClass, HostError, HostFunction, HostMember, MemberInfo};

use super::{Link, current};

/// The longest name an object or a path query may have, in bytes.
pub const MAX_TEXT_BYTES: usize = 4096;

/// What a member gives the script.
pub type Answer = std::result::Result<Data, HostError>;

/// A member of a class with what `reflect` tells of it.
pub type Described = (String, HostMember, MemberInfo);

/// A property's or a method's result's type for `reflect`.
pub fn typed(data_type: &str) -> MemberInfo {
    MemberInfo { data_type: data_type.into(), ..MemberInfo::default() }
}

/// A method's result's type and its arguments' names and types, for `reflect`.
pub fn returns(data_type: &str, arguments: &[(&str, &str)]) -> MemberInfo {
    let arguments = arguments.iter().map(|(n, t)| ArgInfo { name: (*n).into(), data_type: (*t).into(), ..ArgInfo::default() }).collect();
    MemberInfo { arguments, ..typed(data_type) }
}

/// `s` as a script's string.
pub fn text(s: impl Into<String>) -> Data {
    Data::String(s.into())
}

/// `n` as a script's number.
pub fn num(n: f64) -> Data {
    Data::Number(n)
}

/// `p` as a script's array of two numbers.
pub fn pair(p: [f64; 2]) -> Data {
    Data::Array(vec![num(p[0]), num(p[1])])
}

/// The argument at `i`, or `undefined` when the script gave fewer.
pub fn arg(a: &[Data], i: usize) -> &Data {
    a.get(i).unwrap_or(&Data::Undefined)
}

/// A whole number from a handle or an argument, within 0 and 2^53.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn whole(n: f64) -> Option<u64> {
    (n.is_finite() && n.fract() == 0.0 && (0.0..=9_007_199_254_740_992.0).contains(&n)).then_some(n as u64)
}

/// `n` as the nearest `f64`.
#[allow(clippy::cast_precision_loss)]
pub fn float(n: u64) -> f64 {
    n as f64
}

/// A finite number argument, or a `TypeError` naming `what`.
pub fn number(d: &Data, what: &str) -> std::result::Result<f64, HostError> {
    match d {
        Data::Number(n) if n.is_finite() => Ok(*n),
        _ => Err(HostError::Type(format!("{what} must be a finite number"))),
    }
}

/// A coordinate argument: a finite number within the largest canvas, an infinite one (twice its
/// limit, for a distance across it). The edit it leads to checks the document's own limit.
pub fn coordinate(d: &Data, what: &str) -> std::result::Result<f64, HostError> {
    let n = number(d, what)?;
    if n.abs() > vectorcraft_doc::MAX_COORD_INFINITE * 2.0 {
        return Err(HostError::Range(format!("{what} is outside the canvas")));
    }
    Ok(n)
}

/// A point argument `[x, y]`.
pub fn point(d: &Data, what: &str) -> std::result::Result<[f64; 2], HostError> {
    match d {
        Data::Array(a) if a.len() == 2 => Ok([coordinate(&a[0], what)?, coordinate(&a[1], what)?]),
        _ => Err(HostError::Type(format!("{what} must be an array of two numbers"))),
    }
}

/// A boolean argument, or a `TypeError` naming `what`.
pub fn boolean(d: &Data, what: &str) -> std::result::Result<bool, HostError> {
    match d {
        Data::Bool(b) => Ok(*b),
        _ => Err(HostError::Type(format!("{what} must be true or false"))),
    }
}

/// `d`, unless it is `undefined`.
pub fn given(d: &Data) -> Option<&Data> {
    (!matches!(d, Data::Undefined)).then_some(d)
}

/// The host class `name` with `members` and what `reflect` tells of them. A script cannot construct it.
pub fn class(name: &str, parent: Option<&str>, members: Vec<Described>, index: Option<HostFunction>) -> HostClass {
    let info = members.iter().map(|(n, _, i)| (n.clone(), i.clone())).collect();
    let members = members.into_iter().map(|(n, m, _)| (n, m)).collect();
    HostClass { name: name.into(), parent: parent.map(Into::into), members, info, index, construct: None }
}

/// `items` with owned names.
pub fn named(items: Vec<(&str, HostMember, MemberInfo)>) -> Vec<Described> {
    items.into_iter().map(|(n, m, i)| (n.to_string(), m, i)).collect()
}
