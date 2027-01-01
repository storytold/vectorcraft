//! Reads a command's params: the numbers, switches, strings and lists a command is given, and the errors for values of
//! the wrong type.

use serde_json::Value;

use crate::Result;
pub use crate::{bad, str_param};

thread_local! {
    /// Whether the command running on this thread plays a saved step (the engine's `Session::replaying`).
    // Not carried: a command reads its params before its export starts.
    static SAVED_STEP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether this thread is playing a saved step.
pub fn is_reading_saved_step() -> bool {
    SAVED_STEP.get()
}

/// Run `f` with [`given`] reading an explicit null as an omitted value when `saved`, as the readers
/// below did when steps saved by an older version were recorded, and put the earlier setting back.
pub fn reading_saved_step<T>(saved: bool, f: impl FnOnce() -> T) -> T {
    let outer = SAVED_STEP.replace(saved);
    let r = f();
    SAVED_STEP.set(outer);
    r
}

/// The value `p` gives for `key`, for the readers below, which take a default or `None` only when
/// the key is left out: an explicit null is a value of the wrong type, and an error. While a saved
/// step plays ([`reading_saved_step`]), a null reads as an omitted value.
pub fn given<'a>(p: &'a Value, key: &str) -> Option<&'a Value> {
    p.get(key).filter(|v| !(v.is_null() && SAVED_STEP.get()))
}

/// The number `p` gives for `key`. A missing key or null is "missing number `{key}`"; any other
/// value, such as `"40"`, is "`{key}` must be a number, not {v}", as [`number_or`] words it.
pub fn f64_req(p: &Value, key: &str, cmd: &str) -> Result<f64> {
    match p.get(key) {
        None | Some(Value::Null) => Err(bad(cmd, format!("missing number `{key}`"))),
        Some(v) => v.as_f64().ok_or_else(|| bad(cmd, format!("`{key}` must be a number, not {v}"))),
    }
}

/// The number `p` gives for `key`, or `default` when `p` leaves it out. Any other value, null and
/// `"40"` included, is an error: "`{key}` must be a number, not {v}".
pub fn number_or(p: &Value, key: &str, default: f64, cmd: &str) -> Result<f64> {
    match given(p, key) {
        None => Ok(default),
        Some(v) => v.as_f64().ok_or_else(|| bad(cmd, format!("`{key}` must be a number, not {v}"))),
    }
}

/// [`number_or`] for a number that older versions recorded without checking it: while a saved step
/// plays ([`reading_saved_step`]), any value that is not a number reads as `default`.
pub fn recorded_number_or(p: &Value, key: &str, default: f64, cmd: &str) -> Result<f64> {
    if SAVED_STEP.get() { Ok(p.get(key).and_then(Value::as_f64).unwrap_or(default)) } else { number_or(p, key, default, cmd) }
}

/// The number `p` gives for `key`, as [`number_or`] reads it, or `default` when `p` leaves it out. A
/// number outside `range` is an error, as [`in_range`] words it. While a saved step plays, the
/// nearest end is used.
pub fn number_in(p: &Value, key: &str, default: f64, range: (f64, f64), cmd: &str) -> Result<f64> {
    if given(p, key).is_none() { Ok(default) } else { in_range(number_or(p, key, default, cmd)?, key, range, cmd) }
}

/// Reads an optional number. Returns `None` when the key is omitted or null in a saved step.
/// A live call rejects null and values outside the range. A saved step uses the nearest limit.
pub fn param_in(p: &Value, key: &str, range: (f64, f64), cmd: &str) -> Result<Option<f64>> {
    given(p, key).map(|_| number_in(p, key, 0.0, range, cmd)).transpose()
}

/// `v`, which a command was given for `key`, or an error when it is outside `lo` to `hi`: "`{key}`
/// must be from {lo} to {hi}, not {v}". While a saved step plays, the nearest end is used, as when
/// the step was recorded. NaN is refused even while a saved step plays. The lower bound `lo` must be at most `hi`.
pub fn in_range(v: f64, key: &str, (lo, hi): (f64, f64), cmd: &str) -> Result<f64> {
    if (lo..=hi).contains(&v) {
        Ok(v)
    } else if SAVED_STEP.get() && !v.is_nan() {
        Ok(v.clamp(lo, hi))
    } else {
        Err(bad(cmd, format!("`{key}` must be from {lo} to {hi}, not {v}")))
    }
}

/// The number `p` gives for `key`, as [`number_or`] reads it, or `default` when `p` leaves it out. A
/// number below `lo` is an error, as [`at_least`] words it. While a saved step plays, only a number
/// below `lo` reads as `lo`.
pub fn number_at_least(p: &Value, key: &str, default: f64, lo: f64, cmd: &str) -> Result<f64> {
    if given(p, key).is_none() { Ok(default) } else { at_least(number_or(p, key, default, cmd)?, key, lo, cmd) }
}

/// `v`, which a command was given for `key`, or an error when it is below `lo`: "`{key}` must be {lo}
/// or more, not {v}". While a saved step plays, only a number below `lo` reads as `lo`. NaN is always
/// refused.
pub fn at_least(v: f64, key: &str, lo: f64, cmd: &str) -> Result<f64> {
    if v >= lo {
        Ok(v)
    } else if SAVED_STEP.get() && !v.is_nan() {
        Ok(lo)
    } else {
        Err(bad(cmd, format!("`{key}` must be {lo} or more, not {v}")))
    }
}

/// The true or false `p` gives for `key`, or `default` when `p` leaves it out. Any other value,
/// null and `"false"` included, is an error: "`{key}` must be true or false".
pub fn switch_or(p: &Value, key: &str, default: bool, cmd: &str) -> Result<bool> {
    match given(p, key) {
        None => Ok(default),
        Some(v) => v.as_bool().ok_or_else(|| bad(cmd, format!("`{key}` must be true or false"))),
    }
}

/// [`switch_or`] for a switch that older versions recorded without checking it: while a saved step
/// plays ([`reading_saved_step`]), any value that is not true or false reads as `default`.
pub fn recorded_switch_or(p: &Value, key: &str, default: bool, cmd: &str) -> Result<bool> {
    if SAVED_STEP.get() { Ok(p.get(key).and_then(Value::as_bool).unwrap_or(default)) } else { switch_or(p, key, default, cmd) }
}

/// The string `p` gives for `key`, or `None` when `p` leaves it out. Any other value, null and `5`
/// included, is an error: "`{key}` must be a string".
pub fn text_param<'a>(p: &'a Value, key: &str, cmd: &str) -> Result<Option<&'a str>> {
    match given(p, key) {
        None => Ok(None),
        Some(Value::String(v)) => Ok(Some(v)),
        Some(_) => Err(bad(cmd, format!("`{key}` must be a string"))),
    }
}

/// The string `p` gives for `key`, or `None` when `p` leaves it out or gives null. Any other value
/// is the error [`text_param`] gives.
pub fn text_or_null<'a>(p: &'a Value, key: &str, cmd: &str) -> Result<Option<&'a str>> {
    if p.get(key).is_none_or(Value::is_null) { Ok(None) } else { text_param(p, key, cmd) }
}

/// [`text_param`] for a text that older versions recorded without checking it: while a saved step
/// plays ([`reading_saved_step`]), any value that is not a string reads as left out.
pub fn recorded_text<'a>(p: &'a Value, key: &str, cmd: &str) -> Result<Option<&'a str>> {
    if SAVED_STEP.get() { Ok(str_param(p, key)) } else { text_param(p, key, cmd) }
}

/// `v` as exactly `N` finite numbers (`[x, y]`, `[x, y, width, height]`…): `None` when it isn't an
/// array of that length or an entry isn't a number, so nothing malformed is left out or padded.
pub fn finite_numbers<const N: usize>(v: &Value) -> Option<[f64; N]> {
    let a = v.as_array().filter(|a| a.len() == N)?;
    let mut out = [0.0; N];
    for (o, n) in out.iter_mut().zip(a) {
        *o = n.as_f64().filter(|n| n.is_finite())?;
    }
    Some(out)
}

/// The string `p` gives for `key` without the white space around it, or `None` when `p` leaves it
/// out or gives nothing else. A value that is not a string is read as [`recorded_text`] reads it.
pub fn trimmed_param<'a>(p: &'a Value, key: &str, cmd: &str) -> Result<Option<&'a str>> {
    Ok(recorded_text(p, key, cmd)?.map(str::trim).filter(|v| !v.is_empty()))
}

/// Reads the list `p` gives for `key`. An omitted key gives `None`, and so does any value but a list
/// in a saved step. Otherwise such a value gives the error "`{key}` must be a list".
pub fn list_param<'a>(p: &'a Value, key: &str, cmd: &str) -> Result<Option<&'a [Value]>> {
    match p.get(key) {
        None => Ok(None),
        Some(Value::Array(v)) => Ok(Some(v)),
        Some(_) if SAVED_STEP.get() => Ok(None),
        Some(_) => Err(bad(cmd, format!("`{key}` must be a list"))),
    }
}

/// The strings `p` lists for `key`, as [`list_param`] reads the list. An entry that is not a string
/// is an error: "`{key}` must contain only strings".
pub fn texts_param<'a>(p: &'a Value, key: &str, cmd: &str) -> Result<Option<Vec<&'a str>>> {
    let entry = |v: &'a Value| v.as_str().ok_or_else(|| bad(cmd, format!("`{key}` must contain only strings")));
    list_param(p, key, cmd)?.map(|list| list.iter().map(entry).collect()).transpose()
}

/// [`texts_param`] for a list from which older versions left out the entries that are not strings: a
/// saved step still does.
pub fn recorded_texts<'a>(p: &'a Value, key: &str, cmd: &str) -> Result<Option<Vec<&'a str>>> {
    if !SAVED_STEP.get() {
        return texts_param(p, key, cmd);
    }
    Ok(list_param(p, key, cmd)?.map(|list| list.iter().filter_map(Value::as_str).collect()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const C: &str = "test.command";

    fn message<T: std::fmt::Debug>(r: Result<T>) -> String {
        r.unwrap_err().to_string()
    }

    #[test]
    fn a_trimmed_text_is_none_only_when_left_out_or_blank() {
        let p = json!({"name": "  Ink ", "blank": "  ", "none": null, "count": 5});
        assert_eq!(trimmed_param(&p, "name", C).unwrap(), Some("Ink"));
        assert_eq!(trimmed_param(&p, "blank", C).unwrap(), None);
        assert_eq!(trimmed_param(&p, "missing", C).unwrap(), None);
        for key in ["none", "count"] {
            assert!(message(trimmed_param(&p, key, C)).contains(&format!("`{key}`")), "{key}");
        }
    }

    #[test]
    fn a_recorded_switch_of_another_type_is_refused_except_in_a_saved_step() {
        let p = json!({"on": true, "off": false, "text": "true", "count": 1, "none": null});
        for default in [false, true] {
            assert!(recorded_switch_or(&p, "on", default, C).unwrap());
            assert!(!recorded_switch_or(&p, "off", default, C).unwrap());
            assert_eq!(recorded_switch_or(&p, "missing", default, C).unwrap(), default);
            for key in ["text", "count", "none"] {
                assert!(message(recorded_switch_or(&p, key, default, C)).contains(&format!("`{key}`")), "{key}");
                assert_eq!(reading_saved_step(true, || recorded_switch_or(&p, key, default, C)).unwrap(), default, "{key}");
            }
            for (key, value) in [("on", true), ("off", false)] {
                assert_eq!(reading_saved_step(true, || recorded_switch_or(&p, key, default, C)).unwrap(), value, "{key}");
            }
        }
    }

    #[test]
    fn a_recorded_number_of_another_type_is_refused_except_in_a_saved_step() {
        let p = json!({"scale": 2.5, "text": "2", "on": true, "none": null});
        for saved in [false, true] {
            reading_saved_step(saved, || {
                assert_eq!(recorded_number_or(&p, "scale", 1.0, C).unwrap(), 2.5);
                assert_eq!(recorded_number_or(&p, "missing", 1.0, C).unwrap(), 1.0);
            });
        }
        for key in ["text", "on", "none"] {
            assert!(message(recorded_number_or(&p, key, 1.0, C)).contains(&format!("`{key}`")), "{key}");
            assert_eq!(reading_saved_step(true, || recorded_number_or(&p, key, 1.0, C)).unwrap(), 1.0, "{key}");
        }
    }

    #[test]
    fn a_list_of_another_type_is_refused() {
        let p = json!({"names": ["A", "B"], "empty": [], "mixed": ["A", 5], "one": "A", "none": null});
        assert_eq!(texts_param(&p, "names", C).unwrap(), Some(vec!["A", "B"]));
        assert_eq!(texts_param(&p, "empty", C).unwrap(), Some(vec![]));
        assert_eq!(texts_param(&p, "missing", C).unwrap(), None);
        for key in ["mixed", "one", "none"] {
            assert!(message(texts_param(&p, key, C)).contains(&format!("`{key}`")), "{key}");
        }
        assert_eq!(list_param(&p, "mixed", C).unwrap().map(<[Value]>::len), Some(2));
        // A saved step was recorded when another type read as an omitted value.
        for key in ["none", "one"] {
            assert_eq!(reading_saved_step(true, || texts_param(&p, key, C)).unwrap(), None, "{key}");
        }
        // Only `recorded_texts` leaves out an entry, and only in a saved step.
        assert!(message(reading_saved_step(true, || texts_param(&p, "mixed", C))).contains("`mixed`"));
        assert!(message(recorded_texts(&p, "mixed", C)).contains("`mixed`"));
        assert_eq!(reading_saved_step(true, || recorded_texts(&p, "mixed", C)).unwrap(), Some(vec!["A"]));
        assert_eq!(reading_saved_step(true, || recorded_texts(&p, "one", C)).unwrap(), None);
    }

    #[test]
    fn a_recorded_text_of_another_type_is_refused_except_in_a_saved_step() {
        let p = json!({"name": " Ink ", "count": 1, "list": ["Ink"], "none": null});
        for key in ["count", "list", "none"] {
            assert!(message(recorded_text(&p, key, C)).contains(&format!("`{key}`")), "{key}");
            assert_eq!(reading_saved_step(true, || recorded_text(&p, key, C)).unwrap(), None, "{key}");
            assert_eq!(reading_saved_step(true, || trimmed_param(&p, key, C)).unwrap(), None, "{key}");
        }
        assert_eq!(recorded_text(&p, "missing", C).unwrap(), None);
        for saved in [false, true] {
            assert_eq!(reading_saved_step(saved, || recorded_text(&p, "name", C)).unwrap(), Some(" Ink "));
            assert_eq!(reading_saved_step(saved, || trimmed_param(&p, "name", C)).unwrap(), Some("Ink"));
        }
    }

    #[test]
    fn a_saved_step_uses_the_lower_limit_and_refuses_nan() {
        reading_saved_step(true, || {
            assert!(at_least(f64::NAN, "offset", 0.0, C).is_err());
            assert_eq!(at_least(-1.0, "offset", 0.0, C).unwrap(), 0.0);
        });
    }
}
