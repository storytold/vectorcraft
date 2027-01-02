//! A color as a command's parameters and a script's answers give it in JSON.

use serde_json::Value;

use crate::Color;

/// A colour from `"#rrggbb"`, a colour key (`"cmyk 0 100 100 0"`, `"lab 55 60 40"`), `[r,g,b]` (0..1),
/// `{"c":..,"m":..,"y":..,"k":..}` (percent when any component is above 1, else 0..1), `{"gray":..}` or `{"l":..,"a":..,"b":..}` (CIE Lab: L 0..100, a and b about
/// −128..127). `None` for a hex color with an alpha part (`#rrggbbaa` or `#rgba`, with or without the `#`),
/// and for a color with a component too large to store ([`color_is_finite`]).
pub fn color_value(v: &Value) -> Option<Color> {
    given_color(v).filter(color_is_finite)
}

/// Is every component of `c` finite? A number past `f32::MAX`, such as `{"c": 1e300}`, is stored
/// as an infinity.
pub fn color_is_finite(c: &Color) -> bool {
    match *c {
        Color::Rgb { r, g, b } | Color::Lab { l: r, a: g, b } => [r, g, b].iter().all(|x| x.is_finite()),
        Color::Cmyk { c, m, y, k } => [c, m, y, k].iter().all(|x| x.is_finite()),
        Color::Gray { k } => k.is_finite(),
    }
}

/// The color `v` gives: a color object with a `model`, as documents and brushes store one, with its
/// components unscaled, or another form that [`color_value`] reads. `None` for any other value, and for a
/// component too large to store ([`color_is_finite`]).
pub fn stored_color_value(v: &Value) -> Option<Color> {
    if v.get("model").is_some() {
        return serde_json::from_value(v.clone()).ok().filter(color_is_finite);
    }
    color_value(v)
}

/// The color `v` gives, as [`color_value`] reads it, with its components unchecked.
fn given_color(v: &Value) -> Option<Color> {
    match v {
        Value::String(s) if hex_with_alpha(s) => None,
        // A hex, or a colour key ("cmyk 0 100 100 0", as Recolor Artwork lists colours).
        Value::String(s) => Color::from_hex(s).or_else(|| crate::recolor::ColorKey::parse(s).map(|k| k.color())),
        Value::Array(a) if a.len() >= 3 => Some(Color::rgb(a[0].as_f64()? as f32, a[1].as_f64()? as f32, a[2].as_f64()? as f32)),
        Value::Object(o) => {
            if let (Some(c), Some(m), Some(y), Some(k)) = (o.get("c"), o.get("m"), o.get("y"), o.get("k")) {
                // One scale for the whole colour: percent when any component is above 1, else 0..1.
                // Deciding per component read {c: 18, k: 0.79} as K 79 %.
                let v = [c.as_f64()?, m.as_f64()?, y.as_f64()?, k.as_f64()?];
                let scale = if v.iter().any(|x| *x > 1.0) { 100.0 } else { 1.0 };
                let f = |x: f64| (x / scale) as f32;
                return Some(Color::cmyk(f(v[0]), f(v[1]), f(v[2]), f(v[3])));
            }
            if let Some(g) = o.get("gray") {
                let g = g.as_f64()?;
                return Some(Color::gray(if g > 1.0 { g / 100.0 } else { g } as f32));
            }
            if let (Some(l), Some(a), Some(b), None) = (o.get("l"), o.get("a"), o.get("b"), o.get("model")) {
                return Some(Color::lab(l.as_f64()? as f32, a.as_f64()? as f32, b.as_f64()? as f32));
            }
            serde_json::from_value(v.clone()).ok()
        }
        _ => None,
    }
}

/// Is `s` a hex color with an alpha part: eight or four hex digits, with or without the `#`?
/// [`Color::from_hex`] reads `#rrggbbaa` as `#rrggbb`, without the alpha.
pub fn hex_with_alpha(s: &str) -> bool {
    let s = s.trim();
    let h = s.strip_prefix('#').unwrap_or(s);
    matches!(h.len(), 4 | 8) && h.chars().all(|c| c.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_stored_color_is_read_unscaled_and_any_other_form_as_a_param_is() {
        // A stored CMYK color gives its components from 0 to 1; a param gives them in percent when one is above 1.
        let stored = Color::cmyk(0.5, 0.0, 1.0, 0.25);
        assert_eq!(stored_color_value(&serde_json::to_value(stored).unwrap()), Some(stored));
        assert_eq!(stored_color_value(&json!({"c": 50, "m": 0, "y": 100, "k": 25})), Some(stored));
        assert_eq!(stored_color_value(&json!("#ff0000")), Some(Color::rgb(1.0, 0.0, 0.0)));
        for v in [json!({"model": "gray", "k": 1e300}), json!({"model": "rgb"}), json!("red-ish"), json!(5), json!(null)] {
            assert_eq!(stored_color_value(&v), None, "{v}");
        }
    }
}
