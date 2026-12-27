//! The object data entry that holds a parametric shape's numbers, and the transform an open slice
//! keeps in it. The outline of a straight open slice is one line, which does not tell how the shape
//! was moved, turned or scaled, so [`Node::transform`](crate::Node::transform) notes that here.

use craft_geom::Affine;
use serde_json::{Value, json};

/// The object data entry that holds a parametric shape's numbers (JSON). The `vc-` prefix marks it
/// as VectorCraft's own, which SVG export leaves out of the `data-*` attributes it writes.
pub const KEY: &str = "vc-pathtools-shape";
/// The longest entry read back (a damaged file's longer one is no shape).
pub const MAX_STORED: usize = 4096;
/// The entry's field that says a slice is drawn open. Entries of closed shapes leave it out.
pub const SLICE_OPEN: &str = "sliceOpen";
/// The entry's field with the transform from the outline its numbers draw to the path, as the six
/// coefficients of an affine map. It is left out while the path is that outline.
const MOVED: &str = "moved";

/// The transform `entry` keeps ([`MOVED`]).
pub fn moved(entry: &Value) -> Option<Affine> {
    let c: Vec<f64> = entry.get(MOVED)?.as_array()?.iter().map(Value::as_f64).collect::<Option<_>>()?;
    let m = Affine::new(c.try_into().ok()?);
    m.is_finite().then_some(m)
}

/// Adds `a` to the transform the shape entry in `data` keeps, when its slice is drawn open.
pub(crate) fn transform(data: &mut [(String, String)], a: Affine) {
    let Some((_, text)) = data.iter_mut().find(|(k, _)| k == KEY) else { return };
    if a == Affine::IDENTITY || text.len() > MAX_STORED || !text.contains(SLICE_OPEN) {
        return;
    }
    let Ok(mut entry) = serde_json::from_str::<Value>(text) else { return };
    if entry.get(SLICE_OPEN) != Some(&Value::Bool(true)) {
        return;
    }
    let m = a * moved(&entry).unwrap_or(Affine::IDENTITY);
    let Some(fields) = entry.as_object_mut() else { return };
    if m == Affine::IDENTITY || !m.is_finite() {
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
        for text in [r#"{"kind":"star"}"#, r#"{"sliceOpen":false}"#, r#"{"sliceOpen":"yes"}"#, r#"{"sliceOpen":true"#, "[]"] {
            let mut data = entry(text);
            transform(&mut data, Affine::translate((10.0, 0.0)));
            assert_eq!(data, entry(text));
        }
        for bad in [json!({"moved": [1, 0, 0, 1, 5]}), json!({"moved": [1, 0, 0, 1, 5, "x"]}), json!({"moved": 3})] {
            assert_eq!(moved(&bad), None, "{bad}");
        }
    }
}
