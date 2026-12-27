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
