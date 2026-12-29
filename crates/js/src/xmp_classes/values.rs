//! The value types of `XMPMeta.getProperty` and `XMPMeta.setProperty`, and the values they convert.
//!
//! A property holds text. With a value type, `getProperty` gives what the text says as a string, a
//! number, a boolean or an `XMPDateTime` ([`super::date`]), and `setProperty` stores the text that XMP
//! writes for such a value (<https://developer.adobe.com/xmp/docs/xmp-namespaces/xmp-data-types/>).
//!
//! VectorCraft's own rules: a value that does not convert throws; an `INTEGER` is a whole number from
//! -(2^53 - 1) to 2^53 - 1, which a script's number holds exactly; a `NUMBER` is finite, is read with or
//! without an exponent and is written without one; a text with more digits than a number holds is read
//! as the nearest number, and throws when that is 0 and the text is not; and `True` and `False` are
//! read in any case.

use super::{arg, date, not_simple, shown, slot, spend, text, xml_text};
use crate::heap::{Class, Prop, key};
use crate::interp::{Abrupt, ErrorType, Interp, JsResult};
use crate::value::{Str, Value};

/// The most characters the text of a number or a boolean holds. The longest text written for a
/// number has fewer than 400.
const MAX_TEXT: usize = 1024;

/// 2^53 - 1: a number holds each whole number up to it, and no other rounds to one of them.
const MAX_INTEGER: i64 = 9_007_199_254_740_991;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ValueType {
    Text,
    Integer,
    Number,
    Boolean,
    Date,
}

/// The constants of `XMPConst`, their values and the types they name. The reference's example for
/// changing metadata passes `"xmpdate"`; the other values are VectorCraft's own.
pub(super) const TYPES: [(&str, &str, ValueType); 5] = [
    ("STRING", "string", ValueType::Text),
    ("INTEGER", "integer", ValueType::Integer),
    ("NUMBER", "number", ValueType::Number),
    ("BOOLEAN", "boolean", ValueType::Boolean),
    ("XMPDATE", "xmpdate", ValueType::Date),
];

/// The value type the string `v` names.
fn named(v: &Value) -> Option<ValueType> {
    let Value::String(s) = v else { return None };
    let (_, _, t) = TYPES.iter().find(|(_, value, _)| s.len() == value.len() && s.to_rust_string() == *value)?;
    Some(*t)
}

/// The value type argument `v`, `None` when it is left out.
pub(super) fn argument(i: &mut Interp, v: &Value, what: &str) -> JsResult<Option<ValueType>> {
    if matches!(v, Value::Undefined | Value::Null) {
        return Ok(None);
    }
    match named(v) {
        Some(t) => Ok(Some(t)),
        None => Err(i.throw(ErrorType::Range, &format!("{what}: the value type is not one of those of XMPConst"))),
    }
}

/// The options and value type arguments of `setProperty`. The reference's example leaves the options
/// out and gives the value type in their place.
pub(super) fn options_and_type(i: &mut Interp, args: &[Value], what: &str) -> JsResult<(Value, Option<ValueType>)> {
    let (options, value_type) = (arg(args, 3), arg(args, 4));
    if matches!(value_type, Value::Undefined | Value::Null)
        && let Some(t) = named(&options)
    {
        return Ok((Value::Undefined, Some(t)));
    }
    let value_type = argument(i, &value_type, what)?;
    Ok((options, value_type))
}

fn range(i: &mut Interp, what: &str, value: &str, why: &str) -> Abrupt {
    i.throw(ErrorType::Range, &format!("{what}: {value} {why}"))
}

/// `s` in quotation marks, for an exception. An ellipsis stands for the part that is not shown.
fn quoted(s: &str) -> String {
    let start = shown(s);
    let cut = if start.len() < s.len() { "…" } else { "" };
    format!("\"{start}{cut}\"")
}

/// The text of a number or a boolean, refused before it is copied when it is too long to be one.
fn short(i: &mut Interp, s: &Str, what: &str) -> JsResult<String> {
    if s.len() > MAX_TEXT {
        return Err(range(i, what, "the text of a number or a boolean", &format!("holds at most {MAX_TEXT} characters")));
    }
    spend(i, s.len())?;
    Ok(s.to_rust_string())
}

const NOT_WHOLE: &str = "is not a whole number";
const NOT_EXACT: &str = "is outside the whole numbers a script holds exactly";
const NOT_FINITE: &str = "is not a finite number";
const TOO_SMALL: &str = "is too close to 0 for a script's number to hold";

fn read_integer(i: &mut Interp, s: &Str, what: &str) -> JsResult<f64> {
    let s = short(i, s, what)?;
    let digits = s.strip_prefix(['+', '-']).unwrap_or(&s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(range(i, what, &quoted(&s), NOT_WHOLE));
    }
    match s.parse::<i64>() {
        Ok(n) if (-MAX_INTEGER..=MAX_INTEGER).contains(&n) => Ok(n as f64),
        _ => Err(range(i, what, &quoted(&s), NOT_EXACT)),
    }
}

fn read_number(i: &mut Interp, s: &Str, what: &str) -> JsResult<f64> {
    let s = short(i, s, what)?;
    // These characters leave out the names of the infinities and NaN, which `parse` takes too.
    let decimal = s.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E'));
    // Does a digit before the exponent make it another number than 0?
    let nonzero = s.split(['e', 'E']).next().is_some_and(|digits| digits.contains(|c: char| matches!(c, '1'..='9')));
    match s.parse::<f64>() {
        Ok(n) if decimal && n == 0.0 && nonzero => Err(range(i, what, &quoted(&s), TOO_SMALL)),
        // Adding 0 makes -0 a plain 0.
        Ok(n) if decimal && n.is_finite() => Ok(n + 0.0),
        Ok(_) if decimal => Err(range(i, what, &quoted(&s), NOT_FINITE)),
        _ => Err(range(i, what, &quoted(&s), "is not a number")),
    }
}

fn read_boolean(i: &mut Interp, s: &Str, what: &str) -> JsResult<bool> {
    let s = short(i, s, what)?;
    if s.eq_ignore_ascii_case("true") {
        Ok(true)
    } else if s.eq_ignore_ascii_case("false") {
        Ok(false)
    } else {
        Err(range(i, what, &quoted(&s), "is not True or False"))
    }
}

/// The value inside a `Number`, `String` or `Boolean` object, or `v` itself.
fn unwrapped(i: &Interp, v: &Value) -> Value {
    match v.as_object().and_then(|o| i.heap.object(o)).map(|o| &o.class) {
        Some(Class::Number(n)) => Value::Number(*n),
        Some(Class::String(s)) => Value::String(s.clone()),
        Some(Class::Boolean(b)) => Value::Bool(*b),
        _ => v.clone(),
    }
}

/// The text `setProperty` stores for `v` as a value of the type `t`.
pub(super) fn value_text(i: &mut Interp, v: &Value, t: ValueType, what: &str) -> JsResult<String> {
    let n = match (t, unwrapped(i, v)) {
        (ValueType::Text, _) => return xml_text(i, v, what),
        (ValueType::Date, _) => return date::value_text(i, v, what),
        (ValueType::Boolean, v) => {
            let b = match &v {
                Value::Bool(b) => *b,
                Value::String(s) => read_boolean(i, s, what)?,
                _ => return Err(i.type_error(&format!("{what}: the value is not a boolean or a string"))),
            };
            return Ok(if b { "True" } else { "False" }.to_owned());
        }
        (ValueType::Integer, Value::String(s)) => read_integer(i, &s, what)?,
        (ValueType::Number, Value::String(s)) => read_number(i, &s, what)?,
        (ValueType::Integer, Value::Number(n)) if n.fract() != 0.0 || !n.is_finite() => {
            return Err(range(i, what, &crate::number::to_string(n), NOT_WHOLE));
        }
        (ValueType::Integer, Value::Number(n)) if n.abs() > MAX_INTEGER as f64 => {
            return Err(range(i, what, &crate::number::to_string(n), NOT_EXACT));
        }
        (ValueType::Number, Value::Number(n)) if !n.is_finite() => {
            return Err(range(i, what, &crate::number::to_string(n), NOT_FINITE));
        }
        (_, Value::Number(n)) => n,
        _ => return Err(i.type_error(&format!("{what}: the value is not a number or a string"))),
    };
    // XMP writes a number without an exponent, which is also how `f64` is displayed.
    Ok((n + 0.0).to_string())
}

/// Gives the `XMPProperty` `property` the value of the type `t` that its text says. `undefined`, for a
/// property that is not there, stays.
pub(super) fn typed(i: &mut Interp, property: Value, t: ValueType, what: &str) -> JsResult<Value> {
    let Some(o) = property.as_object() else { return Ok(property) };
    i.rooted(std::slice::from_ref(&property), |i| {
        let Value::String(s) = slot(i, o, "value")? else {
            let path = slot(i, o, "path")?;
            let path = text(i, &path)?;
            return Err(not_simple(i, what, &path));
        };
        let value = match t {
            ValueType::Text => return Ok(()),
            ValueType::Integer => Value::Number(read_integer(i, &s, what)?),
            ValueType::Number => Value::Number(read_number(i, &s, what)?),
            ValueType::Boolean => Value::Bool(read_boolean(i, &s, what)?),
            ValueType::Date => date::read(i, &s, what)?,
        };
        let Some(Prop::Data { flags, .. }) = i.get_own_property(o, &key("value"))? else {
            return Err(Abrupt::Internal("an XMPProperty lost its value".into()));
        };
        i.define(o, key("value"), Prop::Data { value, flags })
    })?;
    Ok(property)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LimitKind, Limits, Options};

    #[test]
    fn converting_a_text_takes_fuel_for_its_length() {
        let mut i = Interp::new(Options::default(), Limits::default());
        let text = Value::str(&format!("{}1", "0".repeat(MAX_TEXT - 1)));
        let fuel = 1 + MAX_TEXT as u64 / 256;
        for t in [ValueType::Integer, ValueType::Number] {
            i.fuel = fuel;
            assert_eq!(value_text(&mut i, &text, t, "test").unwrap(), "1", "{t:?}");
            assert_eq!(i.fuel, 0, "{t:?}");
            i.fuel = fuel - 1;
            let result = value_text(&mut i, &text, t, "test");
            assert!(matches!(result, Err(Abrupt::Limit(LimitKind::Fuel))), "{t:?}: {result:?}");
        }
        i.fuel = 1;
        assert_eq!(value_text(&mut i, &Value::str("TRUE"), ValueType::Boolean, "test").unwrap(), "True");
        assert_eq!(i.fuel, 0);
        let result = value_text(&mut i, &Value::str("TRUE"), ValueType::Boolean, "test");
        assert!(matches!(result, Err(Abrupt::Limit(LimitKind::Fuel))), "{result:?}");
    }
}
