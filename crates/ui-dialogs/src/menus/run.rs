//! What the dialogs and panels of this crate use of the app's `menus::run`.

use super::Value;

/// An optional `{key?: bool}` param: none when it is omitted or null (the commands then toggle).
pub fn opt_bool(p: &Value, key: &str) -> Result<Option<bool>, String> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("`{key}` must be true or false")),
    }
}

/// An optional `{key?: string}` param: none when it is omitted or null. Any other value, such as `5`, is an error.
pub fn opt_text<'a>(p: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(format!("`{key}` must be a string")),
    }
}

/// An optional `{key?: [string]}` param: none when it is omitted or null. Any other value, or a list with an entry
/// that is not a string, is an error.
pub fn opt_texts<'a>(p: &'a Value, key: &str) -> Result<Option<Vec<&'a str>>, String> {
    let texts = match p.get(key) {
        None | Some(Value::Null) => return Ok(None),
        Some(list) => list.as_array().and_then(|list| list.iter().map(Value::as_str).collect()),
    };
    texts.map(Some).ok_or_else(|| format!("`{key}` must be an array of strings"))
}

/// The number from 1 at the end of a numbered command's id, such as the `3` of `view.goto3`. Digits with a sign or a leading
/// zero give none.
pub fn slot_number(digits: &str) -> Option<usize> {
    if digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::slot_number;

    #[test]
    fn a_slot_number_has_no_sign_and_no_leading_zero() {
        for (digits, number) in [
            ("1", Some(1)),
            ("30", Some(30)),
            ("", None),
            ("0", None),
            ("01", None),
            ("+1", None),
            ("-1", None),
            ("1x", None),
            ("99999999999999999999", None),
        ] {
            assert_eq!(slot_number(digits), number, "{digits:?}");
        }
    }
}
