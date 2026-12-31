pub fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}
pub fn is_true(v: &bool) -> bool {
    *v
}
pub fn is_one(v: &f32) -> bool {
    *v == 1.0
}
pub fn is_empty_vec<T>(v: &[T]) -> bool {
    v.is_empty()
}
pub fn is_empty_map(v: &serde_json::Map<String, serde_json::Value>) -> bool {
    v.is_empty()
}
/// Read a field's value and drop it, giving `None`: for state that is never taken from a file.
pub fn read_as_none<'de, D: serde::Deserializer<'de>, T>(d: D) -> Result<Option<T>, D::Error> {
    <serde::de::IgnoredAny as serde::Deserialize>::deserialize(d)?;
    Ok(None)
}

/// Read a field's value when it holds at most `most` values, counting itself and every list and
/// object in it, else `None`: the rest of a larger one is skipped as it is read, without being kept
/// in memory. For numbers and flags in lists and objects: a text is read as an empty one.
pub fn value_of_at_most<'de, D: serde::Deserializer<'de>>(d: D, most: usize) -> Result<Option<serde_json::Value>, D::Error> {
    let mut left = most;
    serde::de::DeserializeSeed::deserialize(AtMost(&mut left), d)
}

/// Reads a value and takes each value in it from the count left. `None` when the count runs out.
struct AtMost<'a>(&'a mut usize);

impl<'de> serde::de::DeserializeSeed<'de> for AtMost<'_> {
    type Value = Option<serde_json::Value>;

    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        let Some(left) = self.0.checked_sub(1) else { return read_as_none(d) };
        *self.0 = left;
        d.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for AtMost<'_> {
    type Value = Option<serde_json::Value>;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a value")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(Some(v.into()))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(Some(v.into()))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        Ok(Some(v.into()))
    }

    fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
        Ok(Some(v.into()))
    }

    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(Some(String::new().into()))
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(Some(serde_json::Value::Null))
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut list = vec![];
        while let Some(value) = seq.next_element_seed(AtMost(self.0))? {
            let Some(value) = value else {
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                return Ok(None);
            };
            list.push(value);
        }
        Ok(Some(list.into()))
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut out = serde_json::Map::new();
        while let Some(key) = map.next_key::<String>()? {
            let Some(value) = map.next_value_seed(AtMost(self.0))? else {
                while map.next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?.is_some() {}
                return Ok(None);
            };
            out.insert(key, value);
        }
        Ok(Some(out.into()))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    fn read(text: &str, most: usize) -> Option<Value> {
        let mut d = serde_json::Deserializer::from_str(text);
        let value = super::value_of_at_most(&mut d, most).unwrap();
        d.end().unwrap();
        value
    }

    /// Lists and objects count as one value besides those in them, at every depth.
    #[test]
    fn a_value_is_read_up_to_its_count_and_skipped_beyond_it() {
        let text = r#"{"a": [1, -2, 0.5], "b": {"c": true, "d": null}, "e": "text"}"#;
        assert_eq!(read(text, 9), Some(json!({"a": [1, -2, 0.5], "b": {"c": true, "d": null}, "e": ""})));
        assert_eq!([0, 1, 2, 4, 6, 8].map(|most| read(text, most).is_none()), [true; 6]);
        assert_eq!(read("7", 1), Some(json!(7)));
    }
}
