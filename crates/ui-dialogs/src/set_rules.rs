//! Set-time rules of custom dialog rows ([`Param::on_set`](craft::ui::patterns::form_dialogs::Param::on_set)): each one
//! keeps a value from outside the row (`ui.dialog.set`) in the form the row reads, or refuses it with a message.
//!
//! A custom row without a rule keeps any JSON, and its reader then shows and saves a default in place of a value it
//! cannot read.

use craft::ui::dialog::FieldRefusal;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue};
use serde_json::Value;

use super::form::whole_number;

/// The type of a row's set-time rule.
pub type SetRule = fn(&mut DialogFields, &str, Value) -> Result<(), String>;

/// Why field `key` refuses `value`: it takes numbers from `lo` to `hi`.
pub fn outside(key: &str, value: &Value, (lo, hi): (f64, f64)) -> String {
    format!("{}: it takes a number from {lo} to {hi}", FieldRefusal::Rejects(value).message(key))
}

/// The number `value` holds, when it is in `range`; else the message of [`outside`].
pub fn number_in(key: &str, value: &Value, range: (f64, f64)) -> Result<f64, String> {
    value.as_f64().filter(|n| (range.0..=range.1).contains(n)).ok_or_else(|| outside(key, value, range))
}

/// Sets field `key` to a number in `range`. One given as an integer reads back as an integer.
pub fn set_number_in(fields: &mut DialogFields, key: &str, value: &Value, range: (f64, f64)) -> Result<(), String> {
    let number = number_in(key, value, range)?;
    fields.set(key, value.as_i64().map_or(FieldValue::Number(number), FieldValue::Int));
    Ok(())
}

/// The whole number `value` holds, written as `3` or `3.0`, when it is in `lo..=hi`; else why field `key` refuses it.
pub fn count_in(key: &str, value: &Value, (lo, hi): (i64, i64)) -> Result<i64, String> {
    let count = whole_number(value).filter(|n| (lo..=hi).contains(n));
    count.ok_or_else(|| format!("{}: it takes a whole number from {lo} to {hi}", FieldRefusal::Rejects(value).message(key)))
}

/// Sets field `key` to a whole number in `range`, as [`count_in`] reads it.
pub fn set_count_in(fields: &mut DialogFields, key: &str, value: &Value, range: (i64, i64)) -> Result<(), String> {
    fields.set(key, count_in(key, value, range)?);
    Ok(())
}

/// Sets field `key` to `true` or `false`.
pub fn set_flag(fields: &mut DialogFields, key: &str, value: &Value) -> Result<(), String> {
    fields.set(key, value.as_bool().ok_or_else(|| FieldRefusal::Rejects(value).message(key))?);
    Ok(())
}

/// Sets menu field `key` to one of `ids`, or to the id the field holds. Any other value is refused.
pub fn set_choice<'a>(fields: &mut DialogFields, key: &str, value: &Value, ids: impl IntoIterator<Item = &'a str>) -> Result<(), String> {
    let id = value.as_str().filter(|id| fields.text(key) == Some(*id) || ids.into_iter().any(|offered| offered == *id));
    fields.set(key, id.ok_or_else(|| FieldRefusal::Rejects(value).message(key))?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{DialogFields, set_choice, set_count_in, set_flag, set_number_in};
    use serde_json::json;

    /// A number at an end of the range is kept; one past it, and a value that is no number, leaves the field and names
    /// the range.
    #[test]
    fn a_number_outside_the_range_is_refused_with_the_range() {
        let mut fields = DialogFields::new();
        set_number_in(&mut fields, "scale", &json!(0.5), (0.5, 100.0)).unwrap();
        for value in [json!(0.25), json!(101), json!("7"), json!(null)] {
            let refusal = set_number_in(&mut fields, "scale", &value, (0.5, 100.0)).unwrap_err();
            assert!(refusal.starts_with("`scale` ") && refusal.contains("from 0.5 to 100"), "{refusal}");
            assert_eq!(fields.number("scale"), Some(0.5), "{value}");
        }
    }

    #[test]
    fn a_count_is_a_whole_number() {
        let mut fields = DialogFields::new();
        set_count_in(&mut fields, "rows", &json!(3.0), (1, 500)).unwrap();
        for value in [json!(2.5), json!(0), json!(501)] {
            assert!(set_count_in(&mut fields, "rows", &value, (1, 500)).unwrap_err().contains("from 1 to 500"), "{value}");
        }
        assert_eq!(fields.number("rows"), Some(3.0));
    }

    /// A menu also keeps the id it already holds, which a file can give without the menu offering it.
    #[test]
    fn a_menu_and_a_check_box_refuse_what_they_do_not_offer() {
        let mut fields = DialogFields::from_pairs([("unit", "Old Unit")]);
        set_choice(&mut fields, "unit", &json!("Old Unit"), ["Points"]).unwrap();
        set_choice(&mut fields, "unit", &json!("Points"), ["Points"]).unwrap();
        assert!(set_choice(&mut fields, "unit", &json!("Old Unit"), ["Points"]).is_err());
        assert_eq!(fields.text("unit"), Some("Points"));
        set_flag(&mut fields, "linked", &json!(true)).unwrap();
        assert!(set_flag(&mut fields, "linked", &json!("false")).is_err());
        assert_eq!(fields.bool("linked"), Some(true));
    }
}
