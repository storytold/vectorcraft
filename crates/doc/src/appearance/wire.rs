//! Decode appearance rows with the kind first directly into their typed fields.

use std::borrow::Cow;
use std::cell::Cell;
use std::fmt;

use serde::de::value::{BorrowedStrDeserializer, MapAccessDeserializer, SeqAccessDeserializer, StrDeserializer, StringDeserializer};
use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, forward_to_deserialize_any};

use super::{AppearanceItem, FillLayer, StrokeLayer};

/// Older writers may put the tag anywhere, and Serde also accepts a positional row. Keep
/// Serde's buffered reader for those shapes so ordering and duplicate fields behave as before.
#[derive(Deserialize)]
#[serde(rename = "AppearanceItem", tag = "kind", rename_all = "lowercase")]
enum BufferedRow {
    Fill(FillLayer),
    Stroke(Box<StrokeLayer>),
}

impl From<BufferedRow> for AppearanceItem {
    fn from(row: BufferedRow) -> Self {
        match row {
            BufferedRow::Fill(fill) => Self::Fill(fill),
            BufferedRow::Stroke(stroke) => Self::Stroke(*stroke),
        }
    }
}

#[derive(Deserialize)]
#[serde(variant_identifier, rename_all = "lowercase")]
enum Kind {
    Fill,
    Stroke,
}

impl<'de> Deserialize<'de> for AppearanceItem {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(Row)
    }
}

struct Row;

impl<'de> Visitor<'de> for Row {
    type Value = AppearanceItem;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an appearance row")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        match map.next_key::<FirstField<'de>>()? {
            Some(FirstField::Kind) => {
                let kind = map.next_value::<Kind>()?;
                match kind {
                    Kind::Fill => FillLayer::deserialize(StreamedRow(map)).map(AppearanceItem::Fill),
                    Kind::Stroke => StrokeLayer::deserialize(StreamedRow(map)).map(AppearanceItem::Stroke),
                }
            }
            Some(FirstField::Other(key)) => BufferedRow::deserialize(MapAccessDeserializer::new(ReplayFirst { key: Some(key), map })).map(Into::into),
            None => Err(de::Error::missing_field("kind")),
        }
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        BufferedRow::deserialize(SeqAccessDeserializer::new(seq)).map(Into::into)
    }
}

enum FirstField<'de> {
    Kind,
    Other(Cow<'de, str>),
}

impl<'de> Deserialize<'de> for FirstField<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Key;

        impl<'de> Visitor<'de> for Key {
            type Value = FirstField<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an appearance row field name")
            }

            fn visit_borrowed_str<E: de::Error>(self, name: &'de str) -> Result<Self::Value, E> {
                Ok(if name == "kind" { FirstField::Kind } else { FirstField::Other(Cow::Borrowed(name)) })
            }

            fn visit_str<E: de::Error>(self, name: &str) -> Result<Self::Value, E> {
                Ok(if name == "kind" { FirstField::Kind } else { FirstField::Other(Cow::Owned(name.to_owned())) })
            }

            fn visit_string<E: de::Error>(self, name: String) -> Result<Self::Value, E> {
                Ok(if name == "kind" { FirstField::Kind } else { FirstField::Other(Cow::Owned(name)) })
            }
        }

        deserializer.deserialize_identifier(Key)
    }
}

/// Return the first key again to the buffered reader. Its value is still in the source map.
struct ReplayFirst<'de, A> {
    key: Option<Cow<'de, str>>,
    map: A,
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for ReplayFirst<'de, A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, A::Error> {
        match self.key.take() {
            Some(Cow::Borrowed(key)) => seed.deserialize(BorrowedStrDeserializer::new(key)).map(Some),
            Some(Cow::Owned(key)) => seed.deserialize(StringDeserializer::new(key)).map(Some),
            None => self.map.next_key_seed(seed),
        }
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, A::Error> {
        self.map.next_value_seed(seed)
    }
}

/// Give the typed reader the remaining fields after the tag.
struct StreamedRow<A>(A);

// Not carried: one call sets it and reads it, on one thread.
thread_local! {
    static STREAMING: Cell<bool> = const { Cell::new(false) };
}

struct Streaming(bool);

impl Streaming {
    fn set(on: bool) -> Self {
        Self(STREAMING.replace(on))
    }
}

impl Drop for Streaming {
    fn drop(&mut self) {
        STREAMING.set(self.0);
    }
}

/// Keep Serde's original intermediate representation for fields that depend on it.
/// For example, the buffered reader reads decimal opacity as f64 before narrowing to f32,
/// and validates JSON values in unknown fields inside effects and other nested structures.
/// A flattened struct owns its buffered values, as a tagged enum does. An untagged enum borrows them, and
/// then refuses the empty object that a variant without a value may have.
pub(super) fn read_buffered<'de, D: Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<T, D::Error> {
    if !STREAMING.get() {
        return T::deserialize(deserializer);
    }
    let _streaming = Streaming::set(false);
    #[derive(Deserialize)]
    struct Buffered<T> {
        #[serde(flatten)]
        only: Only<T>,
    }
    #[derive(Deserialize)]
    struct Only<T> {
        value: T,
    }
    let buffered = Buffered::deserialize(MapAccessDeserializer::new(OneValue(Some(deserializer))))?;
    Ok(buffered.only.value)
}

/// A map of one entry, `value`, which the deserializer gives.
struct OneValue<D>(Option<D>);

impl<'de, D: Deserializer<'de>> MapAccess<'de> for OneValue<D> {
    type Error = D::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, D::Error> {
        self.0.as_ref().map(|_| seed.deserialize(BorrowedStrDeserializer::new("value"))).transpose()
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, D::Error> {
        let value = self.0.take().ok_or_else(|| de::Error::custom("the value was already read"))?;
        seed.deserialize(value)
    }
}

impl<'de, A: MapAccess<'de>> Deserializer<'de> for StreamedRow<A> {
    type Error = A::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, A::Error> {
        self.deserialize_struct("appearance row", &[], visitor)
    }

    fn deserialize_struct<V: Visitor<'de>>(self, _: &'static str, fields: &'static [&'static str], visitor: V) -> Result<V::Value, A::Error> {
        let _streaming = Streaming::set(true);
        visitor.visit_map(RowFields { map: self.0, fields, unknown: false })
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        option unit unit_struct newtype_struct seq tuple tuple_struct map enum identifier ignored_any
    }
}

struct RowFields<A> {
    map: A,
    fields: &'static [&'static str],
    unknown: bool,
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for RowFields<A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, A::Error> {
        self.map.next_key_seed(Field { seed, fields: self.fields, unknown: &mut self.unknown })
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, A::Error> {
        if self.unknown {
            // The buffered reader validates unknown fields before discarding them. For example,
            // a syntactically valid JSON number outside the representable range is an error.
            seed.deserialize(self.map.next_value::<serde_json::Value>()?).map_err(de::Error::custom)
        } else {
            self.map.next_value_seed(seed)
        }
    }
}

struct Field<'a, K> {
    seed: K,
    fields: &'static [&'static str],
    unknown: &'a mut bool,
}

impl<'de, K: DeserializeSeed<'de>> DeserializeSeed<'de> for Field<'_, K> {
    type Value = K::Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_identifier(self)
    }
}

impl<'de, K: DeserializeSeed<'de>> Visitor<'de> for Field<'_, K> {
    type Value = K::Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an appearance row field name")
    }

    fn visit_str<E: de::Error>(self, key: &str) -> Result<Self::Value, E> {
        if key == "kind" {
            return Err(E::duplicate_field("kind"));
        }
        *self.unknown = !self.fields.contains(&key);
        self.seed.deserialize(StrDeserializer::new(key))
    }

    fn visit_borrowed_str<E: de::Error>(self, key: &'de str) -> Result<Self::Value, E> {
        if key == "kind" {
            return Err(E::duplicate_field("kind"));
        }
        *self.unknown = !self.fields.contains(&key);
        self.seed.deserialize(BorrowedStrDeserializer::new(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffered(json: &str) -> Result<AppearanceItem, serde_json::Error> {
        let mut source = serde_json::Deserializer::from_str(json);
        let item = BufferedRow::deserialize(&mut source)?;
        source.end()?;
        Ok(item.into())
    }

    #[test]
    fn appearance_rows_match_the_buffered_reader() {
        for json in [
            r#"{"kind":"fill","paint":{"type":"none"},"opacity":0.75,"visible":false}"#,
            r#"{"kind":"fill","paint":{"type":"none"},"opacity":0.5000000298023224}"#,
            r#"{"kind":"stroke","paint":{"type":"none"},"width":1.2345678901234567,"miter_limit":0,"overprint":true}"#,
            r#"{"paint":{"type":"none"},"kind":"fill"}"#,
            r#"{"width":2,"paint":{"type":"none"},"kind":"stroke"}"#,
            r#"{"ki\u006ed":"fill","pa\u0069nt":{"type":"none"},"future":{"entries":[1,null,"x"]}}"#,
            r#"{"kind":"fill","paint":{"type":"none"},"width":{"not":"a fill field"}}"#,
            r#"["fill",{"type":"none"}]"#,
            r#"["stroke",{"type":"none"},2]"#,
            // A buffered variant without a value may have an empty object.
            r#"{"kind":"fill","paint":{"type":"none"},"blend":{"Multiply":{}}}"#,
            r#"{"kind":"stroke","paint":{"type":"none"},"width":2,"blend":{"Screen":{}},"gradient_mode":{"Along":{}}}"#,
            r#"{"kind":"stroke","paint":{"type":"none"},"width":2,"cap":{"Round":{}},"join":{"Bevel":{}}}"#,
            r#"{"kind":"stroke","paint":{"type":"none"},"width":2,"align":{"Inside":{}},"arrow_align":{"Tip":{}}}"#,
        ] {
            let old = buffered(json).unwrap();
            let new = serde_json::from_str::<AppearanceItem>(json).unwrap();
            assert_eq!(old, new, "{json}");
            assert_eq!(serde_json::to_vec(&old).unwrap(), serde_json::to_vec(&new).unwrap(), "{json}");
            let value: serde_json::Value = serde_json::from_str(json).unwrap();
            assert_eq!(serde_json::from_value::<AppearanceItem>(value).unwrap(), old, "{json}");
        }
    }

    #[test]
    fn streamed_appearance_rows_keep_paints_brush_options_and_effects() {
        use super::super::{Effect, Paint};

        let mut stroke = StrokeLayer::new(Paint::Pattern { pattern: "paper".into(), xf: craft_geom::Affine::scale(1.75) }, 2.25);
        stroke.brush = Some("Ink".into());
        stroke.brush_options.insert("pressure".into(), serde_json::json!([0.2, 0.8]));
        stroke.effects.push(Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 2.5}), visible: true });
        let expected = AppearanceItem::Stroke(stroke);
        let json = serde_json::to_string(&expected).unwrap();
        assert!(json.starts_with(r#"{"kind":"stroke","#));
        assert_eq!(serde_json::from_str::<AppearanceItem>(&json).unwrap(), expected);
        assert_eq!(buffered(&json).unwrap(), expected);
    }

    #[test]
    fn appearance_rows_reject_invalid_input_like_the_buffered_reader() {
        for json in [
            r#"{}"#,
            r#"{"kind":"unknown","paint":{"type":"none"}}"#,
            r#"{"kind":{"fill":null},"paint":{"type":"none"}}"#,
            r#"{"kind":"fill","kind":"fill","paint":{"type":"none"}}"#,
            r#"{"paint":{"type":"none"},"kind":"fill","ki\u006ed":"stroke"}"#,
            r#"{"kind":"stroke","paint":{"type":"none"},"width":2,"width":3}"#,
            r#"{"paint":{"type":"none"},"paint":{"type":"none"},"kind":"fill"}"#,
            r#"{"kind":"fill","paint":{"type":"none","type":"solid"}}"#,
            r#"{"kind":"fill","paint":{"type":"none"},"unknown":{"value":1e999}}"#,
            r#"{"kind":"fill","paint":{"type":"none"},"effects":[{"id":"rasterize","unknown":1e999}]}"#,
            r#"{"kind":"stroke","paint":{"type":"none"},"width":2,"effects":[{"id":"a","id":"b"}]}"#,
            r#"{"kind":"stroke","paint":{"type":"none"},"width":1e999}"#,
            r#"{"kind":"fill","paint":{"type":"none"},"opacity":"0.5"}"#,
            r#"{"kind":"stroke","paint":{"type":"none"}}"#,
        ] {
            assert!(buffered(json).is_err(), "the reference accepted {json}");
            assert!(serde_json::from_str::<AppearanceItem>(json).is_err(), "the stream reader accepted {json}");
        }
    }
}
