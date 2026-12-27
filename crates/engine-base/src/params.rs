//! Reads a command's params: the numbers, switches, strings and lists a command is given, and the errors for values of
//! the wrong type.

use serde_json::Value;

use crate::Result;
pub use crate::bad;

thread_local! {
    /// Whether the command running on this thread plays a saved step (the engine's `Session::replaying`).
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

/// The true or false `p` gives for `key`, or `default` when `p` leaves it out. Any other value,
/// null and `"false"` included, is an error: "`{key}` must be true or false".
pub fn switch_or(p: &Value, key: &str, default: bool, cmd: &str) -> Result<bool> {
    match given(p, key) {
        None => Ok(default),
        Some(v) => v.as_bool().ok_or_else(|| bad(cmd, format!("`{key}` must be true or false"))),
    }
}

/// The string `p` gives for `key`, or `None` when it gives none or another type of value.
pub fn str_param<'a>(p: &'a Value, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str)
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

/// Is `s` a hex color with an alpha part: eight or four hex digits, with or without the `#`?
/// `Color::from_hex` reads `#rrggbbaa` as `#rrggbb`, without the alpha.
pub fn hex_with_alpha(s: &str) -> bool {
    let s = s.trim();
    let h = s.strip_prefix('#').unwrap_or(s);
    matches!(h.len(), 4 | 8) && h.chars().all(|c| c.is_ascii_hexdigit())
}
