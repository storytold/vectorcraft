//! The rows of a font sheet.

use serde_json::Value;
use vectorcraft_engine_base::Result;
use vectorcraft_engine_base::params::bad;

/// The command.
pub const COMMAND: &str = "addon.type.fontSheet";
/// The sample text when none is given.
pub(crate) const DEFAULT_TEXT: &str = "The quick brown fox jumps over the lazy dog";
/// Most characters the sample text has.
pub(crate) const MAX_CHARS: usize = 1000;
/// Most distinct point sizes in a sheet.
const MAX_SIZES: usize = 8;

/// `key` of `p`: `default` when omitted, else a number in `range`.
pub fn number(p: &Value, key: &str, default: f64, range: std::ops::RangeInclusive<f64>) -> Result<f64> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_f64()
            .filter(|n| n.is_finite() && range.contains(n))
            .ok_or_else(|| bad(COMMAND, format!("`{key}` must be a number {}..{}", range.start(), range.end()))),
    }
}

/// The point sizes `p` asks for: `sizes`, else the one `size`.
pub fn sample_sizes(p: &Value) -> Result<Vec<f64>> {
    let Some(listed) = p.get("sizes").filter(|value| !value.is_null()) else {
        return Ok(vec![number(p, "size", 12.0, 1.0..=1296.0)?]);
    };
    let invalid = || bad(COMMAND, format!("`sizes` must contain 1..{MAX_SIZES} distinct point sizes from 1 to 1296"));
    let listed = listed.as_array().filter(|values| (1..=MAX_SIZES).contains(&values.len())).ok_or_else(invalid)?;
    let mut sizes = Vec::with_capacity(listed.len());
    for value in listed {
        let size = value.as_f64().filter(|n| (1.0..=1296.0).contains(n) && !sizes.contains(n)).ok_or_else(invalid)?;
        sizes.push(size);
    }
    Ok(sizes)
}

/// The sample text of `p`: one line, not empty, at most `MAX_CHARS` characters.
pub fn sample_text(p: &Value) -> Result<String> {
    let text = match p.get("text") {
        None | Some(Value::Null) => return Ok(DEFAULT_TEXT.into()),
        Some(Value::String(t)) => t.clone(),
        Some(_) => return Err(bad(COMMAND, "`text` must be a string")),
    };
    if text.trim().is_empty() {
        return Err(bad(COMMAND, "`text` must not be empty"));
    }
    // The line and paragraph separators break a line too.
    if text.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
        return Err(bad(COMMAND, "`text` must be one line, without line breaks or other control characters"));
    }
    if text.chars().count() > MAX_CHARS {
        return Err(bad(COMMAND, format!("`text` must be at most {MAX_CHARS} characters")));
    }
    Ok(text)
}
