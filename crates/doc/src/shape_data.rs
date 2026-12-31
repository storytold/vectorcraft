//! The object data entry that holds a parametric shape's numbers, and the transform an open slice
//! keeps in it. The outline of a straight open slice is one line, which does not tell how the shape
//! was moved, turned or scaled, so [`Node::transform`] notes that here.

use craft_geom::Affine;
use serde_json::{Value, json};

use crate::Node;

/// The object data entry that holds a parametric shape's numbers (JSON). The `vc-` prefix marks it
/// as VectorCraft's own, which SVG export leaves out of the `data-*` attributes it writes.
pub const KEY: &str = "vc-pathtools-shape";
/// The longest entry read back (a damaged file's longer one is no shape).
pub const MAX_STORED: usize = 4096;
/// The entry's field that says the shape's slice, when it is cut as one, is drawn open. The entry
/// leaves it out while the setting is off.
pub const SLICE_OPEN: &str = "sliceOpen";
/// The entry's field with the transform from the outline its numbers draw to the path, as the six
/// coefficients of an affine map. It is left out while the path is that outline.
const MOVED: &str = "moved";

/// The text of the shape entry `n` has.
fn stored(n: &Node) -> Option<&str> {
    let data = &n.extras().attrs.as_deref()?.data;
    data.iter().find(|(k, _)| k == KEY).map(|(_, text)| text.as_str())
}

/// Give `n`, which takes the path of `from`, the shape entry of `from` too, or none when `from` has
/// none.
pub fn copy_stored(from: &Node, n: &mut Node) {
    let text = stored(from);
    if text == stored(n) {
        return;
    }
    n.edit_attrs(|a| {
        a.data.retain(|(k, _)| k != KEY);
        a.data.extend(text.map(|text| (KEY.into(), text.into())));
    });
}

/// The transform `entry` keeps ([`MOVED`]): the identity when it has none, `None` when it is damaged.
pub fn moved(entry: &Value) -> Option<Affine> {
    let Some(kept) = entry.get(MOVED) else { return Some(Affine::IDENTITY) };
    let c: Vec<f64> = kept.as_array()?.iter().map(Value::as_f64).collect::<Option<_>>()?;
    let m = Affine::new(c.try_into().ok()?);
    m.is_finite().then_some(m)
}

/// Adds `a` to the transform the shape entry in `data` keeps, when its slice is drawn open. A damaged
/// entry, and one the result would not be finite in, stays as it is.
pub(crate) fn transform(data: &mut [(String, String)], a: Affine) {
    let Some((_, text)) = data.iter_mut().find(|(k, _)| k == KEY) else { return };
    if a == Affine::IDENTITY || text.len() > MAX_STORED || !text.contains(SLICE_OPEN) {
        return;
    }
    let Ok(mut entry) = serde_json::from_str::<Value>(text) else { return };
    if entry.get(SLICE_OPEN) != Some(&Value::Bool(true)) {
        return;
    }
    let Some(m) = moved(&entry).map(|m| a * m).filter(Affine::is_finite) else { return };
    let Some(fields) = entry.as_object_mut() else { return };
    if m == Affine::IDENTITY {
        fields.remove(MOVED);
    } else {
        fields.insert(MOVED.into(), json!(m.as_coeffs()));
    }
    *text = entry.to_string();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(text: &str) -> Vec<(String, String)> {
        vec![("pivot".into(), "1,2".into()), (KEY.into(), text.into())]
    }

    #[test]
    fn an_open_slices_entry_keeps_the_transforms_in_order() {
        let mut data = entry(r#"{"sliceOpen":true}"#);
        let (scale, shift) = (Affine::scale_non_uniform(2.0, 3.0), Affine::translate((10.0, 0.0)));
        transform(&mut data, scale);
        transform(&mut data, shift);
        let kept: Value = serde_json::from_str(&data[1].1).unwrap();
        assert_eq!(moved(&kept), Some(shift * scale));
        assert_eq!(data[0].1, "1,2");
        // Moved back to where it was drawn, it keeps none.
        let mut data = entry(r#"{"sliceOpen":true}"#);
        transform(&mut data, shift);
        transform(&mut data, Affine::translate((-10.0, 0.0)));
        assert_eq!(data, entry(r#"{"sliceOpen":true}"#));
    }

    #[test]
    fn closed_and_damaged_entries_stay_as_they_are() {
        let long = format!(r#"{{"sliceOpen":true,"note":"{}"}}"#, "x".repeat(MAX_STORED));
        let damaged = r#"{"moved":[1,0,0,1,5],"sliceOpen":true}"#;
        for text in [r#"{"kind":"star"}"#, r#"{"sliceOpen":false}"#, r#"{"sliceOpen":"yes"}"#, r#"{"sliceOpen":true"#, "[]", damaged, &long] {
            let mut data = entry(text);
            transform(&mut data, Affine::translate((10.0, 0.0)));
            assert_eq!(data, entry(text));
        }
        // A transform too large to keep.
        let mut data = entry(r#"{"sliceOpen":true}"#);
        transform(&mut data, Affine::scale(f64::INFINITY));
        assert_eq!(data, entry(r#"{"sliceOpen":true}"#));
        assert_eq!(moved(&json!({"sliceOpen": true})), Some(Affine::IDENTITY));
        for bad in [json!({"moved": [1, 0, 0, 1, 5]}), json!({"moved": [1, 0, 0, 1, 5, "x"]}), json!({"moved": 3})] {
            assert_eq!(moved(&bad), None, "{bad}");
        }
    }
}
